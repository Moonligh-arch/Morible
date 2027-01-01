package com.shina.morible.player

import android.media.audiofx.Equalizer
import kotlin.math.abs

/**
 * Hardware-backed Android 5-band Equalizer wrapper with true bypass when flat.
 * Never throws on unsupported or headless devices.
 */
class MoribleEqualizer {
    private var equalizer: Equalizer? = null
    private var attachedSessionId: Int = 0
    private var latestGains: List<Float> = List(EQ_FREQS_HZ.size) { 0f }

    fun attach(audioSessionId: Int, gainsDb: List<Float>) {
        latestGains = clampEqGains(gainsDb)
        if (audioSessionId == 0) return
        if (attachedSessionId == audioSessionId && equalizer != null) {
            applyGains(latestGains)
            return
        }
        release()
        runCatching {
            val eq = Equalizer(0, audioSessionId)
            equalizer = eq
            attachedSessionId = audioSessionId
            applyToHardware(eq, latestGains)
        }
    }

    fun applyGains(gainsDb: List<Float>) {
        latestGains = clampEqGains(gainsDb)
        val eq = equalizer ?: return
        applyToHardware(eq, latestGains)
    }

    private fun applyToHardware(eq: Equalizer, gains: List<Float>) {
        runCatching {
            if (isEqFlat(gains)) {
                eq.enabled = false
                return
            }
            val numBands = eq.numberOfBands.toInt()
            if (numBands <= 0) return
            val range = eq.bandLevelRange
            val minMb = range.getOrElse(0) { (-1500).toShort() }
            val maxMb = range.getOrElse(1) { 1500.toShort() }

            for (bandIdx in 0 until numBands) {
                val centerHz = eq.getCenterFreq(bandIdx.toShort()) / 1000
                val nearestEqIdx = EQ_FREQS_HZ.indices.minByOrNull { abs(EQ_FREQS_HZ[it] - centerHz) } ?: 0
                val targetDb = gains.getOrElse(nearestEqIdx) { 0f }
                eq.setBandLevel(bandIdx.toShort(), dbToMilliBel(targetDb, minMb, maxMb))
            }
            eq.enabled = true
        }
    }

    fun release() {
        runCatching { equalizer?.release() }
        equalizer = null
        attachedSessionId = 0
    }
}
