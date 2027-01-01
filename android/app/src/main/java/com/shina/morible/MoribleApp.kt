package com.shina.morible

import android.app.Application
import coil.ImageLoader
import coil.ImageLoaderFactory
import coil.disk.DiskCache
import coil.memory.MemoryCache
import com.shina.morible.core.db.MoribleDb
import com.shina.morible.core.network.InnerTubeClient
import com.shina.morible.core.network.LyricsClient
import com.shina.morible.core.network.StreamResolver
import com.shina.morible.player.MoriblePlaybackController
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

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

    val httpClient: OkHttpClient by lazy {
        OkHttpClient.Builder()
            .connectTimeout(12, TimeUnit.SECONDS)
            .readTimeout(15, TimeUnit.SECONDS)
            .build()
    }

    val db: MoribleDb by lazy { MoribleDb(this) }

    val innerTube: InnerTubeClient by lazy { InnerTubeClient(httpClient) }

    val streamResolver: StreamResolver by lazy { StreamResolver(httpClient) }

    val lyricsClient: LyricsClient by lazy { LyricsClient(httpClient) }

    val playback: MoriblePlaybackController by lazy { MoriblePlaybackController(this) }

    override fun newImageLoader(): ImageLoader {
        return ImageLoader.Builder(this)
            .okHttpClient(httpClient)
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
