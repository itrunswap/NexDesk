use std::{
    sync::{Arc, Mutex, atomic::Ordering::Relaxed},
    time::Instant,
};

#[cfg(feature = "webrtc")]
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{
        Weak,
        atomic::{AtomicBool, AtomicU8},
    },
    time::Duration,
};

#[cfg(feature = "webrtc")]
use libwebrtc::{
    MediaType,
    audio_frame::AudioFrame,
    audio_source::{AudioSourceOptions, native::NativeAudioSource},
    audio_track::RtcAudioTrack,
    media_stream_track::MediaStreamTrack,
    peer_connection::{
        AnswerOptions, BitrateSettings, IceGatheringState, OfferOptions, PeerConnection,
    },
    peer_connection_factory::{
        ContinualGatheringPolicy, IceTransportsType, PeerConnectionFactory, RtcConfiguration,
        native::PeerConnectionFactoryExt,
    },
    rtp_parameters::RtpCodecCapability,
    rtp_sender::{RtpSender, VideoEncoderBackend},
    rtp_transceiver::{RtpTransceiverDirection, RtpTransceiverInit},
    session_description::{SdpType, SessionDescription},
    stats::{IceCandidateType, IceServerTransportProtocol, QualityLimitationReason, RtcStats},
    video_source::{VideoResolution, native::NativeVideoSource},
    video_stream::native::{NativeVideoStream, NativeVideoStreamOptions},
    video_track::RtcVideoTrack,
};
#[cfg(feature = "webrtc")]
use nexdesk_platform::{AUDIO_CHANNELS, AUDIO_RATE};
use nexdesk_platform::{AudioCapture, AudioStatus};
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
#[cfg(feature = "webrtc")]
use tokio::{
    sync::{Mutex as AsyncMutex, Notify, mpsc},
    time::{MissedTickBehavior, timeout},
};
#[cfg(feature = "webrtc")]
use tokio_stream::StreamExt;

use crate::{
    CaptureStatus, CaptureTarget, ControlPipe, FrameSize, IceServer, MediaError,
    PeerConnectionState, Preset, Quality,
    capture::{CaptureSettings, CaptureTask, FrameSink},
    channel::{self, CURSOR_ATTRIBUTE},
    sound,
    still::{self, StillSource},
};

#[cfg(feature = "webrtc")]
use crate::{
    PixelFrame, ReceivedSound,
    capture::{PROBE_HEIGHT, PROBE_WIDTH},
    channel::POINTER_ATTRIBUTE,
    pixels::PixelPool,
    still::StillReceiver,
};

#[cfg(feature = "webrtc")]
fn screen_content_hint(preset: Preset) -> webrtc_sys::video_track::ffi::ContentHint {
    use webrtc_sys::video_track::ffi::ContentHint;
    match preset {
        Preset::Smooth => ContentHint::Fluid,
        Preset::Auto => ContentHint::Detailed,
        Preset::Clear => ContentHint::Text,
    }
}

#[cfg(feature = "webrtc")]
pub const DESCRIPTION_LIMIT: usize = 48 * 1024;
#[cfg(feature = "webrtc")]
const ICE_DEADLINE: Duration = Duration::from_secs(5);
#[cfg(feature = "webrtc")]
const MAX_CANDIDATES: usize = 64;
// This media stream carries NexDesk's SDR desktop, converted with libyuv's BT.601 matrix.
#[cfg(feature = "webrtc")]
const DESKTOP_STREAM_ID: &str = "desktop";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Codec {
    H264 = 1,
    Vp8 = 2,
    Av1 = 3,
    Hevc = 4,
}

impl Codec {
    pub fn from_value(value: u8) -> Option<Self> {
        Some(match value {
            1 => Self::H264,
            2 => Self::Vp8,
            3 => Self::Av1,
            4 => Self::Hevc,
            _ => return None,
        })
    }

    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::H264 => "video/H264",
            Self::Vp8 => "video/VP8",
            Self::Av1 => "video/AV1",
            Self::Hevc => "video/H265",
        }
    }

    pub fn native_name(self) -> Option<&'static str> {
        match self {
            Self::H264 => Some("h264"),
            Self::Hevc => Some("hevc"),
            Self::Av1 => Some("av1"),
            Self::Vp8 => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EncodingPreference {
    pub codec: Option<Codec>,
    pub software: bool,
}

#[derive(Clone, Copy)]
pub struct DesktopMediaSettings {
    pub capture: CaptureTarget,
    pub extended: bool,
    pub audio: bool,
    pub encoding: Option<EncodingPreference>,
    pub start_paused: bool,
}

#[cfg(feature = "webrtc")]
struct CaptureSetup {
    target: CaptureTarget,
    initially_visible: bool,
    native_unavailable: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct MediaConfig {
    pub capture: CaptureTarget,
    pub codec: Codec,
    pub fps: u16,
    pub audio_probe: bool,
    #[cfg(target_os = "windows")]
    pub prefer_mf_h264: bool,
}

#[cfg(feature = "webrtc")]
impl MediaConfig {
    fn preview_mf(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.prefer_mf_h264
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

#[derive(Clone, Default)]
pub enum IceOptions {
    #[default]
    Lan,
    Routed {
        servers: Vec<IceServer>,
        relay_only: bool,
    },
}

#[cfg(feature = "webrtc")]
impl IceOptions {
    fn routed(&self) -> bool {
        matches!(self, Self::Routed { .. })
    }
}

pub struct HostMedia {
    cfg: MediaConfig,
    #[cfg(feature = "webrtc")]
    factory: PeerConnectionFactory,
    #[cfg(feature = "webrtc")]
    codecs: Vec<RtpCodecCapability>,
    #[cfg(feature = "webrtc")]
    active: AsyncMutex<Weak<Feed>>,
}

struct Feed {
    #[cfg(feature = "webrtc")]
    video: Option<RtcVideoTrack>,
    #[cfg(feature = "webrtc")]
    audio: Option<RtcAudioTrack>,
    capture: Mutex<CaptureTask>,
    source_change: Mutex<()>,
    sink: FrameSink,
    settings: Arc<CaptureSettings>,
    audio_task: Option<JoinHandle<()>>,
    system_sound: Option<Arc<Mutex<AudioCapture>>>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(task) = &self.audio_task {
            task.abort();
        }
    }
}

pub struct HostPeer {
    pub cursor: Option<Arc<tokio::sync::watch::Receiver<nexdesk_core::CursorKind>>>,
    link: HostLink,
    feed: Arc<Feed>,
    applied_quality: Mutex<Option<AppliedQuality>>,
    preferred_codec: Codec,
    negotiated_codec: Codec,
    _still_worker: Option<still::Worker>,
    // Dropping the session cancels the one-time direct/TURN startup probe.
    #[cfg(feature = "webrtc")]
    _startup_route: tokio::task::JoinSet<()>,
}

impl Drop for HostPeer {
    fn drop(&mut self) {
        if let Some(link) = self.native_link() {
            link.endpoint.disconnect();
        }
    }
}

enum HostLink {
    #[cfg(feature = "webrtc")]
    WebRtc { peer: Peer, sender: Arc<RtpSender> },
    #[cfg(target_os = "windows")]
    Native {
        link: crate::NativeLink,
        output: Arc<crate::windows_h264::NativeEncoderOutput>,
    },
    #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
    #[allow(dead_code)]
    Unavailable,
}

struct AppliedQuality {
    quality: Quality,
    bitrate: Option<u64>,
    refresh: PictureRefresh,
}

impl AppliedQuality {
    fn updated(previous: Option<&Self>, quality: Quality, bitrate: Option<u64>) -> Self {
        let mut refresh = previous.map(|state| state.refresh).unwrap_or_default();
        let detail = quality.preset == Preset::Clear;
        let had_detail = previous.is_some_and(|state| state.quality.preset == Preset::Clear);
        let raised_bitrate = previous
            .and_then(|state| state.bitrate)
            .zip(bitrate)
            .is_some_and(|(old, new)| new > old);
        if refresh != PictureRefresh::Resume && (detail != had_detail || detail && raised_bitrate) {
            refresh = PictureRefresh::AfterCapture;
        }
        Self {
            quality,
            bitrate,
            refresh,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PictureRefresh {
    #[default]
    Idle,
    AfterCapture,
    Resume,
}

impl PictureRefresh {
    #[cfg(feature = "webrtc")]
    fn poll(&mut self, sender: &RtpSender) {
        // Resume the single desktop encoding to refresh its prediction reference. The
        // pinned sender API exposes encoding.active but no explicit key-frame request.
        if *self == Self::AfterCapture {
            let mut params = sender.parameters();
            let [encoding] = params.encodings.as_mut_slice() else {
                *self = Self::Idle;
                return;
            };
            if !encoding.active {
                *self = Self::Idle;
                return;
            }
            encoding.active = false;
            if sender.set_parameters(params).is_err() {
                // Transmission is still active. Avoid retrying an optional refresh every tick.
                *self = Self::Idle;
                return;
            }
            *self = Self::Resume;
        }
        if *self == Self::Resume {
            let mut params = sender.parameters();
            if let [encoding] = params.encodings.as_mut_slice() {
                encoding.active = true;
                if sender.set_parameters(params).is_ok() {
                    *self = Self::Idle;
                }
            }
        }
    }
}

pub struct DesktopPipes {
    pub control: ControlPipe,
    pub pointer: Option<ControlPipe>,
    pub collaboration: Option<ControlPipe>,
    pub files: Option<ControlPipe>,
    pub shell: Option<ControlPipe>,
}

impl DesktopPipes {
    #[cfg(target_os = "windows")]
    pub(crate) fn native(
        endpoint: &Arc<nexdesk_transport::Endpoint>,
        extended: bool,
        shell: bool,
    ) -> Result<Self, MediaError> {
        use nexdesk_transport::StreamId;
        let open = |id| {
            endpoint
                .open_stream(id)
                .map(ControlPipe::native)
                .map_err(|_| MediaError::NativeTransport)
        };
        Ok(Self {
            control: open(StreamId::ControlInput)?,
            pointer: Some(ControlPipe::native_pointer(endpoint.clone())),
            collaboration: extended
                .then(|| open(StreamId::Collaboration))
                .transpose()?,
            files: extended.then(|| open(StreamId::Files)).transpose()?,
            shell: shell.then(|| open(StreamId::Shell)).transpose()?,
        })
    }

    #[cfg(feature = "webrtc")]
    fn new(
        peer: &PeerConnection,
        extended: bool,
        shell: bool,
        pointer: bool,
    ) -> Result<Self, MediaError> {
        Ok(Self {
            control: ControlPipe::new(peer)?,
            pointer: pointer.then(|| ControlPipe::pointer(peer).ok()).flatten(),
            collaboration: extended
                .then(|| ControlPipe::collaboration(peer))
                .transpose()?,
            files: extended.then(|| ControlPipe::files(peer)).transpose()?,
            shell: shell.then(|| ControlPipe::shell(peer)).transpose()?,
        })
    }
}

impl HostMedia {
    pub async fn native_encode_444(&self, settings: &DesktopMediaSettings, remote: bool) -> bool {
        #[cfg(target_os = "windows")]
        if remote
            && matches!(settings.capture, CaptureTarget::Source { .. })
            && match settings.encoding {
                Some(preference) => {
                    !preference.software
                        && preference.codec.is_none_or(|codec| codec == Codec::Hevc)
                }
                None => self.cfg.codec == Codec::Hevc,
            }
        {
            return tokio::task::spawn_blocking(crate::windows_h264::supports_444)
                .await
                .unwrap_or(false);
        }
        let _ = (settings, remote);
        false
    }

    pub fn supports_native(&self, settings: &DesktopMediaSettings) -> bool {
        cfg!(target_os = "windows")
            && (!cfg!(feature = "webrtc")
                || settings.encoding.is_none_or(|encoding| !encoding.software))
            && settings
                .encoding
                .and_then(|encoding| encoding.codec)
                .unwrap_or(self.cfg.codec)
                != Codec::Vp8
    }

    pub async fn native_encode_codecs(
        &self,
        settings: &DesktopMediaSettings,
        remote: &[String],
    ) -> Vec<Codec> {
        #[cfg(target_os = "windows")]
        {
            let advanced: Vec<_> = match settings.encoding {
                Some(EncodingPreference { software: true, .. }) => Vec::new(),
                Some(EncodingPreference { codec: None, .. }) => vec![Codec::Hevc, Codec::Av1],
                preference => vec![
                    preference
                        .and_then(|value| value.codec)
                        .unwrap_or(self.cfg.codec),
                ],
            }
            .into_iter()
            .filter(|codec| {
                matches!(codec, Codec::Hevc | Codec::Av1)
                    && codec
                        .native_name()
                        .is_some_and(|name| remote.iter().any(|peer| peer == name))
            })
            .collect();
            if !advanced.is_empty() {
                return tokio::task::spawn_blocking(move || {
                    let supported = crate::windows_h264::native_encoder_codecs();
                    advanced
                        .into_iter()
                        .filter(|codec| supported.contains(codec))
                        .chain([Codec::H264])
                        .collect()
                })
                .await
                .unwrap_or_else(|_| vec![Codec::H264]);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = (settings, remote);
        vec![Codec::H264]
    }

    #[cfg(target_os = "windows")]
    pub async fn native_desktop(
        &self,
        link: crate::NativeLink,
        options: DesktopMediaSettings,
        offer: &str,
        shell: bool,
    ) -> Result<(HostPeer, DesktopPipes), MediaError> {
        use crate::windows_h264::{HardwareSink, NativeEncoderOutput};

        let pipes = DesktopPipes::native(&link.endpoint, options.extended, shell)?;
        let cursor = if matches!(
            options.capture,
            CaptureTarget::Source {
                kind: crate::CaptureKind::Screen,
                ..
            }
        ) && channel::advertised(offer, CURSOR_ATTRIBUTE)
        {
            crate::cursor::watch().await
        } else {
            None
        };
        let mut settings = CaptureSettings::new(self.cfg.fps);
        settings.separate_cursor = cursor.is_some();
        settings.chroma_444.store(link.start_chroma_444, Relaxed);
        let cap = Quality::new(crate::Preset::Auto, self.cfg.fps)
            .bitrate_limit_for(None)
            .unwrap_or(80_000_000) as u32;
        settings.encoder_bps.store(cap, Relaxed);
        link.endpoint.set_bitrate_limit(cap);
        let settings = Arc::new(settings);
        let still_worker = if options.extended && still::advertised(offer) {
            let pipe = ControlPipe::native_still(&link.endpoint)?;
            let (source, worker) = StillSource::start_native(pipe, link.clone());
            settings
                .still
                .set(source)
                .map_err(|_| MediaError::NativeTransport)?;
            Some(worker)
        } else {
            None
        };
        let codec = link.codec;
        let software = options
            .encoding
            .is_some_and(|preference| preference.software);
        let output = Arc::new(NativeEncoderOutput::new(
            &link.endpoint,
            codec,
            software,
            link.bt709_full,
            link.chroma_444,
            link.path.relayed,
        ));
        let sink = FrameSink::Hardware(HardwareSink::start_native(
            settings.clone(),
            output.clone(),
        )?);
        let capture = CaptureTask::spawn(options.capture, sink.clone(), settings.clone(), true)?;
        let system_sound = options
            .audio
            .then(AudioCapture::start)
            .and_then(Result::ok)
            .map(|device| Arc::new(Mutex::new(device)));
        let audio_task = system_sound
            .as_ref()
            .map(|device| tokio::spawn(sound::send_native(link.endpoint.clone(), device.clone())));
        let feed = Arc::new(Feed {
            #[cfg(feature = "webrtc")]
            video: None,
            #[cfg(feature = "webrtc")]
            audio: None,
            capture: Mutex::new(capture),
            source_change: Mutex::new(()),
            sink,
            settings,
            audio_task,
            system_sound,
        });
        Ok((
            HostPeer {
                cursor,
                link: HostLink::Native { link, output },
                feed,
                applied_quality: Mutex::new(None),
                preferred_codec: options
                    .encoding
                    .and_then(|preference| preference.codec)
                    .unwrap_or(self.cfg.codec),
                negotiated_codec: codec,
                _still_worker: still_worker,
                #[cfg(feature = "webrtc")]
                _startup_route: tokio::task::JoinSet::new(),
            },
            pipes,
        ))
    }

    pub fn new(cfg: MediaConfig) -> Result<Self, MediaError> {
        if !(1..=60).contains(&cfg.fps) {
            return Err(MediaError::InvalidFrame);
        }
        #[cfg(not(feature = "webrtc"))]
        {
            Ok(Self { cfg })
        }
        #[cfg(feature = "webrtc")]
        Self::with_web_rtc(cfg)
    }

    #[cfg(feature = "webrtc")]
    fn with_web_rtc(cfg: MediaConfig) -> Result<Self, MediaError> {
        let factory = PeerConnectionFactory::with_zero_playout_delay();
        let codecs = factory.get_rtp_sender_capabilities(MediaType::Video).codecs;
        let native_codec =
            cfg!(target_os = "windows") && matches!(cfg.codec, Codec::Hevc | Codec::Av1);
        let rtc_codec = codecs
            .iter()
            .any(|codec| codec.mime_type.eq_ignore_ascii_case(cfg.codec.mime()));
        if !(native_codec || rtc_codec) {
            return Err(MediaError::CodecUnavailable);
        }
        Ok(Self {
            cfg,
            factory,
            codecs,
            active: AsyncMutex::new(Weak::new()),
        })
    }

    #[cfg(not(feature = "webrtc"))]
    pub async fn answer(&self, _offer: &str) -> Result<(HostPeer, String), MediaError> {
        Err(MediaError::WebRtcDisabled)
    }

    #[cfg(feature = "webrtc")]
    pub async fn answer(&self, offer: &str) -> Result<(HostPeer, String), MediaError> {
        let (peer, answer, _) = self
            .answer_session(offer, None, IceOptions::Lan, false)
            .await?;
        Ok((peer, answer))
    }

    #[cfg(feature = "webrtc")]
    pub async fn answer_desktop(
        &self,
        offer: &str,
        settings: DesktopMediaSettings,
    ) -> Result<(HostPeer, String, DesktopPipes), MediaError> {
        let (peer, answer, pipe) = self
            .answer_session(offer, Some(settings), IceOptions::Lan, false)
            .await?;
        Ok((peer, answer, pipe.ok_or(MediaError::WebRtc)?))
    }

    #[cfg(feature = "webrtc")]
    pub async fn answer_routed(
        &self,
        offer: &str,
        settings: DesktopMediaSettings,
        ice: IceOptions,
        shell: bool,
    ) -> Result<(HostPeer, String, DesktopPipes), MediaError> {
        let (peer, answer, pipe) = self
            .answer_session(offer, Some(settings), ice, shell)
            .await?;
        Ok((peer, answer, pipe.ok_or(MediaError::WebRtc)?))
    }

    #[cfg(feature = "webrtc")]
    async fn answer_session(
        &self,
        offer: &str,
        settings: Option<DesktopMediaSettings>,
        ice: IceOptions,
        shell: bool,
    ) -> Result<(HostPeer, String, Option<DesktopPipes>), MediaError> {
        // Limit the offered video payload types without changing authenticated ICE or DTLS.
        let desktop = settings.is_some();
        let extended = settings.as_ref().is_some_and(|settings| settings.extended);
        let wants_still = extended && still::advertised(offer);
        let separate_cursor = settings.as_ref().is_some_and(|s| {
            matches!(
                s.capture,
                CaptureTarget::Source {
                    kind: crate::CaptureKind::Screen,
                    ..
                }
            )
        }) && channel::advertised(offer, CURSOR_ATTRIBUTE);
        let cursor = if separate_cursor {
            crate::cursor::watch().await
        } else {
            None
        };
        let separate_cursor = cursor.is_some();
        let wants_pointer = desktop && channel::advertised(offer, POINTER_ATTRIBUTE);
        let large_still = still::large_frames(offer);
        let encoding = settings.as_ref().and_then(|settings| settings.encoding);
        let preferred = encoding
            .and_then(|encoding| encoding.codec)
            .unwrap_or(self.cfg.codec);
        let prefer_mf = encoding.map_or(self.cfg.preview_mf(), |p| !p.software);
        #[cfg(target_os = "windows")]
        let native_capture_unavailable = if prefer_mf
            && let Some(CaptureTarget::Source {
                kind: crate::CaptureKind::Window,
                id,
            }) = settings.as_ref().map(|settings| settings.capture)
        {
            !tokio::task::spawn_blocking(move || crate::event_capture::window_capture_available(id))
                .await
                .unwrap_or(false)
        } else {
            false
        };
        #[cfg(not(target_os = "windows"))]
        let native_capture_unavailable = false;
        let prefer_mf = prefer_mf && !native_capture_unavailable;
        let (chosen, codecs, mut offer) =
            self.select_codec(offer, preferred, desktop, prefer_mf)?;
        let mut h264_profile = crate::h264::Profile::Baseline;
        let mut high_payload = None;
        if cfg!(target_os = "windows")
            && desktop
            && prefer_mf
            && chosen == Codec::H264
            && codecs.iter().any(|codec| {
                codec
                    .sdp_fmtp_line
                    .as_deref()
                    .is_some_and(|fmtp| crate::h264::matches_profile(fmtp, crate::h264::MAIN))
            })
        {
            use crate::h264::{HIGH, MAIN, Profile, payload, rewrite_profile};
            if let Some(pt) = payload(&offer, HIGH) {
                // The pass-through encoder takes H.264 access units. The pinned
                // engine understands Main locally, including its software fallback.
                // Keep High on the wire for the receiver which explicitly offered it.
                offer = restrict_video_payloads(&offer, chosen, Some(pt))?;
                offer = rewrite_profile(&offer, pt, HIGH, MAIN);
                h264_profile = Profile::High;
                high_payload = Some(pt);
            } else if let Some(pt) = payload(&offer, MAIN) {
                offer = restrict_video_payloads(&offer, chosen, Some(pt))?;
                h264_profile = Profile::Main;
            }
        }
        let routed = ice.routed();
        let offer = checked_description(&offer, SdpType::Offer, desktop, routed)?;
        let peer = Peer::new(&self.factory, ice)?;
        if desktop {
            set_start_rate(&peer.connection, routed, None)?;
        }
        let pipe = desktop
            .then(|| DesktopPipes::new(&peer.connection, extended, shell, wants_pointer))
            .transpose()?;
        peer.connection.set_remote_description(offer).await?;
        let feed = if let Some(settings) = settings {
            self.create_feed(
                CaptureSetup {
                    target: settings.capture,
                    initially_visible: !settings.start_paused,
                    native_unavailable: native_capture_unavailable,
                },
                extended,
                settings.audio,
                separate_cursor,
                (prefer_mf && matches!(chosen, Codec::H264 | Codec::Av1))
                    .then_some((chosen, h264_profile)),
            )
            .await?
        } else {
            self.feed().await?
        };
        let sender = peer.connection.add_track(
            MediaStreamTrack::Video(feed.video.clone().ok_or(MediaError::WebRtc)?),
            &[DESKTOP_STREAM_ID],
        )?;
        let sender = Arc::new(sender);
        let mut startup_route = tokio::task::JoinSet::new();
        if desktop && routed && !peer.relay_only {
            // Directory sessions may nominate a direct pair. Seed it only
            // once, and honor any cap already applied to the video sender.
            let connection = peer.connection.clone();
            let sender = sender.clone();
            startup_route.spawn(async move {
                let _ = timeout(Duration::from_secs(12), async {
                    loop {
                        match connection.connection_state() {
                            PeerConnectionState::Failed | PeerConnectionState::Closed => break,
                            PeerConnectionState::Connected => {
                                if let Ok(stats) = connection.get_stats().await
                                    && let Some(relayed) = selected_relay(&stats)
                                {
                                    if !relayed {
                                        let cap = sender
                                            .parameters()
                                            .encodings
                                            .iter()
                                            .filter_map(|encoding| encoding.max_bitrate)
                                            .min();
                                        let _ = set_start_rate(&connection, false, cap);
                                    }
                                    break;
                                }
                            }
                            _ => {}
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                })
                .await;
            });
        }
        let video_source = match &feed.sink {
            FrameSink::Raw(source) => source,
            #[cfg(target_os = "windows")]
            FrameSink::Hardware(hardware) => hardware.source.as_ref().ok_or(MediaError::WebRtc)?,
        };
        let still_worker = if wants_still {
            let handler =
                libwebrtc::native::packet_trailer::create_sender_handler(&self.factory, &sender);
            handler.set_enabled(true);
            video_source.set_packet_trailer_handler(handler);
            let (publisher, worker) = StillSource::start(
                ControlPipe::still(&peer.connection)?,
                peer.connection.clone(),
                routed,
                large_still,
            );
            feed.settings
                .still
                .set(publisher)
                .map_err(|_| MediaError::WebRtc)?;
            Some(worker)
        } else {
            None
        };
        if let Some(encoding) = encoding {
            sender.set_video_encoder_backend(if encoding.software || !prefer_mf {
                VideoEncoderBackend::Software
            } else {
                VideoEncoderBackend::Hardware
            });
        }
        #[cfg(target_os = "windows")]
        if let FrameSink::Hardware(hardware) = &feed.sink {
            hardware.attach(&sender);
        }
        for transceiver in peer.connection.transceivers() {
            if matches!(
                transceiver.sender().track(),
                Some(MediaStreamTrack::Video(_))
            ) {
                transceiver.set_codec_preferences(codecs.clone())?;
            }
        }
        if let Some(track) = &feed.audio {
            peer.connection
                .add_track(MediaStreamTrack::Audio(track.clone()), &[DESKTOP_STREAM_ID])?;
        }
        let description = peer
            .connection
            .create_answer(AnswerOptions::default())
            .await?;
        let mut answer = gather(&peer, description, routed).await?;
        if let Some(pt) = high_payload {
            answer =
                crate::h264::rewrite_profile(&answer, pt, crate::h264::MAIN, crate::h264::HIGH);
        }
        if separate_cursor {
            channel::advertise(&mut answer, CURSOR_ATTRIBUTE);
        }
        if pipe.as_ref().is_some_and(|p| p.pointer.is_some()) {
            channel::advertise(&mut answer, POINTER_ATTRIBUTE);
        }
        if still_worker.is_some() {
            still::advertise(&mut answer);
            if large_still {
                still::advertise_large(&mut answer);
            }
        }
        Ok((
            HostPeer {
                cursor,
                link: HostLink::WebRtc { peer, sender },
                feed,
                applied_quality: Mutex::new(None),
                preferred_codec: preferred,
                negotiated_codec: chosen,
                _still_worker: still_worker,
                _startup_route: startup_route,
            },
            answer,
            pipe,
        ))
    }

    #[cfg(feature = "webrtc")]
    fn select_codec(
        &self,
        offer: &str,
        preferred: Codec,
        allow_fallback: bool,
        hardware_preferred: bool,
    ) -> Result<(Codec, Vec<RtpCodecCapability>, String), MediaError> {
        let fallback = [Codec::H264, Codec::Vp8]
            .into_iter()
            .filter(|codec| allow_fallback && *codec != preferred);
        for codec in std::iter::once(preferred).chain(fallback) {
            if codec == Codec::Hevc
                && (!hardware_preferred
                    || !self
                        .factory
                        .video_encoder_codecs(VideoEncoderBackend::Hardware)
                        .contains(&libwebrtc::video_codec::VideoCodec::H265))
            {
                continue;
            }
            let mut supported: Vec<_> = self
                .codecs
                .iter()
                .filter(|entry| entry.mime_type.eq_ignore_ascii_case(codec.mime()))
                .filter(|entry| codec != Codec::Hevc || hevc_main(entry.sdp_fmtp_line.as_deref()))
                .cloned()
                .collect();
            if supported.is_empty() {
                continue;
            }
            supported.extend(
                self.codecs
                    .iter()
                    .filter(|entry| entry.mime_type.eq_ignore_ascii_case("video/rtx"))
                    .cloned(),
            );
            match restrict_video_offer(offer, codec) {
                Ok(sdp) => return Ok((codec, supported, sdp)),
                Err(MediaError::CodecUnavailable) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(MediaError::CodecUnavailable)
    }

    #[cfg(feature = "webrtc")]
    async fn feed(&self) -> Result<Arc<Feed>, MediaError> {
        let mut active = self.active.lock().await;
        if let Some(feed) = active.upgrade() {
            return Ok(feed);
        }
        let feed = self
            .create_feed(
                CaptureSetup {
                    target: self.cfg.capture,
                    initially_visible: true,
                    native_unavailable: false,
                },
                false,
                false,
                false,
                (self.cfg.preview_mf() && self.cfg.codec == Codec::H264)
                    .then_some((Codec::H264, crate::h264::Profile::Baseline)),
            )
            .await?;
        *active = Arc::downgrade(&feed);
        Ok(feed)
    }

    #[cfg(feature = "webrtc")]
    async fn create_feed(
        &self,
        capture: CaptureSetup,
        extended: bool,
        audio: bool,
        separate_cursor: bool,
        mf_encoding: Option<(Codec, crate::h264::Profile)>,
    ) -> Result<Arc<Feed>, MediaError> {
        let mut capture_settings = CaptureSettings::new(self.cfg.fps);
        capture_settings.separate_cursor = separate_cursor;
        let CaptureSetup {
            target,
            initially_visible,
            native_unavailable: _native_unavailable,
        } = capture;
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            capture_settings.native_capture_unavailable = _native_unavailable;
        }
        let settings = Arc::new(capture_settings);
        let (source, sink) = self.video_source(&settings, mf_encoding);
        let video = self.factory.create_video_track("desktop", source);
        video.set_content_hint(screen_content_hint(Preset::Auto));
        let capture =
            CaptureTask::spawn(target, sink.clone(), settings.clone(), initially_visible)?;
        let system_sound = if audio {
            AudioCapture::start()
                .ok()
                .map(|capture| Arc::new(Mutex::new(capture)))
        } else {
            None
        };
        let (audio, audio_task) = if let Some(capture) = &system_sound {
            let source = NativeAudioSource::new(
                AudioSourceOptions::default(),
                AUDIO_RATE,
                AUDIO_CHANNELS,
                40,
            );
            let track = self
                .factory
                .create_audio_track("system-audio", source.clone());
            (
                Some(track),
                Some(tokio::spawn(sound::send(source, capture.clone()))),
            )
        } else if !extended && self.cfg.audio_probe {
            let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 40);
            let track = self
                .factory
                .create_audio_track("probe-tone", source.clone());
            (Some(track), Some(tokio::spawn(audio_probe(source))))
        } else {
            (None, None)
        };
        Ok(Arc::new(Feed {
            video: Some(video),
            audio,
            capture: Mutex::new(capture),
            source_change: Mutex::new(()),
            sink,
            settings,
            audio_task,
            system_sound,
        }))
    }

    #[cfg(feature = "webrtc")]
    fn video_source(
        &self,
        _settings: &Arc<CaptureSettings>,
        _mf_encoding: Option<(Codec, crate::h264::Profile)>,
    ) -> (NativeVideoSource, FrameSink) {
        #[cfg(target_os = "windows")]
        if let Some((codec, profile)) = _mf_encoding {
            use crate::windows_h264::HardwareCodec;
            let encoding = if codec == Codec::Av1 {
                HardwareCodec::Av1
            } else {
                HardwareCodec::H264(profile)
            };
            let source = NativeVideoSource::new_encoded(VideoResolution {
                width: PROBE_WIDTH,
                height: PROBE_HEIGHT,
            });
            if let Ok(sink) = crate::windows_h264::HardwareSink::start(
                source.clone(),
                _settings.clone(),
                encoding,
            ) {
                return (source, FrameSink::Hardware(sink));
            }
        }
        let source = NativeVideoSource::new(
            VideoResolution {
                width: PROBE_WIDTH,
                height: PROBE_HEIGHT,
            },
            true,
        );
        (source.clone(), FrameSink::Raw(source))
    }
}

impl HostPeer {
    pub fn native_link(&self) -> Option<&crate::NativeLink> {
        match &self.link {
            #[cfg(target_os = "windows")]
            HostLink::Native { link, .. } => Some(link),
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { .. } => None,
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            HostLink::Unavailable => None,
        }
    }

    pub fn accept_native_codec_fallback(&self, packet: &[u8]) -> bool {
        #[cfg(target_os = "windows")]
        if packet == crate::NATIVE_FALLBACK_H264 {
            match &self.link {
                HostLink::Native { output, .. } => {
                    if output.request_h264() {
                        let settings = &self.feed.settings;
                        if let Some(still) = settings.still.get() {
                            still.clear();
                        }
                        // Submit the retained picture even on an idle desktop.
                        settings.revision.fetch_add(1, Relaxed);
                    }
                    return true;
                }
                #[cfg(feature = "webrtc")]
                HostLink::WebRtc { .. } => {}
            }
        }
        let _ = packet;
        false
    }
    #[cfg(feature = "webrtc")]
    #[cfg(test)]
    fn rtc_sender(&self) -> &RtpSender {
        match &self.link {
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { sender, .. } => sender,
            #[cfg(target_os = "windows")]
            HostLink::Native { .. } => panic!("expected a WebRTC test peer"),
        }
    }

    fn apply_quality(&self, _quality: Quality, _bitrate: Option<u64>) -> Result<(), MediaError> {
        #[cfg(target_os = "windows")]
        let cap = _bitrate.unwrap_or(64_000_000).min(80_000_000) as u32;
        let applied = match &self.link {
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { sender, .. } => _quality.apply(sender, _bitrate),
            #[cfg(target_os = "windows")]
            HostLink::Native { link, .. } => {
                link.endpoint.set_bitrate_limit(cap);
                Ok(())
            }
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            HostLink::Unavailable => Err(MediaError::NativeTransport),
        };
        #[cfg(target_os = "windows")]
        if applied.is_ok() {
            self.feed.settings.encoder_bps.store(cap, Relaxed);
        }
        applied
    }

    pub fn sound(&self) -> AudioStatus {
        self.feed
            .system_sound
            .as_ref()
            .and_then(|device| device.lock().ok())
            .map(|device| device.status())
            .unwrap_or_default()
    }

    pub fn fps(&self) -> u16 {
        self.feed.settings.fps.load(Relaxed)
    }

    pub fn note_interaction(&self) {
        self.feed.settings.note_interaction(Instant::now());
    }

    pub fn set_quality(&self, quality: Quality) -> Result<(), MediaError> {
        self.set_quality_for_display(quality, None).map(|_| ())
    }

    pub fn set_quality_for_display(
        &self,
        quality: Quality,
        refresh_rate: Option<u16>,
    ) -> Result<Quality, MediaError> {
        if !quality.valid() {
            return Err(MediaError::InvalidFrame);
        }
        let quality = quality.at_capture_limit(refresh_rate.unwrap_or(60));
        let mut applied = self
            .applied_quality
            .lock()
            .map_err(|_| MediaError::WebRtc)?;
        let bitrate = quality.bitrate_limit_for(self.status().source_size());
        self.apply_quality(quality, bitrate)?;
        #[cfg(feature = "webrtc")]
        if let Some(video) = &self.feed.video {
            video.set_content_hint(screen_content_hint(quality.preset));
        }
        self.feed.settings.set(quality);
        *applied = Some(AppliedQuality::updated(applied.as_ref(), quality, bitrate));
        Ok(quality)
    }

    pub fn refresh_quality(&self, capture: CaptureStatus) {
        let Ok(mut applied) = self.applied_quality.try_lock() else {
            return;
        };
        let Some(state) = applied.as_mut() else {
            return;
        };
        if !capture.paused
            && (state.refresh == PictureRefresh::Resume
                || capture.zero_copy == Some(true)
                || capture.text_detail == Some(state.quality.preset == Preset::Clear))
        {
            match &self.link {
                #[cfg(feature = "webrtc")]
                HostLink::WebRtc { sender, .. } => state.refresh.poll(sender),
                #[cfg(target_os = "windows")]
                HostLink::Native { output, .. } if state.refresh != PictureRefresh::Idle => {
                    output.request_keyframe();
                    state.refresh = PictureRefresh::Idle;
                }
                #[cfg(target_os = "windows")]
                HostLink::Native { .. } => {}
                #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
                HostLink::Unavailable => {}
            }
        }
        if let Some(size) = capture.source_size() {
            let bitrate = state.quality.bitrate_limit_for(Some(size));
            if state.bitrate != bitrate && self.apply_quality(state.quality, bitrate).is_ok() {
                state.bitrate = bitrate;
            }
        }
    }

    pub fn set_video_visible(&self, visible: bool) {
        let Ok(mut capture) = self.feed.capture.lock() else {
            return;
        };
        let pause = !visible;
        if capture.paused() == pause {
            return;
        }
        match &self.link {
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { sender, .. } => {
                let mut parameters = sender.parameters();
                let [encoding] = parameters.encodings.as_mut_slice() else {
                    return;
                };
                encoding.active = visible;
                if sender.set_parameters(parameters).is_err() {
                    return;
                }
            }
            #[cfg(target_os = "windows")]
            HostLink::Native { output, .. } => {
                if visible {
                    output.request_keyframe();
                }
            }
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            HostLink::Unavailable => {}
        }
        capture.set_visible(visible);
    }

    pub fn stop_capture(&self) {
        if let Ok(task) = self.feed.capture.lock() {
            task.stop();
        }
    }
    pub fn status(&self) -> CaptureStatus {
        self.feed.capture.lock().map_or(
            CaptureStatus {
                unavailable: true,
                ..CaptureStatus::default()
            },
            |task| task.status(),
        )
    }

    pub fn switch_source(&self, target: CaptureTarget) -> Result<(), MediaError> {
        let _source_change = self
            .feed
            .source_change
            .lock()
            .map_err(|_| MediaError::CaptureUnavailable)?;
        let (previous, worker) = {
            let mut current = self
                .feed
                .capture
                .lock()
                .map_err(|_| MediaError::CaptureUnavailable)?;
            (current.target, current.stop_worker())
        };
        // Leave status and heartbeat access available while DXGI releases the output.
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        let mut current = self
            .feed
            .capture
            .lock()
            .map_err(|_| MediaError::CaptureUnavailable)?;
        let visible = !current.paused();
        let spawn = |target| {
            CaptureTask::spawn(
                target,
                self.feed.sink.clone(),
                self.feed.settings.clone(),
                visible,
            )
        };
        match spawn(target) {
            Ok(next) => *current = next,
            Err(error) => {
                if let Ok(restored) = spawn(previous) {
                    *current = restored;
                }
                return Err(error);
            }
        }
        #[cfg(target_os = "windows")]
        match &self.link {
            HostLink::Native { output, .. } => output.request_keyframe(),
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { .. } => {}
        }
        Ok(())
    }

    pub fn connection_state(&self) -> PeerConnectionState {
        match &self.link {
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { peer, .. } => peer.connection.connection_state(),
            #[cfg(target_os = "windows")]
            HostLink::Native { link, .. } => {
                let capture = self.status();
                if capture.mf_software_fallback || capture.unavailable {
                    PeerConnectionState::Failed
                } else {
                    link.connection_state()
                }
            }
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            HostLink::Unavailable => PeerConnectionState::Failed,
        }
    }

    pub fn has_ended(&self) -> bool {
        one_shot_ended(self.connection_state())
    }

    pub async fn stats(&self) -> Result<MediaStats, MediaError> {
        let mut stats: MediaStats = match &self.link {
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { peer, .. } => peer.stats(true).await,
            #[cfg(target_os = "windows")]
            HostLink::Native { link, .. } => Ok(link.media_stats(true)),
            #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
            HostLink::Unavailable => Err(MediaError::NativeTransport),
        }?;
        let capture = self.status();
        stats.source_size = capture.source_size();
        stats.bitrate_ceiling_bps = self
            .applied_quality
            .lock()
            .ok()
            .and_then(|value| value.as_ref()?.bitrate);
        stats.capture_size = capture.frame_size;
        stats.requested_codec = Some(self.preferred_codec);
        stats.negotiated_codec = Some(self.negotiated_codec);
        #[cfg(target_os = "windows")]
        match &self.link {
            HostLink::Native { output, .. } => {
                if let Some((size, codec, frames, chroma_444)) = output.published_frame() {
                    stats.frame_size = Some(size);
                    stats.video_codec = Some(codec.mime().into());
                    stats.video_frames = frames;
                    stats.negotiated_codec = Some(codec);
                    stats.power_efficient = Some(!capture.mf_native_software);
                    stats.chroma_444 = chroma_444;
                    stats.chroma_444_available = output.allows_444();
                    if chroma_444 {
                        stats.color_conversion = Some("BT.709 全色域".into());
                    }
                    use crate::h264::Profile;
                    let format = match (codec, capture.h264_profile_idc) {
                        (Codec::Hevc, _) if chroma_444 => "HEVC 4:4:4",
                        (Codec::Hevc, _) => "HEVC Main 4:2:0",
                        (Codec::Av1, _) => "AV1 Main 4:2:0",
                        (_, Some(n)) if n == Profile::High as u32 => "H.264 High",
                        (_, Some(n)) if n == Profile::Main as u32 => "H.264 Main",
                        (_, Some(n)) if n == Profile::Baseline as u32 => "H.264 Baseline",
                        _ => "H.264",
                    };
                    stats.encoded_format = Some(format.into());
                    stats.codec_implementation = Some(if chroma_444 {
                        "NVIDIA NVENC".into()
                    } else {
                        format!("Media Foundation {format}")
                    });
                }
            }
            #[cfg(feature = "webrtc")]
            HostLink::WebRtc { .. } => {
                if capture.hardware_encoded > 0
                    && !capture.mf_software_fallback
                    && let FrameSink::Hardware(hardware) = &self.feed.sink
                {
                    let format = hardware.format_name();
                    stats.codec_implementation = Some(format!("Media Foundation {format}"));
                    stats.power_efficient = Some(true);
                    stats.encoded_format = Some(format);
                }
            }
        }
        stats.zero_copy = capture.zero_copy;
        stats.gpu_capture_fallback = capture.gpu_fallback;
        if capture.mf_software_fallback {
            stats.mf_software_fallback = Some(true);
        }
        if let Some(source) = self.feed.settings.still.get() {
            let (scene, sent) = source.stats();
            stats.still_rgb = Some(true);
            stats.still_scene = scene;
            stats.still_sent_bytes = Some(sent);
        }
        stats.text_detail = capture.text_detail;
        stats.capture_work_ms = capture
            .frame_size
            .map(|_| capture.last_frame_work_us as f64 / 1000.0);
        if capture.frame_size.is_some() {
            stats.prepare_ms = Some(capture.preparation_us as f64 / 1000.0);
            stats.submit_ms = Some(capture.submission_us as f64 / 1000.0);
        }
        if stats.encoded_format.is_none()
            && self.negotiated_codec == Codec::Hevc
            && stats.video_frames > 0
        {
            stats.encoded_format = Some("HEVC 4:2:0".into());
        }
        Ok(stats)
    }
}

#[cfg(feature = "webrtc")]
async fn audio_probe(source: NativeAudioSource) {
    let mut clock = tokio::time::interval(Duration::from_millis(10));
    clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut phase = 0.0f32;
    let mut frame = AudioFrame::new(48_000, 1, 480);
    let increment = std::f32::consts::TAU * 440.0 / 48_000.0;
    loop {
        clock.tick().await;
        for sample in frame.data.to_mut() {
            *sample = (phase.sin() * 900.0) as i16;
            phase = (phase + increment) % std::f32::consts::TAU;
        }
        if source.capture_frame(&frame).await.is_err() {
            return;
        }
    }
}

#[cfg(feature = "webrtc")]
struct Peer {
    connection: PeerConnection,
    relay_only: bool,
}

#[cfg(feature = "webrtc")]
impl Peer {
    fn new(factory: &PeerConnectionFactory, ice: IceOptions) -> Result<Self, MediaError> {
        let mut cfg = RtcConfiguration::default();
        cfg.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
        let relay_only = matches!(
            &ice,
            IceOptions::Routed {
                relay_only: true,
                ..
            }
        );
        if let IceOptions::Routed { servers, .. } = ice {
            cfg.ice_servers = servers;
            if relay_only {
                cfg.ice_transport_type = IceTransportsType::Relay;
            }
        }
        Ok(Self {
            connection: factory.create_peer_connection(cfg)?,
            relay_only,
        })
    }

    async fn stats(&self, sending: bool) -> Result<MediaStats, MediaError> {
        let entries = self.connection.get_stats().await?;
        Ok(MediaStats::from_rtc(entries, sending, self.relay_only))
    }
}

#[cfg(feature = "webrtc")]
impl Drop for Peer {
    fn drop(&mut self) {
        self.connection.close();
    }
}

#[cfg(feature = "webrtc")]
pub struct ControllerOffer {
    peer: Peer,
    video: mpsc::Receiver<(RtcVideoTrack, bool)>,
    audio: Option<mpsc::Receiver<RtcAudioTrack>>,
    sdp: String,
    high_payload: Option<u8>,
    pipes: Option<DesktopPipes>,
    routed: bool,
    still_pipe: Option<ControlPipe>,
    accept_still: Arc<AtomicBool>,
}

#[cfg(feature = "webrtc")]
impl ControllerOffer {
    pub async fn new() -> Result<Self, MediaError> {
        Self::with_profile(false, false, IceOptions::Lan, false).await
    }

    pub async fn desktop() -> Result<Self, MediaError> {
        Self::with_profile(true, false, IceOptions::Lan, false).await
    }

    pub async fn collaboration() -> Result<Self, MediaError> {
        Self::with_profile(true, true, IceOptions::Lan, false).await
    }

    pub async fn routed(ice: IceOptions, shell: bool) -> Result<Self, MediaError> {
        Self::with_profile(true, true, ice, shell).await
    }

    async fn with_profile(
        desktop: bool,
        extended: bool,
        ice: IceOptions,
        shell: bool,
    ) -> Result<Self, MediaError> {
        let routed = ice.routed();
        let factory = if desktop {
            PeerConnectionFactory::with_zero_playout_delay()
        } else {
            PeerConnectionFactory::default()
        };
        let peer = Peer::new(&factory, ice)?;
        let still_pipe = extended
            .then(|| ControlPipe::still(&peer.connection))
            .transpose()?;
        let accept_still = Arc::new(AtomicBool::new(false));
        let attach_still = accept_still.clone();
        let pipes = desktop
            .then(|| DesktopPipes::new(&peer.connection, extended, shell, true))
            .transpose()?;
        let (track_sender, video) = mpsc::channel(1);
        let (audio_sender, audio) = mpsc::channel(1);
        peer.connection
            .on_track(Some(Box::new(move |event| match event.track {
                MediaStreamTrack::Video(track) => {
                    event
                        .receiver
                        .set_jitter_buffer_minimum_delay(Duration::ZERO);
                    if attach_still.load(std::sync::atomic::Ordering::Acquire) {
                        let handler = libwebrtc::native::packet_trailer::create_receiver_handler(
                            &factory,
                            &event.receiver,
                        );
                        handler.set_enabled(true);
                        track.set_packet_trailer_handler(handler);
                    }
                    let desktop_sdr = event
                        .streams
                        .iter()
                        .any(|stream| stream.id() == DESKTOP_STREAM_ID);
                    let _ = track_sender.try_send((track, desktop_sdr));
                }
                MediaStreamTrack::Audio(track) if extended => {
                    let _ = audio_sender.try_send(track);
                }
                _ => {}
            })));
        for media in [MediaType::Video, MediaType::Audio] {
            peer.connection.add_transceiver_for_media(
                media,
                RtpTransceiverInit {
                    direction: RtpTransceiverDirection::RecvOnly,
                    stream_ids: Vec::new(),
                    send_encodings: Vec::new(),
                },
            )?;
        }
        let description = peer
            .connection
            .create_offer(OfferOptions {
                ice_restart: false,
                offer_to_receive_video: None,
                offer_to_receive_audio: None,
            })
            .await?;
        let mut sdp = gather(&peer, description, routed).await?;
        let high_payload = if extended && let Some((pt, offer)) = crate::h264::offer_high(&sdp) {
            sdp = offer;
            Some(pt)
        } else {
            None
        };
        if pipes.as_ref().is_some_and(|p| p.pointer.is_some()) {
            channel::advertise(&mut sdp, POINTER_ATTRIBUTE);
        }
        if still_pipe.is_some() {
            still::advertise(&mut sdp);
            still::advertise_large(&mut sdp);
        }
        Ok(Self {
            peer,
            video,
            audio: extended.then_some(audio),
            sdp,
            high_payload,
            pipes,
            routed,
            still_pipe,
            accept_still,
        })
    }

    /// Only controllers capable of rendering the host cursor opt in.
    pub fn with_system_cursor(mut self, enabled: bool) -> Self {
        if enabled && self.pipes.is_some() {
            channel::advertise(&mut self.sdp, CURSOR_ATTRIBUTE);
        }
        self
    }

    pub fn sdp(&self) -> &str {
        &self.sdp
    }

    pub async fn apply_answer(mut self, sdp: &str) -> Result<View, MediaError> {
        if sdp.len() > DESCRIPTION_LIMIT {
            return Err(MediaError::InvalidDescription);
        }
        let decoder_sdp = crate::h264::answer_to_decoder(sdp, self.high_payload);
        let answer = checked_description(
            decoder_sdp.as_deref().unwrap_or(sdp),
            SdpType::Answer,
            self.pipes.is_some(),
            self.routed,
        )?;
        if !channel::advertised(sdp, POINTER_ATTRIBUTE)
            && let Some(pipes) = &mut self.pipes
        {
            pipes.pointer = None;
        }
        let still = self
            .still_pipe
            .take()
            .filter(|_| still::advertised(sdp))
            .map(|pipe| StillReceiver::start(pipe, still::large_frames(sdp)));
        self.accept_still
            .store(still.is_some(), std::sync::atomic::Ordering::Release);
        self.peer.connection.set_remote_description(answer).await?;
        let (track, _desktop_sdr) = timeout(Duration::from_secs(8), self.video.recv())
            .await
            .map_err(|_| MediaError::VideoTimeout)?
            .ok_or(MediaError::VideoTimeout)?;
        let video = NativeVideoStream::with_options(
            track,
            NativeVideoStreamOptions {
                queue_size_frames: Some(1),
            },
        );
        Ok(View {
            pixels: PixelPool::default(),
            still,
            scene: None,
            floor: None,
            ahead: None,
            #[cfg(any(target_os = "macos", test))]
            desktop_sdr: _desktop_sdr,
            color_conversion: None,
            peer: self.peer,
            video,
            audio: self.audio.take(),
            pipes: self.pipes.take(),
        })
    }
}

#[cfg(feature = "webrtc")]
pub struct View {
    pixels: PixelPool,
    still: Option<StillReceiver>,
    scene: Option<(u32, FrameSize)>,
    floor: Option<u32>,
    ahead: Option<std::time::Instant>,
    #[cfg(any(target_os = "macos", test))]
    desktop_sdr: bool,
    color_conversion: Option<&'static str>,
    peer: Peer,
    video: NativeVideoStream,
    audio: Option<mpsc::Receiver<RtcAudioTrack>>,
    pipes: Option<DesktopPipes>,
}

#[cfg(feature = "webrtc")]
impl View {
    pub fn listen_sound(&mut self, volume: Arc<AtomicU8>) -> Option<ReceivedSound> {
        self.audio
            .take()
            .map(|track| ReceivedSound::start(track, volume))
    }

    pub fn take_control(&mut self) -> Option<ControlPipe> {
        self.take_pipes().map(|pipes| pipes.control)
    }

    pub fn take_pipes(&mut self) -> Option<DesktopPipes> {
        self.pipes.take()
    }
    pub async fn next_frame(&mut self) -> Result<Option<PixelFrame>, MediaError> {
        loop {
            let frame = if let Some(still) = &mut self.still {
                tokio::select! {
                    biased;
                    frame = self.video.next() => frame,
                    changed = still.latest.changed() => {
                        if changed.is_err() {
                            self.still = None;
                            self.ahead = None;
                            self.floor = None;
                        } else if let Some(exact) = still.latest.borrow().clone()
                            && still::may_present(self.scene, exact.id, exact.size) {
                            if self.floor != Some(exact.id) {
                                self.ahead = Some(std::time::Instant::now());
                            }
                            self.floor = Some(exact.id);
                            self.scene = Some((exact.id, exact.size));
                            self.color_conversion = Some(crate::pixels::EXACT_COLOR);
                            return Ok(Some(PixelFrame::exact(exact)));
                        }
                        continue;
                    }
                }
            } else {
                self.video.next().await
            };
            let Some(frame) = frame else {
                return Ok(None);
            };
            let id = frame.frame_metadata.as_ref().and_then(|m| m.frame_id);
            if let Some(id) = id {
                if self.floor.is_some_and(|floor| still::older(id, floor)) {
                    continue;
                }
                self.floor = Some(id);
            } else if self
                .ahead
                .is_some_and(|since| since.elapsed() < Duration::from_millis(350))
            {
                // A concealed/untagged frame cannot roll back a newer RGB
                // image. Recover ordinary video if metadata stops arriving.
                continue;
            }
            self.ahead = None;
            let coded = FrameSize {
                width: frame.buffer.width(),
                height: frame.buffer.height(),
            };
            let size = if self.still.is_some() {
                crate::desktop_capture::visible_size(
                    coded,
                    frame
                        .frame_metadata
                        .as_ref()
                        .and_then(|m| m.user_data.as_deref()),
                )
            } else {
                coded
            };
            self.scene = id.map(|id| (id, size));
            if let Some(still) = &self.still {
                still.set_scene(self.scene);
            }
            if let Some(exact) = self.still.as_ref().and_then(|s| s.matching(id, size)) {
                self.color_conversion = Some(crate::pixels::EXACT_COLOR);
                return Ok(Some(PixelFrame::exact(exact)));
            }
            let pixels = PixelFrame::decode(
                frame,
                &self.pixels,
                #[cfg(target_os = "macos")]
                self.desktop_sdr,
            )?
            .visible_extent(size);
            self.color_conversion = Some(pixels.color_conversion());
            return Ok(Some(pixels));
        }
    }

    /// Sampling holds its own connection handle so video can keep decoding.
    pub fn stats(&self) -> impl Future<Output = Result<MediaStats, MediaError>> + Send + 'static {
        let connection = self.peer.connection.clone();
        let relay_only = self.peer.relay_only;
        let color = self.color_conversion;
        let still = self.still.is_some();
        let scene = self.scene.map(|(id, _)| id);
        async move {
            let mut stats = MediaStats::from_rtc(connection.get_stats().await?, false, relay_only);
            stats.color_conversion = color.map(str::to_owned);
            stats.still_rgb = Some(still);
            stats.still_scene = scene;
            Ok(stats)
        }
    }

    pub fn connection_state(&self) -> PeerConnectionState {
        self.peer.connection.connection_state()
    }

    pub fn has_ended(&self) -> bool {
        one_shot_ended(self.connection_state())
    }
}

// One-shot preview and terminal clients have no in-place recovery watchdog.
fn one_shot_ended(state: PeerConnectionState) -> bool {
    matches!(
        state,
        PeerConnectionState::Failed
            | PeerConnectionState::Closed
            | PeerConnectionState::Disconnected
    )
}

#[cfg(feature = "webrtc")]
type GatheredCandidates = HashMap<String, Vec<String>>;

#[cfg(feature = "webrtc")]
async fn gather(
    peer: &Peer,
    description: SessionDescription,
    routed: bool,
) -> Result<String, MediaError> {
    let sdp = description.to_string();
    let relay_only = peer.relay_only;
    let peer = &peer.connection;
    let candidates = Arc::new(Mutex::new(GatheredCandidates::new()));
    let received = Arc::clone(&candidates);
    peer.on_ice_candidate(Some(Box::new(move |candidate| {
        if let Ok(mut received) = received.lock() {
            let count = received.values().map(Vec::len).sum::<usize>();
            let line = candidate.candidate();
            if count < MAX_CANDIDATES && valid_candidate(&line, routed, relay_only) {
                received.entry(candidate.sdp_mid()).or_default().push(line);
            }
        }
    })));
    let done = Arc::new(Notify::new());
    let signal = Arc::clone(&done);
    peer.on_ice_gathering_state_change(Some(Box::new(move |state| {
        if state == IceGatheringState::Complete {
            signal.notify_one();
        }
    })));
    peer.set_local_description(description).await?;
    if peer.ice_gathering_state() != IceGatheringState::Complete {
        let result = timeout(ICE_DEADLINE, done.notified()).await;
        if result.is_err() && !routed {
            return Err(MediaError::IceTimeout);
        }
    }
    peer.on_ice_candidate(None);
    peer.on_ice_gathering_state_change(None);
    let received = candidates.lock().map_err(|_| MediaError::WebRtc)?;
    if received.is_empty() {
        return Err(MediaError::IceTimeout);
    }
    Ok(with_candidates(&sdp, &received))
}

#[cfg(feature = "webrtc")]
fn with_candidates(sdp: &str, candidates: &GatheredCandidates) -> String {
    let mut gathered = String::with_capacity(sdp.len() + 1024);
    for line in sdp.lines() {
        gathered.push_str(line);
        gathered.push_str("\r\n");
        if let Some(entries) = line
            .strip_prefix("a=mid:")
            .and_then(|mid| candidates.get(mid))
        {
            for candidate in entries {
                gathered.push_str("a=");
                gathered.push_str(candidate);
                gathered.push_str("\r\n");
            }
        }
    }
    gathered
}

#[cfg(feature = "webrtc")]
fn checked_description(
    sdp: &str,
    kind: SdpType,
    desktop: bool,
    routed: bool,
) -> Result<SessionDescription, MediaError> {
    if sdp.is_empty() || sdp.len() > DESCRIPTION_LIMIT {
        return Err(MediaError::InvalidDescription);
    }
    let mut fingerprint_seen = false;
    let mut candidates = 0;
    let mut video = 0;
    let mut audio = 0;
    let mut data = 0;
    let mut accepted = String::with_capacity(sdp.len());
    for line in sdp.lines() {
        if let Some(media) = line.strip_prefix("m=") {
            match media.split_ascii_whitespace().next() {
                Some("video") => video += 1,
                Some("audio") => audio += 1,
                Some("application")
                    if desktop && media.ends_with(" UDP/DTLS/SCTP webrtc-datachannel") =>
                {
                    data += 1
                }
                _ => return Err(MediaError::InvalidDescription),
            }
        }
        if let Some(fingerprint) = line.strip_prefix("a=fingerprint:") {
            let Some(hex) = fingerprint.strip_prefix("sha-256 ") else {
                return Err(MediaError::InvalidDescription);
            };
            if hex.split(':').count() != 32
                || !hex.split(':').all(|octet| {
                    octet.len() == 2 && octet.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                return Err(MediaError::InvalidDescription);
            }
            fingerprint_seen = true;
        }
        if let Some(candidate) = line.strip_prefix("a=")
            && candidate.starts_with("candidate:")
        {
            if !valid_candidate(candidate, routed, false) {
                continue;
            }
            candidates += 1;
        }
        accepted.push_str(line);
        accepted.push_str("\r\n");
    }
    if !fingerprint_seen
        || candidates == 0
        || candidates > MAX_CANDIDATES
        || video != 1
        || audio > 1
        || data != usize::from(desktop)
    {
        return Err(MediaError::InvalidDescription);
    }
    SessionDescription::parse(&accepted, kind).map_err(|_| MediaError::InvalidDescription)
}

#[cfg(feature = "webrtc")]
fn restrict_video_offer(sdp: &str, codec: Codec) -> Result<String, MediaError> {
    restrict_video_payloads(sdp, codec, None)
}

// RFC 7798 defaults to Main when profile-id is omitted. Range Extensions
// offers need a verified 4:4:4 encoder and decoder and stay ineligible here.
#[cfg(feature = "webrtc")]
fn hevc_main(fmtp: Option<&str>) -> bool {
    let mut profiles = fmtp
        .into_iter()
        .flat_map(|line| line.split(';'))
        .filter_map(|part| part.split_once('='))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case("profile-id"));
    profiles.next().is_none_or(|(_, value)| value.trim() == "1") && profiles.next().is_none()
}

#[cfg(feature = "webrtc")]
fn restrict_video_payloads(
    sdp: &str,
    codec: Codec,
    preferred_payload: Option<u8>,
) -> Result<String, MediaError> {
    if sdp.len() > DESCRIPTION_LIMIT {
        return Err(MediaError::InvalidDescription);
    }
    let lines = sdp.lines().collect::<Vec<_>>();
    let start = lines
        .iter()
        .position(|line| line.starts_with("m=video "))
        .ok_or(MediaError::InvalidDescription)?;
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.starts_with("m="))
        .map_or(lines.len(), |offset| start + 1 + offset);
    let (_, encoding) = codec
        .mime()
        .split_once('/')
        .ok_or(MediaError::CodecUnavailable)?;
    let media = lines[start].split_ascii_whitespace().collect::<Vec<_>>();
    if media.len() < 4 {
        return Err(MediaError::InvalidDescription);
    }
    let mut primary = HashSet::new();
    let mut rtx = HashSet::new();
    for line in &lines[start + 1..end] {
        if let Some((payload, description)) = line
            .strip_prefix("a=rtpmap:")
            .and_then(|entry| entry.split_once(' '))
            && media[3..].contains(&payload)
            && let Some((name, _clock)) = description.split_once('/')
        {
            if name.eq_ignore_ascii_case(encoding)
                && preferred_payload.is_none_or(|pt| payload.parse().ok() == Some(pt))
                && (codec != Codec::Hevc
                    || hevc_main(lines[start + 1..end].iter().find_map(|line| {
                        let (id, parameters) = line.strip_prefix("a=fmtp:")?.split_once(' ')?;
                        (id == payload).then_some(parameters)
                    })))
            {
                primary.insert(payload);
            }
            if name.eq_ignore_ascii_case("rtx") {
                rtx.insert(payload);
            }
        }
    }
    if primary.is_empty() {
        return Err(MediaError::CodecUnavailable);
    }
    let mut allowed = primary.clone();
    for line in &lines[start + 1..end] {
        if let Some((pt, parameters)) = line.strip_prefix("a=fmtp:").and_then(|s| s.split_once(' '))
            && rtx.contains(pt)
        {
            let mut apt = parameters
                .split(';')
                .filter_map(|part| part.trim().split_once('='))
                .filter(|(key, _)| key.trim().eq_ignore_ascii_case("apt"));
            if let Some((_, target)) = apt.next()
                && primary.contains(target.trim())
                && apt.next().is_none()
            {
                allowed.insert(pt);
            }
        }
    }
    let formats = media[3..]
        .iter()
        .copied()
        .filter(|pt| allowed.contains(pt))
        .collect::<Vec<_>>();

    let mut output = lines[..start].join("\r\n");
    if !output.is_empty() {
        output.push_str("\r\n");
    }
    output.push_str(&media[..3].join(" "));
    output.push(' ');
    output.push_str(&formats.join(" "));
    output.push_str("\r\n");
    for line in &lines[start + 1..end] {
        let payload = ["a=rtpmap:", "a=fmtp:", "a=rtcp-fb:"]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
            .and_then(|entry| entry.split_ascii_whitespace().next());
        if payload.is_none_or(|pt| pt == "*" || allowed.contains(pt)) {
            output.push_str(line);
            output.push_str("\r\n");
        }
    }
    for line in &lines[end..] {
        output.push_str(line);
        output.push_str("\r\n");
    }
    Ok(output)
}

#[cfg(feature = "webrtc")]
fn valid_candidate(line: &str, routed: bool, relay_only: bool) -> bool {
    if line.len() > 512 || line.contains(['\r', '\n', '\0']) || !line.starts_with("candidate:") {
        return false;
    }
    let mut fields = line.split_ascii_whitespace();
    let Some(transport) = fields.nth(2) else {
        return false;
    };
    let Some(address) = fields.nth(1) else {
        return false;
    };
    let Some(port) = fields.next().and_then(|port| port.parse::<u16>().ok()) else {
        return false;
    };
    if port == 0 || fields.next() != Some("typ") {
        return false;
    }
    let candidate_type = fields.next();
    if relay_only && candidate_type != Some("relay")
        || !(transport.eq_ignore_ascii_case("udp")
            || routed && transport.eq_ignore_ascii_case("tcp"))
        || !(candidate_type == Some("host")
            || routed && matches!(candidate_type, Some("relay" | "srflx" | "prflx")))
    {
        return false;
    }
    match address.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(ip) if routed => {
            !ip.is_unspecified()
                && !ip.is_multicast()
                && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
        }
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Err(_) => address.strip_suffix(".local").is_some_and(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }),
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct MediaStats {
    pub transport_engine: TransportEngine,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chroma_444: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chroma_444_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loss_rate_permille: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fec_recovered_shards: Option<u64>,
    /// True when captured pixels stayed on the GPU up to the encoder's input.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zero_copy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_capture_fallback: Option<crate::capture::GpuCaptureFallback>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoded_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decode_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mf_software_fallback: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_rgb: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_scene: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub still_sent_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qp_sum: Option<u64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub video_frames: u32,
    pub video_bytes: u64,
    pub dropped_frames: u32,
    pub lost_packets: i64,
    pub retransmitted_packets: Option<u64>,
    pub average_jitter_ms: Option<f64>,
    pub audio_packets: u64,
    pub codec_implementation: Option<String>,
    pub power_efficient: Option<bool>,
    pub average_codec_ms: Option<f64>,
    pub ice: Option<IcePathStats>,
    pub source_size: Option<FrameSize>,
    pub capture_size: Option<FrameSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_detail: Option<bool>,
    pub frame_size: Option<FrameSize>,
    pub capture_work_ms: Option<f64>,
    pub prepare_ms: Option<f64>,
    pub submit_ms: Option<f64>,
    pub color_conversion: Option<String>,
    pub target_bitrate_bps: Option<u64>,
    pub bitrate_ceiling_bps: Option<u64>,
    pub limitation: Option<VideoLimitation>,
    pub requested_codec: Option<Codec>,
    pub negotiated_codec: Option<Codec>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum TransportEngine {
    #[default]
    #[serde(rename = "webrtc")]
    WebRtc,
    #[serde(rename = "native-udp-v1")]
    NativeUdp,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoLimitation {
    None,
    Cpu,
    Bandwidth,
    Other,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IcePathStats {
    pub protocol: String,
    /// The selected local relay candidate's client-to-TURN transport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_relay: Option<bool>,
    pub local_scope: String,
    pub remote_scope: String,
    pub relayed: bool,
    pub rtt_ms: f64,
}

#[cfg(feature = "webrtc")]
impl MediaStats {
    fn from_rtc(entries: Vec<RtcStats>, sending: bool, relay_only: bool) -> Self {
        let codecs: HashMap<&str, &str> = entries
            .iter()
            .filter_map(|entry| match entry {
                RtcStats::Codec(codec) => {
                    Some((codec.rtc.id.as_str(), codec.codec.mime_type.as_str()))
                }
                _ => None,
            })
            .collect();
        let codec = |id: &str| codecs.get(id).map(|name| (*name).to_owned());
        let mut result = Self {
            ice: ice_path(&entries, relay_only),
            ..Self::default()
        };
        for entry in &entries {
            match entry {
                RtcStats::OutboundRtp(stats) if sending => {
                    if stats.stream.kind == "video" {
                        result.video_codec = codec(&stats.stream.codec_id);
                        result.video_frames = stats.outbound.frames_encoded;
                        result.qp_sum =
                            (stats.outbound.qp_sum > 0).then_some(stats.outbound.qp_sum);
                        result.retransmitted_packets =
                            Some(stats.outbound.retransmitted_packets_sent);
                        result.video_bytes = stats.sent.bytes_sent;
                        result.frame_size =
                            measured_size(stats.outbound.frame_width, stats.outbound.frame_height);
                        result.target_bitrate_bps = (stats.outbound.target_bitrate > 0.0)
                            .then_some(stats.outbound.target_bitrate as u64);
                        if result.frame_size.is_some() {
                            result.limitation =
                                Some(match stats.outbound.quality_limitation_reason {
                                    QualityLimitationReason::None => VideoLimitation::None,
                                    QualityLimitationReason::Cpu => VideoLimitation::Cpu,
                                    QualityLimitationReason::Bandwidth => {
                                        VideoLimitation::Bandwidth
                                    }
                                    QualityLimitationReason::Other => VideoLimitation::Other,
                                });
                        }
                        result.set_video_path(
                            &stats.outbound.encoder_implementation,
                            stats.outbound.power_efficient_encoder,
                            stats.outbound.total_encode_time,
                        );
                    } else if stats.stream.kind == "audio" {
                        result.audio_codec = codec(&stats.stream.codec_id);
                        result.audio_packets = stats.sent.packets_sent;
                    }
                }
                RtcStats::InboundRtp(stats) if !sending => {
                    if stats.stream.kind == "video" {
                        result.video_codec = codec(&stats.stream.codec_id);
                        result.video_frames = stats.inbound.frames_decoded;
                        result.qp_sum = (stats.inbound.qp_sum > 0).then_some(stats.inbound.qp_sum);
                        result.retransmitted_packets =
                            Some(stats.inbound.retransmitted_packets_received);
                        result.video_bytes = stats.inbound.bytes_received;
                        result.frame_size =
                            measured_size(stats.inbound.frame_width, stats.inbound.frame_height);
                        result.dropped_frames = stats.inbound.frames_dropped;
                        result.lost_packets = stats.received.packets_lost;
                        if stats.inbound.jitter_buffer_emitted_count > 0 {
                            result.average_jitter_ms = Some(
                                stats.inbound.jitter_buffer_delay * 1000.0
                                    / stats.inbound.jitter_buffer_emitted_count as f64,
                            );
                        }
                        result.set_video_path(
                            &stats.inbound.decoder_implementation,
                            stats.inbound.power_efficient_decoder,
                            stats.inbound.total_decode_time,
                        );
                        result.decode_ms = result
                            .average_codec_ms
                            .filter(|ms| ms.is_finite() && *ms > 0.0);
                    } else if stats.stream.kind == "audio" {
                        result.audio_codec = codec(&stats.stream.codec_id);
                        result.audio_packets = stats.received.packets_received;
                    }
                }
                _ => {}
            }
        }
        result
    }

    fn set_video_path(&mut self, implementation: &str, efficient: bool, elapsed: f64) {
        if !implementation.is_empty() {
            self.codec_implementation = Some(implementation.to_owned());
            self.power_efficient = Some(efficient);
        }
        if self.video_frames > 0 {
            self.average_codec_ms = Some(elapsed * 1000.0 / f64::from(self.video_frames));
        }
    }
}

#[cfg(feature = "webrtc")]
fn measured_size(width: u32, height: u32) -> Option<FrameSize> {
    (width > 0 && height > 0).then_some(FrameSize { width, height })
}

#[cfg(feature = "webrtc")]
fn set_start_rate(
    peer: &PeerConnection,
    relayed: bool,
    cap: Option<u64>,
) -> Result<(), MediaError> {
    let start = crate::quality::start_bitrate(relayed);
    peer.set_bitrate(BitrateSettings {
        start_bitrate_bps: Some(cap.map_or(start, |cap| start.min(cap))),
        ..Default::default()
    })?;
    Ok(())
}

#[cfg(feature = "webrtc")]
pub(crate) fn selected_pair(
    entries: &[RtcStats],
) -> Option<&libwebrtc::stats::dictionaries::CandidatePairStats> {
    let id = entries.iter().find_map(|entry| match entry {
        RtcStats::Transport(stats) if !stats.transport.selected_candidate_pair_id.is_empty() => {
            Some(stats.transport.selected_candidate_pair_id.as_str())
        }
        _ => None,
    })?;
    entries.iter().find_map(|entry| match entry {
        RtcStats::CandidatePair(stats) if stats.rtc.id == id => Some(&stats.candidate_pair),
        _ => None,
    })
}

#[cfg(feature = "webrtc")]
pub(crate) fn selected_relay(entries: &[RtcStats]) -> Option<bool> {
    let (local, remote) = selected_candidates(entries)?;
    match (local.candidate_type, remote.candidate_type) {
        (Some(IceCandidateType::Relay), _) | (_, Some(IceCandidateType::Relay)) => Some(true),
        (Some(_), Some(_)) => Some(false),
        _ => None,
    }
}

#[cfg(feature = "webrtc")]
fn selected_candidates(
    entries: &[RtcStats],
) -> Option<(
    &libwebrtc::stats::dictionaries::IceCandidateStats,
    &libwebrtc::stats::dictionaries::IceCandidateStats,
)> {
    let pair = selected_pair(entries)?;
    let local = entries.iter().find_map(|entry| match entry {
        RtcStats::LocalCandidate(stats) if stats.rtc.id == pair.local_candidate_id => {
            Some(&stats.local_candidate)
        }
        _ => None,
    })?;
    let remote = entries.iter().find_map(|entry| match entry {
        RtcStats::RemoteCandidate(stats) if stats.rtc.id == pair.remote_candidate_id => {
            Some(&stats.remote_candidate)
        }
        _ => None,
    })?;
    Some((local, remote))
}

#[cfg(feature = "webrtc")]
fn ice_path(entries: &[RtcStats], relay_only: bool) -> Option<IcePathStats> {
    let (local, remote) = selected_candidates(entries)?;
    let pair = selected_pair(entries)?;
    Some(IcePathStats {
        protocol: local.protocol.clone(),
        relay_protocol: local.relay_protocol.map(|protocol| {
            match protocol {
                IceServerTransportProtocol::Udp => "udp",
                IceServerTransportProtocol::Tcp => "tcp",
                IceServerTransportProtocol::Tls => "tls",
            }
            .to_owned()
        }),
        local_relay: local
            .candidate_type
            .map(|kind| kind == IceCandidateType::Relay),
        local_scope: address_scope(&local.address).to_owned(),
        remote_scope: address_scope(&remote.address).to_owned(),
        relayed: relay_only
            || [local.candidate_type, remote.candidate_type]
                .contains(&Some(IceCandidateType::Relay)),
        rtt_ms: pair.current_round_trip_time * 1000.0,
    })
}

#[cfg(feature = "webrtc")]
fn address_scope(address: &str) -> &'static str {
    match address.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
        Ok(ip) if ip.is_loopback() => "loopback",
        Ok(IpAddr::V4(ip)) if ip.is_private() || ip.is_link_local() => "private",
        Ok(IpAddr::V6(ip)) if ip.is_unique_local() || ip.is_unicast_link_local() => "private",
        Ok(_) => "other",
        Err(_) if address.ends_with(".local") => "local-name",
        Err(_) => "unknown",
    }
}

#[cfg(feature = "webrtc")]
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires Windows media codecs and local ICE interfaces"]
    async fn windows_h264_changes_resolution_in_one_session() -> Result<(), MediaError> {
        use libwebrtc::video_frame::{NV12Buffer, VideoFrame, VideoRotation};

        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 30,
            audio_probe: false,
            prefer_mf_h264: true,
        })?;
        let offer = ControllerOffer::collaboration()
            .await?
            .with_system_cursor(true);
        let offered_high = crate::h264::payload(offer.sdp(), crate::h264::HIGH)
            .expect("the pinned native decoder offers High");
        let (host, answer, _pipes) = media
            .answer_desktop(
                offer.sdp(),
                DesktopMediaSettings {
                    capture: CaptureTarget::Pattern,
                    extended: true,
                    audio: false,
                    // Honor --mf-h264 even when a still-capable peer uses host defaults.
                    encoding: None,
                    start_paused: false,
                },
            )
            .await?;
        assert!(
            !channel::advertised(&answer, CURSOR_ATTRIBUTE),
            "a synthetic source cannot supply cursor shapes"
        );
        assert!(still::advertised(&answer));
        assert_eq!(
            crate::h264::payload(&answer, crate::h264::HIGH),
            Some(offered_high)
        );
        assert!(matches!(host.feed.sink, FrameSink::Hardware(_)));
        let mut view = offer.apply_answer(&answer).await?;
        host.feed.capture.lock().unwrap().stop();
        let check_rate =
            |fps: u16, refresh: Option<u16>, expected: u16| -> Result<(), MediaError> {
                let quality = host.set_quality_for_display(
                    Quality {
                        max_mbps: Some(48),
                        ..Quality::new(Preset::Clear, fps)
                    },
                    refresh,
                )?;
                assert_eq!(quality.fps, expected);
                assert_eq!(host.fps(), expected);
                assert_eq!(
                    host.rtc_sender().parameters().encodings[0].max_framerate,
                    Some(f64::from(expected))
                );
                Ok(())
            };
        check_rate(240, Some(144), 144)?;
        check_rate(240, None, 60)?;
        // Change the coded dimensions on each step so an old decoded frame cannot pass.
        for (w, h, fps) in [
            (1920, 1080, 30),
            (2560, 1440, 30),
            (3840, 2160, 30),
            (1920, 1080, 30),
            (1280, 720, 144),
            (1920, 1080, 240),
        ] {
            check_rate(fps, Some(240), fps)?;
            let period = Duration::from_secs(1).div_f64(f64::from(fps));
            let mut tick = tokio::time::interval(period);
            tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
            let mut stripe = 0;
            let mut received = 0_u32;
            let mut first_frame = None;
            timeout(Duration::from_secs(15), async {
                loop {
                    tokio::select! {
                        _ = tick.tick() => {
                            let mut buffer = NV12Buffer::new(w, h);
                            let (y, uv) = buffer.data_mut();
                            y.fill(80);
                            uv.fill(128);
                            let row = stripe * w as usize;
                            y[row..row + w as usize].fill(192);
                            stripe = (stripe + 7) % h as usize;
                            host.feed.sink.submit(VideoFrame::new(VideoRotation::VideoRotation0, buffer));
                        }
                        frame = view.next_frame() => {
                            let frame = frame?.ok_or(MediaError::VideoTimeout)?;
                            if (frame.width, frame.height) == (w,h) {
                                let elapsed = first_frame.get_or_insert_with(std::time::Instant::now).elapsed();
                                received += 1;
                                // Exercise continuous output, without a driver-specific throughput threshold.
                                if fps > 60 && elapsed < Duration::from_secs(2) {
                                    continue;
                                }
                                let status = host.status();
                                let FrameSink::Hardware(hardware) = &host.feed.sink else {
                                    unreachable!("the negotiated desktop uses the MF adapter");
                                };
                                println!("decoded {w}x{h} at target {fps} FPS, MF frames {}, profile {:?}, software fallback {}", status.hardware_encoded, hardware.profile_name(), status.mf_software_fallback);
                                if fps > 60 {
                                    println!("synthetic loopback: {received} decoded frames at {:.1} FPS", f64::from(received - 1) / elapsed.as_secs_f64());
                                }
                                return Ok::<(), MediaError>(());
                            }
                        }
                    }
                }
            }).await.map_err(|_| MediaError::VideoTimeout)??;
        }
        // Odd geometry cannot be represented by our NV12 hardware transform.
        // Exercise the live fallback, then decode fresh 720p software output
        // on the same negotiated peer without relying on a particular driver.
        for _ in 0..100 {
            if host.feed.sink.submit(VideoFrame::new(
                VideoRotation::VideoRotation0,
                NV12Buffer::new(642, 361),
            )) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        timeout(Duration::from_secs(2), async {
            while !host.status().mf_software_fallback {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| MediaError::VideoTimeout)?;
        check_rate(0, Some(144), 144)?;
        check_rate(240, Some(240), 240)?;
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        timeout(Duration::from_secs(10), async {
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let mut buffer = NV12Buffer::new(1280, 720);
                        let (y, uv) = buffer.data_mut();
                        y.fill(160); uv.fill(128);
                        host.feed.sink.submit(VideoFrame::new(VideoRotation::VideoRotation0, buffer));
                    }
                    frame = view.next_frame() => {
                        let frame = frame?.ok_or(MediaError::VideoTimeout)?;
                        if (frame.width, frame.height) == (1280, 720) && frame.rgba[0] > 125 {
                            println!("decoded 1280x720 via software on the same session");
                            return Ok::<(), MediaError>(());
                        }
                    }
                }
            }
        }).await.map_err(|_| MediaError::VideoTimeout)??;
        Ok(())
    }

    const SDR_CHIPS: [[u8; 3]; 16] = [
        [0; 3],
        [8; 3],
        [17; 3],
        [32; 3],
        [48; 3],
        [64; 3],
        [96; 3],
        [128; 3],
        [224; 3],
        [255; 3],
        [41, 78, 216],
        [230, 180, 75],
        [16, 210, 40],
        [224, 35, 55],
        [220, 25, 210],
        [16, 224, 195],
    ];

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE interfaces and platform media codecs"]
    async fn hidden_desktop_stops_capture_and_resumes_at_session_quality() -> Result<(), MediaError>
    {
        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 30,
            audio_probe: false,
            #[cfg(target_os = "windows")]
            prefer_mf_h264: false,
        })?;
        let offer = ControllerOffer::desktop().await?;
        let (host, answer, _pipes) = media
            .answer_desktop(
                offer.sdp(),
                DesktopMediaSettings {
                    capture: CaptureTarget::Pattern,
                    extended: false,
                    audio: false,
                    encoding: None,
                    start_paused: false,
                },
            )
            .await?;
        let mut view = offer.apply_answer(&answer).await?;
        let first = timeout(Duration::from_secs(5), view.next_frame())
            .await
            .map_err(|_| MediaError::VideoTimeout)??
            .ok_or(MediaError::VideoTimeout)?;

        host.set_video_visible(false);
        assert!(host.status().paused);
        host.set_quality(Quality::new(Preset::Clear, 24))?;
        host.refresh_quality(host.status());
        assert!(!host.rtc_sender().parameters().encodings[0].active);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let captured = host.status().submitted;
        // The receiver may still have its one queued frame from before the pause.
        let _ = timeout(Duration::from_millis(100), view.next_frame()).await;
        assert!(
            timeout(Duration::from_millis(300), view.next_frame())
                .await
                .is_err()
        );
        assert_eq!(host.status().submitted, captured);
        assert!(!host.has_ended());
        assert!(!view.has_ended());

        host.set_video_visible(true);
        assert!(!host.status().paused);
        let resumed = timeout(Duration::from_secs(3), view.next_frame())
            .await
            .map_err(|_| MediaError::VideoTimeout)??
            .ok_or(MediaError::VideoTimeout)?;
        assert_eq!((resumed.width, resumed.height), (first.width, first.height));
        assert!(host.status().submitted > captured);
        assert_eq!(host.fps(), 24);
        Ok(())
    }

    // Removing the extension simulates a peer using only the original control channel.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE interfaces and platform media codecs"]
    async fn pointer_channel_requires_bilateral_support_and_preserves_reliable_control()
    -> Result<(), MediaError> {
        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 30,
            audio_probe: false,
            #[cfg(target_os = "windows")]
            prefer_mf_h264: false,
        })?;
        for supported in [true, false] {
            let offer = ControllerOffer::desktop().await?;
            assert!(channel::advertised(offer.sdp(), POINTER_ATTRIBUTE));
            let sdp = if supported {
                offer.sdp().to_owned()
            } else {
                offer.sdp().replace(&format!("{POINTER_ATTRIBUTE}\r\n"), "")
            };
            let (_host, answer, mut host_pipes) = media
                .answer_desktop(
                    &sdp,
                    DesktopMediaSettings {
                        capture: CaptureTarget::Pattern,
                        extended: false,
                        audio: false,
                        encoding: None,
                        start_paused: false,
                    },
                )
                .await?;
            assert_eq!(channel::advertised(&answer, POINTER_ATTRIBUTE), supported);
            let mut view = offer.apply_answer(&answer).await?;
            let controller = view.take_pipes().unwrap();
            assert_eq!(controller.pointer.is_some(), supported);
            assert_eq!(host_pipes.pointer.is_some(), supported);
            timeout(Duration::from_secs(5), async {
                if let Some(pointer) = controller.pointer {
                    assert!(pointer.send_wait(b"move").await);
                    assert_eq!(
                        host_pipes.pointer.as_mut().unwrap().recv().await.as_deref(),
                        Some(b"move".as_slice())
                    );
                }
                assert!(controller.control.send_wait(b"ordered").await);
                assert_eq!(
                    host_pipes.control.recv().await.as_deref(),
                    Some(b"ordered".as_slice())
                );
            })
            .await
            .map_err(|_| MediaError::WebRtc)?;
        }
        Ok(())
    }

    // Exercises the real encoder and the platform decoder. No desktop capture or input
    // permissions: both peers are local, and the video source contains only generated pixels.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE interfaces and platform media codecs"]
    async fn h264_static_rgb_and_first_moving_frame() -> Result<(), MediaError> {
        for (width, height) in [(1920, 1080), (3840, 2160)] {
            verify_static_rgb(FrameSize { width, height }, None).await?;
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires Windows media codecs and local ICE interfaces"]
    async fn windows_h264_preserves_exact_static_rgb_and_first_motion() -> Result<(), MediaError> {
        verify_static_rgb(
            FrameSize {
                width: 1920,
                height: 1080,
            },
            Some(EncodingPreference {
                codec: Some(Codec::H264),
                software: false,
            }),
        )
        .await
    }

    async fn verify_static_rgb(
        size: FrameSize,
        encoding: Option<EncodingPreference>,
    ) -> Result<(), MediaError> {
        use crate::{desktop_capture::DesktopPixels, still::StillDetector};
        use std::time::Instant;
        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 30,
            audio_probe: false,
            #[cfg(target_os = "windows")]
            prefer_mf_h264: false,
        })?;
        let offer = ControllerOffer::collaboration().await?;
        let (host, answer, _pipes) = media
            .answer_desktop(
                offer.sdp(),
                DesktopMediaSettings {
                    capture: CaptureTarget::Pattern,
                    extended: true,
                    audio: false,
                    encoding,
                    start_paused: false,
                },
            )
            .await?;
        assert!(still::advertised(&answer));
        let mut view = offer.apply_answer(&answer).await?;
        host.feed.capture.lock().unwrap().stop();
        host.set_quality(Quality::new(Preset::Auto, 60))?;
        let mut bgra = vec![0; (size.width * size.height * 4) as usize];
        for (i, p) in bgra.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % size.width as usize, i / size.width as usize);
            p.copy_from_slice(&match (x % 13, y % 17) {
                (0 | 5, 2..=13) => [194, 202, 212, 255],
                (1, 2..=13) => [70, 84, 101, 255],
                (3..=8, 4 | 8) => [60, 160, 228, 255],
                _ => [30, 30, 30, 255],
            });
        }
        let publisher = host.feed.settings.still.get().unwrap();
        let mut detector = StillDetector::default();
        let mut converter = DesktopPixels::default();
        let mut tick = tokio::time::interval(Duration::from_millis(17));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut base_mae = None;
        let mut first = None;
        let mut moving_at = None;
        let mut new_page_seen: Option<Instant> = None;
        let mut new_page_exact = false;
        let mut initial_bytes = 0;
        let started = Instant::now();
        timeout(Duration::from_secs(30), async {
            loop {
                tokio::select! {
                    _ = tick.tick() => {
                        let marker = detector.observe(publisher, &bgra, (size.width*4) as usize, size, || host.feed.settings.still_bytes_per_second(), Instant::now());
                        if !detector.needs_video(publisher, marker, Instant::now()) { continue; }
                        let mut frame = converter.frame(&bgra, size.width * 4, size, false).unwrap();
                        frame.frame_metadata = marker.map(|id| libwebrtc::video_frame::FrameMetadata {
                            frame_id: Some(id), user_timestamp: None, user_data: None,
                        });
                        host.feed.sink.submit(frame);
                    }
                    result = view.next_frame() => {
                        let frame = result?.ok_or(MediaError::VideoTimeout)?;
                        if frame.width != size.width || frame.height != size.height { continue; }
                        if let Some(changed) = moving_at {
                            let new_page = frame.rgba[..3].iter().all(|v| *v > 195);
                            if new_page && !new_page_exact && frame.color_conversion() == crate::pixels::EXACT_COLOR {
                                let elapsed = Instant::now().duration_since(changed);
                                assert!(frame.rgba.chunks_exact(4).zip(bgra.chunks_exact(4)).all(|(a,b)| a == [b[2], b[1], b[0], 255]));
                                println!("changed {}p text chart pixel-exact after {} ms ({} compressed bytes)", size.height, elapsed.as_millis(), publisher.stats().1 - initial_bytes);
                                new_page_exact = true;
                            }
                            if let Some(seen) = new_page_seen {
                                assert!(new_page, "a late H.264 frame repainted the previous page");
                                if new_page_exact && seen.elapsed() >= Duration::from_millis(500) { return Ok::<(), MediaError>(()); }
                            } else if new_page {
                                println!("first changed {}p page after {} ms ({})", size.height, Instant::now().duration_since(changed).as_millis(), frame.color_conversion());
                                new_page_seen = Some(Instant::now());
                            }
                        } else if frame.color_conversion() == crate::pixels::EXACT_COLOR {
                            assert!(frame.rgba.chunks_exact(4).zip(bgra.chunks_exact(4)).all(|(a,b)| a == [b[2], b[1], b[0], 255]));
                            println!("{}p RGB MAE: video {:?}, static 0; first video {:?} ms, exact {} ms", size.height, base_mae, first, started.elapsed().as_millis());
                            assert!(base_mae.is_some());
                            initial_bytes = publisher.stats().1;
                            // Retain single-pixel strokes and colored edges on a light background.
                            for pixel in bgra.chunks_exact_mut(4) {
                                for channel in &mut pixel[..3] {
                                    *channel = 255 - *channel;
                                }
                            }
                            moving_at = Some(Instant::now());
                        } else {
                            first.get_or_insert_with(|| started.elapsed().as_millis());
                            let sum: u64 = frame.rgba.chunks_exact(4).zip(bgra.chunks_exact(4)).map(|(a,b)| {
                                u64::from(a[0].abs_diff(b[2])) + u64::from(a[1].abs_diff(b[1])) + u64::from(a[2].abs_diff(b[0]))
                            }).sum();
                            base_mae = Some(sum as f64 / f64::from(3 * size.width * size.height));
                        }
                    }
                }
            }
        }).await.map_err(|_| MediaError::VideoTimeout)?
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE interfaces and platform media codecs"]
    async fn h264_desktop_sdr_roundtrip() -> Result<(), MediaError> {
        use crate::desktop_capture::DesktopPixels;
        let media = HostMedia::new(MediaConfig {
            capture: CaptureTarget::Pattern,
            codec: Codec::H264,
            fps: 2,
            audio_probe: false,
            #[cfg(target_os = "windows")]
            prefer_mf_h264: false,
        })?;
        let offer = ControllerOffer::new().await?;
        let (host, answer) = media.answer(offer.sdp()).await?;
        let mut view = offer.apply_answer(&answer).await?;
        host.feed.capture.lock().unwrap().stop();
        let source = match &host.feed.sink {
            FrameSink::Raw(source) => source,
            #[cfg(target_os = "windows")]
            FrameSink::Hardware(_) => panic!("expected raw desktop input"),
        };
        let (w, h) = (PROBE_WIDTH, PROBE_HEIGHT);
        let mut bgra = vec![0; (w * h * 4) as usize];
        for (i, pixel) in bgra.chunks_exact_mut(4).enumerate() {
            let [r, g, b] = SDR_CHIPS[(i % w as usize) * SDR_CHIPS.len() / w as usize];
            pixel.copy_from_slice(&[b, g, r, 255]);
        }
        let chart = DesktopPixels::default()
            .frame(
                &bgra,
                w * 4,
                FrameSize {
                    width: w,
                    height: h,
                },
                false,
            )
            .ok_or(MediaError::InvalidFrame)?;
        verify_sdr_chart(&mut view, "local encoder", || {
            source.capture_frame(&chart);
        })
        .await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE interfaces and platform media codecs"]
    async fn h264_desktop_sdr_from_windows() -> Result<(), MediaError> {
        use libwebrtc::video_frame::{EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame};
        // An untouched 1080p IDR from Windows x64's bundled libyuv and OpenH264
        // SCREEN_CONTENT_REAL_TIME. Each source swatch is a 120-pixel-wide strip.
        const WINDOWS_IDR: &[u8] = include_bytes!("../fixtures/windows-openh264-sdr-1080p.h264");
        let factory = PeerConnectionFactory::default();
        let offer = ControllerOffer::new().await?;
        let sdp = restrict_video_offer(offer.sdp(), Codec::H264)?;
        let peer = Peer::new(&factory, IceOptions::Lan)?;
        peer.connection
            .set_remote_description(checked_description(&sdp, SdpType::Offer, false, false)?)
            .await?;
        let resolution = VideoResolution {
            width: 1920,
            height: 1080,
        };
        let source = NativeVideoSource::new_encoded(resolution.clone());
        let track = factory.create_video_track("desktop", source.clone());
        let sender = peer
            .connection
            .add_track(MediaStreamTrack::Video(track), &["desktop"])?;
        sender.set_video_encoder_backend(VideoEncoderBackend::PreEncoded);
        let answer = peer
            .connection
            .create_answer(AnswerOptions::default())
            .await?;
        let answer = gather(&peer, answer, false).await?;
        let mut view = offer.apply_answer(&answer).await?;
        verify_sdr_chart(&mut view, "Windows OpenH264", || {
            source.capture_encoded_frame(&EncodedVideoFrame {
                codec: EncodedVideoCodec::H264,
                payload: WINDOWS_IDR,
                timestamp_us: 0,
                frame_type: EncodedFrameType::Key,
                resolution: resolution.clone(),
                frame_metadata: None,
            });
        })
        .await
    }

    async fn verify_sdr_chart(
        view: &mut View,
        sender: &str,
        mut submit: impl FnMut(),
    ) -> Result<(), MediaError> {
        assert!(
            view.desktop_sdr,
            "expected the negotiated NexDesk desktop track"
        );
        let mut tick = tokio::time::interval(Duration::from_millis(80));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut charts = 0;
        let (sample, conversion, width, height) = timeout(Duration::from_secs(20), async {
            loop {
                tokio::select! {
                    _ = tick.tick() => submit(),
                    frame = view.next_frame() => {
                        let frame = frame?.ok_or(MediaError::VideoTimeout)?;
                        let mut sample = [[0u8; 3]; SDR_CHIPS.len()];
                        for (n, chip) in sample.iter_mut().enumerate() {
                            let x = (2 * n + 1) * frame.width as usize / (2 * SDR_CHIPS.len());
                            let i = 4 * (frame.height as usize / 2 * frame.width as usize + x);
                            chip.copy_from_slice(&frame.rgba[i..i + 3]);
                        }
                        // The regular startup pattern is colored and lacks a white band.
                        if sample[9][1].saturating_sub(sample[0][1]) > 150 {
                            charts += 1;
                            if charts == 3 {
                                break Ok::<_, MediaError>((sample, frame.color_conversion(), frame.width, frame.height));
                            }
                        }
                    }
                }
            }
        }).await.map_err(|_| MediaError::VideoTimeout)??;
        let stats = view.stats().await?;
        println!(
            "H.264 SDR decoded from {sender} at {width}x{height} by {:?} ({conversion}), RGB {sample:?}",
            stats.codec_implementation
        );
        for (n, (got, expected)) in sample.iter().zip(SDR_CHIPS).enumerate() {
            let tolerance = if n < 10 { 4 } else { 9 };
            assert!(
                got.iter()
                    .zip(expected)
                    .all(|(&a, b)| a.abs_diff(b) <= tolerance),
                "chip {n}: decoded {got:?}, source {expected:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn refreshes_static_text_on_a_picture_change_and_preserves_a_pending_resume() {
        let clear = Quality::new(Preset::Clear, 30);
        let smooth = Quality::new(Preset::Smooth, 30);
        let rate = Some(16_000_000);
        let mut state = AppliedQuality::updated(None, clear, rate);
        assert_eq!(state.refresh, PictureRefresh::AfterCapture);
        state.refresh = PictureRefresh::Idle;
        assert_eq!(
            AppliedQuality::updated(Some(&state), clear, rate).refresh,
            PictureRefresh::Idle
        );
        assert_eq!(
            AppliedQuality::updated(Some(&state), smooth, rate).refresh,
            PictureRefresh::AfterCapture
        );
        assert_eq!(
            AppliedQuality::updated(Some(&state), clear, Some(24_000_000)).refresh,
            PictureRefresh::AfterCapture
        );
        state.refresh = PictureRefresh::Resume;
        assert_eq!(
            AppliedQuality::updated(Some(&state), smooth, rate).refresh,
            PictureRefresh::Resume
        );
    }

    #[test]
    fn relay_only_signals_only_turn_candidates() {
        let host = "candidate:1 1 udp 2122260223 192.168.1.10 50102 typ host";
        let relay = "candidate:2 1 udp 41754367 192.0.2.1 49160 typ relay";
        assert!(valid_candidate(host, true, false));
        assert!(!valid_candidate(host, true, true));
        assert!(valid_candidate(relay, true, true));
        assert!(!valid_candidate(relay, false, false));
    }

    #[test]
    fn strict_codec_keeps_dtls_and_other_tracks() -> Result<(), MediaError> {
        let offer = concat!(
            "v=0\r\n",
            "m=video 9 UDP/TLS/RTP/SAVPF 96 97 102\r\n",
            "a=fingerprint:sha-256 test-marker\r\n",
            "a=rtpmap:96 VP8/90000\r\n",
            "a=rtpmap:97 rtx/90000\r\n",
            "a=fmtp:97 apt=96\r\n",
            "a=rtpmap:102 H264/90000\r\n",
            "a=fmtp:102 packetization-mode=1\r\n",
            "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n",
            "a=rtpmap:111 opus/48000/2\r\n",
        );
        let restricted = restrict_video_offer(offer, Codec::H264)?;
        assert!(restricted.contains("m=video 9 UDP/TLS/RTP/SAVPF 102\r\n"));
        assert!(restricted.contains("a=fingerprint:sha-256 test-marker\r\n"));
        assert!(restricted.contains("a=fmtp:102 packetization-mode=1\r\n"));
        assert!(restricted.contains("a=rtpmap:111 opus/48000/2\r\n"));
        assert!(!restricted.contains("VP8"));
        assert!(!restricted.contains("apt=96"));
        Ok(())
    }

    #[test]
    fn hevc_main_accepts_only_main_payloads() -> Result<(), MediaError> {
        let offer = concat!(
            "m=video 9 UDP/TLS/RTP/SAVPF 97 98 99 100\r\n",
            "a=rtpmap:97 H265/90000\r\na=fmtp:97 profile-id=4\r\n",
            "a=rtpmap:98 H265/90000\r\na=fmtp:98 profile-id=1;tier-flag=0\r\n",
            "a=rtpmap:99 rtx/90000\r\na=fmtp:99 apt=98\r\n",
            "a=rtpmap:100 H264/90000\r\n",
        );
        let selected = restrict_video_offer(offer, Codec::Hevc)?;
        assert!(selected.starts_with("m=video 9 UDP/TLS/RTP/SAVPF 98 99\r\n"));
        assert!(!selected.contains("profile-id=4"));
        let only_extensions = offer.replace("profile-id=1;", "profile-id=4;");
        assert!(matches!(
            restrict_video_offer(&only_extensions, Codec::Hevc),
            Err(MediaError::CodecUnavailable)
        ));
        assert!(restrict_video_offer(&only_extensions, Codec::H264)?.contains("H264/90000"));
        assert!(hevc_main(None));
        assert!(!hevc_main(Some("profile-id=1;profile-id=4")));
        Ok(())
    }

    #[test]
    fn retransmissions_follow_the_selected_payload_in_offer_order() -> Result<(), MediaError> {
        let offer = concat!(
            "m=video 9 UDP/TLS/RTP/SAVPF 97 115 116 114 111\r\n",
            "a=fmtp:115 rtx-time=300;apt=114\r\na=rtpmap:115 rtx/90000\r\n",
            "a=rtpmap:116 rtx/90000\r\na=fmtp:116 apt=115\r\n",
            "a=rtpmap:97 VP8/90000\r\na=rtpmap:114 H264/90000\r\n",
            "a=rtpmap:111 rtx/90000\r\na=fmtp:111 apt=97\r\n",
            "a=rtcp-fb:114 nack pli\r\na=rtcp-fb:* transport-cc\r\n"
        );
        let answer = restrict_video_offer(offer, Codec::H264)?;
        assert!(answer.starts_with("m=video 9 UDP/TLS/RTP/SAVPF 115 114\r\n"));
        assert!(answer.contains("a=fmtp:115 rtx-time=300;apt=114"));
        assert!(answer.contains("a=rtcp-fb:114 nack pli"));
        assert!(answer.contains("a=rtcp-fb:* transport-cc"));
        assert!(!answer.contains("apt=115") && !answer.contains("apt=97"));
        Ok(())
    }
}
