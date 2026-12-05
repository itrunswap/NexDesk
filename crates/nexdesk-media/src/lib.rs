#![deny(unsafe_code)]

mod capture;
mod channel;
mod cursor;
#[allow(unsafe_code)]
mod desktop_capture;
#[cfg(any(target_os = "windows", all(target_os = "macos", feature = "webrtc")))]
#[allow(unsafe_code)]
mod event_capture;
mod h264;
#[cfg(all(target_os = "macos", feature = "webrtc"))]
#[allow(unsafe_code)]
mod mac_pixels;
#[cfg(any(target_os = "windows", not(feature = "webrtc")))]
mod native_pixels;
mod native_transport;
#[cfg(target_os = "windows")]
mod opus;
mod peer;
mod pixels;
mod quality;
#[allow(unsafe_code)]
mod sdr;
mod sound;
mod still;
mod text_detail;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod windows_decode;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod windows_h264;

pub use capture::{
    CaptureKind, CaptureRegion, CaptureSourceInfo, CaptureStatus, CaptureTarget,
    GpuCaptureFallback, capture_sources,
};
pub use channel::{CONTROL_PACKET_LIMIT, ControlPipe};
#[cfg(feature = "webrtc")]
pub use libwebrtc::{peer_connection::PeerConnectionState, peer_connection_factory::IceServer};
#[cfg(not(feature = "webrtc"))]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum PeerConnectionState {
    New,
    Connecting,
    Connected,
    Disconnected,
    Failed,
    Closed,
}
#[cfg(not(feature = "webrtc"))]
#[derive(Debug, Clone)]
pub struct IceServer {
    pub urls: Vec<String>,
    pub username: String,
    pub password: String,
}
pub use native_transport::{
    DesktopView, NATIVE_ACTIVATE, NATIVE_FALLBACK_H264, NativeLink, advertise_native_media,
    native_decode_capabilities,
};
pub use peer::{
    Codec, DesktopMediaSettings, DesktopPipes, EncodingPreference, HostMedia, HostPeer, IceOptions,
    IcePathStats, MediaConfig, MediaStats, TransportEngine, VideoLimitation,
};
#[cfg(feature = "webrtc")]
pub use peer::{ControllerOffer, View};
#[cfg(target_os = "windows")]
pub use pixels::VideoColorSpace;
pub use pixels::{FramePixels, PixelFrame};
pub use quality::{FrameSize, Preset, Quality, ResolutionLimit};
pub use sound::{ReceivedSound, SoundStatus};
#[cfg(target_os = "windows")]
pub use windows_decode::{
    DecodeOutput, Windows444Texture, WindowsCodec, WindowsDecoder, WindowsTexture,
};

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("native UDP media path closed or rejected its session")]
    NativeTransport,
    #[error("capture source is unavailable or permission was not granted")]
    CaptureUnavailable,
    #[error("could not start the capture worker")]
    CaptureWorker(#[source] std::io::Error),
    #[error("description is outside the M1 media profile")]
    InvalidDescription,
    #[error("ICE did not produce a usable LAN description before the deadline")]
    IceTimeout,
    #[error("no video track arrived before the deadline")]
    VideoTimeout,
    #[error("unsupported or oversized video frame")]
    InvalidFrame,
    #[error("the requested video codec is unavailable")]
    CodecUnavailable,
    #[cfg(target_os = "windows")]
    #[error("the native decoder could not decode the access unit")]
    DecodeFailed,
    #[error("native WebRTC operation failed")]
    WebRtc,
    #[error("WebRTC is disabled in this build")]
    WebRtcDisabled,
}

#[cfg(feature = "webrtc")]
impl From<libwebrtc::RtcError> for MediaError {
    fn from(_: libwebrtc::RtcError) -> Self {
        Self::WebRtc
    }
}
