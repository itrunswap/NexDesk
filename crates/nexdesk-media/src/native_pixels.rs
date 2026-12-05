//! CPU conversion for the standalone media path and full-range Windows readback.
#[cfg(not(feature = "webrtc"))]
use crate::FrameSize;

#[cfg(not(feature = "webrtc"))]
pub(crate) fn bgra_to_nv12(
    (source, stride): (&[u8], u32),
    size: FrameSize,
    (y, ys): (&mut [u8], u32),
    (uv, uvs): (&mut [u8], u32),
) {
    let (width, height) = (size.width as usize, size.height as usize);
    let pixel = |x: usize, row: usize| {
        let at = row * stride as usize + x * 4;
        let (b, g, r) = (source[at], source[at + 1], source[at + 2]);
        (i32::from(r), i32::from(g), i32::from(b))
    };
    for row in 0..height {
        for x in 0..width {
            let (r, g, b) = pixel(x, row);
            y[row * ys as usize + x] = ((66 * r + 129 * g + 25 * b + 128) / 256 + 16) as u8;
        }
    }
    for row in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let a = pixel(x, row);
            let b = pixel((x + 1).min(width - 1), row);
            let c = pixel(x, (row + 1).min(height - 1));
            let d = pixel((x + 1).min(width - 1), (row + 1).min(height - 1));
            let r = a.0 + b.0 + c.0 + d.0;
            let g = a.1 + b.1 + c.1 + d.1;
            let b = a.2 + b.2 + c.2 + d.2;
            let at = row / 2 * uvs as usize + x;
            uv[at] = ((-38 * r - 74 * g + 112 * b + 512) >> 10).saturating_add(128) as u8;
            uv[at + 1] = ((112 * r - 94 * g - 18 * b + 512) >> 10).saturating_add(128) as u8;
        }
    }
}

#[cfg(not(feature = "webrtc"))]
pub(crate) fn downscale_bgra(
    pixels: &[u8],
    stride: u32,
    source: FrameSize,
    size: FrameSize,
    output: &mut [u8],
) {
    // Average each source area before chroma reduction to preserve thin text.
    for y in 0..size.height {
        let start_y = y * source.height / size.height;
        let end_y = ((y + 1) * source.height).div_ceil(size.height);
        for x in 0..size.width {
            let start_x = x * source.width / size.width;
            let end_x = ((x + 1) * source.width).div_ceil(size.width);
            let mut channels = [0u32; 3];
            for row in start_y..end_y {
                for column in start_x..end_x {
                    let at = (row * stride + column * 4) as usize;
                    for (sum, value) in channels.iter_mut().zip(&pixels[at..at + 3]) {
                        *sum += u32::from(*value);
                    }
                }
            }
            let count = (end_x - start_x) * (end_y - start_y);
            let at = ((y * size.width + x) * 4) as usize;
            for (dst, sum) in output[at..at + 3].iter_mut().zip(channels) {
                *dst = ((sum + count / 2) / count) as u8;
            }
            output[at + 3] = 255;
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn nv12_to_rgba(
    y: &[u8],
    uv: &[u8],
    width: usize,
    out: &mut [u8],
    color: crate::VideoColorSpace,
) {
    use crate::VideoColorSpace;
    let (black, luma_gain, r_v, g_u, g_v, b_u, shift) = match color {
        VideoColorSpace::Bt601Studio => (16, 298, 409, 100, 208, 516, 8),
        VideoColorSpace::Bt709Full => (0, 16_384, 25_802, 3_069, 7_670, 30_402, 14),
    };
    let channel = |value: i32| ((value + (1 << (shift - 1))) >> shift).clamp(0, 255) as u8;
    for (row, (luma, rgb)) in y
        .chunks_exact(width)
        .zip(out.chunks_exact_mut(width * 4))
        .enumerate()
    {
        let chroma = &uv[row / 2 * width..][..width];
        for (x, (y, dest)) in luma.iter().zip(rgb.chunks_exact_mut(4)).enumerate() {
            let y = (i32::from(*y) - black) * luma_gain;
            let u = i32::from(chroma[x & !1]) - 128;
            let v = i32::from(chroma[(x & !1) + 1]) - 128;
            dest.copy_from_slice(&[
                channel(y + r_v * v),
                channel(y - g_u * u - g_v * v),
                channel(y + b_u * u),
                255,
            ]);
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn i444_to_rgba(y: &[u8], u: &[u8], v: &[u8], rgba: &mut [u8]) {
    let channel = |value: i32| ((value + 8192) >> 14).clamp(0, 255) as u8;
    for (((&y, &u), &v), pixel) in y.iter().zip(u).zip(v).zip(rgba.chunks_exact_mut(4)) {
        let y = i32::from(y) << 14;
        let u = i32::from(u) - 128;
        let v = i32::from(v) - 128;
        pixel.copy_from_slice(&[
            channel(y + 25_802 * v),
            channel(y - 3_069 * u - 7_670 * v),
            channel(y + 30_402 * u),
            255,
        ]);
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use crate::VideoColorSpace;

    #[test]
    fn full_range_444_keeps_color_per_pixel() {
        let mut out = [0; 8];
        i444_to_rgba(&[54, 18], &[99, 255], &[255, 116], &mut out);
        for (pixel, rgb) in out.chunks_exact(4).zip([[255, 0, 0], [0, 0, 255]]) {
            assert!(pixel[..3].iter().zip(rgb).all(|(&a, b)| a.abs_diff(b) <= 2));
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn full_range_709_preserves_black_white_and_the_primary_colors() {
        for ([y, u, v], rgb) in [
            ([0, 128, 128], [0, 0, 0]),
            ([255, 128, 128], [255, 255, 255]),
            ([54, 99, 255], [255, 0, 0]),
            ([182, 30, 12], [0, 255, 0]),
            ([18, 255, 116], [0, 0, 255]),
        ] {
            let mut out = [0; 16];
            nv12_to_rgba(&[y; 4], &[u, v], 2, &mut out, VideoColorSpace::Bt709Full);
            for pixel in out.chunks_exact(4) {
                assert!(pixel[..3].iter().zip(rgb).all(|(&a, b)| a.abs_diff(b) <= 2));
                assert_eq!(pixel[3], 255);
            }
        }
    }
}
