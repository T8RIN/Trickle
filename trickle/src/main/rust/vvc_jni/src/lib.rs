#[path = "../../interruption.rs"]
mod interruption;

use interruption::Interruption;
use std::sync::Arc;

#[cfg(target_os = "android")]
#[link(name = "jnigraphics")]
unsafe extern "C" {}

use garnetash::{
    BitDepth, ChromaFormat, Cicp, ColorMetadata, ContentLightLevel, DecodedImage, EncodeConfig,
    ImageMetadata, MatrixCoefficients, Orientation, Primaries, TransferFunction, decode,
    decode_266, encode_rgba8, encode_rgba8_266, encode_rgba8_with_alpha, encode_rgba10,
    encode_rgba10_266, encode_rgba10_with_alpha, encode_rgba12, encode_rgba12_266,
    encode_rgba12_with_alpha,
};
use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JObject, JValue};
use jni::sys::{JNI_TRUE, jboolean, jbyteArray, jint, jobject};

#[repr(C)]
struct AndroidBitmapInfo {
    width: u32,
    height: u32,
    stride: u32,
    format: i32,
    flags: u32,
}

const ANDROID_BITMAP_FORMAT_RGBA_8888: i32 = 1;
const RAW_VVC: jint = 0;
const SCALE_MODE_FILL: jint = 1;

unsafe extern "C" {
    fn AndroidBitmap_getInfo(
        env: *mut jni::sys::JNIEnv,
        bitmap: jni::sys::jobject,
        info: *mut AndroidBitmapInfo,
    ) -> i32;
    fn AndroidBitmap_lockPixels(
        env: *mut jni::sys::JNIEnv,
        bitmap: jni::sys::jobject,
        pixels: *mut *mut std::ffi::c_void,
    ) -> i32;
    fn AndroidBitmap_unlockPixels(env: *mut jni::sys::JNIEnv, bitmap: jni::sys::jobject) -> i32;
}

fn throw(env: &mut JNIEnv, message: &str) {
    let _ = env.throw_new("java/lang/IllegalArgumentException", message);
}

fn jbool(value: jboolean) -> bool {
    value == JNI_TRUE
}

fn bit_depth(value: jint) -> Result<BitDepth, String> {
    match value {
        8 => Ok(BitDepth::Eight),
        10 => Ok(BitDepth::Ten),
        12 => Ok(BitDepth::Twelve),
        _ => Err(format!("Unsupported bit depth: {value}")),
    }
}

fn chroma(value: jint) -> Result<ChromaFormat, String> {
    match value {
        0 => Ok(ChromaFormat::Monochrome),
        1 => Ok(ChromaFormat::Yuv420),
        2 => Ok(ChromaFormat::Yuv422),
        3 => Ok(ChromaFormat::Yuv444),
        _ => Err(format!("Unsupported chroma format: {value}")),
    }
}

fn orientation(value: jint) -> Orientation {
    Orientation::from_exif(value as u16)
}

fn optional_bytes(env: &mut JNIEnv, array: &JByteArray) -> Result<Option<Vec<u8>>, String> {
    let bytes = env.convert_byte_array(array).map_err(|e| e.to_string())?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

fn box_bounds(data: &[u8], offset: usize, limit: usize) -> Option<(usize, usize)> {
    let size = u32::from_be_bytes(data.get(offset..offset + 4)?.try_into().ok()?) as usize;
    let header_size = if size == 1 { 16 } else { 8 };
    let size = if size == 0 {
        limit.checked_sub(offset)?
    } else if size == 1 {
        usize::try_from(u64::from_be_bytes(
            data.get(offset + 8..offset + 16)?.try_into().ok()?,
        ))
        .ok()?
    } else {
        size
    };
    let end = offset.checked_add(size)?;
    (size >= header_size && end <= limit).then_some((offset + header_size, end))
}

fn find_box(data: &[u8], start: usize, end: usize, box_type: &[u8; 4]) -> Option<usize> {
    let mut offset = start;
    while offset + 8 <= end {
        let (_, box_end) = box_bounds(data, offset, end)?;
        if data.get(offset + 4..offset + 8)? == box_type {
            return Some(offset);
        }
        offset = box_end;
    }
    None
}

fn normalize_heif_for_garnetash(mut heif: Vec<u8>) -> Vec<u8> {
    let Some(meta) = find_box(&heif, 0, heif.len(), b"meta") else {
        return heif;
    };
    let Some((meta_payload, meta_end)) = box_bounds(&heif, meta, heif.len()) else {
        return heif;
    };
    let Some(iloc) = find_box(&heif, meta_payload + 4, meta_end, b"iloc") else {
        return heif;
    };
    let Some((iloc_payload, _)) = box_bounds(&heif, iloc, meta_end) else {
        return heif;
    };
    let version = heif.get(iloc_payload).copied().unwrap_or_default();
    let sizes_index = iloc_payload + 5;
    let sizes = heif.get(sizes_index).copied().unwrap_or_default();
    let base_offset_size = sizes >> 4;
    let index_size = sizes & 0x0f;

    if version == 1 && index_size == 0 && base_offset_size <= 13 {
        // Garnetash parses iloc v0. Treat v1's two-byte construction_method as
        // part of the ignored base offset so the remaining entry layout aligns.
        heif[iloc_payload] = 0;
        heif[sizes_index] = (base_offset_size + 2) << 4;
    }
    heif
}

unsafe fn read_bitmap(
    env: &mut JNIEnv,
    bitmap: &JObject,
    convert_to_srgb: bool,
    interruption: &Interruption,
) -> Result<(Vec<u8>, u32, u32), String> {
    let raw_env = env.get_raw();
    let raw_bitmap = bitmap.as_raw();
    let mut info = AndroidBitmapInfo {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        flags: 0,
    };
    if unsafe { AndroidBitmap_getInfo(raw_env, raw_bitmap, &mut info) } < 0 {
        return Err("AndroidBitmap_getInfo failed".to_string());
    }
    if convert_to_srgb {
        let width = info.width as jint;
        let row = env.new_int_array(width).map_err(|e| e.to_string())?;
        let mut argb = vec![0; width as usize];
        let mut rgba = Vec::with_capacity(width as usize * info.height as usize * 4);
        for y in 0..info.height {
            interruption.check()?;
            env.call_method(
                bitmap,
                "getPixels",
                "([IIIIIII)V",
                &[
                    JValue::Object(row.as_ref()), JValue::Int(0), JValue::Int(width),
                    JValue::Int(0), JValue::Int(y as jint), JValue::Int(width), JValue::Int(1),
                ],
            )
            .map_err(|e| e.to_string())?;
            env.get_int_array_region(&row, 0, &mut argb).map_err(|e| e.to_string())?;
            for &pixel in &argb {
                let pixel = pixel as u32;
                let alpha = pixel >> 24;
                rgba.extend_from_slice(&[
                    ((((pixel >> 16) & 255) * alpha + 127) / 255) as u8,
                    ((((pixel >> 8) & 255) * alpha + 127) / 255) as u8,
                    (((pixel & 255) * alpha + 127) / 255) as u8,
                    alpha as u8,
                ]);
            }
        }
        return Ok((rgba, info.width, info.height));
    }
    if info.format != ANDROID_BITMAP_FORMAT_RGBA_8888 {
        return Err(format!("Unsupported bitmap format: {}", info.format));
    }

    let mut pixels_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    if unsafe { AndroidBitmap_lockPixels(raw_env, raw_bitmap, &mut pixels_ptr) } < 0 {
        return Err("AndroidBitmap_lockPixels failed".to_string());
    }

    let row_bytes = info.width as usize * 4;
    let mut rgba = Vec::with_capacity(row_bytes * info.height as usize);
    for y in 0..info.height as usize {
        if interruption.is_requested() {
            unsafe { AndroidBitmap_unlockPixels(raw_env, raw_bitmap) };
            return Err("Encoding interrupted".into());
        }
        let row = unsafe {
            std::slice::from_raw_parts(
                (pixels_ptr as *const u8).add(y * info.stride as usize),
                row_bytes,
            )
        };
        rgba.extend_from_slice(row);
    }
    if unsafe { AndroidBitmap_unlockPixels(raw_env, raw_bitmap) } < 0 {
        return Err("AndroidBitmap_unlockPixels failed".to_string());
    }
    Ok((rgba, info.width, info.height))
}

fn widen(samples: &[u8], max: u16) -> Vec<u16> {
    samples
        .iter()
        .map(|&sample| (sample as u32 * max as u32 / 255) as u16)
        .collect()
}

fn has_transparency(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4).any(|pixel| pixel[3] != u8::MAX)
}

fn encode_bitmap(
    rgba: &[u8],
    width: u32,
    height: u32,
    cfg: &EncodeConfig,
    container: jint,
    preserve_alpha: bool,
) -> Result<Vec<u8>, String> {
    let encode_alpha = preserve_alpha && has_transparency(rgba);
    if container == RAW_VVC && encode_alpha {
        return Err(
            "A raw VVC stream cannot preserve alpha; use HEIF or disable alpha".to_string(),
        );
    }
    let result = match (cfg.bit_depth, container, encode_alpha) {
        (BitDepth::Eight, RAW_VVC, _) => encode_rgba8_266(rgba, width, height, cfg),
        (BitDepth::Eight, _, false) => encode_rgba8(rgba, width, height, cfg),
        (BitDepth::Eight, _, true) => encode_rgba8_with_alpha(rgba, width, height, cfg),
        (BitDepth::Ten, RAW_VVC, _) => encode_rgba10_266(&widen(rgba, 1023), width, height, cfg),
        (BitDepth::Ten, _, false) => encode_rgba10(&widen(rgba, 1023), width, height, cfg),
        (BitDepth::Ten, _, true) => {
            encode_rgba10_with_alpha(&widen(rgba, 1023), width, height, cfg)
        }
        (BitDepth::Twelve, RAW_VVC, _) => encode_rgba12_266(&widen(rgba, 4095), width, height, cfg),
        (BitDepth::Twelve, _, false) => encode_rgba12(&widen(rgba, 4095), width, height, cfg),
        (BitDepth::Twelve, _, true) => {
            encode_rgba12_with_alpha(&widen(rgba, 4095), width, height, cfg)
        }
    };
    result.map_err(|e| format!("VVC encode failed: {e}"))
}

fn sample(data: &[u8], index: usize, bytes_per_sample: usize) -> u16 {
    if bytes_per_sample == 1 {
        data[index] as u16
    } else {
        let offset = index * 2;
        u16::from_le_bytes([data[offset], data[offset + 1]])
    }
}

fn decoded_rgba(image: &DecodedImage, interruption: &Interruption) -> Result<Vec<u8>, String> {
    let width = image.width as usize;
    let height = image.height as usize;
    let bytes_per_sample = if image.bit_depth == BitDepth::Eight {
        1
    } else {
        2
    };
    let max = image.bit_depth.max_val() as i32;
    let y_len = width * height * bytes_per_sample;
    let alpha = image.alpha_plane();
    let mut rgba = vec![0u8; width * height * 4];

    if image.chroma == ChromaFormat::Monochrome {
        for index in 0..width * height {
            if index & 1023 == 0 {
                interruption.check()?;
            }
            let value =
                (sample(&image.planes[..y_len], index, bytes_per_sample) as i32 * 255 / max) as u8;
            let dst = index * 4;
            rgba[dst..dst + 3].fill(value);
            rgba[dst + 3] = alpha
                .map(|plane| {
                    (sample(plane.data, index, plane.bytes_per_sample) as i32 * 255 / max) as u8
                })
                .unwrap_or(255);
        }
        return Ok(rgba);
    }

    let sub_w = image.chroma.sub_w();
    let sub_h = image.chroma.sub_h();
    let chroma_width = width.div_ceil(sub_w);
    let chroma_height = height.div_ceil(sub_h);
    let chroma_len = chroma_width * chroma_height * bytes_per_sample;
    let cb = &image.planes[y_len..y_len + chroma_len];
    let cr = &image.planes[y_len + chroma_len..y_len + 2 * chroma_len];
    let neutral = 1i32 << (image.bit_depth.bits() - 1);

    for y in 0..height {
        interruption.check()?;
        for x in 0..width {
            let index = y * width + x;
            let chroma_index = (y / sub_h) * chroma_width + x / sub_w;
            let luma = sample(&image.planes[..y_len], index, bytes_per_sample) as i32;
            let cb = sample(cb, chroma_index, bytes_per_sample) as i32 - neutral;
            let cr = sample(cr, chroma_index, bytes_per_sample) as i32 - neutral;
            let r = luma + ((11485 * cr + 4096) >> 13);
            let g = luma - ((2819 * cb + 5850 * cr + 4096) >> 13);
            let b = luma + ((14516 * cb + 4096) >> 13);
            let dst = index * 4;
            rgba[dst] = (r.clamp(0, max) * 255 / max) as u8;
            rgba[dst + 1] = (g.clamp(0, max) * 255 / max) as u8;
            rgba[dst + 2] = (b.clamp(0, max) * 255 / max) as u8;
            rgba[dst + 3] = alpha
                .map(|plane| {
                    (sample(plane.data, index, plane.bytes_per_sample) as i32 * 255 / max) as u8
                })
                .unwrap_or(255);
        }
    }
    Ok(rgba)
}

fn oriented_rgba(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    orientation: Orientation,
    interruption: &Interruption,
) -> (Vec<u8>, u32, u32) {
    if orientation == Orientation::Normal {
        return (rgba, width, height);
    }

    let swaps_dimensions = matches!(
        orientation,
        Orientation::Transpose
            | Orientation::Rotate90
            | Orientation::Transverse
            | Orientation::Rotate270
    );
    let (output_width, output_height) = if swaps_dimensions {
        (height, width)
    } else {
        (width, height)
    };
    let mut output = vec![0u8; rgba.len()];

    for y in 0..output_height {
        if interruption.is_requested() {
            break;
        }
        for x in 0..output_width {
            let (source_x, source_y) = match orientation {
                Orientation::Normal => (x, y),
                Orientation::FlipH => (width - 1 - x, y),
                Orientation::Rotate180 => (width - 1 - x, height - 1 - y),
                Orientation::FlipV => (x, height - 1 - y),
                Orientation::Transpose => (y, x),
                Orientation::Rotate90 => (y, height - 1 - x),
                Orientation::Transverse => (width - 1 - y, height - 1 - x),
                Orientation::Rotate270 => (width - 1 - y, x),
            };
            let source = (source_y * width + source_x) as usize * 4;
            let destination = (y * output_width + x) as usize * 4;
            output[destination..destination + 4].copy_from_slice(&rgba[source..source + 4]);
        }
    }
    (output, output_width, output_height)
}

fn bilinear_sample(rgba: &[u8], width: u32, height: u32, x: f32, y: f32) -> [u8; 4] {
    let x = x.clamp(0.0, width.saturating_sub(1) as f32);
    let y = y.clamp(0.0, height.saturating_sub(1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let offsets = [
        (y0 * width + x0) as usize * 4,
        (y0 * width + x1) as usize * 4,
        (y1 * width + x0) as usize * 4,
        (y1 * width + x1) as usize * 4,
    ];
    let mut pixel = [0u8; 4];
    for channel in 0..4 {
        let top =
            rgba[offsets[0] + channel] as f32 * (1.0 - fx) + rgba[offsets[1] + channel] as f32 * fx;
        let bottom =
            rgba[offsets[2] + channel] as f32 * (1.0 - fx) + rgba[offsets[3] + channel] as f32 * fx;
        pixel[channel] = (top * (1.0 - fy) + bottom * fy).round() as u8;
    }
    pixel
}

fn sampled_rgba(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    requested_width: u32,
    requested_height: u32,
    scale_mode: jint,
    interruption: Option<&Interruption>,
) -> (Vec<u8>, u32, u32) {
    if requested_width == 0 || requested_height == 0 {
        return (rgba, width, height);
    }

    let scale_x = requested_width as f32 / width as f32;
    let scale_y = requested_height as f32 / height as f32;
    let scale = if scale_mode == SCALE_MODE_FILL {
        scale_x.max(scale_y)
    } else {
        scale_x.min(scale_y)
    };
    let (output_width, output_height, crop_x, crop_y) = if scale_mode == SCALE_MODE_FILL {
        (
            requested_width,
            requested_height,
            (width as f32 - requested_width as f32 / scale) * 0.5,
            (height as f32 - requested_height as f32 / scale) * 0.5,
        )
    } else {
        (
            (width as f32 * scale).round().max(1.0) as u32,
            (height as f32 * scale).round().max(1.0) as u32,
            0.0,
            0.0,
        )
    };

    if output_width == width && output_height == height && crop_x == 0.0 && crop_y == 0.0 {
        return (rgba, width, height);
    }

    let mut output = vec![0u8; output_width as usize * output_height as usize * 4];
    for y in 0..output_height {
        if interruption.is_some_and(Interruption::is_requested) {
            break;
        }
        for x in 0..output_width {
            let source_x = crop_x + (x as f32 + 0.5) / scale - 0.5;
            let source_y = crop_y + (y as f32 + 0.5) / scale - 0.5;
            let pixel = bilinear_sample(&rgba, width, height, source_x, source_y);
            let destination = (y * output_width + x) as usize * 4;
            output[destination..destination + 4].copy_from_slice(&pixel);
        }
    }
    (output, output_width, output_height)
}

unsafe fn create_bitmap(
    env: &mut JNIEnv,
    rgba: &[u8],
    width: u32,
    height: u32,
    display_p3: bool,
    interruption: &Interruption,
) -> Result<jobject, String> {
    let config = env
        .get_static_field(
            "android/graphics/Bitmap$Config",
            "ARGB_8888",
            "Landroid/graphics/Bitmap$Config;",
        )
        .and_then(|value| value.l())
        .map_err(|e| e.to_string())?;
    let sdk_int = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
        .and_then(|value| value.i())
        .map_err(|e| e.to_string())?;
    let width_arg = JValue::Int(width as jint);
    let height_arg = JValue::Int(height as jint);
    let config_arg = JValue::Object(&config);
    let bitmap = if display_p3 && sdk_int >= 26 {
        let named = env
            .get_static_field(
                "android/graphics/ColorSpace$Named",
                "DISPLAY_P3",
                "Landroid/graphics/ColorSpace$Named;",
            )
            .and_then(|value| value.l())
            .map_err(|e| e.to_string())?;
        let color_space = env
            .call_static_method(
                "android/graphics/ColorSpace",
                "get",
                "(Landroid/graphics/ColorSpace$Named;)Landroid/graphics/ColorSpace;",
                &[JValue::Object(&named)],
            )
            .and_then(|value| value.l())
            .map_err(|e| e.to_string())?;
        env.call_static_method(
            "android/graphics/Bitmap",
            "createBitmap",
            "(IILandroid/graphics/Bitmap$Config;ZLandroid/graphics/ColorSpace;)Landroid/graphics/Bitmap;",
            &[width_arg, height_arg, config_arg, JValue::Bool(JNI_TRUE), JValue::Object(&color_space)],
        )
    } else {
        env.call_static_method(
            "android/graphics/Bitmap",
            "createBitmap",
            "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;",
            &[width_arg, height_arg, config_arg],
        )
    }
    .and_then(|value| value.l())
    .map_err(|e| e.to_string())?;

    let raw_env = env.get_raw();
    let raw_bitmap = bitmap.as_raw();
    let mut info = AndroidBitmapInfo {
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        flags: 0,
    };
    if unsafe { AndroidBitmap_getInfo(raw_env, raw_bitmap, &mut info) } < 0 {
        return Err("AndroidBitmap_getInfo failed for decoded bitmap".to_string());
    }

    let mut pixels_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    if unsafe { AndroidBitmap_lockPixels(raw_env, raw_bitmap, &mut pixels_ptr) } < 0 {
        return Err("AndroidBitmap_lockPixels failed for decoded bitmap".to_string());
    }
    let row_bytes = width as usize * 4;
    for y in 0..height as usize {
        if interruption.is_requested() {
            unsafe { AndroidBitmap_unlockPixels(raw_env, raw_bitmap) };
            return Err("VVC decoding interrupted".into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(
                rgba.as_ptr().add(y * row_bytes),
                (pixels_ptr as *mut u8).add(y * info.stride as usize),
                row_bytes,
            );
        }
    }
    if unsafe { AndroidBitmap_unlockPixels(raw_env, raw_bitmap) } < 0 {
        return Err("AndroidBitmap_unlockPixels failed for decoded bitmap".to_string());
    }
    Ok(bitmap.into_raw())
}

fn to_java_bytes(env: &mut JNIEnv, bytes: &[u8]) -> Result<jbyteArray, String> {
    env.byte_array_from_slice(bytes)
        .map(JByteArray::into_raw)
        .map_err(|e| e.to_string())
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn Java_com_t8rin_trickle_VvcEncoder_encodeNative(
    mut env: JNIEnv,
    _class: JClass,
    bitmap: JObject,
    quality: jint,
    lossless: jboolean,
    chroma_value: jint,
    bit_depth_value: jint,
    threads: jint,
    rdoq: jboolean,
    aq: jboolean,
    mtt: jboolean,
    lfnst: jboolean,
    dep_quant: jboolean,
    mts: jboolean,
    dual_tree: jboolean,
    cclm: jboolean,
    deblock: jboolean,
    container: jint,
    preserve_alpha: jboolean,
    has_cicp: jboolean,
    primaries: jint,
    transfer: jint,
    matrix: jint,
    full_range: jboolean,
    icc_profile: JByteArray,
    convert_to_srgb: jboolean,
    orientation_value: jint,
    max_cll: jint,
    max_fall: jint,
    exif: JByteArray,
) -> jbyteArray {
    let interruption = match Interruption::new(&mut env) {
        Ok(value) => Arc::new(value),
        Err(error) => {
            if !env.exception_check().unwrap_or(true) {
                throw(&mut env, &error.to_string());
            }
            return std::ptr::null_mut();
        }
    };
    let result = (|| -> Result<Vec<u8>, String> {
        interruption.check()?;
        let (rgba, width, height) = unsafe { read_bitmap(&mut env, &bitmap, jbool(convert_to_srgb), &interruption) }?;
        let mut color = ColorMetadata::default();
        if jbool(has_cicp) {
            color.cicp = Some(Cicp {
                primaries: Primaries::from_u16(primaries as u16),
                transfer: TransferFunction::from_u16(transfer as u16),
                matrix: MatrixCoefficients::from_u16(matrix as u16),
                full_range: jbool(full_range),
            });
        }
        color.icc = optional_bytes(&mut env, &icc_profile)?;

        let mut metadata = ImageMetadata::new().with_orientation(orientation(orientation_value));
        if max_cll >= 0 && max_fall >= 0 {
            metadata.content_light_level = Some(ContentLightLevel::new(
                max_cll.clamp(0, u16::MAX as jint) as u16,
                max_fall.clamp(0, u16::MAX as jint) as u16,
            ));
        }
        metadata.exif = optional_bytes(&mut env, &exif)?;

        let cfg = EncodeConfig::new()
            .with_quality(quality.clamp(1, 100) as u8)
            .with_lossless(jbool(lossless))
            .with_chroma(chroma(chroma_value)?)
            .with_bit_depth(bit_depth(bit_depth_value)?)
            .with_threads(threads.max(0) as usize)
            .with_rdoq(jbool(rdoq))
            .with_aq(jbool(aq))
            .with_mtt(jbool(mtt))
            .with_lfnst(jbool(lfnst))
            .with_dep_quant(jbool(dep_quant))
            .with_mts(jbool(mts))
            .with_dual_tree(jbool(dual_tree))
            .with_cclm(jbool(cclm))
            .with_deblocking(jbool(deblock))
            .with_color(color)
            .with_metadata(metadata);
        let check = Arc::clone(&interruption);
        let bytes = garnetash::with_cancel_check(
            move || check.is_requested(),
            || encode_bitmap(&rgba, width, height, &cfg, container, jbool(preserve_alpha)),
        )?;
        interruption.check()?;
        Ok(bytes)
    })();

    match result.and_then(|bytes| to_java_bytes(&mut env, &bytes)) {
        Ok(array) => array,
        Err(error) => {
            if !interruption.throw(&mut env) {
                throw(&mut env, &error);
            }
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_com_t8rin_trickle_VvcDecoder_decodeNative(
    mut env: JNIEnv,
    _class: JClass,
    encoded: JByteArray,
    container: jint,
    scaled_width: jint,
    scaled_height: jint,
    scale_mode: jint,
    apply_orientation: jboolean,
) -> jobject {
    let interruption = match Interruption::new(&mut env) {
        Ok(check) => Arc::new(check),
        Err(_) => return std::ptr::null_mut(),
    };
    let result = (|| -> Result<jobject, String> {
        interruption.check()?;
        let encoded = env
            .convert_byte_array(&encoded)
            .map_err(|e| e.to_string())?;
        let check = Arc::clone(&interruption);
        let image = garnetash::with_cancel_check(
            move || check.is_requested(),
            || if container == RAW_VVC {
                decode_266(&encoded)
            } else {
                decode(&normalize_heif_for_garnetash(encoded))
            },
        )
        .map_err(|e| format!("VVC decode failed: {e}"))?;
        interruption.check()?;
        let rgba = decoded_rgba(&image, &interruption)?;
        let (rgba, width, height) = if jbool(apply_orientation) {
            oriented_rgba(rgba, image.width, image.height, image.orientation, &interruption)
        } else {
            (rgba, image.width, image.height)
        };
        interruption.check()?;
        let (rgba, width, height) = sampled_rgba(
            rgba,
            width,
            height,
            scaled_width.max(0) as u32,
            scaled_height.max(0) as u32,
            scale_mode,
            Some(&interruption),
        );
        interruption.check()?;
        let display_p3 = image.color.cicp.is_some_and(|cicp| {
            cicp.primaries == Primaries::from_u16(12) && cicp.transfer == TransferFunction::Srgb
        });
        unsafe { create_bitmap(&mut env, &rgba, width, height, display_p3, &interruption) }
    })();

    if interruption.throw(&mut env) {
        return std::ptr::null_mut();
    }
    match result {
        Ok(bitmap) => bitmap,
        Err(error) => {
            throw(&mut env, &error);
            std::ptr::null_mut()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        (0..width * height)
            .flat_map(|index| {
                [
                    (index % 251) as u8,
                    (index * 3 % 251) as u8,
                    (index * 7 % 251) as u8,
                    alpha,
                ]
            })
            .collect()
    }

    #[test]
    fn opaque_heif_does_not_create_alpha_item() {
        let pixels = rgba(9, 11, u8::MAX);
        let encoded = encode_bitmap(
            &pixels,
            9,
            11,
            &EncodeConfig::new().with_lossless(true),
            1,
            true,
        )
        .unwrap();
        let decoded = decode(&encoded).unwrap();

        assert_eq!((decoded.width, decoded.height), (9, 11));
        assert!(decoded.alpha.is_none());
    }

    #[test]
    fn transparent_heif_round_trips_alpha_at_odd_dimensions() {
        let pixels = rgba(9, 11, 127);
        let encoded = encode_bitmap(
            &pixels,
            9,
            11,
            &EncodeConfig::new().with_lossless(true),
            1,
            true,
        )
        .unwrap();
        let decoded = decode(&encoded).unwrap();

        assert_eq!((decoded.width, decoded.height), (9, 11));
        assert_eq!(
            decoded.alpha_plane().unwrap().data,
            vec![127; 9 * 11].as_slice()
        );
    }

    #[test]
    fn image_toolbox_opaque_dimensions_round_trip() {
        let pixels = vec![u8::MAX; 593 * 791 * 4];
        let encoded = encode_bitmap(&pixels, 593, 791, &EncodeConfig::new(), 1, true).unwrap();
        let decoded = decode(&encoded).unwrap();

        assert_eq!((decoded.width, decoded.height), (593, 791));
        assert!(decoded.alpha.is_none());
    }

    #[test]
    fn opaque_raw_vvc_accepts_preserve_alpha() {
        let pixels = rgba(8, 8, u8::MAX);
        let encoded = encode_bitmap(
            &pixels,
            8,
            8,
            &EncodeConfig::new().with_lossless(true),
            RAW_VVC,
            true,
        )
        .unwrap();
        let decoded = decode_266(&encoded).unwrap();

        assert_eq!((decoded.width, decoded.height), (8, 8));
    }

    #[test]
    fn sampled_fit_and_fill_have_expected_dimensions() {
        let source = rgba(8, 4, u8::MAX);
        let (_, fit_width, fit_height) = sampled_rgba(source.clone(), 8, 4, 4, 4, 0, None);
        let (_, fill_width, fill_height) = sampled_rgba(source, 8, 4, 4, 4, SCALE_MODE_FILL, None);

        assert_eq!((fit_width, fit_height), (4, 2));
        assert_eq!((fill_width, fill_height), (4, 4));
    }

    #[test]
    fn heif_iloc_version_one_is_normalized_for_decode() {
        let pixels = rgba(8, 8, u8::MAX);
        let encoded = encode_bitmap(
            &pixels,
            8,
            8,
            &EncodeConfig::new().with_lossless(true),
            1,
            false,
        )
        .unwrap();
        let version_one = iloc_version_one(encoded);

        assert!(decode(&version_one).is_err());
        let decoded = decode(&normalize_heif_for_garnetash(version_one)).unwrap();
        assert_eq!((decoded.width, decoded.height), (8, 8));
    }

    fn iloc_version_one(mut heif: Vec<u8>) -> Vec<u8> {
        let meta = find_box(&heif, 0, heif.len(), b"meta").unwrap();
        let (meta_payload, meta_end) = box_bounds(&heif, meta, heif.len()).unwrap();
        let iloc = find_box(&heif, meta_payload + 4, meta_end, b"iloc").unwrap();
        let (iloc_payload, _) = box_bounds(&heif, iloc, meta_end).unwrap();
        let item = iloc_payload + 8;
        let extent_offset = u32::from_be_bytes(heif[item + 6..item + 10].try_into().unwrap());

        heif.splice(item + 2..item + 2, [0, 0]);
        heif[iloc_payload] = 1;
        let iloc_size = u32::from_be_bytes(heif[iloc..iloc + 4].try_into().unwrap()) + 2;
        heif[iloc..iloc + 4].copy_from_slice(&iloc_size.to_be_bytes());
        let meta_size = u32::from_be_bytes(heif[meta..meta + 4].try_into().unwrap()) + 2;
        heif[meta..meta + 4].copy_from_slice(&meta_size.to_be_bytes());
        heif[item + 8..item + 12].copy_from_slice(&(extent_offset + 2).to_be_bytes());
        heif
    }
}
