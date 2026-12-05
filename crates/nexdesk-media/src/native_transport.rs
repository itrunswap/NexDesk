use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, atomic::AtomicU8},
};

use nexdesk_transport::{Endpoint, NativeDiagnostics};
use tokio::sync::watch;

#[cfg(feature = "webrtc")]
use crate::View;
use crate::{
    Codec, DesktopPipes, IcePathStats, MediaError, MediaStats, PeerConnectionState, PixelFrame,
    ReceivedSound, TransportEngine,
};

/// An authenticated ICE-selected UDP route carrying only NMP datagrams.
#[derive(Clone)]
pub struct NativeLink {
    pub endpoint: Arc<Endpoint>,
    pub path: IcePathStats,
    pub codec: Codec,
    /// Both peers advertised support for the Native UDP full-range frame flag.
    pub bt709_full: bool,
    /// Host NVENC, receiver NVDEC and full-range signaling are all available.
    pub chroma_444: bool,
    pub start_chroma_444: bool,
    pub diagnostics: NativeDiagnostics,
    pub ice_closed: watch::Receiver<()>,
}

impl NativeLink {
    /// Stop I/O before waiting for the ICE bridge to release its allocations.
    pub async fn close(&self) {
        self.endpoint.disconnect();
        let mut closed = self.ice_closed.clone();
        // An in-flight TURN transaction can outlive the media session. Its
        // cleanup remains owned by the ICE bridge when this wait ends.
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), closed.changed()).await;
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn connection_state(&self) -> PeerConnectionState {
        if self.endpoint.is_closed() {
            PeerConnectionState::Closed
        } else {
            PeerConnectionState::Connected
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn media_stats(&self, sending: bool) -> MediaStats {
        let sample = self.endpoint.stats();
        let mut path = self.path.clone();
        path.rtt_ms = f64::from(sample.srtt_us) / 1000.0;
        let audio_packets = if sending {
            sample.audio_packets_sent
        } else {
            sample.audio_packets_received
        };
        MediaStats {
            transport_engine: TransportEngine::NativeUdp,
            chroma_444_available: self.chroma_444,
            audio_codec: (audio_packets > 0).then(|| "audio/opus".into()),
            audio_packets,
            loss_rate_permille: Some(if sending {
                sample.loss_rate_permille
            } else {
                sample.local_loss_rate_permille
            }),
            fec_recovered_shards: Some(sample.fec_recovered_shards),
            dropped_frames: sample.video_frames_dropped.min(u64::from(u32::MAX)) as u32,
            retransmitted_packets: Some(sample.video_retransmits),
            target_bitrate_bps: sending.then_some(u64::from(sample.target_bps)),
            ice: Some(path),
            ..MediaStats::default()
        }
    }
}

/// The first record on Native UDP's ordered control stream commits the engine
/// after the controller has decoded a picture. WebRTC never sees this record.
pub const NATIVE_ACTIVATE: &[u8] = b"NexDesk native-udp-v1 ready";
pub const NATIVE_FALLBACK_H264: &[u8] = b"NexDesk native-udp-v1 h264";

pub async fn native_decode_capabilities() -> (Vec<Codec>, bool) {
    #[cfg(target_os = "windows")]
    {
        tokio::task::spawn_blocking(|| {
            (
                crate::windows_decode::native_codecs(),
                crate::windows_decode::supports_444(),
            )
        })
        .await
        .unwrap_or_else(|_| (vec![Codec::H264], false))
    }
    #[cfg(not(target_os = "windows"))]
    (Vec::new(), false)
}

pub fn advertise_native_media(sdp: &mut String, system_cursor: bool, extended: bool) {
    if system_cursor {
        crate::channel::advertise(sdp, crate::channel::CURSOR_ATTRIBUTE);
    }
    if extended {
        crate::still::advertise(sdp);
    }
}

pub enum DesktopView {
    #[cfg(feature = "webrtc")]
    WebRtc(Box<View>),
    #[cfg(target_os = "windows")]
    Native(Box<receiver::NativeView>),
    #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
    Unavailable,
}

impl DesktopView {
    pub async fn close_native(&self) {
        match self {
            #[cfg(target_os = "windows")]
            Self::Native(view) => view.link.close().await,
            #[cfg(feature = "webrtc")]
            Self::WebRtc(_) => {}
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => {}
        }
    }

    #[cfg(target_os = "windows")]
    pub async fn native(
        link: NativeLink,
        extended: bool,
        shell: bool,
        sdp: &str,
    ) -> Result<Self, MediaError> {
        receiver::NativeView::start(link, extended, shell, crate::still::advertised(sdp))
            .await
            .map(|view| Self::Native(Box::new(view)))
    }

    pub fn engine(&self) -> TransportEngine {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(_) => TransportEngine::WebRtc,
            #[cfg(target_os = "windows")]
            Self::Native(_) => TransportEngine::NativeUdp,
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => TransportEngine::NativeUdp,
        }
    }

    pub fn take_pipes(&mut self) -> Option<DesktopPipes> {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(view) => view.take_pipes(),
            #[cfg(target_os = "windows")]
            Self::Native(view) => view.pipes.take(),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => None,
        }
    }

    pub fn listen_sound(&mut self, _volume: Arc<AtomicU8>) -> Option<ReceivedSound> {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(view) => view.listen_sound(_volume),
            #[cfg(target_os = "windows")]
            Self::Native(view) => Some(ReceivedSound::start_native(
                view.link.endpoint.clone(),
                _volume,
            )),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => None,
        }
    }

    pub async fn next_frame(&mut self) -> Result<Option<PixelFrame>, MediaError> {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(view) => view.next_frame().await,
            #[cfg(target_os = "windows")]
            Self::Native(view) => view.next_frame().await,
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => Err(MediaError::NativeTransport),
        }
    }

    pub fn connection_state(&self) -> PeerConnectionState {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(view) => view.connection_state(),
            #[cfg(target_os = "windows")]
            Self::Native(view) => view.link.connection_state(),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => PeerConnectionState::Failed,
        }
    }

    pub fn has_ended(&self) -> bool {
        matches!(
            self.connection_state(),
            PeerConnectionState::Failed
                | PeerConnectionState::Closed
                | PeerConnectionState::Disconnected
        )
    }

    pub fn stats(&self) -> Pin<Box<dyn Future<Output = Result<MediaStats, MediaError>> + Send>> {
        match self {
            #[cfg(feature = "webrtc")]
            Self::WebRtc(view) => Box::pin(view.stats()),
            #[cfg(target_os = "windows")]
            Self::Native(view) => Box::pin(std::future::ready(Ok(view.stats()))),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            Self::Unavailable => Box::pin(std::future::ready(Err(MediaError::NativeTransport))),
        }
    }
}

#[cfg(target_os = "windows")]
#[path = "windows_receive.rs"]
mod receiver;
