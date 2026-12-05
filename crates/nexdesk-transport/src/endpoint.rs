use std::{
    collections::VecDeque,
    io::ErrorKind,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    net::UdpSocket,
    sync::{Notify, mpsc, oneshot, watch},
    task::JoinHandle,
};

use crate::{
    Error, NativeDiagnostics,
    congestion::{Controller, Measurements, REPORT_INTERVAL, Rtt, TransportStats},
    crypto::{MasterKey, OpenedPacket, Role, SessionCrypto},
    datagrams::{Datagram, DatagramReader, DatagramWriter},
    fec::{Decoder, Encoder, FecPolicy},
    feedback::Feedback,
    mux::{Mux, Priority},
    pacer::{VideoPacer, wire_rate_bps},
    packet::{HEADER_LEN, MAX_PAYLOAD, MTU, PacketType, TAG_LEN, TIMESTAMP_LEN, Wire},
    reliable::{self, ACK_TIMEOUT, MAX_STREAM_PAYLOAD, ReceiveWindow, SendWindow, StreamId},
    video::{
        Assembly, EncodedFrame, KEYFRAME_DEADLINE, KEYFRAME_INTERVAL, Reassembler, SHARD_PAYLOAD,
        VIDEO_PAYLOAD, VideoFrame, newer,
    },
};

const STREAM_QUEUE: usize = 16;
const VIDEO_QUEUE: usize = 3;
const AUDIO_QUEUE: usize = 4;
const PING_INTERVAL: Duration = Duration::from_millis(250);
const MAINTENANCE: Duration = Duration::from_millis(4);
const RESEND_TTL: Duration = Duration::from_millis(80);
const FRAME_SPREAD: Duration = Duration::from_millis(6);
const VIDEO_DATAGRAM_BYTES: usize = HEADER_LEN + TIMESTAMP_LEN + VIDEO_PAYLOAD + TAG_LEN;
pub const MAX_INPUT_PAYLOAD: usize = MAX_PAYLOAD - 8;

#[derive(Clone, Copy, Debug)]
pub struct EndpointConfig {
    pub initial_mbps: u8,
    pub max_mbps: u8,
    pub low_latency_fec: bool,
    pub relayed: bool,
    pub frame_drop_feedback: bool,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            initial_mbps: 8,
            max_mbps: 48,
            low_latency_fec: false,
            relayed: false,
            frame_drop_feedback: false,
        }
    }
}

struct TimedPayload {
    data: Vec<u8>,
    queued_at: Instant,
}

struct StreamPort {
    send: mpsc::Sender<Vec<u8>>,
    receive: Mutex<Option<mpsc::Receiver<Vec<u8>>>>,
}

/// A single reliable stream. Messages are delivered in order within the
/// stream, independent of the backpressure on the other three streams.
pub struct ReliableStream {
    sender: ReliableSender,
    receiver: ReliableReceiver,
}

pub struct ReliableSender {
    send: mpsc::Sender<Vec<u8>>,
    wake: Arc<Notify>,
}

pub struct ReliableReceiver {
    receive: mpsc::Receiver<Vec<u8>>,
    wake: Arc<Notify>,
}

impl ReliableStream {
    pub async fn send(&self, record: Vec<u8>) -> Result<(), Error> {
        self.sender.send(record).await
    }

    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.receiver.recv().await
    }

    pub fn split(self) -> (ReliableSender, ReliableReceiver) {
        (self.sender, self.receiver)
    }
}

impl ReliableSender {
    /// Enqueues a record. Retries and acknowledgments run in the endpoint.
    pub async fn send(&self, record: Vec<u8>) -> Result<(), Error> {
        validate(&record, MAX_STREAM_PAYLOAD)?;
        self.send.send(record).await.map_err(|_| Error::Closed)?;
        self.wake.notify_one();
        Ok(())
    }
}

impl ReliableReceiver {
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        let record = self.receive.recv().await?;
        self.wake.notify_one();
        Some(record)
    }
}

/// A connected UDP path. Bind the socket and authenticate the peer before
/// constructing it. Input uses a one-slot mailbox, while media and ARQ have
/// bounded queues. The application may subscribe to the target bitrate and
/// IDR requests for its encoder.
pub struct Endpoint {
    input_send: watch::Sender<Option<Arc<TimedPayload>>>,
    input_recv: tokio::sync::Mutex<watch::Receiver<Option<Vec<u8>>>>,
    audio_send: mpsc::Sender<TimedPayload>,
    audio_recv: tokio::sync::Mutex<mpsc::Receiver<Vec<u8>>>,
    video_send: mpsc::Sender<(VideoFrame, PendingVideo)>,
    video_recv: tokio::sync::Mutex<mpsc::Receiver<VideoFrame>>,
    video_depth: Arc<AtomicUsize>,
    streams: Vec<StreamPort>,
    stats: watch::Receiver<TransportStats>,
    keyframe: tokio::sync::Mutex<watch::Receiver<u64>>,
    request_keyframe: Arc<AtomicBool>,
    bitrate_cap: watch::Sender<u32>,
    wake: Arc<Notify>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    io: Option<JoinHandle<Result<(), Error>>>,
    workers: [JoinHandle<()>; 2],
}

impl Endpoint {
    pub async fn connect(
        socket: UdpSocket,
        peer: SocketAddr,
        key: MasterKey,
        session_id: u32,
        role: Role,
        config: EndpointConfig,
    ) -> Result<Self, Error> {
        if peer.port() == 0 || peer.ip().is_unspecified() || peer.ip().is_multicast() {
            return Err(Error::Configuration);
        }
        socket.connect(peer).await?;
        let (reader, writer) = DatagramReader::udp(socket);
        Self::start(
            reader,
            writer,
            key,
            session_id,
            role,
            config,
            NativeDiagnostics::default(),
        )
    }

    /// Uses an already selected UDP path such as a TURN allocation. Each
    /// channel carries one complete datagram. Its owner closes the path by
    /// dropping either channel.
    pub fn connect_datagrams(
        incoming: mpsc::Receiver<Vec<u8>>,
        outgoing: mpsc::Sender<Vec<u8>>,
        key: MasterKey,
        session_id: u32,
        role: Role,
        config: EndpointConfig,
    ) -> Result<Self, Error> {
        Self::connect_datagrams_with_diagnostics(
            incoming,
            outgoing,
            key,
            session_id,
            role,
            config,
            NativeDiagnostics::default(),
        )
    }

    pub fn connect_datagrams_with_diagnostics(
        incoming: mpsc::Receiver<Vec<u8>>,
        outgoing: mpsc::Sender<Vec<u8>>,
        key: MasterKey,
        session_id: u32,
        role: Role,
        config: EndpointConfig,
        diagnostics: NativeDiagnostics,
    ) -> Result<Self, Error> {
        let (reader, writer) = DatagramReader::channels(incoming, outgoing);
        Self::start(reader, writer, key, session_id, role, config, diagnostics)
    }

    pub fn connect_fixed_datagrams(
        incoming: mpsc::Receiver<Datagram>,
        outgoing: mpsc::Sender<Datagram>,
        key: MasterKey,
        session_id: u32,
        role: Role,
        config: EndpointConfig,
        diagnostics: NativeDiagnostics,
    ) -> Result<Self, Error> {
        let (reader, writer) = DatagramReader::fixed_channels(incoming, outgoing);
        Self::start(reader, writer, key, session_id, role, config, diagnostics)
    }

    fn start(
        reader: DatagramReader,
        writer: DatagramWriter,
        key: MasterKey,
        session_id: u32,
        role: Role,
        config: EndpointConfig,
        diagnostics: NativeDiagnostics,
    ) -> Result<Self, Error> {
        if !(1..=80).contains(&config.max_mbps) || !(1..=80).contains(&config.initial_mbps) {
            return Err(Error::Configuration);
        }
        let crypto = SessionCrypto::new(key, session_id, role)?;
        let wake = Arc::new(Notify::new());
        let (input_send, input_in) = watch::channel(None);
        let (input_out, input_recv) = watch::channel(None);
        let (audio_send, audio_in) = mpsc::channel(AUDIO_QUEUE);
        let (audio_out, audio_recv) = mpsc::channel(AUDIO_QUEUE);
        let (video_send, encode_in) = mpsc::channel(VIDEO_QUEUE);
        let (encode_out, encoded) = mpsc::channel(VIDEO_QUEUE);
        let (decode, decode_in) = mpsc::channel(VIDEO_QUEUE);
        let (decode_out, decoded) = mpsc::channel(VIDEO_QUEUE);
        let (video_out, video_recv) = mpsc::channel(VIDEO_QUEUE);
        let (keyframe_out, keyframe) = watch::channel(0);
        let request_keyframe = Arc::new(AtomicBool::new(false));
        let (bitrate_cap, rate_limit) = watch::channel(u32::from(config.max_mbps) * 1_000_000);
        let (stop, stopped) = oneshot::channel();
        let mut streams = Vec::with_capacity(StreamId::ALL.len());
        let stream_io = std::array::from_fn(|_| {
            let (send, commands) = mpsc::channel(STREAM_QUEUE);
            let (out, receive) = mpsc::channel(STREAM_QUEUE);
            streams.push(StreamPort {
                send,
                receive: Mutex::new(Some(receive)),
            });
            StreamIo {
                commands,
                out,
                tx: SendWindow::default(),
                rx: ReceiveWindow::default(),
            }
        });
        let now = Instant::now();
        let controller = Controller::new(
            now,
            u32::from(config.initial_mbps) * 1_000_000,
            u32::from(config.max_mbps) * 1_000_000,
        )
        .with_relay(config.relayed);
        let mut initial = TransportStats::default();
        controller.write_stats(&mut initial);
        let (stat_out, stats) = watch::channel(initial);
        let encoder = tokio::spawn(encode_video(
            encode_in,
            encode_out,
            stats.clone(),
            wake.clone(),
            config.low_latency_fec,
        ));
        let decoder = tokio::spawn(decode_video(decode_in, decode_out, wake.clone()));
        let io = tokio::spawn(
            Actor {
                reader,
                writer,
                crypto,
                wake: wake.clone(),
                start: now,
                last_packet: now,
                last_report: now,
                next_ping: now,
                ping: None,
                rtt: Rtt::default(),
                measurements: Measurements::new(now),
                controller,
                video_pacer: VideoPacer::new(now, initial.target_bps),
                input_in,
                input_out,
                next_input: 1,
                last_input: 0,
                audio_in,
                audio_out,
                encoded,
                decode,
                decoded,
                video_out,
                cache: VecDeque::with_capacity(VIDEO_QUEUE),
                reassembler: Reassembler::default(),
                keyframe_out,
                request_keyframe: request_keyframe.clone(),
                manual_keyframe_at: None,
                rate_limit,
                mux: Mux::default(),
                pending_datagram: None,
                streams: stream_io,
                bulk_cursor: 0,
                stat_out,
                stats: initial,
                report_frame: false,
                frame_drop_feedback: config.frame_drop_feedback,
                peer_report_sequence: 0,
                peer_keyframe_at: None,
                last_video_send: None,
            }
            .run(stopped, diagnostics),
        );
        Ok(Self {
            input_send,
            input_recv: tokio::sync::Mutex::new(input_recv),
            audio_send,
            audio_recv: tokio::sync::Mutex::new(audio_recv),
            video_send,
            video_recv: tokio::sync::Mutex::new(video_recv),
            video_depth: Arc::default(),
            streams,
            stats,
            keyframe: tokio::sync::Mutex::new(keyframe),
            request_keyframe,
            bitrate_cap,
            wake,
            stop: Mutex::new(Some(stop)),
            io: Some(io),
            workers: [encoder, decoder],
        })
    }

    pub fn send_input(&self, data: Vec<u8>) -> Result<(), Error> {
        validate(&data, MAX_INPUT_PAYLOAD)?;
        self.input_send
            .send(Some(Arc::new(TimedPayload {
                data,
                queued_at: Instant::now(),
            })))
            .map_err(|_| Error::Closed)?;
        self.wake.notify_one();
        Ok(())
    }

    pub async fn recv_input(&self) -> Option<Vec<u8>> {
        let mut receive = self.input_recv.lock().await;
        receive.changed().await.ok()?;
        receive.borrow_and_update().clone()
    }

    pub fn send_audio(&self, data: Vec<u8>) -> Result<(), Error> {
        validate(&data, MAX_PAYLOAD)?;
        self.audio_send
            .try_send(TimedPayload {
                data,
                queued_at: Instant::now(),
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::QueueFull,
                mpsc::error::TrySendError::Closed(_) => Error::Closed,
            })?;
        self.wake.notify_one();
        Ok(())
    }

    pub async fn recv_audio(&self) -> Option<Vec<u8>> {
        self.audio_recv.lock().await.recv().await
    }

    pub async fn send_video(&self, frame: VideoFrame) -> Result<(), Error> {
        frame.validate()?;
        let slot = self.video_send.reserve().await.map_err(|_| Error::Closed)?;
        slot.send((frame, PendingVideo::new(&self.video_depth)));
        Ok(())
    }

    pub fn try_send_video(&self, frame: VideoFrame) -> Result<(), Error> {
        frame.validate()?;
        let slot = self.video_send.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => Error::QueueFull,
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
        })?;
        slot.send((frame, PendingVideo::new(&self.video_depth)));
        Ok(())
    }

    /// Original frames accepted for sending, including FEC work and the
    /// currently paced frame. The resend cache and repairs are excluded.
    pub fn queued_video_frames(&self) -> usize {
        self.video_depth.load(Ordering::Relaxed)
    }

    pub async fn recv_video(&self) -> Option<VideoFrame> {
        self.video_recv.lock().await.recv().await
    }

    pub fn open_stream(&self, id: StreamId) -> Result<ReliableStream, Error> {
        let port = &self.streams[id as usize];
        let receive = port
            .receive
            .lock()
            .map_err(|_| Error::Closed)?
            .take()
            .ok_or(Error::StreamOpen)?;
        Ok(ReliableStream {
            sender: ReliableSender {
                send: port.send.clone(),
                wake: self.wake.clone(),
            },
            receiver: ReliableReceiver {
                receive,
                wake: self.wake.clone(),
            },
        })
    }

    pub async fn recv_keyframe_request(&self) -> Option<()> {
        self.keyframe.lock().await.changed().await.ok()
    }

    pub fn request_keyframe(&self) {
        self.request_keyframe.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    pub fn set_bitrate_limit(&self, bps: u32) {
        self.bitrate_cap
            .send_replace(bps.clamp(1_000_000, 80_000_000));
        self.wake.notify_one();
    }

    pub fn is_closed(&self) -> bool {
        self.io.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn stats(&self) -> TransportStats {
        *self.stats.borrow()
    }

    pub fn subscribe_stats(&self) -> watch::Receiver<TransportStats> {
        self.stats.clone()
    }

    /// Close the datagram path even while media workers own an endpoint clone.
    pub fn disconnect(&self) {
        if let Some(stop) = self.stop.lock().ok().and_then(|mut stop| stop.take()) {
            let _ = stop.send(());
        }
    }

    pub async fn close(mut self) -> Result<(), Error> {
        self.disconnect();
        let result = if let Some(task) = self.io.as_mut() {
            task.await.map_err(|_| Error::Closed)?
        } else {
            Ok(())
        };
        self.io.take();
        result
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(task) = &self.io {
            task.abort();
        }
        for worker in &self.workers {
            worker.abort();
        }
    }
}

fn validate(data: &[u8], limit: usize) -> Result<(), Error> {
    if data.is_empty() || data.len() > limit {
        return Err(Error::Payload);
    }
    Ok(())
}

struct PendingVideo(Arc<AtomicUsize>);

impl PendingVideo {
    fn new(depth: &Arc<AtomicUsize>) -> Self {
        depth.fetch_add(1, Ordering::Relaxed);
        Self(depth.clone())
    }
}

impl Drop for PendingVideo {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

type PendingEncodedFrame = (Arc<EncodedFrame>, PendingVideo);

async fn encode_video(
    mut frames: mpsc::Receiver<(VideoFrame, PendingVideo)>,
    output: mpsc::Sender<PendingEncodedFrame>,
    mut stats: watch::Receiver<TransportStats>,
    wake: Arc<Notify>,
    low_latency_fec: bool,
) {
    let mut policy = FecPolicy::default();
    let mut encoder = Encoder::default();
    loop {
        let (frame, pending) = tokio::select! {
            changed = stats.changed() => {
                if changed.is_err() { return; }
                policy.observe(stats.borrow_and_update().loss_rate_permille, Instant::now());
                continue;
            }
            frame = frames.recv() => match frame { Some(frame) => frame, None => return }
        };
        let now = Instant::now();
        policy.observe(stats.borrow_and_update().loss_rate_permille, now);
        let k = frame.data.len().div_ceil(SHARD_PAYLOAD) as u16;
        let m = policy.shards(k, frame.flags.key_frame, low_latency_fec, now);
        let encoded = if m == 0 {
            EncodedFrame::new(frame, 0, encoder.empty_parity())
        } else {
            let Ok((reused, encoded)) = tokio::task::spawn_blocking(move || {
                let encoded = encoder
                    .encode(&frame.data, usize::from(m))
                    .map(|parity| EncodedFrame::new(frame, m, parity));
                (encoder, encoded)
            })
            .await
            else {
                return;
            };
            encoder = reused;
            match encoded {
                Ok(frame) => frame,
                Err(_) => continue,
            }
        };
        if output.send((Arc::new(encoded), pending)).await.is_err() {
            return;
        }
        wake.notify_one();
    }
}

type Decoded = Result<(VideoFrame, usize), Error>;

async fn decode_video(
    mut jobs: mpsc::Receiver<Assembly>,
    output: mpsc::Sender<Decoded>,
    wake: Arc<Notify>,
) {
    let mut decoder = Decoder::default();
    while let Some(frame) = jobs.recv().await {
        let decoded = if frame.needs_recovery() {
            let Ok((reused, decoded)) = tokio::task::spawn_blocking(move || {
                let decoded = frame.finish(&mut decoder);
                (decoder, decoded)
            })
            .await
            else {
                return;
            };
            decoder = reused;
            decoded
        } else {
            frame.finish(&mut decoder)
        };
        if output.send(decoded).await.is_err() {
            return;
        }
        wake.notify_one();
    }
}

struct StreamIo {
    commands: mpsc::Receiver<Vec<u8>>,
    out: mpsc::Sender<Vec<u8>>,
    tx: SendWindow,
    rx: ReceiveWindow,
}

enum Packet {
    Plain(PacketType, Vec<u8>),
    Feedback {
        bytes: Vec<u8>,
        nacks: usize,
        keyframe: bool,
    },
    Stream(StreamId, u32),
    Input {
        id: u64,
        payload: Arc<TimedPayload>,
        redundant: bool,
    },
    Video(FrameSend),
}

struct SealedDatagram {
    bytes: [u8; MTU],
    length: usize,
    stamp: u32,
    priority: Priority,
    packet: Packet,
}

struct CachedFrame {
    frame: Arc<EncodedFrame>,
    resent: bool,
    finished_at: Option<Instant>,
}

struct FrameSend {
    frame: Arc<EncodedFrame>,
    resend: Vec<u16>,
    start: Option<Instant>,
    next: u16,
    _pending: Option<PendingVideo>,
}

impl FrameSend {
    fn new(frame: Arc<EncodedFrame>, resend: Vec<u16>, pending: Option<PendingVideo>) -> Self {
        Self {
            frame,
            resend,
            start: None,
            next: 0,
            _pending: pending,
        }
    }

    fn index(&self) -> u16 {
        if self.resend.is_empty() {
            self.next
        } else {
            self.resend[usize::from(self.next)]
        }
    }

    fn advance(&mut self, now: Instant) -> Option<Instant> {
        let start = *self.start.get_or_insert(now);
        self.next += 1;
        let count = if self.resend.is_empty() {
            self.frame.shards()
        } else {
            self.resend.len() as u16
        };
        if self.next >= count {
            return None;
        }
        // A large frame on a fast link still covers a short scheduling window.
        // On slow links the byte-based token deadline takes precedence.
        Some(start + self.spread() * u32::from(self.next) / u32::from(count - 1))
    }

    fn spread(&self) -> Duration {
        if self.resend.is_empty() && self.frame.shards() >= 5 {
            FRAME_SPREAD
        } else {
            Duration::ZERO
        }
    }
}

struct Actor {
    reader: DatagramReader,
    writer: DatagramWriter,
    crypto: SessionCrypto,
    wake: Arc<Notify>,
    start: Instant,
    last_packet: Instant,
    last_report: Instant,
    next_ping: Instant,
    ping: Option<(u32, Instant)>,
    rtt: Rtt,
    controller: Controller,
    measurements: Measurements,
    video_pacer: VideoPacer,
    input_in: watch::Receiver<Option<Arc<TimedPayload>>>,
    input_out: watch::Sender<Option<Vec<u8>>>,
    next_input: u64,
    last_input: u64,
    audio_in: mpsc::Receiver<TimedPayload>,
    audio_out: mpsc::Sender<Vec<u8>>,
    encoded: mpsc::Receiver<PendingEncodedFrame>,
    decode: mpsc::Sender<Assembly>,
    decoded: mpsc::Receiver<Decoded>,
    video_out: mpsc::Sender<VideoFrame>,
    cache: VecDeque<CachedFrame>,
    reassembler: Reassembler,
    keyframe_out: watch::Sender<u64>,
    request_keyframe: Arc<AtomicBool>,
    manual_keyframe_at: Option<Instant>,
    rate_limit: watch::Receiver<u32>,
    mux: Mux<Packet>,
    pending_datagram: Option<SealedDatagram>,
    streams: [StreamIo; StreamId::ALL.len()],
    bulk_cursor: usize,
    stat_out: watch::Sender<TransportStats>,
    stats: TransportStats,
    report_frame: bool,
    frame_drop_feedback: bool,
    peer_report_sequence: u64,
    peer_keyframe_at: Option<Instant>,
    last_video_send: Option<Instant>,
}

impl Actor {
    async fn run(
        mut self,
        stop: oneshot::Receiver<()>,
        diagnostics: NativeDiagnostics,
    ) -> Result<(), Error> {
        let result = self.forward(stop).await.map_err(|error| match error {
            Error::Io(cause)
                if matches!(
                    cause.kind(),
                    ErrorKind::BrokenPipe | ErrorKind::UnexpectedEof
                ) =>
            {
                Error::Closed
            }
            cause => cause,
        });
        match &result {
            Err(Error::ReliableTimeout) => {
                let reason = if self.last_packet.elapsed() >= ACK_TIMEOUT {
                    "no authenticated peer packets"
                } else {
                    "control stream ACKs stopped progressing"
                };
                diagnostics.fail(
                    "actor_reliable_timeout",
                    format!(
                        "{reason}; last authenticated packet {} ms ago",
                        self.last_packet.elapsed().as_millis()
                    ),
                );
            }
            Err(Error::Io(cause)) => diagnostics.fail(
                "actor_io",
                cause.raw_os_error().map_or_else(
                    || format!("{:?}", cause.kind()),
                    |code| std::io::Error::from_raw_os_error(code).to_string(),
                ),
            ),
            Err(Error::Closed) => {
                diagnostics.fail_if_empty("actor_closed", "datagram path closed");
            }
            Err(cause) => diagnostics.fail("actor_failed", cause.to_string()),
            Ok(()) => diagnostics.note("actor_stopped", "local shutdown"),
        }
        result
    }

    async fn forward(&mut self, mut stop: oneshot::Receiver<()>) -> Result<(), Error> {
        let mut read = [0; MTU + 1];
        let mut burst = 0;
        loop {
            if !matches!(stop.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                return Ok(());
            }
            // Bound work per turn in each direction. Recheck high-priority
            // queues between individual sends, even while video is saturated.
            let mut received = 0;
            for _ in 0..8 {
                match self.reader.try_recv(&mut read) {
                    Ok(size) => {
                        received += 1;
                        if let Ok(packet) = self.crypto.open(&mut read[..size]) {
                            self.receive(packet, size, Instant::now());
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    // Windows reports WSAEMSGSIZE instead of truncating an oversized datagram.
                    Err(error) if error.raw_os_error() == Some(10040) => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            let now = Instant::now();
            // Noncritical streams keep their bounded retransmit windows even
            // when bulk is paused. Only peer silence or a stalled control
            // stream exhausts the connection's time budget.
            if now - self.last_packet >= ACK_TIMEOUT
                || self.streams[StreamId::ControlInput as usize]
                    .tx
                    .ack_timed_out(now)
            {
                return Err(Error::ReliableTimeout);
            }
            if self.rate_limit.has_changed().unwrap_or(false) {
                self.controller
                    .set_cap(*self.rate_limit.borrow_and_update());
                self.controller.write_stats(&mut self.stats);
                self.stat_out.send_replace(self.stats);
            }
            self.intake(now)?;
            self.control(now);
            let queued_video = self.mux.video_ready_at();
            if queued_video.is_none()
                && self
                    .pending_datagram
                    .as_ref()
                    .is_none_or(|pending| pending.priority != Priority::Video)
            {
                self.video_pacer.idle();
            }
            let video_at = if self.pending_datagram.is_some() {
                None
            } else {
                queued_video.map(|queued| {
                    queued.max(self.video_pacer.ready_at(
                        now,
                        self.stats.target_bps,
                        VIDEO_DATAGRAM_BYTES,
                    ))
                })
            };
            let sent = if let Some(pending) = self.pending_datagram.take() {
                // The next packet must follow this sequence on the wire even
                // when a higher-priority item arrived while UDP was blocked.
                self.send_sealed(pending)?
            } else if let Some((priority, packet, _)) = self.mux.pop(
                now,
                self.controller.allow_bulk(),
                video_at.is_none_or(|at| at <= now),
            ) {
                self.send(priority, packet, now)?
            } else {
                false
            };
            if sent {
                burst += 1;
                if burst == 32 {
                    tokio::task::yield_now().await;
                    burst = 0;
                }
                continue;
            }
            if received == 8 {
                tokio::task::yield_now().await;
                continue;
            }
            burst = 0;
            let blocked = self.pending_datagram.is_some();
            let deadline = video_at
                .filter(|_| !blocked)
                .map_or(now + MAINTENANCE, |at| at.min(now + MAINTENANCE));
            tokio::select! {
                biased;
                _ = &mut stop => return Ok(()),
                _ = self.wake.notified() => {},
                ready = self.writer.writable(), if blocked => ready?,
                ready = self.reader.readable() => ready?,
                _ = tokio::time::sleep_until(deadline.into()) => {},
            }
        }
    }

    fn intake(&mut self, now: Instant) -> Result<(), Error> {
        if self.input_in.has_changed().unwrap_or(false)
            && let Some(payload) = self.input_in.borrow_and_update().clone()
        {
            let id = self.next_input;
            self.next_input = self.next_input.checked_add(1).ok_or(Error::KeyExhausted)?;
            self.mux.remove(Priority::Input, |packet| {
                matches!(packet, Packet::Input { .. })
            });
            self.mux.push(
                Priority::Input,
                Packet::Input {
                    id,
                    payload: payload.clone(),
                    redundant: false,
                },
                now,
            );
            if self.stats.loss_rate_permille > 10 {
                self.mux.push(
                    Priority::Input,
                    Packet::Input {
                        id,
                        payload,
                        redundant: true,
                    },
                    now,
                );
            }
        }
        for _ in 0..AUDIO_QUEUE {
            let Ok(audio) = self.audio_in.try_recv() else {
                break;
            };
            self.mux.push(
                Priority::Audio,
                Packet::Plain(PacketType::AudioFrame, audio.data),
                audio.queued_at,
            );
        }
        for _ in 0..VIDEO_QUEUE {
            // A delayed encoder can release several frames in one turn. Use
            // the bounded channel for backpressure until a send slot opens.
            if !self.mux.has_capacity(Priority::Video)
                || (self.cache.len() == VIDEO_QUEUE
                    && self.cache.iter().all(|entry| entry.finished_at.is_none()))
            {
                break;
            }
            let Ok(frame) = self.encoded.try_recv() else {
                break;
            };
            self.add_video(frame, now)?;
        }
        for _ in 0..VIDEO_QUEUE {
            let Ok(decoded) = self.decoded.try_recv() else {
                break;
            };
            match decoded {
                Ok((frame, recovered)) if self.reassembler.output_allowed(frame.frame_id) => {
                    self.stats.video_frames_received += 1;
                    self.stats.video_frames_recovered += u64::from(recovered > 0);
                    self.stats.fec_recovered_shards += recovered as u64;
                    if self.video_out.try_send(frame).is_err() {
                        self.reassembler.failed_output();
                    }
                    self.report_frame = true;
                }
                Ok(_) => (),
                Err(_) => self.reassembler.failed_output(),
            }
        }
        for stream in &mut self.streams {
            stream.rx.deliver(&stream.out);
            if stream.tx.has_capacity()
                && let Ok(record) = stream.commands.try_recv()
            {
                stream.tx.push(record)?;
            }
        }
        let control = &mut self.streams[StreamId::ControlInput as usize].tx;
        if self.mux.len(Priority::Input) < 3
            && let Some(seq) = control.reserve(now, self.rtt.rto(true))
        {
            self.mux.push(
                Priority::Input,
                Packet::Stream(StreamId::ControlInput, seq),
                now,
            );
        }
        // Collaboration carries diagnostics and session commands. Use the
        // feedback queue and leave headroom for pings and acknowledgments.
        if self.mux.len(Priority::Feedback) < 6
            && let Some(seq) = self.streams[StreamId::Collaboration as usize]
                .tx
                .reserve(now, self.rtt.rto(false))
        {
            self.mux.push(
                Priority::Feedback,
                Packet::Stream(StreamId::Collaboration, seq),
                now,
            );
        }
        if self.mux.len(Priority::Bulk) == 0 && self.controller.allow_bulk() {
            let ids = &StreamId::ALL[2..];
            for offset in 0..ids.len() {
                let index = (self.bulk_cursor + offset) % ids.len();
                let id = ids[index];
                if let Some(seq) = self.streams[id as usize]
                    .tx
                    .reserve(now, self.rtt.rto(false))
                {
                    self.mux.push(Priority::Bulk, Packet::Stream(id, seq), now);
                    self.bulk_cursor = (index + 1) % ids.len();
                    break;
                }
            }
        }
        Ok(())
    }

    fn add_video(
        &mut self,
        (frame, pending): PendingEncodedFrame,
        now: Instant,
    ) -> Result<(), Error> {
        if self
            .cache
            .back()
            .is_some_and(|entry| !newer(frame.id(), entry.frame.id()))
        {
            return Ok(());
        }
        // A new keyframe follows the frames already admitted for sending.
        // Evict only a completed frame from the retransmit cache.
        if self.cache.len() == VIDEO_QUEUE
            && let Some(index) = self
                .cache
                .iter()
                .position(|entry| entry.finished_at.is_some())
            && let Some(old) = self.cache.remove(index)
        {
            self.mux.remove(Priority::Video, |packet| matches!(packet, Packet::Video(burst) if burst.frame.id() == old.frame.id()));
        }
        if !self.mux.push(
            Priority::Video,
            Packet::Video(FrameSend::new(frame.clone(), Vec::new(), Some(pending))),
            now,
        ) {
            return Err(Error::QueueFull);
        }
        self.cache.push_back(CachedFrame {
            frame,
            resent: false,
            finished_at: None,
        });
        Ok(())
    }

    fn control(&mut self, now: Instant) {
        if self.mux.len(Priority::Feedback) >= 7 {
            return;
        }
        if now >= self.next_ping {
            self.next_ping = now + PING_INTERVAL;
            self.mux.push(
                Priority::Feedback,
                Packet::Plain(PacketType::HandshakePing, Vec::new()),
                now,
            );
        }
        if self.mux.len(Priority::Feedback) >= 8 {
            return;
        }
        let acks = std::array::from_fn(|i| self.streams[i].rx.ack(StreamId::ALL[i]));
        let (nacks, retry) = self.reassembler.feedback(now, self.rtt.smoothed());
        let manual = self
            .manual_keyframe_at
            .is_none_or(|at| now - at >= KEYFRAME_INTERVAL)
            && self.request_keyframe.swap(false, Ordering::Relaxed);
        let keyframe = retry || manual;
        if keyframe {
            self.manual_keyframe_at = Some(now);
        }
        let report = if self.report_frame || now - self.last_report >= REPORT_INTERVAL {
            self.report_frame = false;
            self.last_report = now;
            let mut report =
                self.measurements
                    .report(now, &self.rtt, self.stats.fec_recovered_shards);
            if self.frame_drop_feedback {
                report.frames_dropped =
                    Some(self.reassembler.dropped.min(u64::from(u32::MAX)) as u32);
            }
            self.stats.local_loss_rate_permille = report.loss_rate_permille;
            Some(report)
        } else {
            None
        };
        if report.is_some() || keyframe || !nacks.is_empty() || acks.iter().any(Option::is_some) {
            let count = nacks.len();
            self.mux.push(
                Priority::Feedback,
                Packet::Feedback {
                    bytes: Feedback {
                        acks,
                        nacks,
                        keyframe,
                        report,
                    }
                    .encode(),
                    nacks: count,
                    keyframe,
                },
                now,
            );
        }
        if let Some(report) = report {
            self.stats.srtt_us = report.srtt_us;
            self.stats.min_rtt_us = report.min_rtt_us;
            self.stats.video_frames_dropped = self.reassembler.dropped;
            self.stat_out.send_replace(self.stats);
        }
    }

    fn receive(&mut self, packet: OpenedPacket<'_>, length: usize, now: Instant) {
        let OpenedPacket {
            header,
            send_ts_us,
            payload,
        } = packet;
        self.last_packet = now;
        self.stats.packets_received += 1;
        self.measurements.observe(
            header.sequence,
            length,
            send_ts_us,
            (now - self.start).as_micros() as u32,
            now,
        );
        match header.kind {
            PacketType::HandshakePing if payload.is_empty() => {
                self.mux.push(
                    Priority::Feedback,
                    Packet::Plain(PacketType::HandshakePong, send_ts_us.to_be_bytes().to_vec()),
                    now,
                );
            }
            PacketType::HandshakePong => {
                if let Ok(bytes) = <[u8; 4]>::try_from(payload)
                    && let Some((stamp, sent)) = self.ping
                    && u32::from_be_bytes(bytes) == stamp
                {
                    self.ping = None;
                    self.rtt.update(now - sent, now);
                }
            }
            PacketType::InputUnreliable => {
                let mut wire = Wire::new(payload);
                if let Ok(sequence) = wire.u64()
                    && sequence > self.last_input
                {
                    let data = wire.rest();
                    if !data.is_empty() {
                        self.last_input = sequence;
                        self.input_out.send_replace(Some(data.to_vec()));
                    }
                }
            }
            PacketType::ReliableStream => {
                if let Ok((id, sequence, data)) = reliable::segment(payload) {
                    self.streams[id as usize].rx.receive(sequence, data);
                }
            }
            PacketType::ControlFeedback => {
                if let Ok(feedback) = Feedback::decode(payload) {
                    self.receive_feedback(feedback, header.sequence, now);
                }
            }
            PacketType::AudioFrame if !payload.is_empty() => {
                if let Ok(slot) = self.audio_out.try_reserve() {
                    slot.send(payload.to_vec());
                    self.stats.audio_packets_received += 1;
                }
            }
            PacketType::VideoData | PacketType::VideoFec => {
                if let Ok(Some(frame)) = self.reassembler.accept(header.kind, payload, now)
                    && self.decode.try_send(frame).is_err()
                {
                    self.reassembler.failed_output();
                }
            }
            _ => {}
        }
    }

    fn receive_feedback(&mut self, feedback: Feedback, sequence: u64, now: Instant) {
        for ack in feedback.acks.into_iter().flatten() {
            self.streams[ack.stream as usize].tx.acknowledge(ack, now);
        }
        if feedback.keyframe
            && self
                .peer_keyframe_at
                .is_none_or(|at| now - at >= KEYFRAME_INTERVAL)
        {
            self.peer_keyframe_at = Some(now);
            self.stats.keyframe_requests_received += 1;
            self.keyframe_out
                .send_replace(self.stats.keyframe_requests_received);
        }
        if let Some(report) = feedback.report
            && sequence > self.peer_report_sequence
        {
            self.peer_report_sequence = sequence;
            let streaming = self
                .last_video_send
                .is_some_and(|at| now - at < REPORT_INTERVAL * 2);
            self.controller
                .report(report, now, streaming, self.rtt.current(now));
            self.controller.write_stats(&mut self.stats);
            self.stat_out.send_replace(self.stats);
        }
        for nack in feedback.nacks {
            if let Some(entry) = self.cache.iter_mut().find(|entry| {
                let lifetime = if entry.frame.key() {
                    KEYFRAME_DEADLINE
                } else {
                    RESEND_TTL
                };
                entry.frame.id() == nack.frame_id
                    && !entry.resent
                    && entry.finished_at.is_none_or(|at| now - at < lifetime)
            }) && entry.frame.data_shards() == nack.data_shards
            {
                let repair = FrameSend::new(entry.frame.clone(), nack.indices().collect(), None);
                entry.resent = self.mux.push_repair(Packet::Video(repair), now);
            }
        }
    }

    fn send(&mut self, priority: Priority, packet: Packet, now: Instant) -> Result<bool, Error> {
        let mut body = [0; MAX_PAYLOAD];
        let (kind, payload) = match &packet {
            Packet::Plain(kind, data) => (*kind, &data[..]),
            Packet::Feedback { bytes, .. } => (PacketType::ControlFeedback, &bytes[..]),
            Packet::Stream(stream, sequence) => {
                let Some(length) = self.streams[*stream as usize]
                    .tx
                    .write(*stream, *sequence, &mut body)
                else {
                    return Ok(true);
                };
                (PacketType::ReliableStream, &body[..length])
            }
            Packet::Input { id, payload, .. } => {
                body[..8].copy_from_slice(&id.to_be_bytes());
                body[8..8 + payload.data.len()].copy_from_slice(&payload.data);
                (PacketType::InputUnreliable, &body[..8 + payload.data.len()])
            }
            Packet::Video(burst) => {
                if burst.frame.key()
                    && burst
                        .start
                        .is_some_and(|start| now - start >= KEYFRAME_DEADLINE)
                {
                    self.cache
                        .retain(|entry| entry.frame.id() != burst.frame.id());
                    return Ok(true);
                }
                let kind = burst.frame.write_shard(burst.index(), &mut body);
                (kind, &body[..VIDEO_PAYLOAD])
            }
        };
        let stamp = (now - self.start).as_micros() as u32;
        let mut bytes = [0; MTU];
        let length = self.crypto.seal(kind, 0, stamp, payload, &mut bytes)?;
        self.send_sealed(SealedDatagram {
            bytes,
            length,
            stamp,
            priority,
            packet,
        })
    }

    fn send_sealed(&mut self, datagram: SealedDatagram) -> Result<bool, Error> {
        match self.writer.try_send(&datagram.bytes[..datagram.length]) {
            Ok(_) => self.stats.packets_sent += 1,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                self.pending_datagram = Some(datagram);
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
        let SealedDatagram {
            length,
            stamp,
            priority,
            mut packet,
            ..
        } = datagram;
        let sent_at = Instant::now();
        match &mut packet {
            Packet::Input {
                payload, redundant, ..
            } => {
                if *redundant {
                    self.stats.input_redundant_packets += 1;
                } else {
                    self.stats
                        .input_queue_latency
                        .record(sent_at - payload.queued_at);
                }
            }
            Packet::Stream(stream, sequence) => {
                self.stats.reliable_retransmits +=
                    u64::from(self.streams[*stream as usize].tx.sent(*sequence, sent_at));
            }
            Packet::Video(burst) => {
                self.video_pacer.sent(sent_at, length);
                if burst.resend.is_empty() {
                    self.last_video_send = Some(sent_at);
                }
                self.stats.video_retransmits += u64::from(!burst.resend.is_empty());
                if let Some(due) = burst.advance(sent_at) {
                    self.mux.resume(priority, packet, due);
                } else if burst.resend.is_empty()
                    && let Some(start) = burst.start
                {
                    let spent = sent_at - start;
                    if let Some(entry) = self
                        .cache
                        .iter_mut()
                        .find(|entry| entry.frame.id() == burst.frame.id())
                    {
                        entry.finished_at = Some(sent_at);
                    }
                    self.stats.video_send_span_max_us = self
                        .stats
                        .video_send_span_max_us
                        .max(spent.as_micros().min(u128::from(u32::MAX)) as u32);
                    let bits = f64::from(burst.frame.shards().saturating_sub(1))
                        * VIDEO_DATAGRAM_BYTES as f64
                        * 8.0;
                    let rate = wire_rate_bps(self.stats.target_bps.max(1)) as f64;
                    let budget =
                        burst.spread().max(Duration::from_secs_f64(bits / rate)) + MAINTENANCE;
                    self.stats.video_send_budget_misses += u64::from(spent > budget);
                }
            }
            Packet::Plain(PacketType::HandshakePing, _) => self.ping = Some((stamp, sent_at)),
            Packet::Plain(PacketType::AudioFrame, _) => self.stats.audio_packets_sent += 1,
            Packet::Feedback {
                nacks, keyframe, ..
            } => {
                self.stats.video_nacks_sent += *nacks as u64;
                self.stats.keyframe_requests_sent += u64::from(*keyframe);
            }
            _ => {}
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{VideoCodec, VideoFlags, congestion::ReceiverReport};

    #[tokio::test]
    async fn a_full_writer_retries_without_skipping_packet_sequences() {
        let (_send, incoming) = mpsc::channel(1);
        let (outgoing, mut recv) = mpsc::channel(1);
        outgoing.try_send(Vec::new()).unwrap();
        let key = MasterKey::new([5; 32]);
        let mut peer = SessionCrypto::new(key.clone(), 17, Role::Controller).unwrap();
        let endpoint = Endpoint::connect_datagrams(
            incoming,
            outgoing,
            key,
            17,
            Role::Host,
            EndpointConfig::default(),
        )
        .unwrap();
        endpoint.send_audio(vec![7]).unwrap();

        tokio::time::timeout(Duration::from_secs(2), async {
            let mut stats = endpoint.subscribe_stats();
            // Leave the channel full through the actor's first feedback tick.
            stats.changed().await.unwrap();
            assert!(recv.recv().await.unwrap().is_empty());
            for sequence in 1..=2 {
                let mut bytes = recv.recv().await.unwrap();
                let packet = peer.open(&mut bytes).unwrap();
                assert_eq!(packet.header.sequence, sequence);
                if sequence == 1 {
                    assert_eq!(packet.header.kind, PacketType::HandshakePing);
                }
            }
        })
        .await
        .unwrap();
        endpoint.close().await.unwrap();
    }

    #[tokio::test]
    async fn video_depth_counts_accepted_frames_until_sent() {
        let (_peer_send, incoming) = mpsc::channel(1);
        let (outgoing, mut peer_recv) = mpsc::channel(1);
        let endpoint = Endpoint::connect_datagrams(
            incoming,
            outgoing,
            MasterKey::new([5; 32]),
            17,
            Role::Host,
            EndpointConfig::default(),
        )
        .unwrap();
        let frame = |frame_id| VideoFrame {
            frame_id,
            codec: VideoCodec::H264,
            flags: VideoFlags::default(),
            data: vec![1],
        };
        for index in 0..VIDEO_QUEUE {
            endpoint.try_send_video(frame(index as u32 + 1)).unwrap();
            assert_eq!(endpoint.queued_video_frames(), index + 1);
        }
        assert!(matches!(
            endpoint.try_send_video(frame(VIDEO_QUEUE as u32 + 1)),
            Err(Error::QueueFull)
        ));
        assert_eq!(endpoint.queued_video_frames(), VIDEO_QUEUE);

        tokio::time::timeout(Duration::from_secs(1), async {
            while endpoint.queued_video_frames() != 0 {
                let _ = peer_recv.recv().await.unwrap();
            }
        })
        .await
        .unwrap();
        endpoint.close().await.unwrap();
    }

    #[tokio::test]
    async fn collaboration_is_sent_while_video_is_busy_and_bulk_is_paused() {
        let (peer_send, incoming) = mpsc::channel(8);
        let (outgoing, mut peer_recv) = mpsc::channel(4);
        let key = MasterKey::new([5; 32]);
        let mut peer = SessionCrypto::new(key.clone(), 17, Role::Controller).unwrap();
        let endpoint = Endpoint::connect_datagrams(
            incoming,
            outgoing,
            key,
            17,
            Role::Host,
            EndpointConfig::default(),
        )
        .unwrap();
        let files = endpoint.open_stream(StreamId::Files).unwrap();
        let collaboration = endpoint.open_stream(StreamId::Collaboration).unwrap();
        let report = Feedback {
            report: Some(ReceiverReport {
                owd_gradient_ms: 20,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut packet = [0; MTU];
        let length = peer
            .seal(
                PacketType::ControlFeedback,
                0,
                0,
                &report.encode(),
                &mut packet,
            )
            .unwrap();
        peer_send.send(packet[..length].to_vec()).await.unwrap();
        let mut stats = endpoint.subscribe_stats();
        tokio::time::timeout(
            Duration::from_secs(1),
            stats.wait_for(|s| s.owd_gradient_ms == 20),
        )
        .await
        .unwrap()
        .unwrap();

        files.send(vec![1]).await.unwrap();
        endpoint
            .send_video(VideoFrame {
                frame_id: 1,
                codec: VideoCodec::Hevc,
                flags: VideoFlags {
                    key_frame: true,
                    has_metadata: false,
                    bt709_full: true,
                    chroma_444: true,
                },
                data: vec![7; 192 * 1024],
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            let mut video_started = false;
            loop {
                let mut packet = peer_recv.recv().await.unwrap();
                let packet = peer.open(&mut packet).unwrap();
                if packet.header.kind == PacketType::VideoData && !video_started {
                    video_started = true;
                    collaboration
                        .send(b"quality update".to_vec())
                        .await
                        .unwrap();
                }
                if packet.header.kind == PacketType::ReliableStream {
                    let (stream, _, bytes) = reliable::segment(packet.payload).unwrap();
                    assert_eq!(stream, StreamId::Collaboration);
                    assert_eq!(bytes, b"quality update");
                    assert!(video_started);
                    break;
                }
            }
        })
        .await
        .expect("collaboration must bypass paused bulk while video is sending");
        assert!(!endpoint.is_closed());
        endpoint.close().await.unwrap();
    }
}
