package com.t8rin.trickle

import android.graphics.Bitmap
import com.t8rin.trickle.pipeline.NativeLoader
import java.nio.ByteBuffer

object HistogramGenerator : NativeLoader() {

    external fun generate(bitmap: Bitmap): List<IntArray>

    external fun generateScope(
        bitmap: Bitmap,
        type: Int,
        size: Int,
        outputBuffer: ByteBuffer
    ): Boolean
}