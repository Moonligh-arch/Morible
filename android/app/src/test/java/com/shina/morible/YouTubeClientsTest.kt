package com.shina.morible

import com.shina.morible.core.network.YouTubeClients
import com.shina.morible.core.network.buildSapisidHash
import com.shina.morible.core.network.extractSapisid
import com.shina.morible.core.network.pointer
import com.shina.morible.core.network.strOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class YouTubeClientsTest {
    @Test
    fun extractSapisidPrefersStandardOverSecure3p() {
        val cookie = "PREF=tz=Asia.Jakarta; __Secure-3PAPISID=sec_val; SAPISID=main_val"
        assertEquals("main_val", extractSapisid(cookie))

        val fallbackOnly = "__Secure-3PAPISID=only_sec; SID=abc"
        assertEquals("only_sec", extractSapisid(fallbackOnly))

        assertNull(extractSapisid("SID=abc; HSID=def"))
    }

    @Test
    fun buildSapisidHashProducesTimestampAnd40CharSha1Hex() {
        val auth = buildSapisidHash(1_700_000_000L, "test_sapisid", "https://music.youtube.com")
        val parts = auth.split('_')
        assertEquals(2, parts.size)
        assertEquals("1700000000", parts[0])
        assertEquals(40, parts[1].length)
        assertTrue(parts[1].all { it in '0'..'9' || it in 'a'..'f' })
    }

    @Test
    fun playbackProfilesIncludeVrAndVisionOsWithExpectedIds() {
        assertEquals("ANDROID_VR", YouTubeClients.ANDROID_VR_1_65_10.clientName)
        assertEquals("28", YouTubeClients.ANDROID_VR_1_65_10.clientId)
        assertEquals("VISIONOS", YouTubeClients.VISIONOS.clientName)

        val ctx = YouTubeClients.ANDROID_VR_1_65_10.buildContext("vd_123", "ID", "en")
        assertEquals("ANDROID_VR", ctx.pointer("/client/clientName").strOrNull())
        assertEquals("ID", ctx.pointer("/client/gl").strOrNull())
        assertEquals("vd_123", ctx.pointer("/client/visitorData").strOrNull())
    }
}
