//! Transport capabilities carried inside the authenticated SDP.
//!
//! Older peers reject unknown fields in the enclosing offer/answer. Unknown
//! SDP attributes are ignored by the existing WebRTC engine.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const ATTRIBUTE: &str = "a=x-nexdesk-transport:";
const MAX_EXTENSION: usize = 8 * 1024;
pub const NATIVE_UDP_V1: &str = "native-udp-v1";
pub const WEBRTC: &str = "webrtc";

#[cfg(feature = "native")]
pub const NATIVE_DESCRIPTION: &str =
    "v=0\r\no=- 0 0 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\nm=video 0 UDP/TLS/RTP/SAVPF 96\r\n";

#[derive(Clone, Serialize, Deserialize)]
pub struct TransportCapabilities {
    pub transport_engines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_transport: Option<NativeCandidates>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_gather_failed: bool,
}

#[cfg(feature = "native")]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum NativeFallbackReason {
    #[error("the remote does not support Native UDP for this session")]
    RemoteUnsupported,
    #[error("local UDP candidate gathering failed")]
    LocalGatherFailed,
    #[error("local UDP candidate gathering timed out")]
    LocalGatherTimeout,
    #[error("the remote could not gather UDP candidates")]
    RemoteGatherFailed,
    #[error("no usable remote UDP candidates")]
    NoRemoteCandidates,
    #[error("no common native codec")]
    NoCommonCodec,
    #[error("Native UDP ICE timed out")]
    IceTimeout,
    #[error("Native UDP ICE failed")]
    IceFailed,
    #[error("Native UDP first frame timed out")]
    FirstFrameTimeout,
    #[error("Native UDP media could not start")]
    NativeStartupFailed,
    #[error("the established Native UDP connection was lost")]
    NativeLinkLost,
}

#[cfg(feature = "native")]
impl NativeFallbackReason {
    pub const fn code(self) -> &'static str {
        match self {
            Self::RemoteUnsupported => "remote_unsupported",
            Self::LocalGatherFailed => "local_gather_failed",
            Self::LocalGatherTimeout => "local_gather_timeout",
            Self::RemoteGatherFailed => "remote_gather_failed",
            Self::NoRemoteCandidates => "no_remote_candidates",
            Self::NoCommonCodec => "no_common_codec",
            Self::IceTimeout => "ice_timeout",
            Self::IceFailed => "ice_failed",
            Self::FirstFrameTimeout => "first_frame_timeout",
            Self::NativeStartupFailed => "native_startup_failed",
            Self::NativeLinkLost => "native_link_lost",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct NativeCandidates {
    #[serde(default)]
    pub codecs: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bt709_full: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chroma_444: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disable_444_on_start: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub frame_drop_feedback: bool,
    pub username_fragment: String,
    pub password: String,
    pub candidates: Vec<String>,
}

impl TransportCapabilities {
    pub fn native(candidates: NativeCandidates) -> Self {
        Self::native_with_fallback(candidates, cfg!(feature = "webrtc"))
    }

    pub fn native_with_fallback(candidates: NativeCandidates, web_rtc: bool) -> Self {
        Self {
            transport_engines: if web_rtc {
                vec![NATIVE_UDP_V1.into(), WEBRTC.into()]
            } else {
                vec![NATIVE_UDP_V1.into()]
            },
            native_transport: Some(candidates),
            native_gather_failed: false,
        }
    }

    #[cfg(feature = "native")]
    pub fn web_rtc_after_native_gather_failure() -> Self {
        Self {
            transport_engines: vec![WEBRTC.into()],
            native_transport: None,
            native_gather_failed: true,
        }
    }

    pub fn web_rtc(&self) -> bool {
        self.transport_engines.iter().any(|engine| engine == WEBRTC)
    }

    pub fn native_candidates(&self) -> Option<&NativeCandidates> {
        self.transport_engines
            .iter()
            .any(|engine| engine == NATIVE_UDP_V1)
            .then_some(self.native_transport.as_ref())
            .flatten()
            .filter(|offer| offer.valid())
    }

    pub fn from_sdp(sdp: &str) -> Option<Self> {
        let mut lines = sdp
            .lines()
            .take_while(|line| !line.starts_with("m="))
            .filter_map(|line| line.strip_prefix(ATTRIBUTE));
        let attribute = lines.next()?;
        if attribute.len() > MAX_EXTENSION || lines.next().is_some() {
            return None;
        }
        let data = Zeroizing::new(URL_SAFE_NO_PAD.decode(attribute).ok()?);
        let capabilities: Self = serde_json::from_slice(&data).ok()?;
        (capabilities.transport_engines.len() <= 8
            && capabilities
                .transport_engines
                .iter()
                .all(|engine| engine.len() <= 32))
        .then_some(capabilities)
    }

    pub fn advertise(&self, sdp: &mut String) -> Option<()> {
        let at = sdp.find("\nm=")? + 1;
        let data = Zeroizing::new(serde_json::to_vec(self).ok()?);
        let text = Zeroizing::new(URL_SAFE_NO_PAD.encode(&*data));
        if text.len() > MAX_EXTENSION {
            return None;
        }
        sdp.insert_str(at, "\r\n");
        sdp.insert_str(at, &text);
        sdp.insert_str(at, ATTRIBUTE);
        Some(())
    }
}

impl NativeCandidates {
    #[cfg(feature = "native")]
    pub(crate) fn full_range_with(&self, peer: &Self) -> bool {
        self.bt709_full && peer.bt709_full
    }

    #[cfg(feature = "native")]
    pub(crate) fn chroma_444_with(&self, peer: &Self) -> bool {
        self.chroma_444 && peer.chroma_444 && self.full_range_with(peer)
    }

    /// The host orders the codecs it can encode. The controller lists codecs
    /// it can decode. Both directions retain H.264 for older Native UDP peers.
    #[cfg(feature = "native")]
    pub fn select_codec(&self, receiver: &Self) -> Option<nexdesk_media::Codec> {
        use nexdesk_media::Codec;
        self.codecs.iter().find_map(|codec| {
            if !receiver.codecs.contains(codec) {
                return None;
            }
            match codec.as_str() {
                "h264" => Some(Codec::H264),
                "hevc" => Some(Codec::Hevc),
                "av1" => Some(Codec::Av1),
                _ => None,
            }
        })
    }

    fn valid(&self) -> bool {
        self.codecs.len() <= 8
            && self.codecs.iter().any(|codec| codec == "h264")
            && (4..=256).contains(&self.username_fragment.len())
            && (22..=256).contains(&self.password.len())
            && (1..=16).contains(&self.candidates.len())
            && self
                .candidates
                .iter()
                .all(|candidate| (1..=512).contains(&candidate.len()))
    }
}

impl Drop for NativeCandidates {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SDP: &str = "v=0\r\ns=-\r\nt=0 0\r\nm=video 9 UDP/TLS/RTP/SAVPF 96\r\n";

    #[test]
    fn native_requires_both_an_engine_and_candidates() {
        let mut sdp = SDP.to_owned();
        assert!(TransportCapabilities::from_sdp(&sdp).is_none());

        let browser = TransportCapabilities {
            transport_engines: vec![WEBRTC.into()],
            native_transport: None,
            native_gather_failed: false,
        };
        browser.advertise(&mut sdp).unwrap();
        assert!(
            TransportCapabilities::from_sdp(&sdp)
                .unwrap()
                .native_candidates()
                .is_none()
        );

        let native = TransportCapabilities::native(NativeCandidates {
            codecs: vec!["h264".into()],
            bt709_full: false,
            chroma_444: false,
            disable_444_on_start: false,
            frame_drop_feedback: false,
            username_fragment: "abcd".into(),
            password: "abcdefghijklmnopqrstuv".into(),
            candidates: vec!["1 1 udp 1 127.0.0.1 9000 typ host".into()],
        });
        let mut sdp = SDP.to_owned();
        native.advertise(&mut sdp).unwrap();
        let extension = TransportCapabilities::from_sdp(&sdp).unwrap();
        assert_eq!(extension.web_rtc(), cfg!(feature = "webrtc"));
        assert!(!extension.native_gather_failed);
        assert_eq!(extension.transport_engines[0], NATIVE_UDP_V1);
        assert!(extension.native_candidates().is_some());
        native.advertise(&mut sdp).unwrap();
        assert!(TransportCapabilities::from_sdp(&sdp).is_none());
    }

    #[cfg(feature = "native")]
    #[test]
    fn gather_failure_is_optional_and_keeps_the_webrtc_answer_compatible() {
        #[derive(Deserialize)]
        struct LegacyCapabilities {
            transport_engines: Vec<String>,
        }

        let legacy =
            serde_json::from_str::<TransportCapabilities>(r#"{"transport_engines":["webrtc"]}"#)
                .unwrap();
        assert!(!legacy.native_gather_failed);
        let mut sdp = SDP.to_owned();
        TransportCapabilities::web_rtc_after_native_gather_failure()
            .advertise(&mut sdp)
            .unwrap();
        let extension = TransportCapabilities::from_sdp(&sdp).unwrap();
        assert!(extension.web_rtc());
        assert!(extension.native_candidates().is_none());
        assert!(extension.native_gather_failed);
        let legacy_peer: LegacyCapabilities =
            serde_json::from_value(serde_json::to_value(extension).unwrap()).unwrap();
        assert_eq!(legacy_peer.transport_engines, [WEBRTC]);
    }

    #[cfg(feature = "native")]
    #[test]
    fn full_range_requires_both_peers_and_legacy_offers_default_to_studio_range() {
        let legacy: NativeCandidates = serde_json::from_str(
            r#"{"codecs":["h264"],"username_fragment":"abcd","password":"abcdefghijklmnopqrstuv","candidates":["1 1 udp 1 127.0.0.1 9000 typ host"]}"#,
        )
        .unwrap();
        assert!(!legacy.bt709_full);
        assert!(!legacy.chroma_444);
        let mut full = legacy.clone();
        full.bt709_full = true;
        full.chroma_444 = true;
        assert!(!legacy.full_range_with(&full));
        assert!(!full.full_range_with(&legacy));
        assert!(full.full_range_with(&full));
        assert!(!legacy.chroma_444_with(&full));
        assert!(full.chroma_444_with(&full));

        let mut sdp = SDP.to_owned();
        TransportCapabilities::native(full)
            .advertise(&mut sdp)
            .unwrap();
        assert!(
            TransportCapabilities::from_sdp(&sdp)
                .unwrap()
                .native_candidates()
                .unwrap()
                .bt709_full
        );
    }

    #[cfg(feature = "native")]
    #[test]
    fn native_codec_selection_intersects_hardware_capabilities_in_host_order() {
        use nexdesk_media::Codec;
        let candidates = |codecs: &[&str]| NativeCandidates {
            codecs: codecs.iter().map(|codec| (*codec).into()).collect(),
            bt709_full: false,
            chroma_444: false,
            disable_444_on_start: false,
            frame_drop_feedback: false,
            username_fragment: "abcd".into(),
            password: "abcdefghijklmnopqrstuv".into(),
            candidates: vec!["1 1 udp 1 127.0.0.1 9000 typ host".into()],
        };
        let host = candidates(&["future", "av1", "hevc", "h264"]);
        assert_eq!(host.select_codec(&candidates(&["h264"])), Some(Codec::H264));
        assert_eq!(
            host.select_codec(&candidates(&["hevc", "h264"])),
            Some(Codec::Hevc)
        );
        assert_eq!(
            host.select_codec(&candidates(&["h264", "hevc", "av1"])),
            Some(Codec::Av1)
        );
        assert_eq!(host.select_codec(&candidates(&["future"])), None);
    }
}
