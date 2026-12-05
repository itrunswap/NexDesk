//! Interpret VideoToolbox's actual CVPixelBuffer before WebRTC flattens it to I420.
use std::{ffi::c_void, ptr::NonNull, slice};

use crate::sdr::nexdesk_planar_to_rgb;
use crate::{FrameSize, text_detail::TextDetail};
use libwebrtc::video_frame::{BoxVideoFrame, native::NativeBuffer};
use objc2::rc::autoreleasepool;

unsafe extern "C" {
    fn nexdesk_cv_capture_pool(width: i32, height: i32) -> *mut c_void;
    fn nexdesk_cv_capture_pool_release(pool: *mut c_void);
    fn nexdesk_cv_capture_begin(pool: *mut c_void) -> *mut c_void;
    fn CVPixelBufferGetBaseAddressOfPlane(image: *mut c_void, plane: usize) -> *mut u8;
    fn CVPixelBufferGetBytesPerRowOfPlane(image: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferUnlockBaseAddress(image: *mut c_void, flags: u64) -> i32;
    fn CFRelease(value: *const c_void);
    fn CFRetain(value: *const c_void) -> *const c_void;
    fn CVPixelBufferGetWidth(image: *const c_void) -> usize;
    fn CVPixelBufferGetHeight(image: *const c_void) -> usize;
    fn nexdesk_cv_color(image: *mut c_void, desktop_sdr: bool) -> i32;
    fn nexdesk_cv_to_rgb(
        image: *mut c_void,
        color: i32,
        rgba: bool,
        out: *mut u8,
        stride: i32,
        width: i32,
        height: i32,
    ) -> bool;
}

#[derive(Default)]
pub(crate) struct CapturePool {
    pool: Option<NonNull<c_void>>,
    dimensions: Option<FrameSize>,
}

// The capture callback exclusively owns this pool. CoreVideo retains outstanding images.
unsafe impl Send for CapturePool {}

impl Drop for CapturePool {
    fn drop(&mut self) {
        if let Some(pool) = self.pool {
            // SAFETY: This is the single ownership reference from nexdesk_cv_capture_pool.
            unsafe { nexdesk_cv_capture_pool_release(pool.as_ptr()) };
        }
    }
}

struct LockedCapture(NonNull<c_void>);

impl Drop for LockedCapture {
    fn drop(&mut self) {
        // SAFETY: capture_begin transferred one locked, owned pixel buffer.
        unsafe {
            CVPixelBufferUnlockBaseAddress(self.0.as_ptr(), 0);
            CFRelease(self.0.as_ptr());
        }
    }
}

impl CapturePool {
    pub(crate) fn convert(
        &mut self,
        bgra: &[u8],
        stride: u32,
        visible: FrameSize,
        size: FrameSize,
        detail: Option<&mut TextDetail>,
    ) -> Option<NativeBuffer> {
        if self.dimensions != Some(size) {
            // SAFETY: The pool validates its dimensions and returns a new owned reference.
            let pool = NonNull::new(unsafe {
                nexdesk_cv_capture_pool(size.width as i32, size.height as i32)
            })?;
            *self = Self {
                pool: Some(pool),
                dimensions: Some(size),
            };
        }
        // SAFETY: The pool remains alive. The returned buffer is exclusively locked for writing.
        let locked = LockedCapture(NonNull::new(unsafe {
            nexdesk_cv_capture_begin(self.pool?.as_ptr())
        })?);
        let cv = locked.0.as_ptr();
        // SAFETY: The pool provides distinct writable 420v Y and UV planes at size.
        unsafe {
            let plane = |n: usize, rows: usize| {
                let stride = CVPixelBufferGetBytesPerRowOfPlane(cv, n);
                let ptr = NonNull::new(CVPixelBufferGetBaseAddressOfPlane(cv, n))?;
                Some((
                    slice::from_raw_parts_mut(ptr.as_ptr(), stride.checked_mul(rows)?),
                    u32::try_from(stride).ok()?,
                ))
            };
            let (y, ys) = plane(0, size.height as usize)?;
            let (uv, uvs) = plane(1, size.height.div_ceil(2) as usize)?;
            crate::desktop_capture::write_nv12(
                (bgra, stride),
                visible,
                size,
                (y, ys),
                (uv, uvs),
                detail,
            )?;
            CVPixelBufferUnlockBaseAddress(cv, 0);
            std::mem::forget(locked);
            // The SDK consumes the +1 reference when wrapping the CVPixelBuffer.
            Some(NativeBuffer::from_cv_pixel_buffer(cv))
        }
    }
}

pub(crate) struct DecodedFrame {
    frame: BoxVideoFrame,
    color: i32,
}

impl DecodedFrame {
    pub(crate) fn new(frame: BoxVideoFrame, desktop_sdr: bool) -> Self {
        // LiveKit's Objective-C bridge autoreleases a wrapper that holds the IOSurface.
        // The Rust receiving worker can keep running long after this frame is displayed.
        let color = if let Some(native) = frame.buffer.as_native() {
            autoreleasepool(|_| {
                let image = native.get_cv_pixel_buffer();
                // SAFETY: The WebRTC frame keeps the borrowed buffer alive. Null is accepted.
                unsafe { nexdesk_cv_color(image, desktop_sdr) }
            })
        } else {
            0
        };
        Self { frame, color }
    }

    pub(crate) fn width(&self) -> u32 {
        self.frame.buffer.width()
    }
    pub(crate) fn height(&self) -> u32 {
        self.frame.buffer.height()
    }
    pub(crate) fn color_description(&self) -> &'static str {
        match self.color {
            2 => "NV12 · BT.601 · 有限范围",
            3 => "NV12 · BT.601 · 全范围",
            4 => "NV12 · BT.709 · 有限范围",
            5 => "NV12 · BT.709 · 全范围",
            6 => "NV12 · BT.2020 · 有限范围",
            7 => "NV12 · BT.2020 · 全范围",
            _ => crate::sdr::description(self.frame.buffer.buffer_type()),
        }
    }

    pub(crate) fn retain_nv12(&self) -> Option<(*const c_void, i32)> {
        if !(2..=7).contains(&self.color) {
            return None;
        }
        let native = self.frame.buffer.as_native()?;
        autoreleasepool(|_| {
            let image = NonNull::new(native.get_cv_pixel_buffer())?.as_ptr();
            // SAFETY: WebRTC owns this native CVPixelBuffer during the call.
            // Return a new CF reference only for unadapted frames; the caller
            // releases it after Metal consumption.
            let retained = unsafe {
                (CVPixelBufferGetWidth(image) == self.width() as usize
                    && CVPixelBufferGetHeight(image) == self.height() as usize)
                    .then(|| CFRetain(image))
            }?;
            Some((retained, self.color))
        })
    }

    pub(crate) fn convert(&self, out: &mut [u8], stride: u32, rgba: bool) {
        // Portable consumers can also convert on a thread without an AppKit run loop.
        if self.frame.buffer.as_native().is_some() {
            autoreleasepool(|_| self.convert_pixels(out, stride, rgba));
        } else {
            self.convert_pixels(out, stride, rgba);
        }
    }

    fn convert_pixels(&self, out: &mut [u8], stride: u32, rgba: bool) {
        let width = self.width() as i32;
        let height = self.height() as i32;
        assert!(stride >= width as u32 * 4 && out.len() >= stride as usize * height as usize);
        if let Some(native) = self.frame.buffer.as_native().filter(|_| self.color != 0) {
            // SAFETY: The immutable source owns the borrowed image; the exclusive destination
            // covers every row. CoreVideo locks and unlocks the source within the call.
            if unsafe {
                nexdesk_cv_to_rgb(
                    native.get_cv_pixel_buffer(),
                    self.color,
                    rgba,
                    out.as_mut_ptr(),
                    stride as i32,
                    width,
                    height,
                )
            } {
                return;
            }
            let image = self.frame.buffer.to_i420();
            let (y, u, v) = image.data();
            let (ys, us, vs) = image.strides();
            // SAFETY: WebRTC's cropped I420 planes live until the call returns. Their
            // dimensions match the logical RTC frame, including ceil-divided chroma.
            unsafe {
                nexdesk_planar_to_rgb(
                    y.as_ptr(),
                    ys as i32,
                    u.as_ptr(),
                    us as i32,
                    v.as_ptr(),
                    vs as i32,
                    out.as_mut_ptr(),
                    stride as i32,
                    width,
                    height,
                    self.color,
                    rgba,
                    420,
                )
            };
        } else {
            crate::sdr::convert(&self.frame, out, stride, rgba);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelFrame, pixels::PixelPool};
    use libwebrtc::video_frame::{VideoBuffer, VideoFrame, VideoRotation, native::NativeBuffer};

    unsafe extern "C" {
        fn CFRetain(value: *const c_void) -> *const c_void;
        fn CFGetRetainCount(value: *const c_void) -> isize;
        fn CVPixelBufferCreate(
            allocator: *const c_void,
            width: usize,
            height: usize,
            format: u32,
            attributes: *const c_void,
            image: *mut *mut c_void,
        ) -> i32;
        fn CVPixelBufferLockBaseAddress(image: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(image: *mut c_void, flags: u64) -> i32;
        fn CVPixelBufferGetBaseAddressOfPlane(image: *mut c_void, plane: usize) -> *mut u8;
        fn CVPixelBufferGetBytesPerRowOfPlane(image: *mut c_void, plane: usize) -> usize;
        fn CVBufferSetAttachment(
            image: *mut c_void,
            key: *const c_void,
            value: *const c_void,
            mode: u32,
        );
        static kCVImageBufferYCbCrMatrixKey: *const c_void;
        static kCVImageBufferYCbCrMatrix_ITU_R_709_2: *const c_void;
        static kCVImageBufferYCbCrMatrix_ITU_R_2020: *const c_void;
    }

    #[test]
    fn decoded_native_frames_release_their_pixel_buffer_on_a_worker() {
        std::thread::spawn(|| {
            let mut image = std::ptr::null_mut();
            // SAFETY: The output is writable and the dimensions and format are valid.
            let result = unsafe {
                CVPixelBufferCreate(
                    std::ptr::null(),
                    4,
                    2,
                    u32::from_be_bytes(*b"420v"),
                    std::ptr::null(),
                    &mut image,
                )
            };
            assert_eq!(result, 0);
            assert!(!image.is_null());
            let pool = PixelPool::default();
            // SAFETY: The test owns the original +1 reference. Each iteration transfers
            // one additional reference to WebRTC, then drops the decoded frame.
            unsafe {
                assert_eq!(CVPixelBufferLockBaseAddress(image, 0), 0);
                let y_stride = CVPixelBufferGetBytesPerRowOfPlane(image, 0);
                let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(image, 1);
                CVPixelBufferGetBaseAddressOfPlane(image, 0).write_bytes(16, y_stride * 2);
                CVPixelBufferGetBaseAddressOfPlane(image, 1).write_bytes(128, uv_stride);
                assert_eq!(CVPixelBufferUnlockBaseAddress(image, 0), 0);
                let baseline = CFGetRetainCount(image);
                for _ in 0..16 {
                    CFRetain(image);
                    let native = NativeBuffer::from_cv_pixel_buffer(image);
                    let frame = VideoFrame::new(
                        VideoRotation::VideoRotation0,
                        Box::new(native) as Box<dyn VideoBuffer>,
                    );
                    let pixels = PixelFrame::decode(frame, &pool, true).unwrap();
                    assert!(pixels.copy_bgra(&mut [0; 32], 16));
                    drop(pixels);
                    assert_eq!(CFGetRetainCount(image), baseline);
                }
                CFRelease(image);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn apple_texture_and_portable_ffi_agree_on_real_cv_buffers() {
        for (fourcc, y, expected) in [(b"420f", 32, 32u8), (b"420v", 44, 33)] {
            let mut cv = std::ptr::null_mut();
            // SAFETY: CoreVideo allocates a 4x2 bi-planar buffer. Write its Y/UV rows
            // while locked, then transfer the owned buffer to WebRTC's native wrapper.
            let native = unsafe {
                assert_eq!(
                    CVPixelBufferCreate(
                        std::ptr::null(),
                        4,
                        2,
                        u32::from_be_bytes(*fourcc),
                        std::ptr::null(),
                        &mut cv
                    ),
                    0
                );
                let range = i32::from(fourcc == b"420f");
                CVBufferSetAttachment(
                    cv,
                    kCVImageBufferYCbCrMatrixKey,
                    kCVImageBufferYCbCrMatrix_ITU_R_2020,
                    1,
                );
                assert_eq!(nexdesk_cv_color(cv, true), 6 + range);
                CVBufferSetAttachment(
                    cv,
                    kCVImageBufferYCbCrMatrixKey,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                    1,
                );
                assert_eq!(nexdesk_cv_color(cv, true), 2 + range);
                assert_eq!(nexdesk_cv_color(cv, false), 4 + range);
                assert_eq!(CVPixelBufferLockBaseAddress(cv, 0), 0);
                let luma = CVPixelBufferGetBaseAddressOfPlane(cv, 0);
                let stride = CVPixelBufferGetBytesPerRowOfPlane(cv, 0);
                for row in 0..2 {
                    luma.add(row * stride).write_bytes(y, 4);
                }
                CVPixelBufferGetBaseAddressOfPlane(cv, 1)
                    .copy_from_nonoverlapping([128, 128, 100, 161].as_ptr(), 4);
                assert_eq!(CVPixelBufferUnlockBaseAddress(cv, 0), 0);
                NativeBuffer::from_cv_pixel_buffer(cv)
            };
            let frame = VideoFrame::new(
                VideoRotation::VideoRotation0,
                Box::new(native) as Box<dyn VideoBuffer>,
            );
            let pixels = PixelFrame::decode(frame, &PixelPool::default(), false).unwrap();
            assert!(pixels.color_conversion().contains("709"));
            assert_eq!(
                pixels.color_conversion().contains("全范围"),
                fourcc == b"420f"
            );
            let mut bgra = [99; 48];
            assert!(pixels.copy_bgra(&mut bgra, 24));
            assert!(bgra[0].abs_diff(expected) <= 1);
            assert_eq!(&bgra[16..24], &[99; 8]);
            let [r, g, b, a] = pixels.rgba[8..12] else {
                unreachable!()
            };
            assert_eq!(&bgra[8..12], &[b, g, r, a]);
        }
    }
}
