#include <jni.h>
#include <android/bitmap.h>
#include <vector>
#include <cstring>
#include "EncodingInterruption.h"

#define BYTE_PER_PIXEL 3
#define BMP_WIDTH_OF_TIMES 4

static inline void writeInt(std::vector<uint8_t> &buf, int value) {
    buf.push_back(value & 0xFF);
    buf.push_back((value >> 8) & 0xFF);
    buf.push_back((value >> 16) & 0xFF);
    buf.push_back((value >> 24) & 0xFF);
}

static inline void writeShort(std::vector<uint8_t> &buf, short value) {
    buf.push_back(value & 0xFF);
    buf.push_back((value >> 8) & 0xFF);
}

extern "C"
JNIEXPORT jbyteArray JNICALL
Java_com_t8rin_trickle_BmpCompressor_compressNative(
        JNIEnv *env,
        jobject /* this */,
        jobject bitmap
) {
    const EncodingInterruption interruption(env);
    if (env->ExceptionCheck() || interruption.throwIfRequested()) return nullptr;

    AndroidBitmapInfo info;
    if (AndroidBitmap_getInfo(env, bitmap, &info) != ANDROID_BITMAP_RESULT_SUCCESS) {
        return nullptr;
    }

    int width = info.width;
    int height = info.height;

    int rowWidthInBytes = BYTE_PER_PIXEL * width;
    bool hasDummy = false;
    std::vector<uint8_t> dummyBytesPerRow;

    if (rowWidthInBytes % BMP_WIDTH_OF_TIMES > 0) {
        hasDummy = true;
        int dummySize = BMP_WIDTH_OF_TIMES - (rowWidthInBytes % BMP_WIDTH_OF_TIMES);
        dummyBytesPerRow.resize(dummySize, 0xFF);
    }

    int imageSize = (rowWidthInBytes + (hasDummy ? dummyBytesPerRow.size() : 0)) * height;
    int imageDataOffset = 0x36;
    int fileSize = imageSize + imageDataOffset;

    std::vector<uint8_t> buffer;
    buffer.reserve(fileSize);

    // BITMAP FILE HEADER
    buffer.push_back(0x42);
    buffer.push_back(0x4D);
    writeInt(buffer, fileSize);
    writeShort(buffer, 0);
    writeShort(buffer, 0);
    writeInt(buffer, imageDataOffset);

    // BITMAP INFO HEADER
    writeInt(buffer, 0x28);
    writeInt(buffer, width);
    writeInt(buffer, height);
    writeShort(buffer, 1);
    writeShort(buffer, 24);
    writeInt(buffer, 0);
    writeInt(buffer, imageSize);
    writeInt(buffer, 0);
    writeInt(buffer, 0);
    writeInt(buffer, 0);
    writeInt(buffer, 0);

    jclass bitmapClass = env->GetObjectClass(bitmap);
    jmethodID getPixels = env->GetMethodID(bitmapClass, "getPixels", "([IIIIIII)V");
    jintArray scanline = env->NewIntArray(width);
    if (!getPixels || !scanline) return nullptr;

    std::vector<jint> pixels(width);
    for (int row = height - 1; row >= 0; row--) {
        if (interruption.throwIfRequested()) return nullptr;
        env->CallVoidMethod(bitmap, getPixels, scanline, 0, width, 0, row, width, 1);
        if (env->ExceptionCheck()) return nullptr;
        env->GetIntArrayRegion(scanline, 0, width, pixels.data());
        if (env->ExceptionCheck()) return nullptr;
        for (auto pixel : pixels) {
            buffer.push_back(static_cast<uint8_t>(pixel));
            buffer.push_back(static_cast<uint8_t>(pixel >> 8));
            buffer.push_back(static_cast<uint8_t>(pixel >> 16));
        }
        if (hasDummy) {
            buffer.insert(buffer.end(), dummyBytesPerRow.begin(), dummyBytesPerRow.end());
        }
    }

    if (interruption.throwIfRequested()) return nullptr;

    jbyteArray result = env->NewByteArray(buffer.size());
    if (result) {
        env->SetByteArrayRegion(result, 0, buffer.size(),
                reinterpret_cast<jbyte *>(buffer.data()));
    }
    return result;
}