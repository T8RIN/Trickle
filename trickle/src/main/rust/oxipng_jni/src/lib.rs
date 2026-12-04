#[path = "../../interruption.rs"]
mod interruption;

use interruption::Interruption;
use std::sync::Arc;

use jni::objects::{JByteArray, JClass};
use jni::sys::{jboolean, jbyteArray, jint, jlong, JNI_TRUE};
use jni::JNIEnv;
use oxipng::{Options, StripChunks};
use std::num::NonZeroU64;

fn throw(env: &mut JNIEnv, msg: &str) {
    let _ = env.throw_new("java/lang/RuntimeException", msg);
}

fn build_options(
    level: jint,
    strip_all: jboolean,
    fix_errors: jboolean,
    force: jboolean,
    interlace: jint,
    timeout_ms: jlong,
    use_zopfli: jboolean,
) -> Options {
    let mut opts = Options::from_preset(level.clamp(0, 6) as u8);

    if use_zopfli == JNI_TRUE {
        use oxipng::{Deflater, ZopfliOptions};
        use std::num::NonZeroUsize;
        opts.deflater = Deflater::Zopfli(ZopfliOptions {
            iteration_count: NonZeroU64::try_from(NonZeroUsize::new(15).unwrap()).unwrap(),
            ..Default::default()
        });
    }

    opts.strip = if strip_all == JNI_TRUE {
        StripChunks::Keep(
            [*b"iCCP", *b"sRGB", *b"gAMA", *b"cHRM", *b"cICP", *b"mDCv", *b"cLLi", *b"gmAP", *b"gdAT"]
                .into_iter()
                .collect(),
        )
    } else {
        StripChunks::None
    };
    opts.fix_errors = fix_errors == JNI_TRUE;
    opts.force = force == JNI_TRUE;
    opts.interlace = match interlace {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    if timeout_ms > 0 {
        opts.timeout = Some(std::time::Duration::from_millis(timeout_ms as u64));
    }

    opts
}

#[no_mangle]
pub extern "system" fn Java_com_t8rin_trickle_Oxipng_optimizePngNative(
    mut env: JNIEnv,
    _class: JClass,
    png: JByteArray,
    level: jint,
    strip_all: jboolean,
    fix_errors: jboolean,
    force: jboolean,
    interlace: jint,
    timeout_ms: jlong,
    use_zopfli: jboolean,
) -> jbyteArray {
    let interruption = match Interruption::new(&mut env) {
        Ok(value) => Arc::new(value),
        Err(e) => {
            if !env.exception_check().unwrap_or(true) {
                throw(&mut env, &e.to_string());
            }
            return std::ptr::null_mut();
        }
    };
    if interruption.throw(&mut env) {
        return std::ptr::null_mut();
    }

    let png_buf = match env.convert_byte_array(png) {
        Ok(bytes) => bytes,
        Err(e) => {
            throw(&mut env, &e.to_string());
            return std::ptr::null_mut();
        }
    };
    let opts = build_options(
        level, strip_all, fix_errors, force, interlace, timeout_ms, use_zopfli,
    );
    let check = Arc::clone(&interruption);
    let optimized = match oxipng::optimize_from_memory_with_cancel(&png_buf, &opts, move || {
        check.is_requested()
    }) {
        Ok(v) => v,
        Err(e) => {
            if !interruption.throw(&mut env) {
                throw(&mut env, &e.to_string());
            }
            return std::ptr::null_mut();
        }
    };
    if interruption.throw(&mut env) {
        return std::ptr::null_mut();
    }

    // --- Return ByteArray without extra copies ---
    let out = match env.new_byte_array(optimized.len() as i32) {
        Ok(arr) => arr,
        Err(e) => {
            throw(&mut env, &e.to_string());
            return std::ptr::null_mut();
        }
    };
    let signed: Vec<i8> = optimized.into_iter().map(|b| b as i8).collect();
    if env.set_byte_array_region(&out, 0, &signed).is_err() {
        throw(&mut env, "set_byte_array_region failed");
        return std::ptr::null_mut();
    }
    out.into_raw()
}
