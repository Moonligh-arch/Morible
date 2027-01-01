package com.shina.morible

import com.shina.morible.core.model.TrackItem
import com.shina.morible.player.ListenOutcome
import com.shina.morible.player.PlaybackQueueState
import com.shina.morible.player.RepeatMode
import com.shina.morible.player.classifyListenOutcome
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PlaybackQueueTest {
    private fun mkTrack(id: String, autoplay: Boolean = false) = TrackItem(
        videoId = id,
        title = id,
        artist = "Artist",
        durationSecs = 180L,
        isAutoplay = autoplay,
    )

    @Test
    fun smartQueueFreshPlaylistWrapsSelectedToFirstAndMidSessionNeverRepeatsPlayed() {
        val playlist = (1..10).map { mkTrack(it.toString()) }

        // Scenario 1: pick #9 from playlist -> [9, 1, 2, 3, 4, 5, 6, 7, 8, 10]
        val fresh = PlaybackQueueState().startFromSource(
            track = playlist[8],
            list = playlist,
            pickedIdx = 8,
            sourceLabel = "PLAYLIST:Indo",
            smartQueue = true,
        )
        assertEquals(0, fresh.currentIndex)
        assertEquals(listOf("9", "1", "2", "3", "4", "5", "6", "7", "8", "10"), fresh.items.map { it.videoId })

        // Standard mode preserves order and points to index 8
        val standard = PlaybackQueueState().startFromSource(
            track = playlist[8],
            list = playlist,
            pickedIdx = 8,
            sourceLabel = "PLAYLIST:Indo",
            smartQueue = false,
        )
        assertEquals(8, standard.currentIndex)
        assertEquals("9", standard.currentTrack?.videoId)

        // Scenario 2: mid-session already on #7 (idx 6) in standard playlist, pick #9 -> [1..7, 9, 8, 10]
        val midBase = PlaybackQueueState(
            items = playlist,
            currentIndex = 6,
            sourceLabel = "PLAYLIST:Indo",
        )
        val midPicked = midBase.startFromSource(
            track = playlist[8],
            list = playlist,
            pickedIdx = 8,
            sourceLabel = "PLAYLIST:Indo",
            smartQueue = true,
        )
        assertEquals(7, midPicked.currentIndex)
        assertEquals(listOf("1", "2", "3", "4", "5", "6", "7", "9", "8", "10"), midPicked.items.map { it.videoId })
    }

    @Test
    fun removeAtAndRemoveByVideoIdAdjustCursorSafely() {
        val base = PlaybackQueueState(
            items = listOf(mkTrack("1"), mkTrack("X", true), mkTrack("2"), mkTrack("X", true)),
            currentIndex = 2,
        )

        val byId = base.removeByVideoId("X")
        assertTrue(byId.removedAny)
        assertFalse(byId.removedActive)
        assertEquals(1, byId.state.currentIndex)
        assertEquals(listOf("1", "2"), byId.state.items.map { it.videoId })

        // Remove active track "2" at index 1
        val rmActive = byId.state.removeAt(1)
        assertTrue(rmActive.removedAny)
        assertTrue(rmActive.removedActive)
        assertEquals(0, rmActive.state.currentIndex)
        assertEquals("1", rmActive.state.currentTrack?.videoId)

        // Remove last remaining track
        val rmLast = rmActive.state.removeAt(0)
        assertTrue(rmLast.removedActive)
        assertNull(rmLast.state.currentIndex)
        assertTrue(rmLast.state.items.isEmpty())
    }

    @Test
    fun visualShuffleUnshufflePreservesCurrentAndKeepsAutoplayAtBottom() {
        val q = PlaybackQueueState(
            items = listOf(
                mkTrack("1"),
                mkTrack("2"),
                mkTrack("3"),
                mkTrack("4"),
                mkTrack("R1", true),
                mkTrack("R2", true),
            ),
            currentIndex = 1,
        )

        val shuffled = q.toggleShuffle(seed = 42L)
        assertTrue(shuffled.shuffle)
        assertEquals(0, shuffled.currentIndex)
        assertEquals("2", shuffled.items[0].videoId)
        assertEquals("R1", shuffled.items[4].videoId)
        assertEquals("R2", shuffled.items[5].videoId)
        assertNotEquals(listOf("1", "2", "3", "4"), shuffled.items.take(4).map { it.videoId })

        val unshuffled = shuffled.toggleShuffle()
        assertFalse(unshuffled.shuffle)
        assertEquals(1, unshuffled.currentIndex)
        assertEquals(listOf("1", "2", "3", "4", "R1", "R2"), unshuffled.items.map { it.videoId })
    }

    @Test
    fun repeatModesAndPreviousThresholdBehaveCorrectly() {
        val q = PlaybackQueueState(
            items = listOf(mkTrack("A"), mkTrack("B"), mkTrack("R", true)),
            currentIndex = 1,
        )
        assertEquals(2, q.nextIndex(fromTrackEnd = true))
        assertEquals(1, q.previousIndex(positionMs = 5_000L))
        assertEquals(0, q.previousIndex(positionMs = 1_000L))

        val repeatAll = q.cycleRepeat()
        assertEquals(RepeatMode.ALL, repeatAll.repeatMode)
        // Entering Repeat ALL trims autoplay items
        assertEquals(listOf("A", "B"), repeatAll.items.map { it.videoId })
        assertEquals(0, repeatAll.nextIndex(fromTrackEnd = true))

        val repeatOne = repeatAll.cycleRepeat()
        assertEquals(RepeatMode.ONE, repeatOne.repeatMode)
        assertEquals(1, repeatOne.nextIndex(fromTrackEnd = true))

        val repeatOff = repeatOne.cycleRepeat()
        assertEquals(RepeatMode.OFF, repeatOff.repeatMode)
    }

    @Test
    fun listenOutcomeEnforcesSixtySecondMinimum() {
        assertEquals(ListenOutcome.COMPLETED, classifyListenOutcome(100f, 120f))
        assertEquals(ListenOutcome.SKIPPED, classifyListenOutcome(10f, 120f))
        assertEquals(ListenOutcome.NEUTRAL, classifyListenOutcome(50f, 120f))
        assertEquals(ListenOutcome.NEUTRAL, classifyListenOutcome(40f, 45f))
        assertEquals(ListenOutcome.NEUTRAL, classifyListenOutcome(5f, 45f))
    }
}
