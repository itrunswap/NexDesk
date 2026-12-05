use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(feature = "webrtc")]
use libwebrtc::{
    data_channel::{DataChannel, DataChannelInit, DataChannelState},
    peer_connection::PeerConnection,
    rtp_parameters::Priority,
};
#[cfg(target_os = "windows")]
use nexdesk_transport::{
    Endpoint, MAX_INPUT_PAYLOAD, MAX_STREAM_PAYLOAD, ReliableReceiver, ReliableSender,
    ReliableStream,
};
use tokio::sync::{Notify, mpsc};
#[cfg(target_os = "windows")]
use tokio::task::JoinHandle;

#[cfg(any(feature = "webrtc", target_os = "windows"))]
use crate::MediaError;

pub use nexdesk_core::CONTROL_PACKET_LIMIT;
#[cfg(feature = "webrtc")]
const SEND_LIMIT: u64 = 64 * 1024;
pub(crate) const CURSOR_ATTRIBUTE: &str = "a=x-nexdesk-cursor:standard-v1";
#[cfg(feature = "webrtc")]
pub(crate) const POINTER_ATTRIBUTE: &str = "a=x-nexdesk-pointer:move-v1";

pub(crate) fn advertised(sdp: &str, attribute: &str) -> bool {
    sdp.lines()
        .take_while(|line| !line.starts_with("m="))
        .any(|line| line == attribute)
}

pub(crate) fn advertise(sdp: &mut String, attribute: &str) {
    if let Some(index) = sdp.find("\nm=") {
        sdp.insert_str(index + 1, &format!("{attribute}\r\n"));
    }
}

/// A bounded control channel, negotiated inside the authenticated SDP.
pub struct ControlPipe {
    transport: PipeTransport,
    receive: mpsc::Receiver<Vec<u8>>,
    closed: Arc<AtomicBool>,
    changed: Arc<Notify>,
    #[cfg(feature = "webrtc")]
    writable: Arc<Notify>,
}

enum PipeTransport {
    #[cfg(feature = "webrtc")]
    WebRtc(DataChannel),
    #[cfg(target_os = "windows")]
    Native {
        sender: mpsc::Sender<Vec<u8>>,
        tasks: [JoinHandle<()>; 2],
    },
    #[cfg(target_os = "windows")]
    Pointer {
        endpoint: Arc<Endpoint>,
        receive: JoinHandle<()>,
    },
    #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
    #[allow(dead_code)]
    Unavailable,
}

impl ControlPipe {
    #[cfg(target_os = "windows")]
    pub(crate) fn native_sender(&self) -> Option<mpsc::Sender<Vec<u8>>> {
        match &self.transport {
            PipeTransport::Native { sender, .. } => Some(sender.clone()),
            _ => None,
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn native_still(endpoint: &Endpoint) -> Result<Self, MediaError> {
        endpoint
            .open_stream(nexdesk_transport::StreamId::Still)
            .map(Self::native)
            .map_err(|_| MediaError::NativeTransport)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn native(stream: ReliableStream) -> Self {
        let (sender, mut receiver) = stream.split();
        let (queue, mut outgoing) = mpsc::channel::<Vec<u8>>(16);
        let (deliver, receive) = mpsc::channel(16);
        let closed = Arc::new(AtomicBool::new(false));
        let changed = Arc::new(Notify::new());
        let finish = |closed: &AtomicBool, changed: &Notify| {
            closed.store(true, Ordering::Release);
            changed.notify_one();
        };
        let send_close = closed.clone();
        let send_changed = changed.clone();
        let send = tokio::spawn(async move {
            while let Some(packet) = outgoing.recv().await {
                if !send_record(&sender, &packet).await {
                    break;
                }
            }
            finish(&send_close, &send_changed);
        });
        let recv_close = closed.clone();
        let recv_changed = changed.clone();
        let recv = tokio::spawn(async move {
            while let Some(packet) = recv_record(&mut receiver).await {
                if deliver.send(packet).await.is_err() {
                    break;
                }
            }
            finish(&recv_close, &recv_changed);
        });
        Self {
            transport: PipeTransport::Native {
                sender: queue,
                tasks: [send, recv],
            },
            receive,
            closed,
            changed,
            #[cfg(feature = "webrtc")]
            writable: Arc::new(Notify::new()),
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn native_pointer(endpoint: Arc<Endpoint>) -> Self {
        let (deliver, receive) = mpsc::channel(4);
        let source = endpoint.clone();
        let task = tokio::spawn(async move {
            while let Some(packet) = source.recv_input().await {
                if packet.len() <= 128 && deliver.try_send(packet).is_err() && deliver.is_closed() {
                    break;
                }
            }
        });
        Self {
            transport: PipeTransport::Pointer {
                endpoint,
                receive: task,
            },
            receive,
            closed: Arc::new(AtomicBool::new(false)),
            changed: Arc::new(Notify::new()),
            #[cfg(feature = "webrtc")]
            writable: Arc::new(Notify::new()),
        }
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn new(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            0,
            "nexdesk-control",
            "nexdesk.control.v2",
            Priority::High,
        )
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn collaboration(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            2,
            "nexdesk-collaboration",
            "nexdesk.collaboration.v1",
            Priority::Medium,
        )
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn files(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(peer, 4, "nexdesk-files", "nexdesk.files.v1", Priority::Low)
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn shell(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            6,
            "nexdesk-shell",
            "nexdesk.shell.v1",
            Priority::Medium,
        )
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn still(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            8,
            "nexdesk-still",
            "nexdesk.rgb.v1",
            Priority::VeryLow,
        )
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn pointer(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::open(
            peer,
            "nexdesk-pointer",
            DataChannelInit {
                id: 10,
                negotiated: true,
                protocol: "nexdesk.pointer.v1".into(),
                ordered: false,
                max_retransmits: Some(0),
                priority: Some(Priority::High),
                ..Default::default()
            },
        )
    }

    #[cfg(feature = "webrtc")]
    fn negotiate(
        peer: &PeerConnection,
        id: i32,
        label: &str,
        protocol: &str,
        priority: Priority,
    ) -> Result<Self, MediaError> {
        Self::open(
            peer,
            label,
            DataChannelInit {
                protocol: protocol.into(),
                negotiated: true,
                priority: Some(priority),
                id,
                ..DataChannelInit::default()
            },
        )
    }

    #[cfg(feature = "webrtc")]
    fn open(peer: &PeerConnection, label: &str, init: DataChannelInit) -> Result<Self, MediaError> {
        let lossy = !init.ordered;
        let channel = peer.create_data_channel(label, init)?;
        let (send, receive) = mpsc::channel(if lossy { 4 } else { 128 });
        let closed = Arc::new(AtomicBool::new(false));
        let changed = Arc::new(Notify::new());
        let writable = Arc::new(Notify::new());
        let flag = closed.clone();
        let wake = changed.clone();
        let wake_writer = writable.clone();
        channel.on_message(Some(Box::new(move |packet| {
            if flag.load(Ordering::Acquire) {
                return;
            }
            if lossy && send.capacity() == 0 {
                return;
            }
            if !packet.binary
                || !(1..=if lossy { 128 } else { CONTROL_PACKET_LIMIT })
                    .contains(&packet.data.len())
                || send.try_send(packet.data.to_vec()).is_err()
            {
                flag.store(true, Ordering::Release);
                wake.notify_one();
                wake_writer.notify_one();
            }
        })));
        let flag = closed.clone();
        let wake = changed.clone();
        let wake_writer = writable.clone();
        channel.on_state_change(Some(Box::new(move |state| {
            if matches!(state, DataChannelState::Closing | DataChannelState::Closed) {
                flag.store(true, Ordering::Release);
            }
            wake.notify_one();
            wake_writer.notify_one();
        })));
        let wake_writer = writable.clone();
        channel.on_buffered_amount_change(Some(Box::new(move |_| wake_writer.notify_one())));
        Ok(Self {
            transport: PipeTransport::WebRtc(channel),
            receive,
            closed,
            changed,
            writable,
        })
    }

    pub fn is_open(&self) -> bool {
        !self.is_closed()
            && match &self.transport {
                #[cfg(feature = "webrtc")]
                PipeTransport::WebRtc(channel) => channel.state() == DataChannelState::Open,
                #[cfg(target_os = "windows")]
                PipeTransport::Native { .. } | PipeTransport::Pointer { .. } => true,
                #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
                PipeTransport::Unavailable => false,
            }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
            || match &self.transport {
                #[cfg(target_os = "windows")]
                PipeTransport::Native { sender, .. } => sender.is_closed(),
                #[cfg(target_os = "windows")]
                PipeTransport::Pointer { endpoint, .. } => endpoint.is_closed(),
                #[cfg(feature = "webrtc")]
                PipeTransport::WebRtc(_) => false,
                #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
                PipeTransport::Unavailable => true,
            }
    }

    pub fn send(&self, packet: &[u8]) -> bool {
        if !self.is_open() || !(1..=CONTROL_PACKET_LIMIT).contains(&packet.len()) {
            return false;
        }
        match &self.transport {
            #[cfg(feature = "webrtc")]
            PipeTransport::WebRtc(channel) => {
                has_space(channel, packet) && channel.send(packet, true).is_ok()
            }
            #[cfg(target_os = "windows")]
            PipeTransport::Native { sender, .. } => sender.try_send(packet.to_vec()).is_ok(),
            #[cfg(target_os = "windows")]
            PipeTransport::Pointer { endpoint, .. } => {
                packet.len() <= 128.min(MAX_INPUT_PAYLOAD)
                    && endpoint.send_input(packet.to_vec()).is_ok()
            }
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            PipeTransport::Unavailable => false,
        }
    }

    /// Wait for send capacity. The caller owns the deadline and cancellation.
    pub async fn send_wait(&self, packet: &[u8]) -> bool {
        if !(1..=CONTROL_PACKET_LIMIT).contains(&packet.len()) {
            return false;
        }
        match &self.transport {
            #[cfg(target_os = "windows")]
            PipeTransport::Native { sender, .. } => {
                !self.is_closed() && sender.send(packet.to_vec()).await.is_ok()
            }
            #[cfg(target_os = "windows")]
            PipeTransport::Pointer { .. } => self.send(packet),
            #[cfg(feature = "webrtc")]
            PipeTransport::WebRtc(channel) => loop {
                let writable = self.writable.notified();
                if self.is_closed() {
                    return false;
                }
                if self.is_open() && has_space(channel, packet) {
                    return channel.send(packet, true).is_ok();
                }
                writable.await;
            },
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            PipeTransport::Unavailable => false,
        }
    }

    pub async fn wait_open(&self) -> bool {
        loop {
            let changed = self.changed.notified();
            if self.is_open() {
                return true;
            }
            if self.is_closed() {
                return false;
            }
            changed.await;
        }
    }

    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        while !self.is_closed() {
            tokio::select! {
                biased;
                _ = self.changed.notified() => {},
                packet = self.receive.recv() => return packet.filter(|_| !self.is_closed()),
            }
        }
        None
    }
}

impl Drop for ControlPipe {
    fn drop(&mut self) {
        match &self.transport {
            #[cfg(feature = "webrtc")]
            PipeTransport::WebRtc(channel) => {
                channel.on_message(None);
                channel.on_state_change(None);
                channel.on_buffered_amount_change(None);
                channel.close();
            }
            #[cfg(target_os = "windows")]
            PipeTransport::Native { tasks, .. } => {
                for task in tasks {
                    task.abort();
                }
            }
            #[cfg(target_os = "windows")]
            PipeTransport::Pointer { receive, .. } => receive.abort(),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            PipeTransport::Unavailable => {}
        }
    }
}

#[cfg(feature = "webrtc")]
fn has_space(channel: &DataChannel, packet: &[u8]) -> bool {
    channel.buffered_amount() <= SEND_LIMIT - packet.len() as u64
}

// Each record begins with its bounded application length. The stream already
// guarantees ordering, so continuation shards need no separate identifiers.
#[cfg(target_os = "windows")]
async fn send_record(sender: &ReliableSender, packet: &[u8]) -> bool {
    let first = packet.len().min(MAX_STREAM_PAYLOAD - 4);
    let mut header = Vec::with_capacity(first + 4);
    header.extend_from_slice(&(packet.len() as u32).to_be_bytes());
    header.extend_from_slice(&packet[..first]);
    if sender.send(header).await.is_err() {
        return false;
    }
    for chunk in packet[first..].chunks(MAX_STREAM_PAYLOAD) {
        if sender.send(chunk.to_vec()).await.is_err() {
            return false;
        }
    }
    true
}

#[cfg(target_os = "windows")]
async fn recv_record(receiver: &mut ReliableReceiver) -> Option<Vec<u8>> {
    let first = receiver.recv().await?;
    let (length, initial) = first.split_first_chunk::<4>()?;
    let size = u32::from_be_bytes(*length) as usize;
    if !(1..=CONTROL_PACKET_LIMIT).contains(&size) || initial.len() > size {
        return None;
    }
    let mut packet = Vec::with_capacity(size);
    packet.extend_from_slice(initial);
    while packet.len() < size {
        let next = receiver.recv().await?;
        if next.len() > size - packet.len() {
            return None;
        }
        packet.extend(next);
    }
    Some(packet)
}
