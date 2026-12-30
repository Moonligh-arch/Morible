package com.shina.morible

import com.shina.morible.core.network.cleanTrackTitle
import com.shina.morible.core.network.parseLrc
import org.junit.Assert.assertEquals
import org.junit.Test

class LyricsParserTest {
    @Test
    fun parseLrcHandlesMultiTimestampsAndSortsChronologically() {
        val sample = "[00:15.50][01:05.200]Chorus line\n[00:05.00]First line\n[ar:Artist]"
        val lines = parseLrc(sample)
        assertEquals(3, lines.size)
        assertEquals(5000L, lines[0].timeMs)
        assertEquals("First line", lines[0].text)
        assertEquals(15500L, lines[1].timeMs)
        assertEquals(65200L, lines[2].timeMs)
    }

    @Test
    fun cleanTrackTitleStripsOfficialSuffixes() {
        assertEquals("Abadi", cleanTrackTitle("Abadi (Official Music Video)"))
        assertEquals("Rahasia Hati", cleanTrackTitle("Rahasia Hati [Lyrics]"))
    }
}
