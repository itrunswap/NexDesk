use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use libwebrtc::{
    data_channel::{DataChannel, DataChannelInit, DataChannelState},
    peer_connection::PeerConnection,
    rtp_parameters::Priority,
};
use tokio::sync::{Notify, mpsc};

use crate::MediaError;

pub use nexdesk_core::CONTROL_PACKET_LIMIT;
const SEND_LIMIT: u64 = 64 * 1024;
pub(crate) const CURSOR_ATTRIBUTE: &str = "a=x-nexdesk-cursor:standard-v1";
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

/// A bounded SCTP stream, negotiated inside the authenticated SDP.
pub struct ControlPipe {
    channel: DataChannel,
    receive: mpsc::Receiver<Vec<u8>>,
    closed: Arc<AtomicBool>,
    changed: Arc<Notify>,
    writable: Arc<Notify>,
}

impl ControlPipe {
    pub(crate) fn new(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            0,
            "nexdesk-control",
            "nexdesk.control.v2",
            Priority::High,
        )
    }

    pub(crate) fn collaboration(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            2,
            "nexdesk-collaboration",
            "nexdesk.collaboration.v1",
            Priority::Medium,
        )
    }

    pub(crate) fn files(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(peer, 4, "nexdesk-files", "nexdesk.files.v1", Priority::Low)
    }

    pub(crate) fn shell(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            6,
            "nexdesk-shell",
            "nexdesk.shell.v1",
            Priority::Medium,
        )
    }

    pub(crate) fn still(peer: &PeerConnection) -> Result<Self, MediaError> {
        Self::negotiate(
            peer,
            8,
            "nexdesk-still",
            "nexdesk.rgb.v1",
            Priority::VeryLow,
        )
    }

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
            channel,
            receive,
            closed,
            changed,
            writable,
        })
    }

    pub fn is_open(&self) -> bool {
        !self.is_closed() && self.channel.state() == DataChannelState::Open
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn send(&self, packet: &[u8]) -> bool {
        self.is_open()
            && (1..=CONTROL_PACKET_LIMIT).contains(&packet.len())
            && self.has_space(packet)
            && self.channel.send(packet, true).is_ok()
    }

    fn has_space(&self, packet: &[u8]) -> bool {
        self.channel.buffered_amount() <= SEND_LIMIT - packet.len() as u64
    }

    /// Wait for SCTP send capacity. The caller owns the deadline and cancellation.
    pub async fn send_wait(&self, packet: &[u8]) -> bool {
        if !(1..=CONTROL_PACKET_LIMIT).contains(&packet.len()) {
            return false;
        }
        loop {
            let writable = self.writable.notified();
            if self.is_closed() {
                return false;
            }
            if self.is_open() && self.has_space(packet) {
                return self.channel.send(packet, true).is_ok();
            }
            writable.await;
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
        self.channel.on_message(None);
        self.channel.on_state_change(None);
        self.channel.on_buffered_amount_change(None);
        self.channel.close();
    }
}
