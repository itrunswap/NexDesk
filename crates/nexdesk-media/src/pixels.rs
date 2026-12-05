use std::{ops::Deref, sync::Arc, time::Instant};

#[cfg(feature = "webrtc")]
use libwebrtc::video_frame::BoxVideoFrame;

#[cfg(feature = "webrtc")]
use crate::{MediaError, capture::valid_size};
#[cfg(feature = "webrtc")]
use std::sync::Mutex;

// Keep one idle allocation per viewer. Published frames and FFI leases retain
// exclusive ownership of their storage until their last reader drops it.
#[cfg(feature = "webrtc")]
#[derive(Clone, Default)]
pub(crate) struct PixelPool(Arc<Mutex<Option<Vec<u8>>>>);

#[cfg(feature = "webrtc")]
impl PixelPool {
    fn take(&self, len: usize) -> RgbaBytes {
        let reusable = self.0.lock().ok().and_then(|mut slot| slot.take());
        let mut bytes = reusable
            .filter(|bytes| bytes.capacity() >= len && bytes.capacity() <= 2 * len)
            .unwrap_or_else(|| vec![0; len]);
        bytes.resize(len, 0);
        RgbaBytes {
            bytes,
            pool: self.clone(),
        }
    }
}

#[cfg(feature = "webrtc")]
struct RgbaBytes {
    bytes: Vec<u8>,
    pool: PixelPool,
}

#[cfg(feature = "webrtc")]
impl Drop for RgbaBytes {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.pool.0.lock() {
            *slot = Some(std::mem::take(&mut self.bytes));
        }
    }
}

pub(crate) const EXACT_COLOR: &str = "RGB · 静止画面无损";

#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u32)]
pub enum VideoColorSpace {
    #[default]
    Bt601Studio = 0,
    Bt709Full = 1,
}

#[cfg(feature = "webrtc")]
struct DecodedPixels {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    bytes: RgbaBytes,
    #[cfg(target_os = "windows")]
    frame: BoxVideoFrame,
    #[cfg(target_os = "windows")]
    visible: crate::FrameSize,
    #[cfg(target_os = "macos")]
    native: crate::mac_pixels::DecodedFrame,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    portable: std::sync::OnceLock<RgbaBytes>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pool: PixelPool,
}

enum Storage {
    #[cfg(feature = "webrtc")]
    Video(DecodedPixels),
    Rgba(Arc<Vec<u8>>),
    #[cfg(target_os = "windows")]
    Windows(Box<crate::windows_decode::WindowsPixels>),
}

pub struct FramePixels(Storage);

impl Deref for FramePixels {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            Storage::Rgba(bytes) => bytes,
            #[cfg(feature = "webrtc")]
            Storage::Video(decoded) => decoded.bytes(),
            #[cfg(target_os = "windows")]
            Storage::Windows(decoded) => decoded.rgba(),
        }
    }
}

#[cfg(feature = "webrtc")]
impl DecodedPixels {
    fn bytes(&self) -> &[u8] {
        #[cfg(target_os = "macos")]
        {
            &self
                .portable
                .get_or_init(|| {
                    let stride = self.native.width() * 4;
                    let mut storage = self.pool.take((stride * self.native.height()) as usize);
                    self.native.convert(&mut storage.bytes, stride, true);
                    storage
                })
                .bytes
        }
        #[cfg(target_os = "windows")]
        {
            &self
                .portable
                .get_or_init(|| {
                    let width = self.frame.buffer.width();
                    let height = self.frame.buffer.height();
                    let stride = width * 4;
                    let mut storage = self.pool.take((stride * height) as usize);
                    crate::sdr::convert(&self.frame, &mut storage.bytes, stride, true);
                    trim_rgba(&mut storage.bytes, stride as usize, self.visible);
                    storage
                })
                .bytes
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            &self.bytes.bytes
        }
    }
}

pub struct PixelFrame {
    color: &'static str,
    pub rgba: FramePixels,
    pub width: u32,
    pub height: u32,
    pub decoded_at: Instant,
}

impl PixelFrame {
    #[cfg(target_os = "windows")]
    pub(crate) fn windows(decoded: crate::windows_decode::WindowsPixels) -> Self {
        let size = decoded.size();
        Self {
            color: if decoded.texture_444().is_some() {
                "YUV 4:4:4 · BT.709 全色域"
            } else {
                match decoded.color_space() {
                    VideoColorSpace::Bt601Studio => crate::sdr::NV12_COLOR,
                    VideoColorSpace::Bt709Full => "NV12 · BT.709 Full (0–255)",
                }
            },
            width: size.width,
            height: size.height,
            rgba: FramePixels(Storage::Windows(Box::new(decoded))),
            decoded_at: Instant::now(),
        }
    }

    #[cfg(target_os = "windows")]
    pub fn video_color_space(&self) -> VideoColorSpace {
        match &self.rgba.0 {
            Storage::Windows(pixels) => pixels.color_space(),
            _ => VideoColorSpace::Bt601Studio,
        }
    }

    pub(crate) fn exact(frame: crate::still::ExactFrame) -> Self {
        Self {
            color: EXACT_COLOR,
            width: frame.size.width,
            height: frame.size.height,
            rgba: FramePixels(Storage::Rgba(frame.rgba)),
            decoded_at: Instant::now(),
        }
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn decode(
        frame: BoxVideoFrame,
        pool: &PixelPool,
        #[cfg(target_os = "macos")] desktop_sdr: bool,
    ) -> Result<Self, MediaError> {
        let decoded_at = Instant::now();
        let width = frame.buffer.width();
        let height = frame.buffer.height();
        if !valid_size(width, height) {
            return Err(MediaError::InvalidFrame);
        }
        #[cfg(not(target_os = "macos"))]
        let color = crate::sdr::description(frame.buffer.buffer_type());
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let rgba = {
            let stride = width * 4;
            let mut bytes = pool.take((stride * height) as usize);
            crate::sdr::convert(&frame, &mut bytes.bytes, stride, true);
            DecodedPixels { bytes }
        };
        #[cfg(target_os = "windows")]
        let rgba = DecodedPixels {
            frame,
            visible: crate::FrameSize { width, height },
            portable: std::sync::OnceLock::new(),
            pool: pool.clone(),
        };
        #[cfg(target_os = "macos")]
        let rgba = DecodedPixels {
            native: crate::mac_pixels::DecodedFrame::new(frame, desktop_sdr),
            portable: std::sync::OnceLock::new(),
            pool: pool.clone(),
        };
        #[cfg(target_os = "macos")]
        let color = rgba.native.color_description();
        Ok(Self {
            color,
            rgba: FramePixels(Storage::Video(rgba)),
            width,
            height,
            decoded_at,
        })
    }

    #[cfg(target_os = "macos")]
    pub fn copy_bgra(&self, destination: &mut [u8], stride: u32) -> bool {
        if stride < self.width * 4
            || stride > i32::MAX as u32
            || (stride as usize)
                .checked_mul(self.height as usize)
                .is_none_or(|bytes| bytes > destination.len())
        {
            return false;
        }
        match &self.rgba.0 {
            #[cfg(feature = "webrtc")]
            Storage::Video(decoded) => decoded.native.convert(destination, stride, false),
            Storage::Rgba(bytes) => {
                let row = self.width as usize * 4;
                for (src, dst) in bytes
                    .chunks_exact(row)
                    .zip(destination.chunks_mut(stride as usize))
                {
                    for (rgba, bgra) in src.chunks_exact(4).zip(dst[..row].chunks_exact_mut(4)) {
                        bgra.copy_from_slice(&[rgba[2], rgba[1], rgba[0], 255]);
                    }
                }
            }
        }
        true
    }

    /// On success the caller owns one CoreVideo reference.
    #[cfg(target_os = "macos")]
    pub fn retain_nv12(&self) -> Option<(*const std::ffi::c_void, i32)> {
        match &self.rgba.0 {
            #[cfg(feature = "webrtc")]
            Storage::Video(decoded) => decoded.native.retain_nv12(),
            Storage::Rgba(_) => None,
        }
    }

    pub fn color_conversion(&self) -> &'static str {
        self.color
    }

    pub(crate) fn visible_extent(mut self, visible: crate::FrameSize) -> Self {
        if self.width == visible.width && self.height == visible.height {
            return self;
        }
        #[cfg(feature = "webrtc")]
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        if let Storage::Video(video) = &mut self.rgba.0 {
            trim_rgba(&mut video.bytes.bytes, self.width as usize * 4, visible);
        }
        #[cfg(target_os = "windows")]
        if let Storage::Windows(decoded) = &mut self.rgba.0 {
            decoded.set_visible(visible);
        }
        #[cfg(feature = "webrtc")]
        #[cfg(target_os = "windows")]
        if let Storage::Video(video) = &mut self.rgba.0 {
            video.visible = visible;
            video.portable.take();
        }
        #[cfg(target_os = "macos")]
        {
            let mut bytes = self.rgba.to_vec();
            trim_rgba(&mut bytes, self.width as usize * 4, visible);
            self.rgba = FramePixels(Storage::Rgba(Arc::new(bytes)));
        }
        self.width = visible.width;
        self.height = visible.height;
        self
    }

    /// Upload the decoder's original SDR planes to a native renderer. The
    /// lifetimes of all planes are tied to the same frame lease.
    #[cfg(target_os = "windows")]
    pub fn render_planes(&self) -> (u32, [(&[u8], u32); 3]) {
        let missing: (&[u8], u32) = (&[], 0);
        if let Storage::Windows(decoded) = &self.rgba.0 {
            let stride = decoded.size().width;
            if let Some(planes) = decoded.i444() {
                return (3, planes.map(|plane| (plane, stride)));
            }
            return match decoded.nv12() {
                Some((y, uv)) => (1, [(y, stride), (uv, stride), missing]),
                None => (1, [missing; 3]),
            };
        }
        #[cfg(feature = "webrtc")]
        if let Storage::Video(decoded) = &self.rgba.0 {
            let buffer = &decoded.frame.buffer;
            if let Some(image) = buffer.as_nv12() {
                let (y, uv) = image.data();
                let (ys, uvs) = image.strides();
                return (1, [(y, ys), (uv, uvs), missing]);
            }
            let planar = if let Some(image) = buffer.as_i420() {
                Some((2, image.data(), image.strides()))
            } else if let Some(image) = buffer.as_i444() {
                Some((3, image.data(), image.strides()))
            } else {
                buffer
                    .as_i422()
                    .map(|image| (4, image.data(), image.strides()))
            };
            if let Some((format, (y, u, v), (ys, us, vs))) = planar {
                return (format, [(y, ys), (u, us), (v, vs)]);
            }
        }
        (0, [(&self.rgba, self.width * 4), missing, missing])
    }

    #[cfg(target_os = "windows")]
    pub fn windows_texture(&self) -> Option<crate::WindowsTexture<'_>> {
        match &self.rgba.0 {
            Storage::Windows(decoded) => decoded.texture(),
            _ => None,
        }
    }

    #[cfg(target_os = "windows")]
    pub fn windows_texture_444(&self) -> Option<crate::Windows444Texture<'_>> {
        match &self.rgba.0 {
            Storage::Windows(decoded) => decoded.texture_444(),
            _ => None,
        }
    }

    /// A discretionary viewing filter. Work on a separate buffer so an active
    /// texture lease or a later reset to 100% always retains the original pixels.
    pub fn with_sharpness(&self, percent: u16) -> Self {
        let src = &*self.rgba;
        let mut dst = src.to_vec();
        let stride = self.width as usize * 4;
        let gain = (i32::from(percent.min(300)) - 100) * 32 / 100;
        if gain != 0 && self.width >= 3 && self.height >= 3 && !src.is_empty() {
            for y in 1..self.height as usize - 1 {
                let i = y * stride;
                let (up, row, down) = (
                    &src[i - stride..i],
                    &src[i..i + stride],
                    &src[i + stride..i + stride * 2],
                );
                let out = &mut dst[i..i + stride];
                for x in 4..stride - 4 {
                    let c = row[x];
                    let (l, r, t, b) = (row[x - 4], row[x + 4], up[x], down[x]);
                    let lo = c.min(l).min(r).min(t).min(b);
                    let hi = c.max(l).max(r).max(t).max(b);
                    let lap = 4 * i32::from(c)
                        - i32::from(l)
                        - i32::from(r)
                        - i32::from(t)
                        - i32::from(b);
                    let change = ((lap * gain) >> 8).clamp(-24, 24);
                    out[x] = (i32::from(c) + change).clamp(i32::from(lo), i32::from(hi)) as u8;
                }
            }
        }
        Self {
            rgba: FramePixels(Storage::Rgba(Arc::new(dst))),
            width: self.width,
            height: self.height,
            color: self.color,
            decoded_at: self.decoded_at,
        }
    }
}

pub(crate) fn trim_rgba(bytes: &mut Vec<u8>, pitch: usize, visible: crate::FrameSize) {
    let row = visible.width as usize * 4;
    if row != pitch {
        for y in 1..visible.height as usize {
            bytes.copy_within(y * pitch..y * pitch + row, y * row);
        }
    }
    bytes.truncate(row * visible.height as usize);
}

#[cfg(feature = "webrtc")]
#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_renderer_leases_original_i444_chroma_and_cropped_extent() {
        #[cfg(feature = "webrtc")]
        use libwebrtc::video_frame::{I444Buffer, VideoBuffer, VideoFrame, VideoRotation};
        let mut source = I444Buffer::new(8, 8);
        let (y, u, v) = source.data_mut();
        y.fill(128);
        u.fill(99);
        v.fill(161);
        let frame = VideoFrame::new(
            VideoRotation::VideoRotation0,
            Box::new(source) as Box<dyn VideoBuffer>,
        );
        let frame = PixelFrame::decode(frame, &PixelPool::default())
            .unwrap()
            .visible_extent(crate::FrameSize {
                width: 6,
                height: 7,
            });
        let (layout, [_, (u, stride), (v, _)]) = frame.render_planes();
        assert_eq!((layout, frame.width, frame.height), (3, 6, 7));
        assert!(stride >= 8);
        assert_eq!((u[3], v[3]), (99, 161));
        assert_eq!(frame.rgba.len(), 6 * 7 * 4); // CPU fallback remains available.
    }

    #[test]
    fn local_sharpness_preserves_source_and_bounds_edges() {
        let mut input = vec![255; 5 * 5 * 4];
        for (i, pixel) in input.chunks_exact_mut(4).enumerate() {
            let x = [21, 21, 80, 210, 210][i % 5];
            pixel.copy_from_slice(&[x, x, x, 255]);
        }
        let frame = PixelFrame::exact(crate::still::ExactFrame {
            size: crate::FrameSize {
                width: 5,
                height: 5,
            },
            id: 1,
            rgba: Arc::new(input.clone()),
        });
        let crisp = frame.with_sharpness(200);
        assert_ne!(crisp.rgba[48], input[48]);
        assert_eq!(&*frame.rgba, input.as_slice());
        assert_eq!(&*frame.with_sharpness(100).rgba, input.as_slice());
        assert!(
            crisp
                .rgba
                .chunks_exact(4)
                .all(|p| (21..=210).contains(&p[0]) && p[3] == 255)
        );
    }

    unsafe extern "C" {
        fn nexdesk_nv12_to_rgb(
            y: *const u8,
            ys: i32,
            uv: *const u8,
            uvs: i32,
            out: *mut u8,
            stride: i32,
            width: i32,
            height: i32,
            color: i32,
            rgba: bool,
        ) -> bool;
        fn nexdesk_planar_to_rgb(
            y: *const u8,
            ys: i32,
            u: *const u8,
            us: i32,
            v: *const u8,
            vs: i32,
            out: *mut u8,
            stride: i32,
            width: i32,
            height: i32,
            color: i32,
            rgba: bool,
            sampling: i32,
        );
    }

    fn color_chip(y: u8, u: u8, v: u8, color: i32, rgba: bool) -> [u8; 3] {
        let mut rgb = [0x55u8; 24];
        let mut planar = rgb;
        // SAFETY: Both conversions read a 2x2 image with one chroma pair,
        // writing two 8-byte rows in separate 12-byte-stride destinations.
        unsafe {
            assert!(nexdesk_nv12_to_rgb(
                [y; 4].as_ptr(),
                2,
                [u, v].as_ptr(),
                2,
                rgb.as_mut_ptr(),
                12,
                2,
                2,
                color,
                rgba
            ));
            nexdesk_planar_to_rgb(
                [y; 4].as_ptr(),
                2,
                &u,
                1,
                &v,
                1,
                planar.as_mut_ptr(),
                12,
                2,
                2,
                color,
                rgba,
                420,
            );
        }
        assert_eq!(rgb, planar);
        assert_eq!(rgb[3], 255);
        assert_eq!(&rgb[8..12], &[0x55; 4]);
        assert_eq!(&rgb[0..8], &rgb[12..20]);
        [rgb[0], rgb[1], rgb[2]]
    }

    #[test]
    fn grey_ramp_survives_full_and_video_range() {
        for color in 2..=7 {
            for level in [
                0u8, 8, 16, 24, 32, 48, 64, 96, 128, 160, 192, 216, 224, 235, 240, 248, 255,
            ] {
                let y = if color % 2 == 1 {
                    level
                } else {
                    (16 + (u16::from(level) * 219 + 127) / 255) as u8
                };
                assert!(
                    color_chip(y, 128, 128, color, true)
                        .iter()
                        .all(|&v| v.abs_diff(level) <= 2),
                    "matrix {color} grey {level}"
                );
            }
        }
    }

    #[test]
    fn color_matrices_match_sdr_equations_and_texture_channel_order() {
        for (color, kr, kb) in [(2, 0.299, 0.114), (4, 0.2126, 0.0722), (6, 0.2627, 0.0593)] {
            for full in [false, true] {
                let y = if full { 128.0 } else { 112.0 * 255.0 / 219.0 };
                let gain = if full { 1.0 } else { 255.0 / 224.0 };
                let red = y + 2.0 * (1.0 - kr) * 33.0 * gain;
                let blue = y - 2.0 * (1.0 - kb) * 28.0 * gain;
                let green = (y - kr * red - kb * blue) / (1.0 - kr - kb);
                let expected = [red, green, blue].map(|v: f64| v.round() as u8);
                let [r, g, b] = color_chip(128, 100, 161, color + i32::from(full), true);
                assert!(r.abs_diff(expected[0]) <= 2 && g.abs_diff(expected[1]) <= 2);
                // libyuv's fixed-point SIMD tables may cap the blue U multiplier
                // at 2.0. Both unlimited and capped SDK builds are supported.
                let capped_blue = (y - 28.0 * (2.0 * (1.0 - kb) * gain).min(2.0)).round() as u8;
                assert!(
                    (expected[2].saturating_sub(1)..=capped_blue.saturating_add(1)).contains(&b)
                );
                assert_eq!(
                    color_chip(128, 100, 161, color + i32::from(full), false),
                    [b, g, r]
                );
            }
        }
    }

    #[test]
    fn a_live_frame_cannot_be_recycled() {
        let pool = PixelPool::default();
        let mut first = pool.take(100);
        first.bytes.fill(2);
        let second = pool.take(100);
        let address = second.bytes.as_ptr();
        assert_ne!(address, first.bytes.as_ptr());
        drop(second);
        let mut reused = pool.take(100);
        assert_eq!(reused.bytes.as_ptr(), address);
        reused.bytes.fill(3);
        assert!(first.bytes.iter().all(|&byte| byte == 2));
    }
}
