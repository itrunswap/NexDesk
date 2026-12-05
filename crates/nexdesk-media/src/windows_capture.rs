//! The D3D11 capture worker retains BGRA on the GPU and leases NV12 surfaces
//! to Media Foundation. A quiet, authenticated scene can request one readback.
use super::{Capture, FrameClock, MAX_WAIT, RawFrame, SETTLE, nexdesk_capture_wait};
use crate::desktop_capture::FrameMetadata;
use crate::{
    CaptureKind, CaptureRegion, FrameSize,
    capture::{CapturePacer, CaptureSettings},
    desktop_capture::{BgraFrame, capture_metadata, coded_size, resize_bgra},
    windows_h264::{GpuFrame, HardwareSink},
};
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn nexdesk_gpu_capture_open(kind: u32, id: u64, cursor: u32) -> *mut c_void;
    fn nexdesk_gpu_capture_convert_with_color(
        capture: *mut c_void,
        width: u32,
        height: u32,
        coded_width: u32,
        coded_height: u32,
        preferred_color: u32,
        frame: *mut *mut c_void,
    ) -> i32;
    fn nexdesk_gpu_capture_convert_444(
        capture: *mut c_void,
        width: u32,
        height: u32,
        coded_width: u32,
        coded_height: u32,
        frame: *mut *mut c_void,
    ) -> i32;
    fn nexdesk_gpu_capture_snapshot(capture: *mut c_void, frame: *mut RawFrame) -> i32;
    fn nexdesk_gpu_capture_unmap(capture: *mut c_void);
}

pub(crate) struct CapturedSurface {
    pub(crate) frame: GpuFrame,
    pub(crate) metadata: Option<FrameMetadata>,
    pub(crate) region: CaptureRegion,
    pub(crate) size: FrameSize,
    pub(crate) started: Instant,
}

pub(crate) fn run(
    kind: CaptureKind,
    id: u64,
    pacer: &CapturePacer,
    settings: &CaptureSettings,
    hardware: &HardwareSink,
    deliver: impl Fn(CapturedSurface),
) -> bool {
    while pacer.wait_for_frame(Duration::ZERO) {
        if !hardware.accepts_surfaces() {
            return false;
        }
        if let Some(result) = run_visible(kind, id, pacer, settings, hardware, &deliver) {
            if let Some(still) = settings.still.get() {
                still.clear();
            }
            return result;
        }
    }
    true
}

fn run_visible(
    kind: CaptureKind,
    id: u64,
    pacer: &CapturePacer,
    settings: &CaptureSettings,
    hardware: &HardwareSink,
    deliver: &impl Fn(CapturedSurface),
) -> Option<bool> {
    // SAFETY: The handle is exclusively owned by this capture worker.
    let Some(handle) = NonNull::new(unsafe {
        nexdesk_gpu_capture_open(
            u32::from(kind == CaptureKind::Window),
            id,
            u32::from(!settings.separate_cursor),
        )
    }) else {
        return Some(false);
    };
    let capture = Capture(handle);
    let mut clock = FrameClock::new(Instant::now());
    let mut cached = None;
    let mut first_frame = Instant::now();
    let mut revision = settings.revision.load(Relaxed);
    let mut scene = None;
    let mut pool_busy = None;
    let mut last_444 = false;
    loop {
        if !hardware.accepts_surfaces() {
            return Some(false);
        }
        let fixed_fps = settings.fixed_fps.load(Relaxed);
        if !pacer.wait_active(clock.delay(Instant::now(), fixed_fps)) {
            return None;
        }
        let timeout = if cached.is_some() && fixed_fps {
            0
        } else if cached.is_some() {
            clock
                .revisit
                .saturating_duration_since(Instant::now())
                .min(MAX_WAIT)
                .as_millis()
                .max(1) as u32
        } else {
            MAX_WAIT.as_millis() as u32
        };
        let mut raw = RawFrame::default();
        // SAFETY: The live capture and writable descriptor are used on their
        // owner thread. GPU wait only fills geometry and retains its own surface.
        let status = unsafe { nexdesk_capture_wait(capture.0.as_ptr(), timeout, &mut raw) };
        let now = Instant::now();
        match status {
            1 => cached = Some(raw),
            2 => {
                cached = None;
                first_frame = now;
                scene = None;
                if let Some(still) = settings.still.get() {
                    still.clear();
                }
                continue;
            }
            0 if cached.is_none() && now.duration_since(first_frame) < Duration::from_secs(2) => {
                continue;
            }
            0 if cached.is_some() => {}
            // Retain the legacy capturer's handling of an ended/invalid source.
            _ => return Some(false),
        }
        let Some(raw) = cached else {
            return Some(false);
        };
        let next_revision = settings.revision.load(Relaxed);
        let chroma_444 = hardware.use_444(settings);
        let changed = status == 1 || revision != next_revision || chroma_444 != last_444;
        if chroma_444 && !last_444 {
            scene = None;
            if let Some(still) = settings.still.get() {
                still.clear();
            }
        }
        last_444 = chroma_444;
        if !changed
            && !fixed_fps
            && now < clock.revisit
            && scene.as_ref().is_none_or(|scene: &SurfaceScene| {
                !scene.snapshot_due(now, settings.still_bytes_per_second_at(now))
            })
        {
            continue;
        }
        let region = CaptureRegion {
            left: raw.left,
            top: raw.top,
            width: raw.width,
            height: raw.height,
        };
        let publisher = settings.still.get().filter(|_| !chroma_444);
        let mask = if publisher.is_some() { u32::MAX } else { !1 };
        let source_size = FrameSize {
            width: raw.width & mask,
            height: raw.height & mask,
        };
        let visible = settings.output_size(source_size);
        let size = if publisher.is_some() {
            coded_size(visible)
        } else {
            visible
        };
        let frame_id = publisher.map(|publisher| {
            if changed {
                scene = None;
            }
            let scene = scene
                .get_or_insert_with(|| SurfaceScene::new(publisher.begin_surface_scene(), now));
            if scene.snapshot_due(now, settings.still_bytes_per_second()) {
                scene.read = true;
                if let Some(bgra) = read_snapshot(&capture, source_size, visible) {
                    pacer.while_running(|| {
                        publisher.publish_surface(scene.id, visible, bgra, || {
                            settings.still_bytes_per_second()
                        })
                    });
                }
            }
            scene.id
        });
        let mut frame = ptr::null_mut();
        // SAFETY: The capture owns its retained BGRA surface. On success the
        // output owns its NV12 or AYUV lease through the encoder submission.
        let result = unsafe {
            if chroma_444 {
                nexdesk_gpu_capture_convert_444(
                    capture.0.as_ptr(),
                    visible.width,
                    visible.height,
                    size.width,
                    size.height,
                    &mut frame,
                )
            } else {
                nexdesk_gpu_capture_convert_with_color(
                    capture.0.as_ptr(),
                    visible.width,
                    visible.height,
                    size.width,
                    size.height,
                    hardware.capture_color() as u32,
                    &mut frame,
                )
            }
        };
        match (result, NonNull::new(frame)) {
            (1, Some(frame)) => {
                pool_busy = None;
                // SAFETY: A successful conversion transfers the lease once.
                let frame = unsafe { GpuFrame::from_raw(frame) };
                pacer.while_running(|| {
                    deliver(CapturedSurface {
                        frame,
                        metadata: capture_metadata(frame_id, visible, size),
                        size,
                        region,
                        started: now,
                    })
                });
            }
            (0, None) => {
                if now.duration_since(*pool_busy.get_or_insert(now)) >= Duration::from_secs(2) {
                    return Some(false);
                }
            }
            (_, None) if chroma_444 => {
                hardware.fall_back_444(settings);
                continue;
            }
            _ => return Some(false),
        }
        revision = next_revision;
        clock.submitted(now, changed, settings.fps.load(Relaxed), fixed_fps);
    }
}

fn read_snapshot(capture: &Capture, source: FrameSize, output: FrameSize) -> Option<Vec<u8>> {
    let mut raw = RawFrame::default();
    // SAFETY: This worker holds the capture handle and unmaps after copying.
    if unsafe { nexdesk_gpu_capture_snapshot(capture.0.as_ptr(), &mut raw) } != 1 {
        return None;
    }
    let pixels = (|| {
        let region = CaptureRegion {
            left: raw.left,
            top: raw.top,
            width: raw.width,
            height: raw.height,
        };
        // SAFETY: The snapshot is mapped, and there is no subsequent wait or
        // conversion on this thread until the borrowed pixels are copied.
        let frame = unsafe { BgraFrame::borrow(raw.pixels, raw.stride, region) }?;
        if source == output {
            let row = (output.width * 4) as usize;
            let mut bgra = Vec::with_capacity(row * output.height as usize);
            for line in frame.pixels.chunks(frame.stride as usize) {
                bgra.extend_from_slice(&line[..row]);
            }
            Some(bgra)
        } else {
            let mut bgra = Vec::new();
            resize_bgra(frame, source, output, &mut bgra)?;
            Some(bgra)
        }
    })();
    // SAFETY: The CPU view can no longer be accessed by Rust.
    unsafe { nexdesk_gpu_capture_unmap(capture.0.as_ptr()) };
    pixels
}

struct SurfaceScene {
    id: u32,
    since: Instant,
    read: bool,
}

impl SurfaceScene {
    fn new(id: u32, since: Instant) -> Self {
        Self {
            id,
            since,
            read: false,
        }
    }

    fn snapshot_due(&self, now: Instant, bytes_per_second: u32) -> bool {
        !self.read && bytes_per_second != 0 && now.duration_since(self.since) >= SETTLE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stable_scene_with_a_budget_is_read_once() {
        let start = Instant::now();
        let mut scene = SurfaceScene::new(1, start);
        for frame in 0..16 {
            let now = start + Duration::from_millis(frame * 17);
            assert!(!scene.snapshot_due(now, 50_000));
            scene = SurfaceScene::new(frame as u32 + 2, now);
        }
        let settled = scene.since + SETTLE;
        assert!(!scene.snapshot_due(settled, 0));
        assert!(scene.snapshot_due(settled, 50_000));
        scene.read = true;
        assert!(!scene.snapshot_due(settled + Duration::from_secs(1), 50_000));
    }
}
