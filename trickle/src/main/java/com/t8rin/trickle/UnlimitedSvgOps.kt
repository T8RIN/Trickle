package com.t8rin.trickle

import android.os.Build
import dalvik.system.BaseDexClassLoader

object UnlimitedSvgOps {

    val libraryPath: String? by lazy {
        if (Build.VERSION.SDK_INT < 27) return@lazy null
        val loader = javaClass.classLoader as? BaseDexClassLoader
        loader?.findLibrary("trickle_svg")
    }
}
