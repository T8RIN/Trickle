package com.t8rin.trickle

import android.graphics.Bitmap
import java.io.Closeable

class GifDecoder private constructor(
    private var handle: Long,
    val width: Int,
    val height: Int,
    val loopCount: Int,
    val delays: IntArray
) : Closeable {

    @Synchronized
    fun renderFrame(index: Int, output: Bitmap): Boolean {
        if (handle == 0L || index !in delays.indices || !output.isMutable) return false
        return nativeRenderFrame(handle, index, output)
    }

    @Synchronized
    override fun close() {
        if (handle != 0L) {
            nativeClose(handle)
            handle = 0
        }
    }

    private external fun nativeRenderFrame(handle: Long, index: Int, output: Bitmap): Boolean

    companion object {
        init {
            System.loadLibrary("trickle_rust")
        }

        fun open(data: ByteArray): GifDecoder? {
            val handle = nativeOpen(data)
            if (handle == 0L) return null
            try {
                val info = nativeInfo(handle)
                return GifDecoder(
                    handle = handle,
                    width = info[0],
                    height = info[1],
                    loopCount = info[2],
                    delays = info.copyOfRange(3, info.size)
                )
            } catch (error: Throwable) {
                nativeClose(handle)
                throw error
            }
        }

        @JvmStatic
        private external fun nativeOpen(data: ByteArray): Long

        @JvmStatic
        private external fun nativeInfo(handle: Long): IntArray

        @JvmStatic
        private external fun nativeClose(handle: Long)
    }
}