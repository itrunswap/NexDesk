//! A single worker owns the capture session and any borrowed BGRA surface.
//! Frame notifications wake it immediately; a quiet desktop only revisits the
//! retained frame for still refinement, quality changes and receiver liveness.
use crate::{
    CaptureKind, CaptureRegion,
    capture::{CapturePacer, CaptureSettings},
    desktop_capture::{BgraFrame, CaptureError, CapturedFrame, DesktopPixels, to_nv12},
    still::StillDetector,
};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

#[cfg(target_os = "windows")]
#[path = "windows_capture.rs"]
mod windows_capture;
#[cfg(target_os = "windows")]
pub(crate) use windows_capture::run as run_gpu;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawFrame {
    pixels: *const u8,
    width: u32,
    height: u32,
    stride: u32,
    left: i32,
    top: i32,
}
unsafe extern "C" {
    fn nexdesk_capture_open(kind: u32, id: u64, cursor: u32) -> *mut c_void;
    fn nexdesk_capture_wait(handle: *mut c_void, timeout_ms: u32, frame: *mut RawFrame) -> i32;
    fn nexdesk_capture_close(handle: *mut c_void);
}
struct Capture(NonNull<c_void>);
impl Capture {
    fn open(kind: CaptureKind, id: u64, separate_cursor: bool) -> Option<Self> {
        // SAFETY: The platform returns an owning handle for this worker.
        NonNull::new(unsafe {
            nexdesk_capture_open(
                u32::from(kind == CaptureKind::Window),
                id,
                u32::from(!separate_cursor),
            )
        })
        .map(Self)
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: This worker is the sole owner, and the platform drains or detaches event callbacks.
        unsafe { nexdesk_capture_close(self.0.as_ptr()) }
    }
}

#[cfg(all(target_os = "windows", feature = "webrtc"))]
pub(crate) fn window_capture_available(id: u64) -> bool {
    // WGC can report support but fail to start if the per-user Windows capture
    // service is missing. Resolve that before negotiating an encoded source.
    Capture::open(CaptureKind::Window, id, false).is_some()
}

#[cfg(all(target_os = "windows", not(feature = "webrtc")))]
pub(crate) fn sources(kind: CaptureKind) -> Vec<crate::CaptureSourceInfo> {
    use crate::CaptureSourceInfo;
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        Graphics::Gdi::{DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW},
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetWindow, GetWindowTextW, IsWindowVisible,
        },
    };
    use windows_sys::core::BOOL;

    unsafe extern "system" fn window(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows calls back synchronously with its live context.
        let sources = unsafe { &mut *(data as *mut Vec<CaptureSourceInfo>) };
        let mut title = [0u16; 256];
        // SAFETY: HWND is supplied by EnumWindows and the caption buffer is writable.
        let length = unsafe {
            if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32)
        };
        if length > 0 {
            sources.push(CaptureSourceInfo {
                id: hwnd as usize as u64,
                title: String::from_utf16_lossy(&title[..length as usize]),
                display_id: -1,
            });
        }
        i32::from(sources.len() < 256)
    }

    let mut sources = Vec::new();
    if kind == CaptureKind::Window {
        // SAFETY: The callback and vector remain valid throughout enumeration.
        unsafe { EnumWindows(Some(window), (&mut sources as *mut Vec<_>) as LPARAM) };
    } else {
        for id in 0..32 {
            let mut device = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: Native capture selects this same Win32 adapter index.
            if unsafe { EnumDisplayDevicesW(std::ptr::null(), id, &mut device, 0) } == 0 {
                break;
            }
            if device.StateFlags & DISPLAY_DEVICE_ACTIVE != 0 {
                sources.push(CaptureSourceInfo {
                    id: u64::from(id),
                    title: String::new(),
                    display_id: -1,
                });
            }
        }
    }
    sources
}

const SETTLE: Duration = Duration::from_millis(100);
const HEARTBEAT: Duration = Duration::from_millis(750);
const MAX_WAIT: Duration = Duration::from_millis(150);

struct FrameClock {
    next: Instant,
    revisit: Instant,
    interval: Duration,
    passes: u8,
}
impl FrameClock {
    fn new(now: Instant) -> Self {
        Self {
            next: now,
            revisit: now + MAX_WAIT,
            interval: Duration::ZERO,
            passes: 0,
        }
    }

    fn delay(&self, now: Instant, fixed_fps: bool) -> Duration {
        let delay = self.next.saturating_duration_since(now);
        if cfg!(target_os = "windows") && !fixed_fps {
            // Start listening just before the slot so compositor jitter does
            // not make us miss the next refresh. The native capture still waits for a frame.
            delay.saturating_sub((self.interval / 4).min(Duration::from_millis(2)))
        } else {
            delay
        }
    }

    fn submitted(&mut self, now: Instant, changed: bool, fps: u16, fixed_fps: bool) {
        let interval = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
        let next = self.next + interval;
        // Advance the previous slot to avoid adding scheduler jitter to every
        // frame. Restart after idle or a rate change; do not replay missed slots.
        self.next = if interval == self.interval && next > now {
            next
        } else {
            now + interval
        };
        self.interval = interval;
        self.passes = if changed {
            0
        } else {
            self.passes.saturating_add(1)
        };
        self.revisit = if fixed_fps {
            self.next
        } else {
            now + if self.passes < 3 { SETTLE } else { HEARTBEAT }
        };
    }
}

pub(crate) fn run(
    kind: CaptureKind,
    id: u64,
    pacer: &CapturePacer,
    settings: &CaptureSettings,
    deliver: &impl Fn(Result<CapturedFrame, CaptureError>),
) -> bool {
    loop {
        if !pacer.wait_for_frame(Duration::ZERO) {
            return true;
        }
        match run_visible(kind, id, pacer, settings, deliver) {
            Some(ended) => return ended,
            None => continue, // Drop the native stream and mapped surfaces while hidden.
        }
    }
}

fn run_visible(
    kind: CaptureKind,
    id: u64,
    pacer: &CapturePacer,
    settings: &CaptureSettings,
    deliver: &impl Fn(Result<CapturedFrame, CaptureError>),
) -> Option<bool> {
    let Some(capture) = Capture::open(kind, id, settings.separate_cursor) else {
        return Some(false);
    };
    let (mut scratch, mut converter, mut still) = (
        Vec::new(),
        DesktopPixels::default(),
        StillDetector::default(),
    );
    let mut cached = None;
    let mut clock = FrameClock::new(Instant::now());
    let mut revision = settings.revision.load(Relaxed);
    let mut startup = Instant::now();
    loop {
        // Cap active motion at the requested frame rate. After idle this wait is zero.
        let fixed_fps = settings.fixed_fps.load(Relaxed);
        if !pacer.wait_active(clock.delay(Instant::now(), fixed_fps)) {
            return None;
        }
        let now = Instant::now();
        let timeout_ms = if cached.is_some() && fixed_fps {
            // The pacing wait above already reached the next frame slot.
            // Check for a new native frame without waiting past that slot.
            0
        } else if cached.is_some() {
            clock
                .revisit
                .saturating_duration_since(now)
                .min(MAX_WAIT)
                .as_millis()
                .max(1) as u32
        } else {
            MAX_WAIT.as_millis() as u32
        };
        let mut raw = RawFrame::default();
        // SAFETY: handle and output live on this thread. No Rust slice survives this call.
        let status = unsafe { nexdesk_capture_wait(capture.0.as_ptr(), timeout_ms, &mut raw) };
        let now = Instant::now();
        match status {
            1 => cached = Some(raw),
            2 => {
                cached = None;
                startup = now;
                continue;
            }
            0 if cached.is_none() && now.duration_since(startup) > Duration::from_secs(2) => {
                return Some(false);
            }
            0 => {}
            -2 => {
                deliver(Err(CaptureError::Permanent));
                return Some(true);
            }
            _ => return Some(false),
        }
        let next_revision = settings.revision.load(Relaxed);
        let changed = status == 1 || revision != next_revision;
        if !changed && !fixed_fps && now < clock.revisit {
            continue;
        }
        let Some(raw) = cached else { continue };
        let region = CaptureRegion {
            left: raw.left,
            top: raw.top,
            width: raw.width,
            height: raw.height,
        };
        // SAFETY: Native backends retain and lock this frame across timeouts until the next
        // successful wait/invalidation. Only this worker can call wait or release the handle.
        let Some(frame) = (unsafe { BgraFrame::borrow(raw.pixels, raw.stride, region) }) else {
            return Some(false);
        };
        if let Some(frame) = to_nv12(
            frame,
            settings,
            pacer,
            &mut scratch,
            &mut converter,
            &mut still,
        ) {
            deliver(Ok(frame));
        }
        revision = next_revision;
        clock.submitted(now, changed, settings.fps.load(Relaxed), fixed_fps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_wake_immediately_after_idle_and_final_frame_is_refined() {
        let start = Instant::now();
        let mut clock = FrameClock::new(start);
        clock.submitted(start, true, 60, false);
        assert_eq!(clock.revisit - start, SETTLE);
        for _ in 0..3 {
            clock.submitted(clock.revisit, false, 60, false);
        }
        assert!(clock.revisit - clock.next > Duration::from_millis(700));
        let changed = clock.next + Duration::from_millis(42);
        assert!(changed < clock.revisit);
        assert!(clock.next.saturating_duration_since(changed).is_zero());
        clock.submitted(changed, true, 30, false);
        assert_eq!(clock.revisit - changed, SETTLE);
    }

    #[test]
    fn fixed_rate_revisits_quiet_frames_at_each_frame_slot() {
        let start = Instant::now();
        let mut clock = FrameClock::new(start);
        clock.submitted(start, true, 60, true);
        let step = Duration::from_secs_f64(1.0 / 60.0);
        for frame in 1..=20 {
            let now = start + step * frame;
            assert_eq!(clock.revisit, now);
            assert_eq!(clock.next, now);
            clock.submitted(now, false, 60, true);
        }
        let now = clock.next;
        clock.submitted(now, false, 30, false);
        assert_eq!(clock.revisit - now, HEARTBEAT);
    }

    #[test]
    fn late_wakeups_do_not_reduce_fixed_rate_or_replay_missed_slots() {
        let start = Instant::now();
        let mut clock = FrameClock::new(start);
        for fps in [60, 100] {
            let start = clock.next;
            let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
            clock.submitted(start, true, fps, true);
            for slot in 1..60 {
                let deadline = start + interval * slot;
                let now = deadline + Duration::from_millis(1);
                assert_eq!(clock.revisit, deadline);
                clock.submitted(now, false, fps, true);
                assert_eq!(clock.delay(now, true), interval - Duration::from_millis(1));
            }
            let resumed = clock.next + Duration::from_secs(1);
            clock.submitted(resumed, true, fps, true);
            assert_eq!(clock.delay(resumed, true), interval);
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn adaptive_capture_listens_before_the_next_vsync() {
        let start = Instant::now();
        let mut clock = FrameClock::new(start);
        clock.submitted(start, true, 60, false);
        let just_before_refresh = clock.next - Duration::from_millis(1);
        assert_eq!(clock.delay(just_before_refresh, false), Duration::ZERO);
        assert_eq!(
            clock.delay(just_before_refresh, true),
            Duration::from_millis(1)
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "requires an interactive Windows desktop with screen capture enabled"]
    fn wgc_reopens_after_its_apartment_is_released() {
        let id = crate::capture_sources(CaptureKind::Screen).unwrap()[0].id;
        for _ in 0..3 {
            // Including the cursor selects WGC directly. Drop the whole
            // capture (including COM) before repeating on this thread.
            let capture = Capture::open(CaptureKind::Screen, id, false)
                .expect("a monitor with WGC permission");
            drop(capture);
        }
    }
}
