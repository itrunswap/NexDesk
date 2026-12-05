use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "webrtc")]
use libwebrtc::{
    video_frame::{I420Buffer, VideoBuffer, VideoFrame, VideoRotation},
    video_source::native::NativeVideoSource,
};
use serde::Serialize;

use crate::desktop_capture::CaptureError;
#[cfg(feature = "webrtc")]
use crate::desktop_capture::{DesktopCapture, SourceType};
#[cfg(target_os = "windows")]
use crate::windows_h264::HardwareSink;
use crate::{FrameSize, MediaError, Preset, Quality, ResolutionLimit};

pub(crate) const PROBE_WIDTH: u32 = 960;
pub(crate) const PROBE_HEIGHT: u32 = 540;
pub(crate) const MAX_WIDTH: u32 = 4096;
pub(crate) const MAX_HEIGHT: u32 = 4096;
const STILL_INTERACTION_PAUSE: Duration = Duration::from_millis(350);

pub(crate) struct CaptureSettings {
    pub(crate) separate_cursor: bool,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub(crate) native_capture_unavailable: bool,
    pub(crate) fps: AtomicU16,
    pub(crate) fixed_fps: AtomicBool,
    low_latency: AtomicBool,
    #[cfg(target_os = "windows")]
    pub(crate) encoder_bps: std::sync::atomic::AtomicU32,
    #[cfg(target_os = "windows")]
    pub(crate) encoder_max_qp: AtomicU8,
    #[cfg(target_os = "windows")]
    pub(crate) chroma_444: AtomicBool,
    resolution: AtomicU8,
    pub(crate) revision: AtomicU64,
    pub(crate) text_detail: AtomicBool,
    pub(crate) still: OnceLock<crate::still::StillSource>,
    detail_budget: AtomicU16,
    still_clock: Instant,
    suppress_still_until_ns: AtomicU64,
}

impl CaptureSettings {
    pub(crate) fn new(fps: u16) -> Self {
        Self {
            separate_cursor: false,
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            native_capture_unavailable: false,
            fps: AtomicU16::new(fps),
            fixed_fps: AtomicBool::new(false),
            low_latency: AtomicBool::new(false),
            #[cfg(target_os = "windows")]
            encoder_bps: std::sync::atomic::AtomicU32::new(8_000_000),
            #[cfg(target_os = "windows")]
            encoder_max_qp: AtomicU8::new(28),
            #[cfg(target_os = "windows")]
            chroma_444: AtomicBool::new(true),
            resolution: AtomicU8::new(0),
            revision: AtomicU64::new(0),
            text_detail: AtomicBool::new(false),
            still: OnceLock::new(),
            detail_budget: AtomicU16::new(16_000),
            still_clock: Instant::now(),
            suppress_still_until_ns: AtomicU64::new(0),
        }
    }

    pub(crate) fn set(&self, quality: Quality) {
        #[cfg(target_os = "windows")]
        self.chroma_444.store(quality.wants_chroma_444(), Relaxed);
        #[cfg(target_os = "windows")]
        self.encoder_max_qp.store(
            if quality.preset == Preset::Smooth {
                34
            } else {
                28
            },
            Relaxed,
        );
        self.text_detail
            .store(quality.preset == Preset::Clear, Relaxed);
        self.fixed_fps.store(quality.fixed_fps, Relaxed);
        self.low_latency.store(quality.low_latency, Relaxed);
        // Keep enhancement traffic subordinate to interactive video. A manual
        // cap below 4 Mbps reserves the entire link for the base stream.
        let kbps = if quality.low_latency
            || quality.preset == Preset::Smooth
            || quality.max_mbps.is_some_and(|mbps| mbps < 4)
        {
            0
        } else {
            quality
                .max_mbps
                .map_or(16_000, |mbps| (mbps * 250).min(16_000))
        };
        if self.detail_budget.swap(kbps, Relaxed) != kbps
            && let Some(source) = self.still.get()
        {
            source.clear();
        }
        self.resolution
            .store(quality.resolution.map_or(0, |limit| limit as u8), Relaxed);
        self.fps.store(quality.fps, Relaxed);
        self.revision.fetch_add(1, Relaxed);
    }

    pub(crate) fn still_bytes_per_second(&self) -> u32 {
        self.still_bytes_per_second_at(Instant::now())
    }

    pub(crate) fn still_bytes_per_second_at(&self, now: Instant) -> u32 {
        if self.low_latency.load(Relaxed)
            || self.still_elapsed_ns(now) < self.suppress_still_until_ns.load(Relaxed)
        {
            0
        } else {
            u32::from(self.detail_budget.load(Relaxed)) * 125
        }
    }

    pub(crate) fn note_interaction(&self, now: Instant) {
        let Some(source) = self.still.get() else {
            return;
        };
        let now = self.still_elapsed_ns(now);
        let deadline = now.saturating_add(STILL_INTERACTION_PAUSE.as_nanos() as u64);
        let previous = self.suppress_still_until_ns.fetch_max(deadline, Relaxed);
        // Publish suppression before cancellation so a concurrent capture
        // cannot put a still back into the watch channel after clear().
        source.clear();
        if previous <= now {
            // Retag the retained GPU scene even when the desktop pixels did not
            // change. One revision per interaction burst is enough.
            self.revision.fetch_add(1, Relaxed);
        }
    }

    fn still_elapsed_ns(&self, now: Instant) -> u64 {
        u64::try_from(now.duration_since(self.still_clock).as_nanos()).unwrap_or(u64::MAX)
    }

    pub(crate) fn output_size(&self, source: FrameSize) -> FrameSize {
        let limit = ResolutionLimit::from_value(self.resolution.load(Relaxed));
        match limit {
            Some(limit) => source.fit(limit.size()),
            None if valid_size(source.width, source.height) => source,
            None => source.fit(FrameSize {
                width: 4096,
                height: 2304,
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureKind {
    Screen,
    Window,
}

#[cfg(feature = "webrtc")]
impl From<CaptureKind> for SourceType {
    fn from(kind: CaptureKind) -> Self {
        match kind {
            CaptureKind::Screen => Self::Screen,
            CaptureKind::Window => Self::Window,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureTarget {
    Pattern,
    Source {
        kind: CaptureKind,
        id: u64,
    },
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    SystemPicker,
}

#[derive(Serialize)]
pub struct CaptureSourceInfo {
    pub id: u64,
    pub title: String,
    pub display_id: i64,
}

#[cfg(feature = "webrtc")]
pub fn capture_sources(kind: CaptureKind) -> Result<Vec<CaptureSourceInfo>, MediaError> {
    let capturer = DesktopCapture::new(kind.into(), false, true)?;
    Ok(capturer
        .sources()?
        .into_iter()
        .map(|source| CaptureSourceInfo {
            id: source.id,
            title: source.title,
            display_id: source.display_id,
        })
        .collect())
}

#[cfg(not(feature = "webrtc"))]
pub fn capture_sources(_kind: CaptureKind) -> Result<Vec<CaptureSourceInfo>, MediaError> {
    #[cfg(target_os = "windows")]
    {
        Ok(crate::event_capture::sources(_kind))
    }
    #[cfg(not(target_os = "windows"))]
    Err(MediaError::NativeTransport)
}

#[derive(Default)]
struct Counters {
    submitted: AtomicU64,
    skipped: AtomicU64,
    failed: AtomicBool,
    frame: Mutex<Option<CaptureFrame>>,
}

#[derive(Clone, Copy)]
struct CaptureFrame {
    region: Option<CaptureRegion>,
    text_detail: Option<bool>,
    size: FrameSize,
    preparation: Duration,
    submission: Duration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct CaptureRegion {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct CaptureStatus {
    pub submitted: u64,
    pub skipped: u64,
    pub last_frame_work_us: u64,
    pub preparation_us: u64,
    pub submission_us: u64,
    pub unavailable: bool,
    pub paused: bool,
    pub hardware_encoded: u64,
    pub mf_software_fallback: bool,
    pub mf_native_software: bool,
    pub h264_profile_idc: Option<u32>,
    pub zero_copy: Option<bool>,
    pub gpu_fallback: Option<GpuCaptureFallback>,
    pub region: Option<CaptureRegion>,
    pub frame_size: Option<FrameSize>,
    pub text_detail: Option<bool>,
}

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuCaptureFallback {
    CaptureUnavailable = 1,
    EncoderRejected = 2,
}

impl CaptureStatus {
    pub fn source_size(&self) -> Option<FrameSize> {
        self.region
            .map(|r| FrameSize {
                width: r.width,
                height: r.height,
            })
            .or(self.frame_size)
    }
}

#[derive(Clone)]
pub(crate) enum FrameSink {
    #[cfg(feature = "webrtc")]
    Raw(NativeVideoSource),
    #[cfg(target_os = "windows")]
    Hardware(HardwareSink),
    #[cfg(not(any(feature = "webrtc", target_os = "windows")))]
    #[allow(dead_code)]
    Unavailable,
}

impl FrameSink {
    #[cfg(feature = "webrtc")]
    pub(crate) fn submit<T: VideoBuffer + AsRef<dyn VideoBuffer> + 'static>(
        &self,
        frame: VideoFrame<T>,
    ) -> bool {
        match self {
            Self::Raw(source) => source.capture_frame(&frame),
            #[cfg(target_os = "windows")]
            Self::Hardware(sink) => sink.submit(frame),
        }
    }

    #[cfg(not(feature = "webrtc"))]
    fn submit(&self, _frame: crate::desktop_capture::CpuFrame) -> bool {
        match self {
            #[cfg(target_os = "windows")]
            Self::Hardware(sink) => sink.submit(_frame),
            #[cfg(not(target_os = "windows"))]
            Self::Unavailable => false,
        }
    }
}

pub(crate) struct CaptureTask {
    pub(crate) target: CaptureTarget,
    worker: Option<thread::JoinHandle<()>>,
    visible: bool,
    pacer: Arc<CapturePacer>,
    settings: Arc<CaptureSettings>,
    counters: Arc<Counters>,
    #[cfg(target_os = "windows")]
    hardware: Option<crate::windows_h264::HardwareStats>,
}

impl CaptureTask {
    pub(crate) fn stop(&self) {
        self.pacer.set(CaptureState::Stopped);
        if let Some(source) = self.settings.still.get() {
            source.clear();
        }
    }

    pub(crate) fn stop_worker(&mut self) -> Option<thread::JoinHandle<()>> {
        self.stop();
        self.worker.take()
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        self.pacer.set(CaptureState::for_visibility(visible));
        if !visible && let Some(source) = self.settings.still.get() {
            source.clear();
        }
    }

    pub(crate) fn paused(&self) -> bool {
        !self.visible
    }

    pub(crate) fn spawn(
        target: CaptureTarget,
        source: FrameSink,
        settings: Arc<CaptureSettings>,
        visible: bool,
    ) -> Result<Self, MediaError> {
        let pacer = Arc::new(CapturePacer {
            state: Mutex::new(CaptureState::for_visibility(visible)),
            changed: Condvar::new(),
        });
        let counters = Arc::new(Counters::default());
        let pacing = pacer.clone();
        let shared = counters.clone();
        #[cfg(target_os = "windows")]
        let hardware = match &source {
            #[cfg(feature = "webrtc")]
            FrameSink::Raw(_) => None,
            FrameSink::Hardware(sink) => Some(sink.stats()),
        };
        let capture_settings = settings.clone();
        let worker = thread::Builder::new()
            .name("nexdesk-capture".into())
            .spawn(move || {
                if !pacing.wait_for_frame(Duration::ZERO) {
                    return;
                }
                match target {
                    CaptureTarget::Pattern => {
                        let mut sequence = 0;
                        run_capture_loop(&pacing, &settings.fps, || {
                            let started = Instant::now();
                            let size = settings.output_size(FrameSize {
                                width: PROBE_WIDTH,
                                height: PROBE_HEIGHT,
                            });
                            let frame = pattern(sequence, size);
                            sequence = sequence.wrapping_add(1);
                            let prepared = Instant::now();
                            let accepted = source.submit(frame);
                            record_frame(
                                &shared,
                                accepted,
                                CaptureFrame {
                                    region: None,
                                    text_detail: None,
                                    size,
                                    preparation: prepared - started,
                                    submission: prepared.elapsed(),
                                },
                            );
                        });
                    }
                    target => capture_desktop(target, source, &pacing, &settings, &shared),
                }
            })
            .map_err(MediaError::CaptureWorker)?;
        Ok(Self {
            target,
            worker: Some(worker),
            visible,
            pacer,
            settings: capture_settings,
            counters,
            #[cfg(target_os = "windows")]
            hardware,
        })
    }

    pub(crate) fn status(&self) -> CaptureStatus {
        #[cfg(target_os = "windows")]
        let (hardware_encoded, encoder_failed) =
            self.hardware.as_ref().map_or((0, false), |s| s.read());
        #[cfg(not(target_os = "windows"))]
        let (hardware_encoded, encoder_failed) = (0, false);
        let frame = self.counters.frame.lock().ok().and_then(|frame| *frame);
        #[cfg(target_os = "windows")]
        let native_software = self.hardware.as_ref().is_some_and(|stats| stats.software());
        #[cfg(not(target_os = "windows"))]
        let native_software = false;
        #[cfg(target_os = "windows")]
        let (gpu_path, gpu_fallback, h264_profile_idc) =
            self.hardware.as_ref().map_or((false, None, None), |s| {
                (
                    s.zero_copy() && !encoder_failed,
                    s.gpu_fallback(),
                    s.profile_idc(),
                )
            });
        #[cfg(not(target_os = "windows"))]
        let (gpu_path, gpu_fallback, h264_profile_idc) = (false, None, None);
        let zero_copy = frame
            .filter(|frame| frame.region.is_some())
            .map(|_| gpu_path);
        CaptureStatus {
            submitted: self.counters.submitted.load(Relaxed),
            skipped: self.counters.skipped.load(Relaxed),
            last_frame_work_us: frame
                .map_or(0, |f| (f.preparation + f.submission).as_micros() as u64),
            preparation_us: frame.map_or(0, |f| f.preparation.as_micros() as u64),
            submission_us: frame.map_or(0, |f| f.submission.as_micros() as u64),
            unavailable: self.worker.is_none() || self.counters.failed.load(Relaxed),
            mf_software_fallback: encoder_failed,
            mf_native_software: native_software,
            h264_profile_idc,
            zero_copy,
            gpu_fallback,
            paused: self.paused(),
            hardware_encoded: if native_software { 0 } else { hardware_encoded },
            region: frame.and_then(|frame| frame.region),
            frame_size: frame.map(|frame| frame.size),
            text_detail: frame.and_then(|frame| frame.text_detail),
        }
    }
}

impl Drop for CaptureTask {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.stop();
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CaptureState {
    Running,
    Paused,
    Stopped,
}

impl CaptureState {
    fn for_visibility(visible: bool) -> Self {
        if visible { Self::Running } else { Self::Paused }
    }
}

pub(crate) struct CapturePacer {
    state: Mutex<CaptureState>,
    changed: Condvar,
}

impl CapturePacer {
    /// Serialize raw-pixel publication with stopping or hiding this capture.
    pub(crate) fn while_running<T>(&self, capture: impl FnOnce() -> T) -> Option<T> {
        let state = self.state.lock().ok()?;
        (*state == CaptureState::Running).then(capture)
    }
    fn state(&self) -> CaptureState {
        self.state
            .lock()
            .map_or(CaptureState::Stopped, |state| *state)
    }

    fn set(&self, next: CaptureState) {
        if let Ok(mut state) = self.state.lock()
            && *state != CaptureState::Stopped
            && *state != next
        {
            *state = next;
            self.changed.notify_one();
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) fn wait_active(&self, delay: Duration) -> bool {
        self.state.lock().is_ok_and(|state| {
            self.changed
                .wait_timeout_while(state, delay, |s| *s == CaptureState::Running)
                .is_ok_and(|(s, _)| *s == CaptureState::Running)
        })
    }

    pub(crate) fn wait_for_frame(&self, delay: Duration) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        let Ok((state, _)) = self
            .changed
            .wait_timeout_while(state, delay, |state| *state == CaptureState::Running)
        else {
            return false;
        };
        self.changed
            .wait_while(state, |state| *state == CaptureState::Paused)
            .is_ok_and(|state| *state == CaptureState::Running)
    }
}

fn run_capture_loop(pacer: &CapturePacer, fps: &AtomicU16, mut capture: impl FnMut()) {
    let mut delay = Duration::ZERO;
    while pacer.wait_for_frame(delay) {
        let started = Instant::now();
        capture();
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps.load(Relaxed)));
        delay = interval.saturating_sub(started.elapsed());
    }
}

fn capture_desktop(
    target: CaptureTarget,
    source: FrameSink,
    pacer: &Arc<CapturePacer>,
    settings: &Arc<CaptureSettings>,
    counters: &Arc<Counters>,
) {
    #[cfg(feature = "webrtc")]
    let (source_type, selected_id) = match target {
        CaptureTarget::Source { kind, id } => (kind.into(), Some(id)),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        CaptureTarget::SystemPicker => (SourceType::Generic, None),
        CaptureTarget::Pattern => return,
    };
    #[cfg(target_os = "windows")]
    if let (CaptureTarget::Source { kind, id }, FrameSink::Hardware(hardware)) = (target, &source) {
        if crate::event_capture::run_gpu(kind, id, pacer, settings, hardware, |captured| {
            let prepared = Instant::now();
            let accepted =
                hardware.submit_surface(captured.frame, captured.size, captured.metadata);
            record_frame(
                counters,
                accepted,
                CaptureFrame {
                    region: Some(captured.region),
                    text_detail: None,
                    size: captured.size,
                    preparation: prepared - captured.started,
                    submission: prepared.elapsed(),
                },
            );
        }) {
            return;
        }
        hardware.disable_surfaces();
    }
    #[cfg(all(target_os = "windows", feature = "webrtc"))]
    let hardware = match &source {
        FrameSink::Hardware(hardware) => Some(hardware.clone()),
        FrameSink::Raw(_) => None,
    };
    let shared = counters.clone();
    let pacing = pacer.clone();
    let deliver = move |result: Result<crate::desktop_capture::CapturedFrame, CaptureError>| {
        let state = pacing.state();
        if state == CaptureState::Stopped {
            return;
        }
        match result {
            Ok(captured) if state == CaptureState::Running => {
                let size = captured.size();
                let prepared = Instant::now();
                let accepted = source.submit(captured.frame);
                record_frame(
                    &shared,
                    accepted,
                    CaptureFrame {
                        region: Some(captured.region),
                        text_detail: Some(captured.text_detail),
                        size,
                        preparation: prepared - captured.started,
                        submission: prepared.elapsed(),
                    },
                );
            }
            Ok(_) => {}
            #[cfg(feature = "webrtc")]
            Err(CaptureError::Temporary) => {
                shared.skipped.fetch_add(1, Relaxed);
            }
            Err(CaptureError::Permanent) => {
                shared.failed.store(true, Relaxed);
                pacing.set(CaptureState::Stopped);
            }
        }
    };
    #[cfg(any(target_os = "windows", all(target_os = "macos", feature = "webrtc")))]
    if !settings.native_capture_unavailable
        && let CaptureTarget::Source { kind, id } = target
        && crate::event_capture::run(kind, id, pacer, settings, &deliver)
    {
        return;
    }
    #[cfg(all(target_os = "windows", feature = "webrtc"))]
    if let Some(hardware) = hardware {
        // Without DXGI or WGC, keep the legacy capturer and WebRTC encoder
        // together. Native CPU NV12 capture still uses MF when available.
        hardware.use_software();
    }
    #[cfg(feature = "webrtc")]
    {
        let Ok(mut capturer) = DesktopCapture::new(
            source_type,
            selected_id.is_none(),
            !settings.separate_cursor,
        ) else {
            counters.failed.store(true, Relaxed);
            return;
        };
        let capture = capturer.start(selected_id, settings.clone(), pacer.clone(), deliver);
        if capture.is_ok() {
            run_capture_loop(pacer, &settings.fps, || capturer.capture_frame());
        } else {
            counters.failed.store(true, Relaxed);
        }
    }
    #[cfg(not(feature = "webrtc"))]
    counters.failed.store(true, Relaxed);
}

fn record_frame(counters: &Counters, accepted: bool, frame: CaptureFrame) {
    if accepted {
        if let Ok(mut last) = counters.frame.lock() {
            *last = Some(frame);
        }
        counters.submitted.fetch_add(1, Relaxed);
    } else {
        counters.skipped.fetch_add(1, Relaxed);
    }
}

pub(crate) fn valid_size(width: u32, height: u32) -> bool {
    (2..=MAX_WIDTH).contains(&width)
        && (2..=MAX_HEIGHT).contains(&height)
        && width * height <= 4096 * 2304
}

#[cfg(feature = "webrtc")]
fn pattern(sequence: u32, size: FrameSize) -> VideoFrame<I420Buffer> {
    let mut image = I420Buffer::new(size.width, size.height);
    let (y, u, v) = image.data_mut();
    let width = size.width as usize;
    for (row, line) in y.chunks_exact_mut(width).enumerate() {
        for (column, pixel) in line.iter_mut().enumerate() {
            let band = column * 6 / width;
            *pixel = 44 + band as u8 * 22;
            if row / 36 == 8
                && ((column as u32).wrapping_sub(sequence.wrapping_mul(12)) % size.width) < 96
            {
                *pixel = 240;
            }
        }
    }
    u.fill(110);
    v.fill(155);
    VideoFrame::new(VideoRotation::VideoRotation0, image)
}

#[cfg(not(feature = "webrtc"))]
fn pattern(sequence: u32, size: FrameSize) -> crate::desktop_capture::CpuFrame {
    let length = (size.width * size.height) as usize;
    let mut nv12 = vec![0; length + length / 2];
    let (luma, chroma) = nv12.split_at_mut(length);
    for (row, line) in luma.chunks_exact_mut(size.width as usize).enumerate() {
        for (column, pixel) in line.iter_mut().enumerate() {
            *pixel = 44 + (column * 6 / size.width as usize) as u8 * 22;
            if row / 36 == 8
                && (column as u32).wrapping_sub(sequence.wrapping_mul(12)) % size.width < 96
            {
                *pixel = 240;
            }
        }
    }
    for pair in chroma.chunks_exact_mut(2) {
        pair.copy_from_slice(&[110, 155]);
    }
    crate::desktop_capture::CpuFrame {
        size,
        nv12,
        frame_metadata: None,
    }
}
