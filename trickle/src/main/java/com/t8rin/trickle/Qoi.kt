package com.t8rin.trickle

import android.graphics.Bitmap
import com.t8rin.trickle.pipeline.NativeLoader

object Qoi : NativeLoader() {

    external fun encode(bitmap: Bitmap): ByteArray

    external fun decode(data: ByteArray): Bitmap?
}