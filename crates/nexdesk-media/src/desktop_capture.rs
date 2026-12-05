//! Bounds and checks the desktop capturer's native buffer and source selection.

#[cfg(feature = "webrtc")]
use std::sync::Arc;
use std::{slice, time::Instant};

#[cfg(feature = "webrtc")]
use cxx::UniquePtr;
#[cfg(feature = "webrtc")]
pub(crate) use libwebrtc::video_frame::FrameMetadata;
#[cfg(all(feature = "webrtc", not(target_os = "macos")))]
use libwebrtc::video_frame::NV12Buffer as DesktopBuffer;
#[cfg(all(feature = "webrtc", target_os = "macos"))]
use libwebrtc::video_frame::native::NativeBuffer as DesktopBuffer;
#[cfg(feature = "webrtc")]
use libwebrtc::video_frame::{VideoBuffer, VideoFrame, VideoRotation};
#[cfg(feature = "webrtc")]
use webrtc_sys::desktop_capturer::{
    DesktopCapturerCallback, DesktopCapturerCallbackWrapper,
    ffi::{DesktopCapturer, DesktopCapturerOptions, DesktopFrame, Source, new_desktop_capturer},
};

#[cfg(feature = "webrtc")]
pub(crate) use webrtc_sys::desktop_capturer::{CaptureError, ffi::SourceType};

#[cfg(feature = "webrtc")]
use crate::MediaError;
use crate::still::StillDetector;
use crate::text_detail::TextDetail;
use crate::{
    CaptureRegion, FrameSize,
    capture::{CapturePacer, CaptureSettings},
};

/// Borrowed for one conversion. Both capture backends own their native surfaces.
pub(crate) struct BgraFrame<'a> {
    pub(crate) pixels: &'a [u8],
    pub(crate) stride: u32,
    pub(crate) region: CaptureRegion,
}

impl<'a> BgraFrame<'a> {
    /// SAFETY: every visible row must be readable for this frame lifetime. The last row may lack padding.
    pub(crate) unsafe fn borrow(
        pointer: *const u8,
        stride: u32,
        region: CaptureRegion,
    ) -> Option<Self> {
        let CaptureRegion { width, height, .. } = region;
        if !(2..=8192).contains(&width)
            || !(2..=8192).contains(&height)
            || width * height > 8192 * 4320
            || !(width * 4..=65_536).contains(&stride)
            || pointer.is_null()
        {
            return None;
        }
        let length = (stride as usize)
            .checked_mul(height as usize - 1)?
            .checked_add(width as usize * 4)?;
        // SAFETY: Native ownership and lifetime are established by the caller.
        Some(Self {
            pixels: unsafe { slice::from_raw_parts(pointer, length) },
            stride,
            region,
        })
    }
}

pub(crate) struct CapturedFrame {
    pub(crate) frame: CapturedVideo,
    pub(crate) region: CaptureRegion,
    pub(crate) started: Instant,
    pub(crate) text_detail: bool,
}

#[cfg(feature = "webrtc")]
type CapturedVideo = VideoFrame<DesktopBuffer>;

#[cfg(not(feature = "webrtc"))]
type CapturedVideo = CpuFrame;

#[cfg(not(feature = "webrtc"))]
#[derive(Clone)]
pub(crate) struct FrameMetadata {
    pub(crate) frame_id: Option<u32>,
    pub(crate) user_data: Option<Vec<u8>>,
}

#[cfg(not(feature = "webrtc"))]
pub(crate) enum CaptureError {
    Permanent,
}

#[cfg(not(feature = "webrtc"))]
pub(crate) struct CpuFrame {
    pub(crate) size: FrameSize,
    pub(crate) nv12: Vec<u8>,
    pub(crate) frame_metadata: Option<FrameMetadata>,
}

impl CapturedFrame {
    pub(crate) fn size(&self) -> FrameSize {
        #[cfg(not(feature = "webrtc"))]
        {
            self.frame.size
        }
        #[cfg(feature = "webrtc")]
        FrameSize {
            width: self.frame.buffer.width(),
            height: self.frame.buffer.height(),
        }
    }
}

#[cfg(feature = "webrtc")]
pub(crate) struct DesktopCapture {
    capturer: UniquePtr<DesktopCapturer>,
    #[cfg(target_os = "macos")]
    explicit_screen: bool,
}

#[cfg(feature = "webrtc")]
impl DesktopCapture {
    pub(crate) fn new(
        source_type: SourceType,
        system_picker: bool,
        include_cursor: bool,
    ) -> Result<Self, MediaError> {
        #[cfg(target_os = "macos")]
        let explicit_screen = source_type == SourceType::Screen && !system_picker;
        let capturer = new_desktop_capturer(DesktopCapturerOptions {
            source_type,
            include_cursor,
            allow_sck_system_picker: system_picker,
        });
        if capturer.is_null() {
            return Err(MediaError::CaptureUnavailable);
        }
        Ok(Self {
            capturer,
            #[cfg(target_os = "macos")]
            explicit_screen,
        })
    }

    pub(crate) fn sources(&self) -> Result<Vec<Source>, MediaError> {
        let sources = self.capturer.get_source_list();
        #[cfg(target_os = "macos")]
        if self.explicit_screen && sources.is_empty() {
            // WebRTC's ScreenCaptureKit capturer accepts display IDs but leaves
            // its source list empty when the system picker is disabled.
            let displays =
                nexdesk_platform::capture_display_ids().ok_or(MediaError::CaptureUnavailable)?;
            return Ok(displays
                .into_iter()
                .map(|id| Source {
                    id: u64::from(id),
                    title: String::new(),
                    display_id: i64::from(id),
                })
                .collect());
        }
        Ok(sources)
    }

    pub(crate) fn start(
        &mut self,
        source: Option<u64>,
        settings: Arc<CaptureSettings>,
        pacer: Arc<CapturePacer>,
        callback: impl FnMut(Result<CapturedFrame, CaptureError>) + Send + 'static,
    ) -> Result<(), MediaError> {
        if let Some(source) = source
            && (!self.sources()?.iter().any(|entry| entry.id == source)
                || !self.capturer.select_source(source))
        {
            return Err(MediaError::CaptureUnavailable);
        }
        self.capturer
            .pin_mut()
            .start(Box::new(DesktopCapturerCallbackWrapper::new(Box::new(
                FrameCallback {
                    callback,
                    settings,
                    pacer,
                    scaled_bgra: Vec::new(),
                    pixels: DesktopPixels::default(),
                    still: StillDetector::default(),
                },
            ))));
        Ok(())
    }

    pub(crate) fn capture_frame(&self) {
        self.capturer.capture_frame();
    }
}

#[cfg(feature = "webrtc")]
struct FrameCallback<F> {
    callback: F,
    settings: Arc<CaptureSettings>,
    pacer: Arc<CapturePacer>,
    scaled_bgra: Vec<u8>,
    pixels: DesktopPixels,
    still: StillDetector,
}

#[cfg(feature = "webrtc")]
impl<F> DesktopCapturerCallback for FrameCallback<F>
where
    F: FnMut(Result<CapturedFrame, CaptureError>) + Send,
{
    fn on_capture_result(&mut self, result: Result<UniquePtr<DesktopFrame>, CaptureError>) {
        (self.callback)(result.and_then(|frame| {
            frame
                .as_ref()
                .and_then(|frame| {
                    let region = CaptureRegion {
                        left: frame.left(),
                        top: frame.top(),
                        width: frame.width().try_into().ok()?,
                        height: frame.height().try_into().ok()?,
                    };
                    // SAFETY: The owning DesktopFrame stays alive through this synchronous conversion.
                    let raw = unsafe {
                        BgraFrame::borrow(frame.data(), frame.stride().try_into().ok()?, region)
                    }?;
                    to_nv12(
                        raw,
                        &self.settings,
                        &self.pacer,
                        &mut self.scaled_bgra,
                        &mut self.pixels,
                        &mut self.still,
                    )
                })
                .ok_or(CaptureError::Temporary)
        }));
    }
}

#[cfg(feature = "webrtc")]
unsafe extern "C" {
    fn ARGBScale(
        src: *const u8,
        stride: i32,
        width: i32,
        height: i32,
        dst: *mut u8,
        dst_stride: i32,
        dst_width: i32,
        dst_height: i32,
        filter: i32,
    ) -> i32;
}

pub(crate) fn to_nv12(
    frame: BgraFrame<'_>,
    settings: &CaptureSettings,
    pacer: &CapturePacer,
    scratch: &mut Vec<u8>,
    converter: &mut DesktopPixels,
    still: &mut StillDetector,
) -> Option<CapturedFrame> {
    let started = Instant::now();
    let native = settings.still.get().is_some();
    let region = frame.region;
    let dimensions = |n| if native { n } else { n & !1 };
    let (width, height) = (dimensions(region.width), dimensions(region.height));
    let source = FrameSize { width, height };
    let output = settings.output_size(source);
    let (pixels, stride) = resize_bgra(frame, source, output, scratch)?;
    let text_detail = settings
        .text_detail
        .load(std::sync::atomic::Ordering::Relaxed);
    let id = pacer.while_running(|| {
        settings.still.get().and_then(|publisher| {
            still.observe(
                publisher,
                pixels,
                stride as usize,
                output,
                || settings.still_bytes_per_second(),
                started,
            )
        })
    })?;
    if !settings
        .fixed_fps
        .load(std::sync::atomic::Ordering::Relaxed)
        && settings
            .still
            .get()
            .is_some_and(|source| !still.needs_video(source, id, started))
    {
        return None;
    }
    let coded = if native { coded_size(output) } else { output };
    let mut frame = converter.frame_with_extent(pixels, stride, output, coded, text_detail)?;
    frame.frame_metadata = capture_metadata(id, output, coded);
    Some(CapturedFrame {
        frame,
        region,
        started,
        text_detail,
    })
}

pub(crate) fn resize_bgra<'a>(
    frame: BgraFrame<'a>,
    source: FrameSize,
    output: FrameSize,
    scratch: &'a mut Vec<u8>,
) -> Option<(&'a [u8], u32)> {
    if source == output {
        if !scratch.is_empty() {
            *scratch = Vec::new();
        }
        return Some((frame.pixels, frame.stride));
    }
    if source.width > frame.region.width
        || source.height > frame.region.height
        || !crate::capture::valid_size(output.width, output.height)
    {
        return None;
    }
    let stride = output.width * 4;
    let length = (stride * output.height) as usize;
    if scratch.len() != length {
        *scratch = vec![0; length];
    }
    // SAFETY: Source and destination are disjoint, validated BGRA planes.
    // Box filtering precedes chroma subsampling so scaled text retains color edges.
    #[cfg(feature = "webrtc")]
    let result = unsafe {
        ARGBScale(
            frame.pixels.as_ptr(),
            frame.stride as i32,
            source.width as i32,
            source.height as i32,
            scratch.as_mut_ptr(),
            stride as i32,
            output.width as i32,
            output.height as i32,
            3,
        )
    };
    #[cfg(feature = "webrtc")]
    if result != 0 {
        return None;
    }
    #[cfg(not(feature = "webrtc"))]
    crate::native_pixels::downscale_bgra(frame.pixels, frame.stride, source, output, scratch);
    Some((scratch.as_slice(), stride))
}

pub(crate) fn capture_metadata(
    id: Option<u32>,
    visible: FrameSize,
    coded: FrameSize,
) -> Option<FrameMetadata> {
    (id.is_some() || coded != visible).then(|| FrameMetadata {
        frame_id: id,
        #[cfg(feature = "webrtc")]
        user_timestamp: None,
        user_data: (coded != visible).then(|| {
            let [a, b] = (visible.width as u16).to_be_bytes();
            let [c, d] = (visible.height as u16).to_be_bytes();
            vec![a, b, c, d]
        }),
    })
}

#[derive(Default)]
pub(crate) struct DesktopPixels {
    detail: TextDetail,
    #[cfg(all(feature = "webrtc", target_os = "macos"))]
    pool: crate::mac_pixels::CapturePool,
}

impl DesktopPixels {
    fn frame_with_extent(
        &mut self,
        pixels: &[u8],
        stride: u32,
        visible: FrameSize,
        coded: FrameSize,
        enhance: bool,
    ) -> Option<CapturedVideo> {
        let detail = enhance.then_some(&mut self.detail);
        #[cfg(all(feature = "webrtc", target_os = "macos"))]
        let image = self.pool.convert(pixels, stride, visible, coded, detail)?;
        #[cfg(all(feature = "webrtc", not(target_os = "macos")))]
        let image = {
            let mut image = DesktopBuffer::new(coded.width, coded.height);
            let (ys, uvs) = image.strides();
            let (y, uv) = image.data_mut();
            write_nv12((pixels, stride), visible, coded, (y, ys), (uv, uvs), detail)?;
            image
        };
        #[cfg(feature = "webrtc")]
        {
            Some(VideoFrame::new(VideoRotation::VideoRotation0, image))
        }
        #[cfg(not(feature = "webrtc"))]
        {
            if ((coded.width | coded.height) & 1) != 0 {
                return None;
            }
            let luma = (coded.width * coded.height) as usize;
            let mut nv12 = vec![0; luma + luma / 2];
            let (y, uv) = nv12.split_at_mut(luma);
            write_nv12(
                (pixels, stride),
                visible,
                coded,
                (y, coded.width),
                (uv, coded.width),
                detail,
            )?;
            Some(CpuFrame {
                size: coded,
                nv12,
                frame_metadata: None,
            })
        }
    }

    #[cfg(all(test, feature = "webrtc"))]
    pub(crate) fn frame(
        &mut self,
        pixels: &[u8],
        stride: u32,
        size: FrameSize,
        enhance: bool,
    ) -> Option<VideoFrame<DesktopBuffer>> {
        self.frame_with_extent(pixels, stride, size, size, enhance)
    }
}

pub(crate) fn write_nv12(
    src: (&[u8], u32),
    visible: FrameSize,
    coded: FrameSize,
    (y, ys): (&mut [u8], u32),
    (uv, uvs): (&mut [u8], u32),
    detail: Option<&mut TextDetail>,
) -> Option<()> {
    if !crate::capture::valid_size(coded.width, coded.height)
        || visible.width == 0
        || visible.height == 0
        || visible.width > coded.width
        || visible.height > coded.height
    {
        return None;
    }
    let fits = |length: usize, stride: u32, rows: u32, row: u32| {
        row <= stride
            && stride <= i32::MAX as u32
            && u64::from(rows - 1) * u64::from(stride) + u64::from(row) <= length as u64
    };
    if !fits(src.0.len(), src.1, visible.height, visible.width * 4)
        || !fits(y.len(), ys, coded.height, coded.width)
        || !fits(
            uv.len(),
            uvs,
            coded.height.div_ceil(2),
            coded.width.div_ceil(2) * 2,
        )
    {
        return None;
    }
    // SAFETY: each visible row in each disjoint plane was checked. Window
    // subrectangles can end at the last visible pixel of their parent buffer.
    #[cfg(feature = "webrtc")]
    unsafe {
        webrtc_sys::yuv_helper::ffi::argb_to_nv12(
            src.0.as_ptr(),
            src.1 as i32,
            y.as_mut_ptr(),
            ys as i32,
            uv.as_mut_ptr(),
            uvs as i32,
            visible.width as i32,
            visible.height as i32,
        )
    }
    .ok()?;
    #[cfg(not(feature = "webrtc"))]
    crate::native_pixels::bgra_to_nv12(src, visible, (y, ys), (uv, uvs));
    if let Some(detail) = detail {
        detail.apply(
            y,
            ys as usize,
            visible.width as usize,
            visible.height as usize,
        );
    }
    if visible != coded {
        // Populate only the narrow codec border, directly in the destination planes.
        // Keep the last chroma pair together even for an odd visible width.
        extend_plane(y, ys as usize, visible, coded, 1);
        let chroma = |s: FrameSize| FrameSize {
            width: s.width.div_ceil(2),
            height: s.height.div_ceil(2),
        };
        extend_plane(uv, uvs as usize, chroma(visible), chroma(coded), 2);
    }
    Some(())
}

fn extend_plane(
    plane: &mut [u8],
    stride: usize,
    visible: FrameSize,
    coded: FrameSize,
    step: usize,
) {
    let w = visible.width as usize * step;
    let end = coded.width as usize * step;
    if end != w {
        for row in plane.chunks_mut(stride).take(visible.height as usize) {
            for x in (w..end).step_by(step) {
                row.copy_within(w - step..w, x);
            }
        }
    }
    let last = (visible.height as usize - 1) * stride;
    for y in visible.height as usize..coded.height as usize {
        plane.copy_within(last..last + end, y * stride);
    }
}

/// Reserve a narrow replicated border so a codec can satisfy its alignment
/// without resampling the desktop. The viewer removes it before displaying or
/// mapping input. Ordinary 720p, 1080p, 1440p and 2160p need no border.
pub(crate) fn coded_size(visible: FrameSize) -> FrameSize {
    let width = visible.width.next_multiple_of(8);
    let height = visible.height.next_multiple_of(8);
    if crate::capture::valid_size(width, height) {
        FrameSize { width, height }
    } else {
        visible
    }
}

pub(crate) fn visible_size(coded: FrameSize, data: Option<&[u8]>) -> FrameSize {
    if let Some([a, b, c, d]) = data {
        let width = u16::from_be_bytes([*a, *b]).into();
        let height = u16::from_be_bytes([*c, *d]).into();
        let visible = FrameSize { width, height };
        if crate::capture::valid_size(width, height) && coded_size(visible) == coded {
            return visible;
        }
    }
    coded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_bgra_needs_only_visible_bytes_in_the_last_row() {
        let size = FrameSize {
            width: 2,
            height: 2,
        };
        let mut y = [0; 4];
        let mut uv = [0; 2];
        let src = [255; 20]; // stride 12, then 8 visible bytes
        assert!(write_nv12((&src, 12), size, size, (&mut y, 2), (&mut uv, 2), None).is_some());
        assert!(y.iter().all(|p| *p > 230));
        assert!(
            write_nv12(
                (&src[..19], 12),
                size,
                size,
                (&mut y, 2),
                (&mut uv, 2),
                None
            )
            .is_none()
        );
    }
    #[test]
    fn encoder_border_preserves_the_full_window_and_rejects_stale_geometry() {
        let visible = FrameSize {
            width: 1408,
            height: 834,
        };
        let coded = coded_size(visible);
        assert_eq!(
            coded,
            FrameSize {
                width: 1408,
                height: 840
            }
        );
        assert_eq!(visible_size(coded, Some(&[5, 128, 3, 66])), visible);
        assert_eq!(visible_size(coded, Some(&[4, 0, 2, 0])), coded);
        for visible in [
            FrameSize {
                width: 1920,
                height: 1080,
            },
            FrameSize {
                width: 2160,
                height: 3840,
            },
        ] {
            assert_eq!(coded_size(visible), visible);
        }
    }
}
