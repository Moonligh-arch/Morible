package com.shina.morible

import com.shina.morible.core.model.TrackItem
import com.shina.morible.core.network.buildDiverseMix
import com.shina.morible.core.network.cleanPrimaryArtistName
import com.shina.morible.core.network.isPlaceholderArtist
import com.shina.morible.core.network.parseDurationSecs
import com.shina.morible.core.network.sanitizeArtistFromParts
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InnerTubeLogicTest {
    @Test
    fun placeholderArtistFiltersLabelsAndViewsWhilePreservingRealArtists() {
        val bad = listOf(
            "",
            "   ",
            "-",
            "Song",
            "  VIDEO  ",
            "EP",
            "Unknown Artist",
            "41M views",
            "1,2 rb penayangan",
            "450 rb x ditonton",
            "12 jt kali diputar",
        )
        for (item in bad) {
            assertTrue("expected placeholder for '$item'", isPlaceholderArtist(item))
        }

        val valid = listOf("21 Savage", "5 Seconds of Summer", "100 gecs", "Rony Parulian", "Coldplay")
        for (artist in valid) {
            assertFalse("expected valid artist for '$artist'", isPlaceholderArtist(artist))
        }

        assertEquals("-", sanitizeArtistFromParts(sequenceOf("Song", "4:12", "41M views")))
        assertEquals("Dendi Nata", sanitizeArtistFromParts(sequenceOf("Video", "Dendi Nata", "3:28")))
        assertEquals("Dendi Nata", cleanPrimaryArtistName("Dendi Nata - Topic"))
    }

    @Test
    fun diverseMixEnforcesArtistCapExcludesDislikedAndUsesCooldownFallback() {
        fun mk(id: String, artist: String) = TrackItem(videoId = id, title = id, artist = artist)

        val familiar = listOf(
            mk("f1", "Artist A"),
            mk("f2", "Artist A"),
            mk("f3", "Artist A"),
            mk("f4", "Artist B"),
            mk("f5", "Artist C"),
            mk("disliked", "Artist D"),
        )
        val discovery = listOf(
            mk("d1", "Artist E"),
            mk("d2", "Artist F"),
            mk("cool1", "Artist G"),
        )
        val mixed = buildDiverseMix(
            familiar = familiar,
            discovery = discovery,
            excludeIds = setOf("disliked"),
            cooldownIds = setOf("cool1"),
            target = 6,
            maxPerArtist = 2,
            seed = 42L,
        )

        assertEquals(6, mixed.size)
        assertTrue(mixed.none { it.videoId == "disliked" })
        val byArtistA = mixed.count { it.artist == "Artist A" }
        assertTrue("Artist A cap <= 2, got $byArtistA", byArtistA <= 2)
    }

    @Test
    fun parseDurationHandlesMmSsAndHhMmSs() {
        assertEquals(225L, parseDurationSecs("3:45"))
        assertEquals(3723L, parseDurationSecs("1:02:03"))
        assertEquals(0L, parseDurationSecs("invalid"))
    }
}
