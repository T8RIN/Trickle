#include "EncodingInterruption.h"
//
// Created by Radzivon Bartoshyk on 12/10/2024.
//

#include <jni.h>
#include <android/bitmap.h>

template<typename Pixel>
static bool hasTransparentPixels(
        const void *pixels, const AndroidBitmapInfo &info, Pixel mask, Pixel opaque
) {
    for (uint32_t y = 0; y < info.height; ++y) {
        if (EncodingInterruption::currentRequested()) return false;
        const auto *row = reinterpret_cast<const Pixel *>(
                static_cast<const uint8_t *>(pixels) + y * info.stride
        );
        for (uint32_t x = 0; x < info.width; ++x) {
            if ((row[x] & mask) != opaque) return true;
        }
    }
    return false;
}

extern "C"
JNIEXPORT jboolean JNICALL
Java_com_t8rin_trickle_TrickleUtils_checkHasAlphaImpl(JNIEnv *env, jobject thiz, jobject bitmap) {
    const EncodingInterruption interruption(env);
    if (interruption.throwIfRequested()) return false;
    AndroidBitmapInfo info;
    void *pixels;
    int lock;

    lock = AndroidBitmap_getInfo(env, bitmap, &info);
    if (lock != ANDROID_BITMAP_RESULT_SUCCESS) return false;

    lock = AndroidBitmap_lockPixels(env, bitmap, &pixels);
    if (lock != ANDROID_BITMAP_RESULT_SUCCESS) return false;

    bool result;
    switch (info.format) {
        case ANDROID_BITMAP_FORMAT_RGBA_8888:
            result = hasTransparentPixels<uint32_t>(pixels, info, 0xff000000, 0xff000000);
            break;
        case ANDROID_BITMAP_FORMAT_RGBA_1010102:
            result = hasTransparentPixels<uint32_t>(pixels, info, 0xc0000000, 0xc0000000);
            break;
        case ANDROID_BITMAP_FORMAT_RGBA_F16:
            result = hasTransparentPixels<uint64_t>(
                    pixels, info, 0xffff000000000000ULL, 0x3c00000000000000ULL
            );
            break;
        case ANDROID_BITMAP_FORMAT_A_8:
            result = hasTransparentPixels<uint8_t>(pixels, info, 0xff, 0xff);
            break;
        case ANDROID_BITMAP_FORMAT_RGBA_4444:
            result = hasTransparentPixels<uint16_t>(pixels, info, 0xf000, 0xf000);
            break;
        default:
            result = false;
    }

    AndroidBitmap_unlockPixels(env, bitmap);

    return interruption.throwIfRequested() ? false : result;
}