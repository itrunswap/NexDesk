//! Thread-affine Media Foundation decoder for complete, authenticated access
//! units. Decoded surfaces can outlive the decoder and move to the raster thread.

use std::{
    ffi::c_void,
    marker::PhantomData,
    ptr::{self, NonNull},
    rc::Rc,
    sync::OnceLock,
};

use crate::{FrameSize, MediaError, PixelFrame, VideoColorSpace};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum WindowsCodec {
    H264 = 1,
    Hevc = 2,
    Av1 = 3,
}

pub(crate) fn native_codecs() -> Vec<crate::Codec> {
    use crate::Codec;
    // Capability probes are independent of paired sessions and stop before
    // decoding untrusted data. Actual sessions recheck the decoder at their size.
    static CODECS: OnceLock<Vec<Codec>> = OnceLock::new();
    CODECS
        .get_or_init(|| {
            let size = FrameSize {
                width: 1920,
                height: 1080,
            };
            let mut codecs = vec![Codec::H264];
            for (format, codec) in [
                (WindowsCodec::Hevc, Codec::Hevc),
                (WindowsCodec::Av1, Codec::Av1),
            ] {
                if WindowsDecoder::open(format, size, 60, true)
                    .is_ok_and(|decoder| decoder.hardware())
                {
                    codecs.push(codec);
                }
            }
            codecs
        })
        .clone()
}

#[repr(C)]
#[derive(Default)]
struct NativeFrame {
    lease: *mut c_void,
    texture: *mut c_void,
    subresource: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    decode_us: u32,
    timestamp_us: i64,
}

#[repr(C)]
#[derive(Default)]
struct Native444Frame {
    lease: *mut c_void,
    planes: [*mut c_void; 3],
    width: u32,
    height: u32,
    decode_us: u32,
    timestamp_us: i64,
}

unsafe extern "C" {
    fn nexdesk_mf_decode_open_with_color(
        codec: u32,
        width: u32,
        height: u32,
        fps: u32,
        device: *mut c_void,
        prefer_hardware: u32,
        color_space: u32,
    ) -> *mut c_void;
    fn nexdesk_mf_decode_push(
        decoder: *mut c_void,
        bytes: *const u8,
        length: usize,
        timestamp_us: i64,
        key_frame: u32,
        output: *mut NativeFrame,
    ) -> i32;
    fn nexdesk_mf_decode_close(decoder: *mut c_void);
    fn nexdesk_mf_decode_hardware(decoder: *const c_void) -> u32;
    fn nexdesk_mf_decoded_release(lease: *mut c_void);
    fn nexdesk_mf_decoded_copy_nv12(lease: *const c_void, output: *mut u8, length: usize) -> i32;
    fn nexdesk_nvdec_444_probe() -> i32;
    fn nexdesk_nvdec_444_open(width: u32, height: u32, device: *mut c_void) -> *mut c_void;
    fn nexdesk_nvdec_444_push(
        handle: *mut c_void,
        bytes: *const u8,
        length: usize,
        timestamp_us: i64,
        key_frame: u32,
        output: *mut Native444Frame,
    ) -> i32;
    fn nexdesk_nvdec_444_close(handle: *mut c_void);
    fn nexdesk_nvdec_444_release(lease: *mut c_void);
    fn nexdesk_nvdec_444_copy(lease: *const c_void, output: *mut u8, length: usize) -> i32;
}

pub(crate) fn supports_444() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    // SAFETY: The probe exclusively owns the driver objects it creates.
    *SUPPORTED.get_or_init(|| unsafe { nexdesk_nvdec_444_probe() != 0 })
}

pub enum DecodeOutput {
    MoreInput,
    NeedsKeyFrame,
    /// The input was consumed and this output picture could not obtain a surface.
    SurfaceBusy {
        timestamp_us: i64,
    },
    Frame {
        frame: PixelFrame,
        timestamp_us: i64,
        decode_us: u32,
        /// Submit the same access unit again if the decoder emitted older output first.
        consumed: bool,
    },
}

pub struct WindowsDecoder {
    handle: NonNull<c_void>,
    color_space: VideoColorSpace,
    chroma_444: bool,
    _thread_affine: PhantomData<Rc<()>>,
}

impl WindowsDecoder {
    pub fn hardware(&self) -> bool {
        // SAFETY: The decoder is live and cannot leave its owning thread.
        self.chroma_444 || unsafe { nexdesk_mf_decode_hardware(self.handle.as_ptr()) != 0 }
    }
    /// Creates a decoder on a dedicated MTA worker. Without a renderer device
    /// the default hardware adapter is tried when `prefer_hardware` is true.
    pub fn open(
        codec: WindowsCodec,
        size: FrameSize,
        fps: u32,
        prefer_hardware: bool,
    ) -> Result<Self, MediaError> {
        // SAFETY: A null device asks the native adapter to choose its own device.
        unsafe { Self::open_on(codec, size, fps, prefer_hardware, ptr::null_mut()) }
    }

    /// # Safety
    /// `device` must be null or a live ID3D11Device interface pointer for the
    /// entire call. The decoder takes its own COM reference.
    pub unsafe fn open_on(
        codec: WindowsCodec,
        size: FrameSize,
        fps: u32,
        prefer_hardware: bool,
        device: *mut c_void,
    ) -> Result<Self, MediaError> {
        // SAFETY: The original caller owns the device for the duration of this open.
        unsafe {
            Self::open_with_color(
                codec,
                size,
                fps,
                prefer_hardware,
                device,
                VideoColorSpace::Bt601Studio,
            )
        }
    }

    pub(crate) fn open_native(
        codec: WindowsCodec,
        size: FrameSize,
        color_space: VideoColorSpace,
        chroma_444: bool,
    ) -> Result<Self, MediaError> {
        if chroma_444 {
            if codec != WindowsCodec::Hevc || color_space != VideoColorSpace::Bt709Full {
                return Err(MediaError::CodecUnavailable);
            }
            // SAFETY: Null requests a device on the decoder's current thread.
            let handle =
                unsafe { nexdesk_nvdec_444_open(size.width, size.height, ptr::null_mut()) };
            return Ok(Self {
                handle: NonNull::new(handle).ok_or(MediaError::CodecUnavailable)?,
                color_space,
                chroma_444,
                _thread_affine: PhantomData,
            });
        }
        // SAFETY: A null device selects the default adapter on this worker.
        unsafe { Self::open_with_color(codec, size, 60, true, ptr::null_mut(), color_space) }
    }

    unsafe fn open_with_color(
        codec: WindowsCodec,
        size: FrameSize,
        fps: u32,
        prefer_hardware: bool,
        device: *mut c_void,
        color_space: VideoColorSpace,
    ) -> Result<Self, MediaError> {
        // SAFETY: Device authority is established by the caller. Scalar bounds
        // are checked by the native decoder before allocating a transform.
        let handle = unsafe {
            nexdesk_mf_decode_open_with_color(
                codec as u32,
                size.width,
                size.height,
                fps,
                device,
                u32::from(prefer_hardware),
                color_space as u32,
            )
        };
        Ok(Self {
            handle: NonNull::new(handle).ok_or(MediaError::CodecUnavailable)?,
            color_space,
            chroma_444: false,
            _thread_affine: PhantomData,
        })
    }

    pub fn push(
        &mut self,
        access_unit: &[u8],
        timestamp_us: i64,
        key_frame: bool,
    ) -> Result<DecodeOutput, MediaError> {
        let mut native = NativeFrame::default();
        let mut planes = None;
        // SAFETY: This decoder remains on its opening thread. Native code
        // copies the access unit before returning and initializes the output.
        let result = unsafe {
            if self.chroma_444 {
                let mut decoded = Native444Frame::default();
                let status = nexdesk_nvdec_444_push(
                    self.handle.as_ptr(),
                    access_unit.as_ptr(),
                    access_unit.len(),
                    timestamp_us,
                    u32::from(key_frame),
                    &mut decoded,
                );
                // NEXDESK_DECODE_SURFACE_BUSY retires an output timestamp.
                if status == 3 {
                    return Ok(DecodeOutput::SurfaceBusy {
                        timestamp_us: decoded.timestamp_us,
                    });
                }
                if !decoded.lease.is_null() {
                    let [Some(y), Some(u), Some(v)] = decoded.planes.map(NonNull::new) else {
                        nexdesk_nvdec_444_release(decoded.lease);
                        return Err(MediaError::DecodeFailed);
                    };
                    planes = Some([y, u, v]);
                    native = NativeFrame {
                        lease: decoded.lease,
                        width: decoded.width,
                        height: decoded.height,
                        timestamp_us: decoded.timestamp_us,
                        decode_us: decoded.decode_us,
                        ..NativeFrame::default()
                    };
                }
                status
            } else {
                nexdesk_mf_decode_push(
                    self.handle.as_ptr(),
                    access_unit.as_ptr(),
                    access_unit.len(),
                    timestamp_us,
                    u32::from(key_frame),
                    &mut native,
                )
            }
        };
        if !native.lease.is_null() {
            let (timestamp_us, decode_us) = (native.timestamp_us, native.decode_us);
            let frame = PixelFrame::windows(WindowsPixels {
                visible: FrameSize {
                    width: native.width,
                    height: native.height,
                },
                frame: native,
                planes,
                color_space: self.color_space,
                portable: OnceLock::new(),
                rgba: OnceLock::new(),
            });
            return Ok(DecodeOutput::Frame {
                frame,
                timestamp_us,
                decode_us,
                consumed: result == 1,
            });
        }
        match result {
            0 => Ok(DecodeOutput::MoreInput),
            -2 => Ok(DecodeOutput::NeedsKeyFrame),
            _ => Err(MediaError::DecodeFailed),
        }
    }
}

impl Drop for WindowsDecoder {
    fn drop(&mut self) {
        // SAFETY: The unique handle cannot leave its owning thread.
        unsafe {
            if self.chroma_444 {
                nexdesk_nvdec_444_close(self.handle.as_ptr());
            } else {
                nexdesk_mf_decode_close(self.handle.as_ptr());
            }
        }
    }
}

pub(crate) struct WindowsPixels {
    frame: NativeFrame,
    planes: Option<[NonNull<c_void>; 3]>,
    visible: FrameSize,
    color_space: VideoColorSpace,
    portable: OnceLock<Option<Box<[u8]>>>,
    rgba: OnceLock<Box<[u8]>>,
}

// SAFETY: The native lease owns an immutable MF output sample and its device.
// The device's immediate context is D3D multithread protected. CPU access is
// serialized by OnceLock, and the texture borrower must honor the GPU fence.
unsafe impl Send for WindowsPixels {}
// SAFETY: Same immutable lease and single CPU initialization as for Send.
unsafe impl Sync for WindowsPixels {}

pub struct WindowsTexture<'a> {
    /// Borrowed ID3D11Texture2D. Hold the originating PixelFrame through GPU completion.
    pub texture: NonNull<c_void>,
    pub subresource: u32,
    pub x: u32,
    pub y: u32,
    _frame: PhantomData<&'a WindowsPixels>,
}

pub struct Windows444Texture<'a> {
    /// Borrowed ID3D11Texture2D objects. Hold the PixelFrame until GPU completion.
    pub planes: [NonNull<c_void>; 3],
    _frame: PhantomData<&'a WindowsPixels>,
}

impl WindowsPixels {
    pub(crate) fn texture_444(&self) -> Option<Windows444Texture<'_>> {
        self.planes.map(|planes| Windows444Texture {
            planes,
            _frame: PhantomData,
        })
    }

    pub(crate) fn color_space(&self) -> VideoColorSpace {
        self.color_space
    }

    pub(crate) fn size(&self) -> FrameSize {
        FrameSize {
            width: self.frame.width,
            height: self.frame.height,
        }
    }

    pub(crate) fn set_visible(&mut self, visible: FrameSize) {
        self.visible = visible;
        self.rgba.take();
    }

    pub(crate) fn texture(&self) -> Option<WindowsTexture<'_>> {
        Some(WindowsTexture {
            texture: NonNull::new(self.frame.texture)?,
            subresource: self.frame.subresource,
            x: self.frame.x,
            y: self.frame.y,
            _frame: PhantomData,
        })
    }

    pub(crate) fn nv12(&self) -> Option<(&[u8], &[u8])> {
        if self.planes.is_some() {
            return None;
        }
        let luma = self.frame.width as usize * self.frame.height as usize;
        let bytes = self.portable.get_or_init(|| {
            let mut bytes = vec![0; luma + luma / 2].into_boxed_slice();
            // SAFETY: The frame lease stays alive and the output has room
            // for the full visible NV12 frame, as rechecked in C++.
            let copied = unsafe {
                nexdesk_mf_decoded_copy_nv12(self.frame.lease, bytes.as_mut_ptr(), bytes.len())
            };
            (copied == 1).then_some(bytes)
        });
        Some(bytes.as_deref()?.split_at(luma))
    }

    pub(crate) fn i444(&self) -> Option<[&[u8]; 3]> {
        self.planes?;
        let luma = self.frame.width as usize * self.frame.height as usize;
        let bytes = self.portable.get_or_init(|| {
            let mut bytes = vec![0; luma * 3].into_boxed_slice();
            // SAFETY: The originating lease stays alive throughout the readback.
            let copied = unsafe {
                nexdesk_nvdec_444_copy(self.frame.lease, bytes.as_mut_ptr(), bytes.len())
            };
            (copied == 1).then_some(bytes)
        });
        let (y, chroma) = bytes.as_deref()?.split_at(luma);
        let (u, v) = chroma.split_at(luma);
        Some([y, u, v])
    }

    pub(crate) fn rgba(&self) -> &[u8] {
        self.rgba.get_or_init(|| {
            if let Some([y, u, v]) = self.i444() {
                let mut rgba = vec![0; y.len() * 4];
                crate::native_pixels::i444_to_rgba(y, u, v, &mut rgba);
                crate::pixels::trim_rgba(&mut rgba, self.frame.width as usize * 4, self.visible);
                return rgba.into_boxed_slice();
            }
            let Some((y, uv)) = self.nv12() else {
                return Box::default();
            };
            let mut rgba = vec![0; y.len() * 4];
            let width = self.frame.width as i32;
            #[cfg(feature = "webrtc")]
            if self.color_space == VideoColorSpace::Bt601Studio {
                // SAFETY: Native validation enforces even, tightly packed NV12 dimensions.
                let ok = unsafe {
                    crate::sdr::nexdesk_nv12_to_rgb(
                        y.as_ptr(),
                        width,
                        uv.as_ptr(),
                        width,
                        rgba.as_mut_ptr(),
                        width * 4,
                        width,
                        self.frame.height as i32,
                        2,
                        true,
                    )
                };
                if !ok {
                    return Box::default();
                }
                crate::pixels::trim_rgba(&mut rgba, width as usize * 4, self.visible);
                return rgba.into_boxed_slice();
            }
            crate::native_pixels::nv12_to_rgba(y, uv, width as usize, &mut rgba, self.color_space);
            crate::pixels::trim_rgba(&mut rgba, width as usize * 4, self.visible);
            rgba.into_boxed_slice()
        })
    }
}

impl Drop for WindowsPixels {
    fn drop(&mut self) {
        // SAFETY: This is the only owner of the originating native frame lease.
        unsafe {
            if self.planes.is_some() {
                nexdesk_nvdec_444_release(self.frame.lease);
            } else {
                nexdesk_mf_decoded_release(self.frame.lease);
            }
        }
    }
}
