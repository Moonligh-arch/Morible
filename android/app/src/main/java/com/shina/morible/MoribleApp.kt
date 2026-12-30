package com.shina.morible

import android.app.Application
import coil.ImageLoader
import coil.ImageLoaderFactory
import coil.disk.DiskCache
import coil.memory.MemoryCache

/**
 * Runtime profile defaults shared across Morible Android and unit tests.
 */
data class MoribleConfig(
    val lowRamMode: Boolean = true,
    val audioOnly: Boolean = true,
    val minSupportedSdk: Int = 21,
) {
    fun thumbnailCapPx(): Int = if (lowRamMode) 96 else 160

    fun largeCoverCapPx(): Int = if (lowRamMode) 320 else 480

    fun imageMemoryPercent(): Double = if (lowRamMode) 0.10 else 0.20

    fun imageDiskCacheBytes(): Long =
        if (lowRamMode) 24L * 1024L * 1024L else 64L * 1024L * 1024L
}

class MoribleApp : Application(), ImageLoaderFactory {
    val config: MoribleConfig = MoribleConfig()

    override fun newImageLoader(): ImageLoader {
        return ImageLoader.Builder(this)
            .memoryCache {
                MemoryCache.Builder(this)
                    .maxSizePercent(config.imageMemoryPercent())
                    .build()
            }
            .diskCache {
                DiskCache.Builder()
                    .directory(cacheDir.resolve("covers_cache"))
                    .maxSizeBytes(config.imageDiskCacheBytes())
                    .build()
            }
            .crossfade(!config.lowRamMode)
            .build()
    }
}
