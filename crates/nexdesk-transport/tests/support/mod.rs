use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use nexdesk_transport::{
    CongestionState, Endpoint, EndpointConfig, MasterKey, Role, StreamId, TransportStats,
    VideoCodec, VideoFlags, VideoFrame,
    packet::{Header, MTU, PacketType},
};
use rand::{
    Rng, RngCore, SeedableRng,
    rngs::{OsRng, StdRng},
};
use tokio::{
    net::UdpSocket,
    task::JoinHandle,
    time::{self, MissedTickBehavior},
};

#[derive(Clone, Copy)]
pub struct Model {
    pub label: &'static str,
    pub loss: u8,
    pub jitter_ms: u64,
    pub ramp: bool,
    pub erase_first_video: bool,
    pub bottleneck: Option<Bottleneck>,
}

#[derive(Clone, Copy)]
pub struct Bottleneck {
    pub bps: u32,
    pub buffer: Duration,
}

pub const CASES: [Model; 3] = [
    Model {
        label: "0%",
        loss: 0,
        jitter_ms: 0,
        ramp: false,
        erase_first_video: false,
        bottleneck: None,
    },
    Model {
        label: "2%",
        loss: 2,
        jitter_ms: 0,
        ramp: false,
        erase_first_video: false,
        bottleneck: None,
    },
    Model {
        label: "5% + 15ms jitter",
        loss: 5,
        jitter_ms: 15,
        ramp: false,
        erase_first_video: false,
        bottleneck: None,
    },
];

#[derive(Default)]
struct Counts {
    seen: AtomicU64,
    dropped: AtomicU64,
}

pub struct Pair {
    pub host: Arc<Endpoint>,
    pub controller: Arc<Endpoint>,
    tasks: [JoinHandle<io::Result<()>>; 2],
    counts: Arc<Counts>,
    #[cfg(target_os = "windows")]
    _timer: CaptureTimer,
}

impl Pair {
    pub async fn new(model: Model, seed: u64) -> Self {
        Self::with_config(
            model,
            seed,
            EndpointConfig {
                initial_mbps: 16,
                max_mbps: 30,
                frame_drop_feedback: true,
                ..EndpointConfig::default()
            },
        )
        .await
    }

    pub async fn with_config(model: Model, seed: u64, cfg: EndpointConfig) -> Self {
        #[cfg(target_os = "windows")]
        let timer = CaptureTimer::start();
        let host = local_socket().await;
        let controller = local_socket().await;
        let host_address = host.local_addr().unwrap();
        let controller_address = controller.local_addr().unwrap();
        let relay_a = Arc::new(local_socket().await);
        let relay_b = Arc::new(local_socket().await);
        let a = relay_a.local_addr().unwrap();
        let b = relay_b.local_addr().unwrap();
        let counts = Arc::new(Counts::default());
        let forward = tokio::spawn(proxy(
            relay_a.clone(),
            relay_b.clone(),
            controller_address,
            model,
            seed,
            counts.clone(),
        ));
        let reverse_model = Model {
            ramp: false,
            erase_first_video: false,
            ..model
        };
        let reverse = tokio::spawn(proxy(
            relay_b,
            relay_a,
            host_address,
            reverse_model,
            seed ^ 0xfa,
            counts.clone(),
        ));
        let id = OsRng.next_u32();
        let mut exporter = MasterKey::new([0; 32]);
        OsRng.fill_bytes(&mut *exporter);
        let host = Arc::new(
            Endpoint::connect(host, a, exporter.clone(), id, Role::Host, cfg)
                .await
                .unwrap(),
        );
        let controller = Arc::new(
            Endpoint::connect(controller, b, exporter, id, Role::Controller, cfg)
                .await
                .unwrap(),
        );
        Self {
            host,
            controller,
            tasks: [forward, reverse],
            counts,
            #[cfg(target_os = "windows")]
            _timer: timer,
        }
    }

    pub fn network_counts(&self) -> (u64, u64) {
        (
            self.counts.seen.load(Relaxed),
            self.counts.dropped.load(Relaxed),
        )
    }
}

// Match the timer resolution held by native/windows/event_capture.cpp for
// the lifetime of a Windows Desktop Duplication or WGC video capture.
#[cfg(target_os = "windows")]
struct CaptureTimer(bool);

#[cfg(target_os = "windows")]
impl CaptureTimer {
    fn start() -> Self {
        // SAFETY: these winmm functions take only a period in milliseconds.
        Self(unsafe { timeBeginPeriod(1) } == 0)
    }
}

#[cfg(target_os = "windows")]
impl Drop for CaptureTimer {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: the guard owns exactly one successful request.
            unsafe { timeEndPeriod(1) };
        }
    }
}

#[cfg(target_os = "windows")]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period_ms: u32) -> u32;
    fn timeEndPeriod(period_ms: u32) -> u32;
}

impl Drop for Pair {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

async fn local_socket() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").await.unwrap()
}

type Delayed = Reverse<(Instant, u64, Vec<u8>)>;

async fn proxy(
    input: Arc<UdpSocket>,
    output: Arc<UdpSocket>,
    target: SocketAddr,
    model: Model,
    seed: u64,
    counts: Arc<Counts>,
) -> io::Result<()> {
    let mut random = StdRng::seed_from_u64(seed);
    let mut dropped_video = false;
    let mut pending = BinaryHeap::<Delayed>::new();
    let start = Instant::now();
    let mut bottleneck_free = start;
    let mut buffer = [0; MTU + 1];
    let mut ordinal = 0;
    loop {
        while pending
            .peek()
            .is_some_and(|entry| entry.0.0 <= Instant::now())
        {
            if let Some(Reverse((_, _, packet))) = pending.pop() {
                output.send_to(&packet, target).await?;
            }
        }
        let wake_at = pending.peek().map_or_else(
            || Instant::now() + Duration::from_secs(1),
            |entry| entry.0.0,
        );
        tokio::select! {
            result = input.recv_from(&mut buffer), if pending.len() < 4096 => {
                let (size, _) = result?;
                counts.seen.fetch_add(1, Relaxed);
                let first_shard = model.erase_first_video && !dropped_video
                    && Header::decode(&buffer[..size]).is_ok_and(|h| h.kind == PacketType::VideoData);
                if first_shard || random.gen_range(0..100) < model.loss {
                    dropped_video |= first_shard;
                    counts.dropped.fetch_add(1, Relaxed);
                    continue;
                }
                let now = Instant::now();
                let mut delay = Duration::from_micros(random.gen_range(0..=model.jitter_ms * 1000));
                if let Some(bottleneck) = model.bottleneck {
                    let begin = bottleneck_free.max(now);
                    if begin - now > bottleneck.buffer {
                        counts.dropped.fetch_add(1, Relaxed);
                        continue;
                    }
                    // Simulate UDP and IPv4 headers plus TURN ChannelData.
                    let bits = ((size + 32) * 8) as u64;
                    bottleneck_free = begin + Duration::from_nanos((bits * 1_000_000_000).div_ceil(u64::from(bottleneck.bps)));
                    delay += bottleneck_free - now;
                }
                if model.ramp {
                    let time = now - start;
                    if (Duration::from_millis(250)..Duration::from_millis(1100)).contains(&time) {
                        // A rising queue of 0.2 ms per elapsed millisecond,
                        // followed by a clean path to exercise the rate recovery.
                        delay += (time - Duration::from_millis(250)) / 5;
                    }
                }
                if delay.is_zero() {
                    output.send_to(&buffer[..size], target).await?;
                } else {
                    ordinal += 1;
                    pending.push(Reverse((now + delay, ordinal, buffer[..size].to_vec())));
                }
            }
            _ = time::sleep_until(wake_at.into()) => {}
        }
    }
}

pub struct Trial {
    pub label: &'static str,
    pub frames_sent: u32,
    pub frames_delivered: u32,
    pub input_sent: u32,
    pub input_delivered: u32,
    pub input_e2e_p50: u64,
    pub input_e2e_p95: u64,
    pub network_packets: u64,
    pub network_dropped: u64,
    pub file_bytes: u64,
    pub min_target_bps: u32,
    pub last_target_bps: u32,
    pub backoff_target_bps: Option<u32>,
    pub overuse: bool,
    pub rx: TransportStats,
    pub tx: TransportStats,
}

impl Trial {
    pub fn line(&self) -> String {
        format!(
            concat!(
                "{} packets={} lost={} video={}/{} fec_frames={} fec_shards={} input={}/{} ",
                "p0_queue_us={}/{} input_e2e_us={}/{} file_bytes={} rate_min_final={}/{} ",
                "overuse={} rate_backoff_bps={} nacks={} repairs={} redundant={} burst_us_max={} budget_misses={}",
            ),
            self.label,
            self.network_packets,
            self.network_dropped,
            self.frames_delivered,
            self.frames_sent,
            self.rx.video_frames_recovered,
            self.rx.fec_recovered_shards,
            self.input_delivered,
            self.input_sent,
            self.tx
                .input_queue_latency
                .percentile_upper_us(50)
                .unwrap_or(0),
            self.tx
                .input_queue_latency
                .percentile_upper_us(95)
                .unwrap_or(0),
            self.input_e2e_p50,
            self.input_e2e_p95,
            self.file_bytes,
            self.min_target_bps,
            self.last_target_bps,
            self.overuse,
            self.backoff_target_bps.unwrap_or(0),
            self.rx.video_nacks_sent,
            self.tx.video_retransmits,
            self.tx.input_redundant_packets,
            self.tx.video_send_span_max_us,
            self.tx.video_send_budget_misses,
        )
    }
}

pub fn frame(id: u32, size: usize, key: bool) -> VideoFrame {
    VideoFrame {
        frame_id: id,
        codec: VideoCodec::H264,
        flags: VideoFlags {
            key_frame: key,
            has_metadata: false,
            bt709_full: false,
            chroma_444: false,
        },
        data: vec![(id % 251) as u8; size],
    }
}

fn percentile(sorted: &[u64], p: usize) -> u64 {
    if sorted.is_empty() {
        0
    } else {
        sorted[(sorted.len() * p).div_ceil(100) - 1]
    }
}

pub async fn run(model: Model, seed: u64, frames: u32) -> Trial {
    let pair = Pair::new(model, seed).await;
    let send_file = pair.host.open_stream(StreamId::Files).unwrap();
    let mut recv_file = pair.controller.open_stream(StreamId::Files).unwrap();
    let file_bytes = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let file_count = file_bytes.clone();
    let file_reader = tokio::spawn(async move {
        let mut next = 0;
        while let Some(data) = recv_file.recv().await {
            assert_eq!(data.len(), 768);
            assert_eq!(data[0], next);
            next = next.wrapping_add(1);
            file_count.fetch_add(data.len() as u64, Relaxed);
        }
    });
    let stop_file = done.clone();
    let file_sender = tokio::spawn(async move {
        let mut pace = time::interval(Duration::from_millis(2));
        let mut next = 0;
        while !stop_file.load(Relaxed) {
            pace.tick().await;
            send_file.send(vec![next; 768]).await.unwrap();
            next = next.wrapping_add(1);
        }
    });

    let start = Instant::now();
    let host = pair.host.clone();
    let pointer_sender = tokio::spawn(async move {
        let mut pace = time::interval(Duration::from_millis(5));
        pace.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let count = frames * 3;
        for index in 0..count {
            pace.tick().await;
            let mut event = (start.elapsed().as_micros() as u64).to_be_bytes().to_vec();
            event.extend_from_slice(&index.to_be_bytes());
            host.send_input(event).unwrap();
        }
        count
    });
    let controller = pair.controller.clone();
    let input_end = done.clone();
    let pointer_reader = tokio::spawn(async move {
        let mut delays = Vec::new();
        let mut previous = None;
        while !input_end.load(Relaxed) {
            if let Ok(Some(input)) =
                time::timeout(Duration::from_millis(50), controller.recv_input()).await
            {
                let sent = u64::from_be_bytes(input[..8].try_into().unwrap());
                let index = u32::from_be_bytes(input[8..12].try_into().unwrap());
                assert!(previous.is_none_or(|old| index > old));
                previous = Some(index);
                delays.push(start.elapsed().as_micros() as u64 - sent);
            }
        }
        delays.sort_unstable();
        delays
    });
    let controller = pair.controller.clone();
    let video_end = done.clone();
    let video_reader = tokio::spawn(async move {
        let mut seen = 0;
        while !video_end.load(Relaxed) {
            if let Ok(Some(frame)) =
                time::timeout(Duration::from_millis(50), controller.recv_video()).await
            {
                assert!(
                    frame
                        .data
                        .iter()
                        .all(|&byte| byte == (frame.frame_id % 251) as u8)
                );
                seen += 1;
            }
        }
        seen
    });
    let mut pace = time::interval(Duration::from_micros(16667));
    let mut min_target_bps = u32::MAX;
    let mut previous_target_bps = pair.host.stats().target_bps;
    let mut backoff_target_bps = None;
    let mut overuse = false;
    for id in 1..=frames {
        pace.tick().await;
        let stats = pair.host.stats();
        min_target_bps = min_target_bps.min(stats.target_bps);
        if stats.congestion == CongestionState::Overuse && stats.target_bps < previous_target_bps {
            let lowest = backoff_target_bps.unwrap_or(stats.target_bps);
            backoff_target_bps = Some(stats.target_bps.min(lowest));
        }
        previous_target_bps = stats.target_bps;
        overuse |= stats.congestion == CongestionState::Overuse;
        let key = id % 29 == 1;
        let size = (stats.encoder_bitrate_bps(60) as usize / (8 * 60)).clamp(2048, 48 * 1024);
        pair.host
            .send_video(frame(id, if key { size * 2 } else { size }, key))
            .await
            .unwrap();
    }
    let input_sent = pointer_sender.await.unwrap();
    time::sleep(Duration::from_millis(260)).await;
    done.store(true, Relaxed);
    let frames_delivered = video_reader.await.unwrap();
    let inputs = pointer_reader.await.unwrap();
    file_sender.abort();
    file_reader.abort();
    let (network_packets, network_dropped) = pair.network_counts();
    let tx = pair.host.stats();
    Trial {
        label: model.label,
        frames_sent: frames,
        frames_delivered,
        input_sent,
        input_delivered: inputs.len() as u32,
        input_e2e_p50: percentile(&inputs, 50),
        input_e2e_p95: percentile(&inputs, 95),
        network_packets,
        network_dropped,
        file_bytes: file_bytes.load(Relaxed),
        min_target_bps,
        last_target_bps: tx.target_bps,
        backoff_target_bps,
        overuse,
        rx: pair.controller.stats(),
        tx,
    }
}
