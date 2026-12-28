package com.t8rin.trickle

import java.io.Closeable

class GifEncoder(
    width: Int,
    height: Int,
    repeat: Int
) : Closeable {

    private var handle = nativeStart(width, height, repeat)

    val isOpen: Boolean
        get() = handle != 0L

    @Synchronized
    fun addFrame(
        pixels: IntArray,
        width: Int,
        height: Int,
        x: Int,
        y: Int,
        delay: Int,
        dispose: Int,
        transparent: Int,
        quality: Int
    ): ByteArray? = nativeAddFrame(
        handle = handle,
        pixels = pixels,
        width = width,
        height = height,
        x = x,
        y = y,
        delay = delay,
        dispose = dispose,
        transparent = transparent,
        quality = quality
    )

    @Synchronized
    fun finish(): ByteArray? {
        val current = handle
        handle = 0
        return nativeFinish(current)
    }

    @Synchronized
    override fun close() {
        if (handle != 0L) {
            nativeAbort(handle)
            handle = 0
        }
    }

    private external fun nativeStart(width: Int, height: Int, repeat: Int): Long

    private external fun nativeAddFrame(
        handle: Long,
        pixels: IntArray,
        width: Int,
        height: Int,
        x: Int,
        y: Int,
        delay: Int,
        dispose: Int,
        transparent: Int,
        quality: Int
    ): ByteArray?

    private external fun nativeFinish(handle: Long): ByteArray?

    private external fun nativeAbort(handle: Long)

    private companion object {
        init {
            System.loadLibrary("trickle_rust")
        }
    }
}