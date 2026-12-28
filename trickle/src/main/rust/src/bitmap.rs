use jhm17::rgb_to_ycbcr;
use jni::JNIEnv;
use jni::objects::JObject;
use jni::sys::{JNIEnv as RawEnv, jobject};
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr::NonNull;

use crate::interruption::Interruption;

#[repr(C)]
struct BitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

#[cfg_attr(target_os = "android", link(name = "jnigraphics"))]
unsafe extern "C" {
    fn AndroidBitmap_getInfo(env: *mut RawEnv, bitmap: jobject, info: *mut BitmapInfo) -> i32;
    fn AndroidBitmap_lockPixels(env: *mut RawEnv, bitmap: jobject, pixels: *mut *mut c_void)
    -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut RawEnv, bitmap: jobject) -> i32;
}

const ALPHA_MASK: u32 = 3;
const ALPHA_PREMUL: u32 = 0;

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Rgba8888,
    Rgb565,
    Alpha8,
    RgbaF16,
    Rgba1010102,
}

impl Format {
    fn from_android(value: i32) -> Result<Self, String> {
        match value {
            1 => Ok(Self::Rgba8888),
            4 => Ok(Self::Rgb565),
            8 => Ok(Self::Alpha8),
            9 => Ok(Self::RgbaF16),
            10 => Ok(Self::Rgba1010102),
            _ => Err(format!("Unsupported bitmap format: {value}")),
        }
    }

    fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Alpha8 => 1,
            Self::Rgb565 => 2,
            Self::Rgba8888 | Self::Rgba1010102 => 4,
            Self::RgbaF16 => 8,
        }
    }

    fn read_rgb(self, pixel: &[u8], premultiplied: bool) -> [u8; 3] {
        match self {
            Self::Rgba8888 => [pixel[0], pixel[1], pixel[2]].map(|value| {
                if premultiplied {
                    unpremultiply(value as u32, pixel[3] as u32, 255) as u8
                } else {
                    value
                }
            }),
            Self::Rgb565 => {
                let value = u16::from_le_bytes([pixel[0], pixel[1]]);
                let r = ((value >> 11) & 31) as u8;
                let g = ((value >> 5) & 63) as u8;
                let b = (value & 31) as u8;
                [
                    (r << 3) | (r >> 2),
                    (g << 2) | (g >> 4),
                    (b << 3) | (b >> 2),
                ]
            }
            Self::Alpha8 => [0; 3],
            Self::RgbaF16 => {
                let read =
                    |offset| half_to_float(u16::from_le_bytes([pixel[offset], pixel[offset + 1]]));
                let alpha = if premultiplied { read(6) } else { 1.0 };
                [read(0), read(2), read(4)].map(|value| {
                    if alpha <= 0.0 {
                        0
                    } else {
                        ((value / alpha).clamp(0.0, 1.0) * 255.0).round() as u8
                    }
                })
            }
            Self::Rgba1010102 => {
                let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
                let alpha = value >> 30;
                [0, 10, 20].map(|shift| {
                    let channel = (value >> shift) & 1023;
                    let channel = if premultiplied {
                        unpremultiply(channel, alpha, 3).min(1023)
                    } else {
                        channel
                    };
                    ((channel * 255 + 511) / 1023) as u8
                })
            }
        }
    }
}

pub(crate) struct LockedBitmap {
    env: *mut RawEnv,
    bitmap: jobject,
    pixels: NonNull<u8>,
    info: BitmapInfo,
    format: Format,
    row_bytes: usize,
    length: usize,
}

impl LockedBitmap {
    pub(crate) fn new(
        env: &JNIEnv,
        bitmap: &JObject,
        width: u16,
        height: u16,
    ) -> Result<Self, String> {
        let env = env.get_raw();
        let bitmap = bitmap.as_raw();
        let mut info = MaybeUninit::uninit();
        if unsafe { AndroidBitmap_getInfo(env, bitmap, info.as_mut_ptr()) } != 0 {
            return Err("AndroidBitmap_getInfo failed".into());
        }
        let info = unsafe { info.assume_init() };
        let format = Format::from_android(info.format)?;
        let row_bytes = usize::from(width) * format.bytes_per_pixel();
        let stride = info.stride as usize;
        if info.width != u32::from(width) || info.height != u32::from(height) || stride < row_bytes
        {
            return Err("Invalid bitmap dimensions or stride".into());
        }
        let length = stride
            .checked_mul(usize::from(height) - 1)
            .and_then(|offset| offset.checked_add(row_bytes))
            .filter(|&length| length <= isize::MAX as usize)
            .ok_or("Bitmap is too large")?;
        let mut pixels = std::ptr::null_mut();
        if unsafe { AndroidBitmap_lockPixels(env, bitmap, &mut pixels) } != 0 {
            return Err("AndroidBitmap_lockPixels failed".into());
        }
        let Some(pixels) = NonNull::new(pixels.cast()) else {
            unsafe { AndroidBitmap_unlockPixels(env, bitmap) };
            return Err("Bitmap has no pixels".into());
        };
        Ok(Self {
            env,
            bitmap,
            pixels,
            info,
            format,
            row_bytes,
            length,
        })
    }

    pub(crate) fn write_rgba(&mut self, rgba: &[u8]) -> Option<()> {
        if self.format != Format::Rgba8888
            || rgba.len() != self.row_bytes * self.info.height as usize
        {
            return None;
        }
        let stride = self.info.stride as usize;
        for (y, row) in rgba.chunks_exact(self.row_bytes).enumerate() {
            // new() validated the row width and the last byte against the locked bitmap's stride.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    row.as_ptr(),
                    self.pixels.as_ptr().add(y * stride),
                    row.len(),
                );
            }
        }
        Some(())
    }

    pub(crate) fn packed_rgba(&self) -> Option<&[u8]> {
        if self.format != Format::Rgba8888 || self.info.stride as usize != self.row_bytes {
            return None;
        }
        let pixels = self.bytes();
        (!self.premultiplied() || pixels.chunks_exact(4).all(|pixel| pixel[3] == 255))
            .then_some(pixels)
    }

    pub(crate) fn read_rgb(
        &self,
        grayscale: bool,
        interruption: &Interruption,
    ) -> Result<Vec<u8>, String> {
        let channels = if grayscale { 1 } else { 3 };
        let length = (self.info.width as usize)
            .checked_mul(self.info.height as usize)
            .and_then(|length| length.checked_mul(channels))
            .ok_or("Bitmap is too large")?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(length)
            .map_err(|error| error.to_string())?;
        let premultiplied = self.premultiplied();
        let bytes = self.bytes();
        for y in 0..self.info.height as usize {
            interruption.check()?;
            let start = y * self.info.stride as usize;
            for pixel in
                bytes[start..start + self.row_bytes].chunks_exact(self.format.bytes_per_pixel())
            {
                let [r, g, b] = self.format.read_rgb(pixel, premultiplied);
                if grayscale {
                    output.push(rgb_to_ycbcr(r, g, b).0);
                } else {
                    output.extend_from_slice(&[r, g, b]);
                }
            }
        }
        Ok(output)
    }

    fn premultiplied(&self) -> bool {
        self.info.flags & ALPHA_MASK == ALPHA_PREMUL
    }

    fn bytes(&self) -> &[u8] {
        // Android keeps this buffer valid until the matching unlock in Drop.
        unsafe { std::slice::from_raw_parts(self.pixels.as_ptr(), self.length) }
    }
}

impl Drop for LockedBitmap {
    fn drop(&mut self) {
        unsafe { AndroidBitmap_unlockPixels(self.env, self.bitmap) };
    }
}

fn unpremultiply(value: u32, alpha: u32, max_alpha: u32) -> u32 {
    if alpha == 0 {
        0
    } else {
        (value * max_alpha + alpha / 2) / alpha
    }
}

fn half_to_float(bits: u16) -> f32 {
    let sign = (u32::from(bits) & 0x8000) << 16;
    let exponent = u32::from(bits >> 10) & 31;
    let fraction = u32::from(bits & 1023);
    match exponent {
        0 => fraction as f32 / 16_777_216.0 * if sign == 0 { 1.0 } else { -1.0 },
        31 => f32::from_bits(sign | 0x7F80_0000 | (fraction << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | (fraction << 13)),
    }
}
