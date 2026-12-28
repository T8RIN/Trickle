package com.t8rin.trickle

import android.graphics.Bitmap
import com.t8rin.trickle.pipeline.NativeLoader

object Watermark : NativeLoader() {

    external fun embedLsbWatermark(
        source: Bitmap,
        destination: Bitmap,
        watermark: String,
        isImage: Boolean
    ): Boolean

    external fun extractLsbWatermark(bitmap: Bitmap, isImage: Boolean): String?

    external fun embedFdWatermark(
        source: Bitmap,
        destination: Bitmap,
        watermark: String,
        isImage: Boolean
    ): Boolean

    external fun extractFdWatermark(bitmap: Bitmap, isImage: Boolean): String?
}