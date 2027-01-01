package com.shina.morible

import com.shina.morible.player.EQ_FREQS_HZ
import com.shina.morible.player.clampEqGains
import com.shina.morible.player.dbToMilliBel
import com.shina.morible.player.isEqFlat
import com.shina.morible.player.parseEqGains
import com.shina.morible.player.serializeEqGains
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EqualizerLogicTest {
    @Test
    fun flatBypassAndClampingWorkWithinExpectedBounds() {
        assertEquals(5, EQ_FREQS_HZ.size)
        assertTrue(isEqFlat(listOf(0f, 0.01f, -0.04f, 0f, 0f)))
        assertFalse(isEqFlat(listOf(0f, 1.5f, 0f, 0f, 0f)))

        val clamped = clampEqGains(listOf(25f, -30f, 3.5f))
        assertEquals(listOf(12f, -12f, 3.5f, 0f, 0f), clamped)

        assertEquals(600.toShort(), dbToMilliBel(6.0f, (-1500).toShort(), 1500.toShort()))
        assertEquals((-1500).toShort(), dbToMilliBel(-20f, (-1500).toShort(), 1500.toShort()))
    }

    @Test
    fun serializeAndParseRoundTripPreservesEqGains() {
        val gains = listOf(4f, -2.5f, 0f, 3f, 6.5f)
        val encoded = serializeEqGains(gains)
        val decoded = parseEqGains(encoded)
        assertEquals(gains, decoded)
        assertEquals(listOf(0f, 0f, 0f, 0f, 0f), parseEqGains(null))
    }
}
