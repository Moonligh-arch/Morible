package com.shina.morible

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MoribleConfigTest {
    @Test
    fun defaultConfigPrioritizesLowRamAudioOnlyAndApi21() {
        val cfg = MoribleConfig()
        assertTrue(cfg.lowRamMode)
        assertTrue(cfg.audioOnly)
        assertEquals(21, cfg.minSupportedSdk)
        assertEquals(96, cfg.thumbnailCapPx())
        assertEquals(320, cfg.largeCoverCapPx())
    }

    @Test
    fun nonLowRamConfigAllowsHigherCoverCaps() {
        val cfg = MoribleConfig(lowRamMode = false)
        assertEquals(160, cfg.thumbnailCapPx())
        assertEquals(480, cfg.largeCoverCapPx())
    }
}
