use crate::bitmap::LockedBitmap;
use crate::interruption::Interruption;
use gif::{DecodeOptions, Decoder, DisposalMethod, Frame, Repeat};
use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JObject};
use jni::sys::{jboolean, jint, jintArray, jlong};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

type Pixel = [u8; 4];

struct Region {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

impl Region {
    fn new(frame: &Frame, width: usize, height: usize) -> Self {
        let left = usize::from(frame.left).min(width);
        let top = usize::from(frame.top).min(height);
        Self {
            left,
            top,
            width: usize::from(frame.width).min(width - left),
            height: usize::from(frame.height).min(height - top),
        }
    }

    fn rows(&self, stride: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
        (self.top..self.top + self.height).map(move |y| {
            let start = y * stride + self.left;
            start..start + self.width
        })
    }
}

struct GifDecoder {
    reader: Option<Decoder<Cursor<Vec<u8>>>>,
    width: u16,
    height: u16,
    info: Vec<jint>,
    canvas: Vec<Pixel>,
    saved: Vec<Pixel>,
    background: Pixel,
    previous: Option<(Region, DisposalMethod, bool)>,
    next: usize,
}

impl GifDecoder {
    fn open(bytes: Vec<u8>, interrupted: impl Fn() -> bool) -> Option<Self> {
        // Scan metadata without expanding the LZW blocks. Decoding starts at the first requested frame.
        let mut options = DecodeOptions::new();
        options.skip_frame_decoding(true);
        let mut header = options.read_info(bytes.as_slice()).ok()?;
        let width = header.width();
        let height = header.height();
        if width == 0 || height == 0 || u32::from(width) * u32::from(height) > i32::MAX as u32 / 4 {
            return None;
        }
        let loops = match header.repeat() {
            Repeat::Infinite => 0,
            Repeat::Finite(n) => i32::from(n.max(1)),
        };
        let background = header
            .bg_color()
            .and_then(|index| {
                let rgb = header.global_palette()?.get(index * 3..index * 3 + 3)?;
                Some([rgb[0], rgb[1], rgb[2], 255])
            })
            .unwrap_or_default();
        let mut info = vec![i32::from(width), i32::from(height), loops];
        while let Some(frame) = header.next_frame_info().ok()? {
            if interrupted() || frame.width == 0 || frame.height == 0 {
                return None;
            }
            info.try_reserve(1).ok()?;
            info.push(i32::from(frame.delay) * 10);
        }
        if info.len() == 3 {
            return None;
        }
        drop(header);
        let reader = Decoder::new(Cursor::new(bytes)).ok()?;
        Some(Self {
            reader: Some(reader),
            width,
            height,
            info,
            background,
            canvas: Vec::new(),
            saved: Vec::new(),
            previous: None,
            next: 0,
        })
    }

    fn render(&mut self, index: usize, interrupted: impl Fn() -> bool) -> Option<()> {
        if index >= self.info.len() - 3 || interrupted() {
            return None;
        }
        if self.next > index + 1 {
            let mut input = self.reader.take()?.into_inner().into_inner();
            input.set_position(0);
            self.reader = Some(Decoder::new(input).ok()?);
            self.canvas.fill([0; 4]);
            self.previous = None;
            self.next = 0;
        }
        let width = usize::from(self.width);
        let height = usize::from(self.height);
        if self.canvas.is_empty() {
            self.canvas.try_reserve_exact(width * height).ok()?;
            self.canvas.resize(width * height, [0; 4]);
        }
        let reader = self.reader.as_mut()?;
        while self.next <= index {
            if interrupted() {
                return None;
            }
            // A failure partway through a frame must rewind the stream on the next request.
            let current = self.next;
            self.next = usize::MAX;
            let frame = reader.read_next_frame().ok()??;
            let region = Region::new(frame, width, height);
            let dispose = frame.dispose;
            let transparent = frame.transparent;
            let stride = usize::from(frame.width);
            if let Some((last, method, had_transparency)) = self.previous.take() {
                match method {
                    DisposalMethod::Background => {
                        let color = if had_transparency {
                            [0; 4]
                        } else {
                            self.background
                        };
                        for row in last.rows(width) {
                            self.canvas[row].fill(color);
                        }
                    }
                    DisposalMethod::Previous => {
                        for (y, row) in last.rows(width).enumerate() {
                            let start = y * last.width;
                            self.canvas[row]
                                .copy_from_slice(&self.saved[start..start + last.width]);
                        }
                    }
                    _ => {}
                }
            }
            if dispose == DisposalMethod::Previous {
                self.saved.clear();
                self.saved.try_reserve(region.width * region.height).ok()?;
                for row in region.rows(width) {
                    self.saved.extend_from_slice(&self.canvas[row]);
                }
            }
            let mut colors = [[0u8; 4]; 256];
            for (color, rgb) in colors
                .iter_mut()
                .zip(reader.palette().ok()?.chunks_exact(3))
            {
                *color = [rgb[0], rgb[1], rgb[2], 255];
            }
            if let Some(index) = transparent {
                colors[usize::from(index)] = [0; 4];
            }
            let frame = reader.current_frame_info()?;
            for (y, row) in region.rows(width).enumerate() {
                if y % 64 == 0 && interrupted() {
                    return None;
                }
                let start = y * stride;
                let pixels = frame.buffer.get(start..start + region.width)?;
                for (pixel, &idx) in self.canvas[row].iter_mut().zip(pixels) {
                    let color = colors[usize::from(idx)];
                    if color[3] != 0 {
                        *pixel = color;
                    }
                }
            }
            self.previous = Some((region, dispose, transparent.is_some()));
            self.next = current + 1;
        }
        Some(())
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_t8rin_trickle_GifDecoder_nativeOpen(
    mut env: JNIEnv,
    _class: JClass,
    data: JByteArray,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let check = Interruption::new(&mut env).ok()?;
        if check.throw(&mut env) {
            return None;
        }
        let decoder = GifDecoder::open(env.convert_byte_array(data).ok()?, || check.is_requested());
        if check.throw(&mut env) {
            return None;
        }
        Some(Box::into_raw(Box::new(decoder?)) as jlong)
    }))
    .ok()
    .flatten()
    .unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_t8rin_trickle_GifDecoder_nativeInfo(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
) -> jintArray {
    let decoder = unsafe { &*(handle as *const GifDecoder) };
    let Ok(array) = env.new_int_array(decoder.info.len() as jint) else {
        return std::ptr::null_mut();
    };
    if env.set_int_array_region(&array, 0, &decoder.info).is_err() {
        return std::ptr::null_mut();
    }
    array.into_raw()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_t8rin_trickle_GifDecoder_nativeRenderFrame(
    mut env: JNIEnv,
    _object: JObject,
    handle: jlong,
    index: jint,
    output: JObject,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let check = Interruption::new(&mut env).ok()?;
        let decoder = unsafe { &mut *(handle as *mut GifDecoder) };
        let result = decoder.render(index as usize, || check.is_requested());
        if check.throw(&mut env) {
            return None;
        }
        result?;
        let mut bitmap = LockedBitmap::new(&env, &output, decoder.width, decoder.height).ok()?;
        bitmap.write_rgba(decoder.canvas.as_flattened())
    }))
    .ok()
    .flatten()
    .is_some() as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_t8rin_trickle_GifDecoder_nativeClose(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if handle != 0 {
        unsafe { drop(Box::from_raw(handle as *mut GifDecoder)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gif::Encoder;
    use std::borrow::Cow;

    fn animation(transparent_background: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut enc = Encoder::new(
                &mut bytes,
                3,
                1,
                &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
            )
            .unwrap();
            enc.set_repeat(Repeat::Finite(4)).unwrap();
            for (left, color, dispose) in [
                (0, 1, DisposalMethod::Keep),
                (1, 2, DisposalMethod::Previous),
                (2, 3, DisposalMethod::Background),
                (0, 2, DisposalMethod::Keep),
            ] {
                enc.write_frame(&Frame {
                    width: 1,
                    height: 1,
                    left,
                    delay: 40000,
                    dispose,
                    transparent: (transparent_background || dispose != DisposalMethod::Background)
                        .then_some(0),
                    buffer: Cow::Owned(vec![color]),
                    ..Frame::default()
                })
                .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn preserves_disposal_and_delays_on_skips_and_rewind() {
        let mut decoder = GifDecoder::open(animation(true), || false).unwrap();
        assert_eq!(decoder.info, [3, 1, 4, 400000, 400000, 400000, 400000]);
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let blue = [0, 0, 255, 255];
        let clear = [0; 4];
        decoder.render(2, || false).unwrap();
        assert_eq!(decoder.canvas, [red, clear, blue]);
        decoder.render(3, || false).unwrap();
        assert_eq!(decoder.canvas, [green, clear, clear]);
        decoder.render(1, || false).unwrap();
        assert_eq!(decoder.canvas, [red, green, clear]);
    }

    #[test]
    fn background_is_defined_by_the_disposed_frame() {
        let mut decoder = GifDecoder::open(animation(false), || false).unwrap();
        decoder.render(3, || false).unwrap();
        assert_eq!(decoder.canvas[2], [0, 0, 0, 255]);
    }

    #[test]
    fn rejects_invalid_input_and_recovers_after_interruption() {
        assert!(GifDecoder::open(b"GIF89a".to_vec(), || false).is_none());
        assert!(GifDecoder::open(animation(true), || true).is_none());
        let mut decoder = GifDecoder::open(animation(true), || false).unwrap();
        assert!(decoder.render(4, || false).is_none());
        let calls = std::cell::Cell::new(0);
        assert!(
            decoder
                .render(2, || {
                    calls.set(calls.get() + 1);
                    calls.get() == 3
                })
                .is_none()
        );
        decoder.render(0, || false).unwrap();
        assert_eq!(decoder.canvas[0], [255, 0, 0, 255]);
    }
}
