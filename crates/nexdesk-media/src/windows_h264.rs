//! Low-delay Media Foundation encoding. The encoder is thread-affine; only leased D3D11 textures
//! can cross from the capture worker without copying pixels through memory.
#[cfg(any(feature = "webrtc", test))]
use crate::capture::valid_size;
use crate::{
    Codec, FrameSize, MediaError, Quality, VideoColorSpace,
    capture::{CaptureSettings, GpuCaptureFallback},
    desktop_capture::FrameMetadata,
    h264::Profile,
};
#[cfg(feature = "webrtc")]
use libwebrtc::{
    rtp_sender::{RtpSender, VideoEncoderBackend},
    video_frame::{
        BoxVideoFrame, EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, VideoBuffer,
        VideoFrame,
    },
    video_source::{VideoResolution, native::NativeVideoSource},
};
use nexdesk_transport::{Endpoint, VideoCodec, VideoFlags, VideoFrame as TransportFrame};
#[cfg(feature = "webrtc")]
use std::sync::Mutex;
use std::{
    collections::VecDeque,
    ffi::c_void,
    ptr::NonNull,
    slice,
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const MF_ENCODE_PEAK_EXCEEDED: i32 = -3;

#[derive(Clone)]
pub(crate) struct HardwareSink {
    frames: SyncSender<Option<InputFrame>>,
    #[cfg(feature = "webrtc")]
    pub(crate) source: Option<NativeVideoSource>,
    stats: HardwareStats,
    prefer_full_range: bool,
    native: Option<Arc<NativeEncoderOutput>>,
    #[cfg(feature = "webrtc")]
    codec: HardwareCodec,
    #[cfg(feature = "webrtc")]
    senders: Arc<Mutex<Vec<Weak<RtpSender>>>>,
}

#[derive(Clone, Copy)]
pub(crate) enum HardwareCodec {
    H264(Profile),
    Hevc,
    Av1,
}

impl Default for HardwareCodec {
    fn default() -> Self {
        Self::H264(Profile::Baseline)
    }
}

impl HardwareCodec {
    fn native(codec: Codec) -> Self {
        match codec {
            Codec::Hevc => Self::Hevc,
            Codec::Av1 => Self::Av1,
            _ => Self::H264(Profile::High),
        }
    }

    fn transport(self) -> VideoCodec {
        match self {
            Self::H264(_) => VideoCodec::H264,
            Self::Hevc => VideoCodec::Hevc,
            Self::Av1 => VideoCodec::Av1,
        }
    }

    #[cfg(feature = "webrtc")]
    fn encoded(self) -> EncodedVideoCodec {
        match self {
            Self::H264(_) => EncodedVideoCodec::H264,
            Self::Hevc => EncodedVideoCodec::H265,
            Self::Av1 => EncodedVideoCodec::AV1,
        }
    }
}

pub(crate) fn native_encoder_codecs() -> &'static [Codec] {
    static CODECS: OnceLock<Vec<Codec>> = OnceLock::new();
    CODECS.get_or_init(|| {
        [
            (VideoCodec::Hevc, Codec::Hevc),
            (VideoCodec::Av1, Codec::Av1),
        ]
        .into_iter()
        .filter_map(|(format, codec)| {
            // SAFETY: This bounded probe creates and releases the MFT on
            // the current blocking thread. It owns all device references.
            (unsafe { nexdesk_mf_encoder_probe(format as u32) } != 0).then_some(codec)
        })
        .collect()
    })
}

pub(crate) fn supports_444() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    // SAFETY: The native probe owns and destroys its driver objects.
    *SUPPORTED.get_or_init(|| unsafe { nexdesk_nvenc_444_probe() != 0 })
}

#[derive(Clone, Default)]
pub(crate) struct HardwareStats {
    encoded: Arc<AtomicU64>,
    profile: Arc<AtomicU32>,
    fallback: Arc<AtomicBool>,
    zero_copy: Arc<AtomicBool>,
    software: Arc<AtomicBool>,
    gpu_fallback: Arc<AtomicU8>,
    studio_only: Arc<AtomicBool>,
}
impl HardwareStats {
    pub(crate) fn read(&self) -> (u64, bool) {
        (
            self.encoded.load(Ordering::Relaxed),
            self.fallback.load(Ordering::Acquire),
        )
    }

    pub(crate) fn software(&self) -> bool {
        self.software.load(Ordering::Acquire)
    }

    pub(crate) fn zero_copy(&self) -> bool {
        self.zero_copy.load(Ordering::Acquire) && self.gpu_fallback().is_none()
    }

    pub(crate) fn gpu_fallback(&self) -> Option<GpuCaptureFallback> {
        match self.gpu_fallback.load(Ordering::Acquire) {
            1 => Some(GpuCaptureFallback::CaptureUnavailable),
            2 => Some(GpuCaptureFallback::EncoderRejected),
            _ => None,
        }
    }

    pub(crate) fn profile_idc(&self) -> Option<u32> {
        let profile = self.profile.load(Ordering::Acquire);
        (!self.fallback.load(Ordering::Acquire) && profile != 0).then_some(profile)
    }

    fn disable_surfaces(&self, reason: GpuCaptureFallback) {
        let _ = self.gpu_fallback.compare_exchange(
            0,
            reason as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

pub(crate) struct GpuFrame {
    handle: NonNull<c_void>,
    color_space: VideoColorSpace,
    chroma_444: bool,
}

// SAFETY: A GPU frame is a ref-counted read-only lease of a slot on a
// multithread-protected D3D11 device. The last lease gates further writes.
unsafe impl Send for GpuFrame {}

impl GpuFrame {
    /// SAFETY: `handle` must own a live lease returned by capture.
    pub(crate) unsafe fn from_raw(handle: NonNull<c_void>) -> Self {
        // SAFETY: The live lease owns the slot and its immutable color space.
        let color_space = match unsafe { nexdesk_gpu_frame_color(handle.as_ptr()) } {
            1 => VideoColorSpace::Bt709Full,
            _ => VideoColorSpace::Bt601Studio,
        };
        Self {
            handle,
            color_space,
            // SAFETY: The native lease owns this immutable texture.
            chroma_444: unsafe { nexdesk_gpu_frame_is_444(handle.as_ptr()) != 0 },
        }
    }

    fn device(&self) -> Option<NonNull<c_void>> {
        // SAFETY: This lease's texture keeps the returned device alive.
        NonNull::new(unsafe { nexdesk_gpu_frame_device(self.handle.as_ptr()) })
    }
}

impl Drop for GpuFrame {
    fn drop(&mut self) {
        // SAFETY: Exactly one owner releases this native lease.
        unsafe { nexdesk_gpu_frame_release(self.handle.as_ptr()) };
    }
}

enum InputFrame {
    #[cfg(feature = "webrtc")]
    Cpu(BoxVideoFrame),
    #[cfg(not(feature = "webrtc"))]
    Cpu(crate::desktop_capture::CpuFrame),
    Gpu(GpuFrame, FrameSize, Option<FrameMetadata>),
}

pub(crate) struct NativeEncoderOutput {
    endpoint: Weak<Endpoint>,
    frame_id: AtomicU32,
    keyframe: AtomicBool,
    published_size: AtomicU64,
    published_frames: AtomicU32,
    negotiated: Codec,
    force_h264: AtomicBool,
    software: bool,
    bt709_full: bool,
    chroma_444: bool,
    relayed: bool,
    force_420: AtomicBool,
}

impl NativeEncoderOutput {
    pub(crate) fn new(
        endpoint: &Arc<Endpoint>,
        negotiated: Codec,
        software: bool,
        bt709_full: bool,
        chroma_444: bool,
        relayed: bool,
    ) -> Self {
        Self {
            endpoint: Arc::downgrade(endpoint),
            frame_id: AtomicU32::new(0),
            keyframe: AtomicBool::new(true),
            published_size: AtomicU64::new(0),
            published_frames: AtomicU32::new(0),
            negotiated,
            force_h264: AtomicBool::new(false),
            software,
            bt709_full,
            chroma_444,
            relayed,
            force_420: AtomicBool::new(false),
        }
    }

    pub(crate) fn published_frame(&self) -> Option<(FrameSize, Codec, u32, bool)> {
        let size = self.published_size.load(Ordering::Acquire);
        let codec = Codec::from_value((size >> 32) as u8)?;
        Some((
            FrameSize {
                width: (size >> 16) as u16 as u32,
                height: size as u16 as u32,
            },
            codec,
            self.published_frames.load(Ordering::Relaxed),
            size & (1 << 40) != 0,
        ))
    }

    pub(crate) fn request_h264(&self) -> bool {
        (self.negotiated != Codec::H264 || self.allows_444())
            && !self.force_h264.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn allows_444(&self) -> bool {
        self.chroma_444
            && !self.force_420.load(Ordering::Acquire)
            && !self.force_h264.load(Ordering::Acquire)
    }

    fn use_444(&self, settings: &CaptureSettings) -> bool {
        settings.chroma_444.load(Ordering::Relaxed) && self.allows_444()
    }

    fn fall_back_444(&self, settings: &CaptureSettings) {
        self.force_420.store(true, Ordering::Release);
        self.request_keyframe();
        settings.revision.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn request_keyframe(&self) {
        self.keyframe.store(true, Ordering::Release);
    }

    fn publish(
        &self,
        unit: AccessUnit<'_>,
        size: FrameSize,
        metadata: Option<FrameMetadata>,
        codec: HardwareCodec,
    ) -> bool {
        let Some(endpoint) = self.endpoint.upgrade() else {
            return false;
        };
        if unit.payload.len() > nexdesk_transport::MAX_FRAME_BYTES - 20 {
            self.request_keyframe();
            return false;
        }
        let visible = crate::desktop_capture::visible_size(
            size,
            metadata.as_ref().and_then(|m| m.user_data.as_deref()),
        );
        let mut data = Vec::with_capacity(20 + unit.payload.len());
        for dimension in [size.width, size.height, visible.width, visible.height] {
            data.extend_from_slice(&(dimension as u16).to_be_bytes());
        }
        data.extend_from_slice(&unit.timestamp_us.to_be_bytes());
        data.extend_from_slice(
            &metadata
                .and_then(|frame| frame.frame_id)
                .unwrap_or(0)
                .to_be_bytes(),
        );
        data.extend_from_slice(unit.payload);
        if endpoint
            .try_send_video(TransportFrame {
                frame_id: self.frame_id.fetch_add(1, Ordering::Relaxed),
                codec: codec.transport(),
                flags: VideoFlags {
                    key_frame: unit.is_key,
                    has_metadata: true,
                    bt709_full: unit.color_space == VideoColorSpace::Bt709Full,
                    chroma_444: unit.chroma_444,
                },
                data,
            })
            .is_ok()
        {
            let codec = match codec {
                HardwareCodec::H264(_) => Codec::H264,
                HardwareCodec::Hevc => Codec::Hevc,
                HardwareCodec::Av1 => Codec::Av1,
            };
            self.published_frames.fetch_add(1, Ordering::Relaxed);
            self.published_size.store(
                ((codec as u64) << 32)
                    | (u64::from(unit.chroma_444) << 40)
                    | (u64::from(visible.width) << 16)
                    | u64::from(visible.height),
                Ordering::Release,
            );
            true
        } else {
            self.request_keyframe();
            false
        }
    }
}

impl HardwareSink {
    #[cfg(feature = "webrtc")]
    pub(crate) fn start(
        source: NativeVideoSource,
        settings: Arc<CaptureSettings>,
        codec: HardwareCodec,
    ) -> Result<Self, MediaError> {
        Self::start_worker(Some(source), settings, codec, None)
    }

    pub(crate) fn start_native(
        settings: Arc<CaptureSettings>,
        output: Arc<NativeEncoderOutput>,
    ) -> Result<Self, MediaError> {
        let codec = HardwareCodec::native(output.negotiated);
        Self::start_worker(
            #[cfg(feature = "webrtc")]
            None,
            settings,
            codec,
            Some(output),
        )
    }

    fn start_worker(
        #[cfg(feature = "webrtc")] source: Option<NativeVideoSource>,
        settings: Arc<CaptureSettings>,
        codec: HardwareCodec,
        native: Option<Arc<NativeEncoderOutput>>,
    ) -> Result<Self, MediaError> {
        let (frames, incoming) = mpsc::sync_channel(1);
        let sink = Self {
            frames,
            #[cfg(feature = "webrtc")]
            source: source.clone(),
            stats: HardwareStats::default(),
            prefer_full_range: native.as_ref().is_some_and(|output| output.bt709_full),
            native: native.clone(),
            #[cfg(feature = "webrtc")]
            codec,
            #[cfg(feature = "webrtc")]
            senders: Arc::default(),
        };
        if native.as_ref().is_some_and(|output| output.software) {
            sink.stats
                .disable_surfaces(GpuCaptureFallback::EncoderRejected);
        }
        let stats = sink.stats.clone();
        #[cfg(feature = "webrtc")]
        let senders = sink.senders.clone();
        thread::Builder::new()
            .name("nexdesk-mf-encode".into())
            .spawn(move || {
                let mut worker = Worker {
                    codec,
                    software: native.as_ref().is_some_and(|output| output.software),
                    ..Worker::default()
                };
                while let Ok(Some(frame)) = incoming.recv() {
                    if stats.fallback.load(Ordering::Acquire) {
                        break;
                    }
                    let is_gpu = matches!(frame, InputFrame::Gpu(..));
                    let chroma_444 =
                        matches!(&frame, InputFrame::Gpu(surface, ..) if surface.chroma_444);
                    let full_range = matches!(&frame, InputFrame::Gpu(surface, ..)
                        if surface.color_space == VideoColorSpace::Bt709Full);
                    if is_gpu && stats.gpu_fallback().is_some()
                        || !chroma_444 && full_range && stats.studio_only.load(Ordering::Acquire)
                        || chroma_444
                            && native
                                .as_ref()
                                .is_none_or(|output| !output.use_444(&settings))
                    {
                        continue;
                    }
                    if worker
                        .encode(
                            #[cfg(feature = "webrtc")]
                            source.as_ref(),
                            native.as_deref(),
                            &frame,
                            &settings,
                            &stats,
                        )
                        .is_err()
                    {
                        if chroma_444 && let Some(output) = &native {
                            worker.encoder = None;
                            worker.format = None;
                            output.fall_back_444(&settings);
                            continue;
                        }
                        if full_range {
                            worker.encoder = None;
                            worker.format = None;
                            stats.studio_only.store(true, Ordering::Release);
                            settings.revision.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        if native.as_ref().is_some_and(|output| output.request_h264()) {
                            continue;
                        }
                        if is_gpu {
                            worker = Worker {
                                codec: worker.codec,
                                last_timestamp: worker.last_timestamp,
                                gcc: worker.gcc,
                                force_cbr: worker.force_cbr,
                                ..Worker::default()
                            };
                            stats.disable_surfaces(GpuCaptureFallback::EncoderRejected);
                            stats.profile.store(0, Ordering::Release);
                            continue; // Resume through the existing CPU NV12 hardware path.
                        }
                        if native.is_some() && !worker.software {
                            worker.encoder = None;
                            worker.format = None;
                            worker.software = true;
                            continue;
                        }
                        // Swap all live senders before sending raw frames to the same source.
                        // Registration is serialized with fallback for concurrent preview attachments.
                        drop(worker.encoder.take());
                        #[cfg(feature = "webrtc")]
                        switch_to_software(&senders, &stats);
                        #[cfg(not(feature = "webrtc"))]
                        stats.fallback.store(true, Ordering::Release);
                        #[cfg(feature = "webrtc")]
                        if let Some(source) = &source
                            && let InputFrame::Cpu(frame) = frame
                            && nv12_length(FrameSize {
                                width: frame.buffer.width(),
                                height: frame.buffer.height(),
                            })
                            .is_some()
                        {
                            source.capture_frame(&frame);
                        }
                        break;
                    }
                }
            })
            .map_err(MediaError::CaptureWorker)?;
        Ok(sink)
    }
    #[cfg(feature = "webrtc")]
    pub(crate) fn attach(&self, sender: &Arc<RtpSender>) {
        if let Ok(mut list) = self.senders.lock() {
            list.retain(|s| s.strong_count() != 0);
            let backend = if self.stats.fallback.load(Ordering::Acquire) {
                VideoEncoderBackend::Software
            } else {
                list.push(Arc::downgrade(sender));
                VideoEncoderBackend::PreEncoded
            };
            sender.set_video_encoder_backend(backend);
        }
    }
    pub(crate) fn stats(&self) -> HardwareStats {
        self.stats.clone()
    }

    pub(crate) fn accepts_surfaces(&self) -> bool {
        !self.stats.fallback.load(Ordering::Acquire) && self.stats.gpu_fallback().is_none()
    }

    pub(crate) fn capture_color(&self) -> VideoColorSpace {
        if self.prefer_full_range && !self.stats.studio_only.load(Ordering::Acquire) {
            VideoColorSpace::Bt709Full
        } else {
            VideoColorSpace::Bt601Studio
        }
    }

    pub(crate) fn use_444(&self, settings: &CaptureSettings) -> bool {
        self.native
            .as_ref()
            .is_some_and(|output| output.use_444(settings))
    }

    pub(crate) fn fall_back_444(&self, settings: &CaptureSettings) {
        if let Some(output) = &self.native {
            output.fall_back_444(settings);
        }
    }

    pub(crate) fn disable_surfaces(&self) {
        self.stats
            .disable_surfaces(GpuCaptureFallback::CaptureUnavailable);
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn use_software(&self) {
        switch_to_software(&self.senders, &self.stats);
        // Wake an encoder whose input went idle as the native capturer closed.
        let _ = self.frames.try_send(None);
    }

    pub(crate) fn submit_surface(
        &self,
        frame: GpuFrame,
        size: FrameSize,
        metadata: Option<FrameMetadata>,
    ) -> bool {
        self.accepts_surfaces()
            && self
                .frames
                .try_send(Some(InputFrame::Gpu(frame, size, metadata)))
                .is_ok()
    }
    #[cfg(feature = "webrtc")]
    pub(crate) fn profile_name(&self) -> Option<&'static str> {
        match self.stats.profile_idc() {
            Some(n) if n == Profile::High as u32 => Some("High"),
            Some(n) if n == Profile::Main as u32 => Some("Main"),
            Some(n) if n == Profile::Baseline as u32 => Some("Baseline"),
            _ => None,
        }
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn format_name(&self) -> String {
        match self.codec {
            HardwareCodec::H264(_) => self
                .profile_name()
                .map_or_else(|| "H.264".into(), |profile| format!("H.264 {profile}")),
            HardwareCodec::Av1 => "AV1".into(),
            HardwareCodec::Hevc => "HEVC Main 4:2:0".into(),
        }
    }
    #[cfg(feature = "webrtc")]
    pub(crate) fn submit<T: VideoBuffer + AsRef<dyn VideoBuffer> + 'static>(
        &self,
        frame: VideoFrame<T>,
    ) -> bool {
        if self.stats.fallback.load(Ordering::Acquire) {
            return self
                .source
                .as_ref()
                .is_some_and(|source| source.capture_frame(&frame));
        }
        let frame = VideoFrame {
            rotation: frame.rotation,
            timestamp_us: frame.timestamp_us,
            frame_metadata: frame.frame_metadata,
            buffer: Box::new(frame.buffer) as Box<dyn VideoBuffer>,
        };
        self.frames.try_send(Some(InputFrame::Cpu(frame))).is_ok()
    }

    #[cfg(not(feature = "webrtc"))]
    pub(crate) fn submit(&self, frame: crate::desktop_capture::CpuFrame) -> bool {
        !self.stats.fallback.load(Ordering::Acquire)
            && self.frames.try_send(Some(InputFrame::Cpu(frame))).is_ok()
    }
}

#[cfg(feature = "webrtc")]
fn switch_to_software(senders: &Mutex<Vec<Weak<RtpSender>>>, stats: &HardwareStats) {
    let active = senders.lock().unwrap_or_else(|error| error.into_inner());
    if !stats.fallback.load(Ordering::Acquire) {
        for sender in active.iter().filter_map(Weak::upgrade) {
            sender.set_video_encoder_backend(VideoEncoderBackend::Software);
        }
        stats.fallback.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct Worker {
    encoder: Option<Encoder>,
    format: Option<EncoderFormat>,
    bitrate: u32,
    gcc: Option<u32>,
    metadata: VecDeque<(i64, Option<FrameMetadata>)>,
    #[cfg(feature = "webrtc")]
    scratch: Vec<u8>,
    keyframe: bool,
    codec: HardwareCodec,
    last_timestamp: i64,
    native_keyframes: u64,
    last_rate_change: Option<Instant>,
    last_attempt: Option<Instant>,
    waiting_for_output: Option<Instant>,
    software: bool,
    force_cbr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EncoderFormat {
    size: FrameSize,
    fps: u16,
    device: Option<NonNull<c_void>>,
    color_space: VideoColorSpace,
    chroma_444: bool,
    max_qp: u8,
}

impl Worker {
    fn encode(
        &mut self,
        #[cfg(feature = "webrtc")] source: Option<&NativeVideoSource>,
        native: Option<&NativeEncoderOutput>,
        frame: &InputFrame,
        settings: &CaptureSettings,
        stats: &HardwareStats,
    ) -> Result<(), ()> {
        let (size, device, color_space, metadata) = match frame {
            #[cfg(feature = "webrtc")]
            InputFrame::Cpu(frame) => (
                FrameSize {
                    width: frame.buffer.width(),
                    height: frame.buffer.height(),
                },
                None,
                VideoColorSpace::Bt601Studio,
                &frame.frame_metadata,
            ),
            #[cfg(not(feature = "webrtc"))]
            InputFrame::Cpu(frame) => (
                frame.size,
                None,
                VideoColorSpace::Bt601Studio,
                &frame.frame_metadata,
            ),
            InputFrame::Gpu(surface, size, metadata) => (
                *size,
                Some(surface.device().ok_or(())?),
                surface.color_space,
                metadata,
            ),
        };
        let fps = settings
            .fps
            .load(Ordering::Relaxed)
            .clamp(1, Quality::MAX_FPS);
        let mut queued_video_frames = 0;
        if let Some(native) = native {
            let endpoint = native.endpoint.upgrade().ok_or(())?;
            let transport = endpoint.stats();
            queued_video_frames = endpoint.queued_video_frames();
            self.gcc = Some(transport.encoder_bitrate_bps(u32::from(fps)));
            self.keyframe |= transport.keyframe_requests_received != self.native_keyframes;
            self.keyframe |= native.keyframe.swap(false, Ordering::AcqRel);
            self.native_keyframes = transport.keyframe_requests_received;
            if native.force_h264.load(Ordering::Acquire)
                && !matches!(self.codec, HardwareCodec::H264(_))
            {
                self.codec = HardwareCodec::H264(Profile::High);
                self.format = None;
            }
        }
        #[cfg(feature = "webrtc")]
        if let Some(rate) = source.and_then(NativeVideoSource::take_rate_control_request) {
            self.gcc = Some(rate.target_bitrate_bps.min(u32::MAX.into()) as u32);
        }
        if self.gcc == Some(0) {
            self.waiting_for_output = None;
            return Ok(());
        }
        let cap = settings.encoder_bps.load(Ordering::Relaxed);
        let bitrate = self.gcc.unwrap_or(8_000_000).min(cap).max(1);
        let increase = bitrate.saturating_sub(self.bitrate);
        let fast_increase =
            native.is_some() && u64::from(increase) * 100 > u64::from(self.bitrate) * 15;
        let rate_interval = Duration::from_millis(if fast_increase { 250 } else { 500 });
        let rate_changed = self.bitrate > cap
            || native.is_some() && self.bitrate.saturating_sub(bitrate) > self.bitrate / 7
            || (self.bitrate.abs_diff(bitrate) > self.bitrate / 10
                && self
                    .last_rate_change
                    .is_none_or(|at| at.elapsed() >= rate_interval));
        let prefer_peak_vbr = native.is_some() && !self.force_cbr;
        let relayed = native.is_some_and(|output| output.relayed);
        let format = EncoderFormat {
            size,
            fps,
            device,
            color_space,
            chroma_444: matches!(frame, InputFrame::Gpu(surface, ..) if surface.chroma_444),
            max_qp: if prefer_peak_vbr {
                settings.encoder_max_qp.load(Ordering::Relaxed)
            } else {
                0
            },
        };
        let codec = if format.chroma_444 {
            HardwareCodec::Hevc
        } else {
            self.codec
        };
        if self.format != Some(format)
            || rate_changed
                && self
                    .encoder
                    .as_mut()
                    .is_none_or(|e| !e.set_bitrate(bitrate))
        {
            self.encoder = None; // release the previous hardware session before opening the next
            self.encoder = Some(
                Encoder::start(
                    format,
                    bitrate,
                    codec,
                    self.software,
                    prefer_peak_vbr,
                    relayed,
                )
                .ok_or(())?,
            );
            self.format = Some(format);
            self.metadata.clear();
            self.waiting_for_output = None;
            self.keyframe = true;
            self.bitrate = bitrate;
            self.last_rate_change = Some(Instant::now());
        } else if rate_changed {
            self.bitrate = bitrate;
            self.last_rate_change = Some(Instant::now());
        }
        if queued_video_frames >= 2 && !self.keyframe {
            // Skip the capture before the encoder references it. Deliberately
            // waiting for the transport must not trip the encoder watchdog.
            self.waiting_for_output = None;
            return Ok(());
        }
        // A driver can keep returning NOT_ACCEPTING without producing a frame.
        // A single submission before a long pause does not make the driver stuck.
        let now = Instant::now();
        if self
            .last_attempt
            .replace(now)
            .is_some_and(|last| now.duration_since(last) > Duration::from_secs(1))
        {
            self.waiting_for_output = None;
        }
        if self
            .waiting_for_output
            .get_or_insert_with(Instant::now)
            .elapsed()
            >= Duration::from_secs(2)
        {
            return Err(());
        }
        #[cfg(feature = "webrtc")]
        if let Some(source) = source {
            self.keyframe |= source.take_keyframe_request();
        }
        let input = match frame {
            #[cfg(feature = "webrtc")]
            InputFrame::Cpu(frame) => EncoderInput::Bytes(
                packed_nv12(frame.buffer.as_ref(), size, &mut self.scratch).ok_or(())?,
            ),
            #[cfg(not(feature = "webrtc"))]
            InputFrame::Cpu(frame) => EncoderInput::Bytes(&frame.nv12),
            InputFrame::Gpu(surface, ..) => EncoderInput::Gpu(surface),
        };
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ())?
            .as_micros() as i64;
        let timestamp = time.max(self.last_timestamp + 1);
        self.last_timestamp = timestamp;
        let encoder = self.encoder.as_mut().ok_or(())?;
        for _ in 0..3 {
            let (consumed, output) = match encoder.encode(input, timestamp, self.keyframe) {
                Ok(frame) => frame,
                Err(EncodeError::PeakExceeded) => {
                    self.force_cbr = true;
                    self.format = None;
                    self.encoder = None;
                    settings.revision.fetch_add(1, Ordering::Relaxed);
                    return Ok(());
                }
                Err(EncodeError::Driver) => return Err(()),
            };
            if consumed {
                self.metadata.push_back((timestamp, metadata.clone()));
                if self.metadata.len() > 32 {
                    return Err(());
                }
            }
            if let Some(unit) = output {
                self.waiting_for_output = None;
                // MF can emit a previous frame while refusing the current input.
                let i = self
                    .metadata
                    .iter()
                    .position(|(ts, _)| *ts == unit.timestamp_us)
                    .ok_or(())?;
                let (_, metadata) = self.metadata.remove(i).ok_or(())?;
                let is_key = unit.is_key;
                let profile = unit.profile;
                let published = if let Some(native) = native {
                    if unit.chroma_444
                        && unit.payload.len() > nexdesk_transport::MAX_FRAME_BYTES - 20
                    {
                        return Err(());
                    }
                    native.publish(unit, size, metadata, codec)
                } else {
                    #[cfg(not(feature = "webrtc"))]
                    return Err(());
                    #[cfg(feature = "webrtc")]
                    source.ok_or(())?.capture_encoded_frame(&EncodedVideoFrame {
                        codec: self.codec.encoded(),
                        payload: unit.payload,
                        timestamp_us: unit.timestamp_us,
                        frame_metadata: metadata,
                        frame_type: if is_key {
                            EncodedFrameType::Key
                        } else {
                            EncodedFrameType::Delta
                        },
                        resolution: VideoResolution {
                            width: size.width,
                            height: size.height,
                        },
                    })
                };
                if published {
                    if is_key {
                        self.keyframe = false;
                    }
                    if let Some(profile) = profile {
                        stats.profile.store(profile, Ordering::Release);
                    }
                    stats.zero_copy.store(device.is_some(), Ordering::Release);
                    stats.software.store(self.software, Ordering::Release);
                    stats.encoded.fetch_add(1, Ordering::Relaxed);
                }
            }
            if consumed {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(any(feature = "webrtc", test))]
fn nv12_length(size: FrameSize) -> Option<usize> {
    (valid_size(size.width, size.height) && (size.width | size.height) & 1 == 0)
        .then(|| (size.width * size.height) as usize * 3 / 2)
}

fn sps_profile(bytes: &[u8]) -> Option<u32> {
    bytes
        .windows(5)
        .find_map(|nal| (nal[..3] == [0, 0, 1] && nal[3] & 0x1f == 7).then_some(u32::from(nal[4])))
}

// The RTP passthrough consumes size-delimited AV1 OBUs. Require a usable
// sequence header from a new MFT and reject incompatible vendor bitstreams
// before WebRTC can silently drop them. AV1 Profile 0 is the negotiated L1T1 path.
fn av1_sequence_header(mut bytes: &[u8]) -> Option<bool> {
    let mut sequence = false;
    while let Some((&header, rest)) = bytes.split_first() {
        let obu_type = (header >> 3) & 15;
        if header & 0x83 != 2 || !matches!(obu_type, 1..=8 | 15) {
            return None;
        }
        bytes = rest;
        if header & 4 != 0 {
            let (&extension, rest) = bytes.split_first()?;
            if extension != 0 {
                return None; // No temporal or spatial layers in the forwarded stream.
            }
            bytes = rest;
        }
        let mut size = 0usize;
        let mut size_known = false;
        for shift in [0, 7, 14, 21] {
            let (&byte, rest) = bytes.split_first()?;
            bytes = rest;
            size |= usize::from(byte & 127) << shift;
            if byte < 128 {
                size_known = true;
                break;
            }
        }
        if !size_known {
            return None;
        }
        let (obu, tail) = bytes.split_at_checked(size)?;
        if obu_type == 1 {
            if obu.first()? >> 5 != 0 {
                return None;
            }
            sequence = true;
        }
        bytes = tail;
    }
    Some(sequence)
}

#[cfg(feature = "webrtc")]
fn packed_nv12<'a>(
    buffer: &dyn VideoBuffer,
    size: FrameSize,
    scratch: &'a mut Vec<u8>,
) -> Option<&'a [u8]> {
    let length = nv12_length(size)?;
    scratch.resize(length, 0);
    let (width, height) = (size.width as usize, size.height as usize);
    let (luma, chroma) = scratch.split_at_mut(width * height);
    if let Some(nv12) = buffer.as_nv12() {
        let (y, uv) = nv12.data();
        let (ys, uvs) = nv12.strides();
        copy_rows(y, ys as usize, luma, width);
        copy_rows(uv, uvs as usize, chroma, width);
    } else {
        let i420 = buffer.to_i420();
        let (y, u, v) = i420.data();
        let (ys, us, vs) = i420.strides();
        copy_rows(y, ys as usize, luma, width);
        for ((row, u), v) in chroma
            .chunks_exact_mut(width)
            .zip(u.chunks(us as usize))
            .zip(v.chunks(vs as usize))
        {
            for ((out, u), v) in row.chunks_exact_mut(2).zip(u).zip(v) {
                out.copy_from_slice(&[*u, *v]);
            }
        }
    }
    Some(scratch)
}
#[cfg(feature = "webrtc")]
fn copy_rows(src: &[u8], stride: usize, dst: &mut [u8], width: usize) {
    if stride == width {
        dst.copy_from_slice(&src[..dst.len()]);
    } else {
        for (out, input) in dst.chunks_exact_mut(width).zip(src.chunks(stride)) {
            out.copy_from_slice(&input[..width]);
        }
    }
}

#[repr(C)]
struct Output {
    bytes: *const u8,
    size: usize,
    key_frame: u32,
    timestamp_us: i64,
}

#[repr(C)]
struct MfEncoderConfig {
    device: *mut c_void,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    codec: u32,
    max_profile: u32,
    software: u32,
    color_space: u32,
    prefer_peak_vbr: u32,
    max_qp: u32,
}

unsafe extern "C" {
    fn nexdesk_gpu_frame_device(frame: *const c_void) -> *mut c_void;
    fn nexdesk_gpu_frame_color(frame: *const c_void) -> u32;
    fn nexdesk_gpu_frame_is_444(frame: *const c_void) -> u32;
    fn nexdesk_gpu_frame_release(frame: *mut c_void);
    fn nexdesk_mf_h264_set_bitrate(handle: *mut c_void, bitrate: u32) -> i32;
    fn nexdesk_mf_encoder_open_for_path(
        config: *const MfEncoderConfig,
        relayed: u32,
    ) -> *mut c_void;
    fn nexdesk_mf_encoder_probe(codec: u32) -> i32;
    #[cfg(test)]
    fn nexdesk_mf_h264_profile(handle: *mut c_void) -> u32;
    fn nexdesk_mf_h264_encode(
        handle: *mut c_void,
        bytes: *const u8,
        size: usize,
        timestamp_us: i64,
        request_key_frame: u32,
        output: *mut Output,
    ) -> i32;
    fn nexdesk_mf_h264_encode_dxgi(
        handle: *mut c_void,
        frame: *const c_void,
        timestamp_us: i64,
        request_key_frame: u32,
        output: *mut Output,
    ) -> i32;
    fn nexdesk_mf_h264_close(handle: *mut c_void);
    fn nexdesk_nvenc_444_probe() -> i32;
    fn nexdesk_nvenc_444_open_for_path(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        device: *mut c_void,
        relayed: u32,
    ) -> *mut c_void;
    fn nexdesk_nvenc_444_bitrate(handle: *mut c_void, bitrate: u32) -> i32;
    fn nexdesk_nvenc_444_encode(
        handle: *mut c_void,
        frame: *const c_void,
        timestamp_us: i64,
        request_key_frame: u32,
        output: *mut Output,
    ) -> i32;
    fn nexdesk_nvenc_444_close(handle: *mut c_void);
}

struct Encoder {
    handle: NonNull<c_void>,
    codec: HardwareCodec,
    color_space: VideoColorSpace,
    chroma_444: bool,
    av1_header: bool,
    hevc_parameters: u8,
}

#[derive(Clone, Copy)]
enum EncoderInput<'a> {
    Bytes(&'a [u8]),
    Gpu(&'a GpuFrame),
}

#[derive(Debug)]
enum EncodeError {
    Driver,
    PeakExceeded,
}

struct AccessUnit<'a> {
    payload: &'a [u8],
    is_key: bool,
    timestamp_us: i64,
    profile: Option<u32>,
    color_space: VideoColorSpace,
    chroma_444: bool,
}

impl Encoder {
    #[cfg(test)]
    fn new(
        size: FrameSize,
        fps: u16,
        bitrate: u32,
        codec: HardwareCodec,
        device: Option<NonNull<c_void>>,
    ) -> Option<Self> {
        Self::start(
            EncoderFormat {
                size,
                fps,
                device,
                color_space: VideoColorSpace::Bt601Studio,
                chroma_444: false,
                max_qp: 0,
            },
            bitrate,
            codec,
            false,
            false,
            false,
        )
    }

    fn start(
        format: EncoderFormat,
        bitrate: u32,
        codec: HardwareCodec,
        software: bool,
        prefer_peak_vbr: bool,
        relayed: bool,
    ) -> Option<Self> {
        if format.chroma_444 {
            let device = format.device?;
            // SAFETY: The source frame retains the device until the encoder acquires it.
            let handle = unsafe {
                nexdesk_nvenc_444_open_for_path(
                    format.size.width,
                    format.size.height,
                    u32::from(format.fps),
                    bitrate,
                    device.as_ptr(),
                    u32::from(relayed),
                )
            };
            return Some(Self {
                handle: NonNull::new(handle)?,
                codec: HardwareCodec::Hevc,
                color_space: VideoColorSpace::Bt709Full,
                chroma_444: true,
                av1_header: false,
                hevc_parameters: 0,
            });
        }
        let codec = if software {
            HardwareCodec::H264(Profile::High)
        } else {
            codec
        };
        let config = MfEncoderConfig {
            device: format.device.map_or(std::ptr::null_mut(), NonNull::as_ptr),
            width: format.size.width,
            height: format.size.height,
            fps: u32::from(format.fps),
            bitrate,
            codec: codec.transport() as u32,
            max_profile: match codec {
                HardwareCodec::H264(profile) => profile as u32,
                _ => 0,
            },
            software: u32::from(software),
            color_space: format.color_space as u32,
            prefer_peak_vbr: u32::from(prefer_peak_vbr),
            max_qp: u32::from(format.max_qp),
        };
        // SAFETY: A non-null return transfers one thread-affine encoder. The
        // caller's live texture lease owns the device until MF retains a ref.
        let handle =
            NonNull::new(unsafe { nexdesk_mf_encoder_open_for_path(&config, u32::from(relayed)) })?;
        Some(Self {
            handle,
            codec,
            color_space: format.color_space,
            chroma_444: false,
            av1_header: false,
            hevc_parameters: 0,
        })
    }

    #[cfg(test)]
    fn profile(&self) -> u32 {
        // SAFETY: Only the owning worker accesses the live encoder.
        unsafe { nexdesk_mf_h264_profile(self.handle.as_ptr()) }
    }

    fn set_bitrate(&mut self, bitrate: u32) -> bool {
        // SAFETY: only the owning encoder thread calls this method.
        unsafe {
            if self.chroma_444 {
                nexdesk_nvenc_444_bitrate(self.handle.as_ptr(), bitrate) != 0
            } else {
                nexdesk_mf_h264_set_bitrate(self.handle.as_ptr(), bitrate) != 0
            }
        }
    }

    fn encode(
        &mut self,
        input: EncoderInput<'_>,
        timestamp_us: i64,
        key_frame: bool,
    ) -> Result<(bool, Option<AccessUnit<'_>>), EncodeError> {
        let mut output = Output {
            bytes: std::ptr::null(),
            size: 0,
            key_frame: 0,
            timestamp_us: 0,
        };
        // SAFETY: The handle lives on this worker. Input and output live through
        // the call and MF takes its own texture lease for asynchronous input.
        let status = unsafe {
            match input {
                EncoderInput::Bytes(bytes) => nexdesk_mf_h264_encode(
                    self.handle.as_ptr(),
                    bytes.as_ptr(),
                    bytes.len(),
                    timestamp_us,
                    u32::from(key_frame),
                    &mut output,
                ),
                EncoderInput::Gpu(frame) if self.chroma_444 => nexdesk_nvenc_444_encode(
                    self.handle.as_ptr(),
                    frame.handle.as_ptr(),
                    timestamp_us,
                    u32::from(key_frame),
                    &mut output,
                ),
                EncoderInput::Gpu(frame) => nexdesk_mf_h264_encode_dxgi(
                    self.handle.as_ptr(),
                    frame.handle.as_ptr(),
                    timestamp_us,
                    u32::from(key_frame),
                    &mut output,
                ),
            }
        };
        match status {
            0 => Ok((true, None)),
            2 if output.size == 0 => Ok((false, None)),
            1 | 2 if !output.bytes.is_null() && (4..=MAX_OUTPUT).contains(&output.size) => {
                // SAFETY: Native storage remains valid until the next mutable call on this encoder.
                let payload = unsafe { slice::from_raw_parts(output.bytes, output.size) };
                let (is_key, profile) = match self.codec {
                    HardwareCodec::H264(_) => {
                        if !payload.starts_with(&[0, 0, 1]) && !payload.starts_with(&[0, 0, 0, 1]) {
                            return Err(EncodeError::Driver);
                        }
                        let idr = payload
                            .windows(4)
                            .any(|nal| nal[..3] == [0, 0, 1] && nal[3] & 0x1f == 5);
                        (idr || output.key_frame != 0, sps_profile(payload))
                    }
                    HardwareCodec::Av1 => {
                        self.av1_header |=
                            av1_sequence_header(payload).ok_or(EncodeError::Driver)?;
                        if !self.av1_header {
                            return Err(EncodeError::Driver);
                        }
                        (output.key_frame != 0, None)
                    }
                    HardwareCodec::Hevc => {
                        let (parameters, key) = hevc_headers(payload).ok_or(EncodeError::Driver)?;
                        self.hevc_parameters |= parameters;
                        if self.hevc_parameters != 7 {
                            return Err(EncodeError::Driver);
                        }
                        (key, None)
                    }
                };
                Ok((
                    status == 1,
                    Some(AccessUnit {
                        payload,
                        timestamp_us: output.timestamp_us,
                        is_key,
                        profile,
                        color_space: self.color_space,
                        chroma_444: self.chroma_444,
                    }),
                ))
            }
            MF_ENCODE_PEAK_EXCEEDED => Err(EncodeError::PeakExceeded),
            _ => Err(EncodeError::Driver),
        }
    }
}

fn hevc_headers(bytes: &[u8]) -> Option<(u8, bool)> {
    if !bytes.starts_with(&[0, 0, 1]) && !bytes.starts_with(&[0, 0, 0, 1]) {
        return None;
    }
    let mut parameters = 0;
    let mut key = false;
    for header in bytes.windows(5).filter(|nal| nal[..3] == [0, 0, 1]) {
        if header[3] & 0x80 != 0 || header[4] & 7 == 0 {
            return None;
        }
        match (header[3] >> 1) & 63 {
            kind @ 32..=34 => parameters |= 1 << (kind - 32),
            16..=21 => key = true,
            _ => {}
        }
    }
    Some((parameters, key))
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: The worker exclusively owns the handle and closes it once on its creation thread.
        unsafe {
            if self.chroma_444 {
                nexdesk_nvenc_444_close(self.handle.as_ptr());
            } else {
                nexdesk_mf_h264_close(self.handle.as_ptr());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_parameter_sets_and_random_access_units_are_classified() {
        let mut access_unit = Vec::new();
        for nal in [32, 33, 34, 19] {
            access_unit.extend([0, 0, 0, 1, nal << 1, 1, 128]);
        }
        assert_eq!(hevc_headers(&access_unit), Some((7, true)));
        assert_eq!(hevc_headers(&[0, 0, 1, 2, 1, 128]), Some((0, false)));
        assert_eq!(hevc_headers(&[0, 0, 1, 2, 0, 128]), None);
        assert_eq!(hevc_headers(&[0, 0, 0, 2, 38, 1]), None);
    }

    #[cfg(feature = "webrtc")]
    #[test]
    #[ignore = "requires a Windows hardware H.264 MFT"]
    fn worker_uses_the_requested_high_refresh_rate_or_returns_a_fallback_error() {
        use libwebrtc::video_frame::{NV12Buffer, VideoRotation};

        let size = FrameSize {
            width: 1280,
            height: 720,
        };
        let source = NativeVideoSource::new_encoded(VideoResolution {
            width: size.width,
            height: size.height,
        });
        let mut buffer = NV12Buffer::new(size.width, size.height);
        let (y, uv) = buffer.data_mut();
        y.fill(80);
        uv.fill(128);
        let frame = InputFrame::Cpu(VideoFrame::new(
            VideoRotation::VideoRotation0,
            Box::new(buffer),
        ));
        let stats = HardwareStats::default();
        for fps in [144, 240] {
            let settings = CaptureSettings::new(fps);
            let mut worker = Worker::default();
            // Probe the same native format directly to allow drivers with a lower limit.
            let supported = Encoder::new(size, fps, 8_000_000, worker.codec, None).is_some();
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let result = worker.encode(Some(&source), None, &frame, &settings, &stats);
                if !supported {
                    assert!(
                        result.is_err(),
                        "unsupported {fps} FPS was silently replaced"
                    );
                    break;
                }
                result.expect("the native driver accepted this high-refresh format");
                assert_eq!(
                    worker.format,
                    Some(EncoderFormat {
                        size,
                        fps,
                        device: None,
                        color_space: VideoColorSpace::Bt601Studio,
                        chroma_444: false,
                        max_qp: 0,
                    })
                );
                if worker.waiting_for_output.is_none() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "no H.264 output at target {fps} FPS"
                );
            }
        }
    }

    #[test]
    #[ignore = "requires a Windows hardware H.264 MFT"]
    fn mf_reconfigures_bitrate_and_honors_a_midstream_idr() {
        let size = FrameSize {
            width: 1920,
            height: 1080,
        };
        let codec = HardwareCodec::H264(Profile::High);
        let Some(mut encoder) = Encoder::new(size, 30, 8_000_000, codec, None) else {
            eprintln!(
                "hardware MFT unavailable; live software fallback is covered by the peer test"
            );
            return;
        };
        let mut pixels = vec![128; nv12_length(size).unwrap()];
        let mut sequence = 0;
        let mut updated = false;
        let mut saw_sps = false;
        let forced = 12;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if sequence == forced && !updated {
                if !encoder.set_bitrate(4_000_000) {
                    drop(encoder);
                    encoder = Encoder::new(size, 30, 4_000_000, codec, None).unwrap();
                }
                updated = true;
            }
            pixels[..1920].fill(32 + (sequence % 128) as u8);
            let negotiated = encoder.profile();
            let (consumed, result) = encoder
                .encode(
                    EncoderInput::Bytes(&pixels),
                    sequence * 33_333,
                    sequence == 0 || sequence == forced,
                )
                .unwrap();
            if !saw_sps
                && let Some(profile) = result.as_ref().and_then(|unit| {
                    unit.payload
                        .windows(5)
                        .find(|bytes| bytes[..3] == [0, 0, 1] && bytes[3] & 0x1f == 7)
                        .map(|sps| u32::from(sps[4]))
                })
            {
                assert!(profile <= negotiated);
                println!("MF negotiated H.264 profile_idc {negotiated}, SPS profile_idc {profile}");
                saw_sps = true;
            }
            if let Some(unit) = result
                && unit.timestamp_us == forced * 33_333
            {
                assert!(saw_sps);
                assert!(unit.is_key);
                assert!(
                    unit.payload
                        .windows(4)
                        .any(|bytes| bytes[..3] == [0, 0, 1] && bytes[3] & 0x1f == 5)
                );
                return;
            }
            if consumed {
                sequence += 1;
            }
        }
        panic!("the requested IDR was not produced at the new rate");
    }

    #[cfg(feature = "webrtc")]
    #[test]
    fn padded_nv12_rows_keep_their_visible_chroma_and_luma() {
        use libwebrtc::video_frame::NV12Buffer;
        let mut buffer = NV12Buffer::with_strides(4, 2, 8, 8);
        let (y, uv) = buffer.data_mut();
        y.fill(7);
        y[..4].copy_from_slice(&[1, 2, 3, 4]);
        y[8..12].copy_from_slice(&[5, 6, 7, 8]);
        uv[..4].copy_from_slice(&[11, 12, 13, 14]);
        let mut scratch = Vec::new();
        assert_eq!(
            packed_nv12(
                &buffer,
                FrameSize {
                    width: 4,
                    height: 2
                },
                &mut scratch
            )
            .unwrap(),
            &[1, 2, 3, 4, 5, 6, 7, 8, 11, 12, 13, 14]
        );
    }

    #[test]
    fn dynamic_nv12_sizes_include_portrait_and_4k() {
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160), (2160, 3840)] {
            assert_eq!(
                nv12_length(FrameSize {
                    width: w,
                    height: h
                }),
                Some((w * h * 3 / 2) as usize)
            );
        }
        for (w, h) in [(0, 1080), (1921, 1080), (8192, 8192)] {
            assert_eq!(
                nv12_length(FrameSize {
                    width: w,
                    height: h
                }),
                None
            );
        }
    }

    #[test]
    fn mf_av1_requires_well_formed_main_profile_obus() {
        assert_eq!(
            av1_sequence_header(&[0x12, 0, 0x0a, 1, 0x00, 0x32, 1, 0x00]),
            Some(true)
        );
        assert_eq!(av1_sequence_header(&[0x32, 1, 0xff]), Some(false));
        for invalid in [
            &[0x0a, 4, 0x00][..], // Truncated payload.
            &[0x0a, 0x80, 0x80],  // Truncated length.
            &[0x0a, 1, 0x20],     // High (4:4:4) profile.
            &[0x08, 0x00],        // Missing payload length.
            &[0x36, 0x20, 1, 0],  // Unexpected temporal layer.
        ] {
            assert_eq!(av1_sequence_header(invalid), None);
        }
    }
}
