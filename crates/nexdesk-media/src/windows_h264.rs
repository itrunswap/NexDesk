//! Low-delay Media Foundation encoding. The encoder is thread-affine; only leased D3D11 textures
//! can cross from the capture worker without copying pixels through memory.
use crate::{
    FrameSize, MediaError, Quality,
    capture::{CaptureSettings, GpuCaptureFallback, valid_size},
    h264::Profile,
};
use libwebrtc::{
    rtp_sender::{RtpSender, VideoEncoderBackend},
    video_frame::{
        BoxVideoFrame, EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame, FrameMetadata,
        VideoBuffer, VideoFrame,
    },
    video_source::{VideoResolution, native::NativeVideoSource},
};
use std::{
    collections::VecDeque,
    ffi::c_void,
    ptr::NonNull,
    slice,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct HardwareSink {
    frames: SyncSender<Option<InputFrame>>,
    pub(crate) source: NativeVideoSource,
    stats: HardwareStats,
    codec: HardwareCodec,
    senders: Arc<Mutex<Vec<Weak<RtpSender>>>>,
}

#[derive(Clone, Copy)]
pub(crate) enum HardwareCodec {
    H264(Profile),
    Av1,
}

impl Default for HardwareCodec {
    fn default() -> Self {
        Self::H264(Profile::Baseline)
    }
}

impl HardwareCodec {
    fn encoded(self) -> EncodedVideoCodec {
        match self {
            Self::H264(_) => EncodedVideoCodec::H264,
            Self::Av1 => EncodedVideoCodec::AV1,
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct HardwareStats {
    encoded: Arc<AtomicU64>,
    profile: Arc<AtomicU32>,
    fallback: Arc<AtomicBool>,
    zero_copy: Arc<AtomicBool>,
    gpu_fallback: Arc<AtomicU8>,
}
impl HardwareStats {
    pub(crate) fn read(&self) -> (u64, bool) {
        (
            self.encoded.load(Ordering::Relaxed),
            self.fallback.load(Ordering::Acquire),
        )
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

pub(crate) struct GpuFrame(NonNull<c_void>);

// SAFETY: A GPU frame is a ref-counted read-only lease of a slot on a
// multithread-protected D3D11 device. The last lease gates further writes.
unsafe impl Send for GpuFrame {}

impl GpuFrame {
    /// SAFETY: `handle` must own a live lease returned by capture.
    pub(crate) unsafe fn from_raw(handle: NonNull<c_void>) -> Self {
        Self(handle)
    }

    fn device(&self) -> Option<NonNull<c_void>> {
        // SAFETY: This lease's texture keeps the returned device alive.
        NonNull::new(unsafe { nexdesk_gpu_frame_device(self.0.as_ptr()) })
    }
}

impl Drop for GpuFrame {
    fn drop(&mut self) {
        // SAFETY: Exactly one owner releases this native lease.
        unsafe { nexdesk_gpu_frame_release(self.0.as_ptr()) };
    }
}

enum InputFrame {
    Cpu(BoxVideoFrame),
    Gpu(GpuFrame, FrameSize, Option<FrameMetadata>),
}

impl HardwareSink {
    pub(crate) fn start(
        source: NativeVideoSource,
        settings: Arc<CaptureSettings>,
        codec: HardwareCodec,
    ) -> Result<Self, MediaError> {
        let (frames, incoming) = mpsc::sync_channel(1);
        let sink = Self {
            frames,
            source: source.clone(),
            stats: HardwareStats::default(),
            codec,
            senders: Arc::default(),
        };
        let stats = sink.stats.clone();
        let senders = sink.senders.clone();
        thread::Builder::new()
            .name("nexdesk-mf-encode".into())
            .spawn(move || {
                let mut worker = Worker {
                    codec,
                    ..Worker::default()
                };
                while let Ok(Some(frame)) = incoming.recv() {
                    if stats.fallback.load(Ordering::Acquire) {
                        break;
                    }
                    let is_gpu = matches!(frame, InputFrame::Gpu(..));
                    if is_gpu && stats.gpu_fallback().is_some() {
                        continue;
                    }
                    if worker.encode(&source, &frame, &settings, &stats).is_err() {
                        if is_gpu {
                            worker = Worker {
                                codec,
                                last_timestamp: worker.last_timestamp,
                                gcc: worker.gcc,
                                ..Worker::default()
                            };
                            stats.disable_surfaces(GpuCaptureFallback::EncoderRejected);
                            stats.profile.store(0, Ordering::Release);
                            continue; // Resume through the existing CPU NV12 hardware path.
                        }
                        // Swap all live senders before sending raw frames to the same source.
                        // Registration is serialized with fallback for concurrent preview attachments.
                        drop(worker.encoder.take());
                        switch_to_software(&senders, &stats);
                        if let InputFrame::Cpu(frame) = frame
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

    pub(crate) fn disable_surfaces(&self) {
        self.stats
            .disable_surfaces(GpuCaptureFallback::CaptureUnavailable);
    }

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
    pub(crate) fn profile_name(&self) -> Option<&'static str> {
        match self.stats.profile_idc() {
            Some(n) if n == Profile::High as u32 => Some("High"),
            Some(n) if n == Profile::Main as u32 => Some("Main"),
            Some(n) if n == Profile::Baseline as u32 => Some("Baseline"),
            _ => None,
        }
    }

    pub(crate) fn format_name(&self) -> String {
        match self.codec {
            HardwareCodec::H264(_) => self
                .profile_name()
                .map_or_else(|| "H.264".into(), |profile| format!("H.264 {profile}")),
            HardwareCodec::Av1 => "AV1".into(),
        }
    }
    pub(crate) fn submit<T: VideoBuffer + AsRef<dyn VideoBuffer> + 'static>(
        &self,
        frame: VideoFrame<T>,
    ) -> bool {
        if self.stats.fallback.load(Ordering::Acquire) {
            return self.source.capture_frame(&frame);
        }
        let frame = VideoFrame {
            rotation: frame.rotation,
            timestamp_us: frame.timestamp_us,
            frame_metadata: frame.frame_metadata,
            buffer: Box::new(frame.buffer) as Box<dyn VideoBuffer>,
        };
        self.frames.try_send(Some(InputFrame::Cpu(frame))).is_ok()
    }
}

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
    format: Option<(FrameSize, u16, Option<NonNull<c_void>>)>,
    bitrate: u32,
    gcc: Option<u32>,
    metadata: VecDeque<(i64, Option<FrameMetadata>)>,
    scratch: Vec<u8>,
    keyframe: bool,
    codec: HardwareCodec,
    last_timestamp: i64,
    last_rate_change: Option<Instant>,
    last_attempt: Option<Instant>,
    waiting_for_output: Option<Instant>,
}

impl Worker {
    fn encode(
        &mut self,
        source: &NativeVideoSource,
        frame: &InputFrame,
        settings: &CaptureSettings,
        stats: &HardwareStats,
    ) -> Result<(), ()> {
        let (size, device, metadata) = match frame {
            InputFrame::Cpu(frame) => (
                FrameSize {
                    width: frame.buffer.width(),
                    height: frame.buffer.height(),
                },
                None,
                &frame.frame_metadata,
            ),
            InputFrame::Gpu(surface, size, metadata) => {
                (*size, Some(surface.device().ok_or(())?), metadata)
            }
        };
        let fps = settings
            .fps
            .load(Ordering::Relaxed)
            .clamp(1, Quality::MAX_FPS);
        if let Some(rate) = source.take_rate_control_request() {
            self.gcc = Some(rate.target_bitrate_bps.min(u32::MAX.into()) as u32);
        }
        if self.gcc == Some(0) {
            self.waiting_for_output = None;
            return Ok(());
        }
        let cap = settings.encoder_bps.load(Ordering::Relaxed);
        let bitrate = self.gcc.unwrap_or(8_000_000).min(cap).max(1);
        let rate_changed = self.bitrate > cap
            || (self.bitrate.abs_diff(bitrate) > self.bitrate / 10
                && self
                    .last_rate_change
                    .is_none_or(|at| at.elapsed() >= Duration::from_millis(500)));
        let format = (size, fps, device);
        if self.format != Some(format)
            || rate_changed
                && self
                    .encoder
                    .as_mut()
                    .is_none_or(|e| !e.set_bitrate(bitrate))
        {
            self.encoder = None; // release the previous hardware session before opening the next
            self.encoder = Some(Encoder::new(size, fps, bitrate, self.codec, device).ok_or(())?);
            self.format = Some(format);
            self.metadata.clear();
            self.waiting_for_output = None;
            self.keyframe = true;
            self.bitrate = bitrate;
        } else if rate_changed {
            self.bitrate = bitrate;
        }
        if rate_changed {
            self.last_rate_change = Some(Instant::now());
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
        self.keyframe |= source.take_keyframe_request();
        let input = match frame {
            InputFrame::Cpu(frame) => EncoderInput::Bytes(
                packed_nv12(frame.buffer.as_ref(), size, &mut self.scratch).ok_or(())?,
            ),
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
            let (consumed, output) = encoder.encode(input, timestamp, self.keyframe)?;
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
                if source.capture_encoded_frame(&EncodedVideoFrame {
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
                }) {
                    if is_key {
                        self.keyframe = false;
                    }
                    if let Some(profile) = unit.profile {
                        stats.profile.store(profile, Ordering::Release);
                    }
                    stats.zero_copy.store(device.is_some(), Ordering::Release);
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

unsafe extern "C" {
    fn nexdesk_gpu_frame_device(frame: *const c_void) -> *mut c_void;
    fn nexdesk_gpu_frame_release(frame: *mut c_void);
    fn nexdesk_mf_h264_set_bitrate(handle: *mut c_void, bitrate: u32) -> i32;
    fn nexdesk_mf_h264_open_with_profile(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        max_profile: u32,
    ) -> *mut c_void;
    fn nexdesk_mf_h264_open_dxgi(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        max_profile: u32,
        device: *mut c_void,
    ) -> *mut c_void;
    fn nexdesk_mf_av1_open(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        device: *mut c_void,
    ) -> *mut c_void;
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
}

struct Encoder {
    handle: NonNull<c_void>,
    codec: HardwareCodec,
    av1_header: bool,
}

#[derive(Clone, Copy)]
enum EncoderInput<'a> {
    Bytes(&'a [u8]),
    Gpu(&'a GpuFrame),
}

struct AccessUnit<'a> {
    payload: &'a [u8],
    is_key: bool,
    timestamp_us: i64,
    profile: Option<u32>,
}

impl Encoder {
    fn new(
        size: FrameSize,
        fps: u16,
        bitrate: u32,
        codec: HardwareCodec,
        device: Option<NonNull<c_void>>,
    ) -> Option<Self> {
        // SAFETY: A non-null return transfers one thread-affine encoder. The
        // caller's live texture lease owns the device until MF retains a ref.
        let handle = NonNull::new(unsafe {
            match (codec, device) {
                (HardwareCodec::H264(max_profile), Some(device)) => nexdesk_mf_h264_open_dxgi(
                    size.width,
                    size.height,
                    u32::from(fps),
                    bitrate,
                    max_profile as u32,
                    device.as_ptr(),
                ),
                (HardwareCodec::H264(max_profile), None) => nexdesk_mf_h264_open_with_profile(
                    size.width,
                    size.height,
                    u32::from(fps),
                    bitrate,
                    max_profile as u32,
                ),
                (HardwareCodec::Av1, device) => nexdesk_mf_av1_open(
                    size.width,
                    size.height,
                    u32::from(fps),
                    bitrate,
                    device.map_or(std::ptr::null_mut(), NonNull::as_ptr),
                ),
            }
        })?;
        Some(Self {
            handle,
            codec,
            av1_header: false,
        })
    }

    #[cfg(test)]
    fn profile(&self) -> u32 {
        // SAFETY: Only the owning worker accesses the live encoder.
        unsafe { nexdesk_mf_h264_profile(self.handle.as_ptr()) }
    }

    fn set_bitrate(&mut self, bitrate: u32) -> bool {
        // SAFETY: only the owning encoder thread calls this method.
        unsafe { nexdesk_mf_h264_set_bitrate(self.handle.as_ptr(), bitrate) != 0 }
    }

    fn encode(
        &mut self,
        input: EncoderInput<'_>,
        timestamp_us: i64,
        key_frame: bool,
    ) -> Result<(bool, Option<AccessUnit<'_>>), ()> {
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
                EncoderInput::Gpu(frame) => nexdesk_mf_h264_encode_dxgi(
                    self.handle.as_ptr(),
                    frame.0.as_ptr(),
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
                            return Err(());
                        }
                        let idr = payload
                            .windows(4)
                            .any(|nal| nal[..3] == [0, 0, 1] && nal[3] & 0x1f == 5);
                        (idr || output.key_frame != 0, sps_profile(payload))
                    }
                    HardwareCodec::Av1 => {
                        self.av1_header |= av1_sequence_header(payload).ok_or(())?;
                        if !self.av1_header {
                            return Err(());
                        }
                        (output.key_frame != 0, None)
                    }
                };
                Ok((
                    status == 1,
                    Some(AccessUnit {
                        payload,
                        timestamp_us: output.timestamp_us,
                        is_key,
                        profile,
                    }),
                ))
            }
            _ => Err(()),
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: The worker exclusively owns the handle and closes it once on its creation thread.
        unsafe { nexdesk_mf_h264_close(self.handle.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                let result = worker.encode(&source, &frame, &settings, &stats);
                if !supported {
                    assert!(
                        result.is_err(),
                        "unsupported {fps} FPS was silently replaced"
                    );
                    break;
                }
                result.expect("the native driver accepted this high-refresh format");
                assert_eq!(worker.format, Some((size, fps, None)));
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
