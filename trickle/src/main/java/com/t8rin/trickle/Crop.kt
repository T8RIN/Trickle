package com.t8rin.trickle

import android.graphics.Bitmap
import com.t8rin.trickle.pipeline.NativeLoader
import java.util.concurrent.atomic.AtomicBoolean

object Crop : NativeLoader() {

    external fun calculateSourceRegion(
        sourceWidth: Int,
        sourceHeight: Int,
        left: Int,
        top: Int,
        width: Int,
        height: Int,
        angle: Float,
        resizeScale: Float,
        sourceRotationDegrees: Int,
        flipHorizontally: Boolean,
        exifDegrees: Int,
        exifTranslation: Int
    ): IntArray?

    external fun calculateBitmapCropMatrix(
        sourceWidth: Int,
        sourceHeight: Int,
        regionLeft: Int,
        regionTop: Int,
        left: Int,
        top: Int,
        angle: Float,
        resizeScale: Float,
        sourceRotationDegrees: Int,
        flipHorizontally: Boolean,
        exifDegrees: Int,
        exifTranslation: Int
    ): FloatArray

    external fun cropBitmapRegion(
        bitmap: Bitmap,
        outputPath: String,
        sourceWidth: Int,
        sourceHeight: Int,
        regionLeft: Int,
        regionTop: Int,
        left: Int,
        top: Int,
        width: Int,
        height: Int,
        angle: Float,
        resizeScale: Float,
        sourceRotationDegrees: Int,
        flipHorizontally: Boolean,
        exifDegrees: Int,
        exifTranslation: Int,
        cancellationSignal: AtomicBoolean
    ): Boolean
}