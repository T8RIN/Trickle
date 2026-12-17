package com.t8rin.trickle

import android.os.Build
import android.os.SharedMemory
import android.system.ErrnoException
import dalvik.system.BaseDexClassLoader
import java.nio.ByteBuffer
import java.nio.ByteOrder

object UnlimitedSvgOps {

    val libraryPath: String
        get() = (javaClass.classLoader as BaseDexClassLoader).findLibrary("trickle_svg")
            ?: error("Unable to locate libtrickle_svg.so")

    class Cache internal constructor(
        val buffer: ByteBuffer,
        private val release: (ByteBuffer) -> Unit
    ) : AutoCloseable {
        override fun close() = release(buffer)
    }

    fun allocateCache(size: Int): Cache {
        if (Build.VERSION.SDK_INT >= 27) {
            try {
                val page = SharedMemory.create("svg-kv", size).use { it.mapReadWrite() }
                return Cache(page.order(ByteOrder.nativeOrder()), SharedMemory::unmap)
            } catch (_: ErrnoException) {
                // Some devices restrict ashmem even when the API is available.
            }
        }
        System.loadLibrary("trickle_svg")
        val page = mapAnonymous(size) ?: throw OutOfMemoryError("Unable to map SVG cache")
        return Cache(page.order(ByteOrder.nativeOrder()), ::unmapAnonymous)
    }

    private external fun mapAnonymous(size: Int): ByteBuffer?
    private external fun unmapAnonymous(buffer: ByteBuffer)
}
