package com.shina.morible

import com.shina.morible.core.network.MoribleJson
import com.shina.morible.core.network.audioExtForMime
import com.shina.morible.core.network.cleanStreamAuthor
import com.shina.morible.core.network.codecTagFromMime
import com.shina.morible.core.network.pickBestAudioFormat
import com.shina.morible.core.network.resolveExpiryMs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class StreamResolverTest {
    @Test
    fun pickBestAudioFormatPrefersOpusThenAacThenMuxed() {
        val withOpus = MoribleJson.parseToJsonElement(
            """
            {
              "streamingData": {
                "adaptiveFormats": [
                  {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac", "bitrate": 129000, "itag": 140},
                  {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus50", "bitrate": 52000, "itag": 249},
                  {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus160", "bitrate": 158000, "itag": 251}
                ]
              }
            }
            """.trimIndent(),
        )
        val picked = pickBestAudioFormat(withOpus, "high")!!
        assertEquals(251L, picked.itag)
        assertEquals("audio/webm", picked.mimeType)

        val lowPicked = pickBestAudioFormat(withOpus, "low")!!
        assertEquals(249L, lowPicked.itag)

        val withPremium = MoribleJson.parseToJsonElement(
            """
            {
              "streamingData": {
                "adaptiveFormats": [
                  {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus160", "bitrate": 158000, "itag": 251},
                  {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus256", "bitrate": 256000, "itag": 774},
                  {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac", "bitrate": 129000, "itag": 140}
                ]
              }
            }
            """.trimIndent(),
        )
        assertEquals(774L, pickBestAudioFormat(withPremium, "high")!!.itag)

        val aacOnly = MoribleJson.parseToJsonElement(
            """
            {
              "streamingData": {
                "adaptiveFormats": [
                  {"mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "url": "https://x/aac48", "bitrate": 48000, "itag": 139},
                  {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac128", "bitrate": 129000, "itag": 140}
                ]
              }
            }
            """.trimIndent(),
        )
        val aac = pickBestAudioFormat(aacOnly, "high")!!
        assertEquals(140L, aac.itag)
        assertEquals("audio/mp4", aac.mimeType)

        val muxedOnly = MoribleJson.parseToJsonElement(
            """
            {
              "streamingData": {
                "formats": [
                  {"mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"", "url": "https://x/mp4", "height": 360, "bitrate": 450000, "itag": 18}
                ]
              }
            }
            """.trimIndent(),
        )
        val muxed = pickBestAudioFormat(muxedOnly, "high")!!
        assertEquals(18L, muxed.itag)
        assertEquals("video/mp4", muxed.mimeType)
    }

    @Test
    fun mimeMappingsAndAuthorCleanupMatchDesktop() {
        assertEquals("webm", audioExtForMime("audio/webm; codecs=\"opus\""))
        assertEquals("m4a", audioExtForMime("audio/mp4"))
        assertEquals("Opus", codecTagFromMime("audio/webm", 251L))
        assertEquals("AAC", codecTagFromMime("audio/mp4", 140L))
        assertEquals("Dendi Nata", cleanStreamAuthor("Dendi Nata - Topic"))
        assertNull(cleanStreamAuthor("Song"))
        assertEquals(1_750_000_000_000L, resolveExpiryMs("https://x/a?expire=1750000000", null, 0L))
    }
}
