package com.shina.morible.core.network

import com.shina.morible.core.model.LyricLine
import com.shina.morible.core.model.LyricsResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import kotlin.math.abs
import kotlin.math.roundToLong

@Serializable
private data class LrcLibTrack(
    val trackName: String = "",
    val artistName: String = "",
    val duration: Double = 0.0,
    @SerialName("plainLyrics") val plainLyrics: String? = null,
    @SerialName("syncedLyrics") val syncedLyrics: String? = null,
)

class LyricsClient(private val http: OkHttpClient) {
    suspend fun fetchLyrics(
        title: String,
        artist: String,
        album: String? = null,
        durationSecs: Long? = null,
    ): Result<LyricsResult> = withContext(Dispatchers.IO) {
        runCatching {
            val cleanTitle = cleanTrackTitle(title)
            val cleanArtist = artist.split(',', '&', '•').firstOrNull()?.trim().orEmpty()

            val urlBuilder = "https://lrclib.net/api/search".toHttpUrl().newBuilder()
                .addQueryParameter("track_name", cleanTitle)
                .addQueryParameter("artist_name", cleanArtist)
            val cleanAlbum = album?.trim().orEmpty()
            if (cleanAlbum.isNotEmpty()) {
                urlBuilder.addQueryParameter("album_name", cleanAlbum)
            }

            val req = Request.Builder()
                .url(urlBuilder.build())
                .header("User-Agent", "Morible-Android/1.5")
                .get()
                .build()

            val rawJson = http.newCall(req).execute().use { resp ->
                if (!resp.isSuccessful) {
                    error("LrcLib HTTP ${resp.code}")
                }
                resp.body?.string().orEmpty()
            }

            val tracks = MoribleJson.decodeFromString<List<LrcLibTrack>>(rawJson)
            val usable = tracks.filter {
                !it.syncedLyrics.isNullOrBlank() || !it.plainLyrics.isNullOrBlank()
            }
            if (usable.isEmpty()) {
                return@runCatching LyricsResult(synced = false, lines = emptyList(), plain = null)
            }

            val best = pickBestTrack(usable, cleanTitle, cleanArtist, durationSecs) ?: usable.first()
            val syncedRaw = best.syncedLyrics?.takeIf { it.isNotBlank() }
            if (syncedRaw != null) {
                val lines = parseLrc(syncedRaw)
                if (lines.isNotEmpty()) {
                    return@runCatching LyricsResult(
                        synced = true,
                        lines = lines,
                        plain = best.plainLyrics,
                    )
                }
            }

            LyricsResult(
                synced = false,
                lines = emptyList(),
                plain = best.plainLyrics,
            )
        }
    }
}

private val TITLE_CLEAN_MARKERS = listOf(
    "(Official",
    "[Official",
    "(Lyrics",
    "[Lyrics",
    "(Audio",
    "[Audio",
)

fun cleanTrackTitle(raw: String): String {
    var out = raw.trim()
    for (marker in TITLE_CLEAN_MARKERS) {
        val idx = out.indexOf(marker)
        if (idx >= 0) {
            out = out.substring(0, idx)
        }
    }
    return out.trim()
}

private fun pickBestTrack(
    tracks: List<LrcLibTrack>,
    title: String,
    artist: String,
    durationSecs: Long?,
): LrcLibTrack? {
    val target = durationSecs?.takeIf { it > 0 }
    val matchedDuration = tracks.filter { t ->
        target == null || t.duration <= 0.0 || abs(t.duration.roundToLong() - target) <= 4L
    }
    val pool = matchedDuration.ifEmpty { tracks }
    return pool.maxByOrNull { scoreTrack(it, title, artist, target) }
}

private fun scoreTrack(
    track: LrcLibTrack,
    title: String,
    artist: String,
    targetDur: Long?,
): Double {
    var score = 0.0
    if (!track.syncedLyrics.isNullOrBlank()) score += 1.5
    if (targetDur != null) {
        val diff = abs(track.duration.roundToLong() - targetDur)
        if (diff <= 2L) score += 1.2 - diff.toDouble() * 0.2
    }
    score += stringSimilarity(title, track.trackName)
    score += stringSimilarity(artist, track.artistName)
    return score
}

fun parseLrc(raw: String): List<LyricLine> {
    val out = mutableListOf<LyricLine>()
    for (rawLine in raw.lineSequence()) {
        var rest = rawLine.trim()
        val timestamps = mutableListOf<Long>()
        while (rest.startsWith('[')) {
            val end = rest.indexOf(']')
            if (end <= 1) break
            val tag = rest.substring(1, end)
            val ms = parseLrcTimestamp(tag) ?: break
            timestamps.add(ms)
            rest = rest.substring(end + 1).trimStart()
        }
        val text = rest.trim()
        for (timeMs in timestamps) {
            out.add(LyricLine(timeMs = timeMs, text = text))
        }
    }
    out.sortBy { it.timeMs }
    return out
}

private fun parseLrcTimestamp(tag: String): Long? {
    val colon = tag.indexOf(':')
    if (colon <= 0) return null
    val mins = tag.substring(0, colon).trim().toLongOrNull() ?: return null
    val secPart = tag.substring(colon + 1)
    val dotIdx = secPart.indexOf('.').let { if (it >= 0) it else secPart.indexOf(':') }
    val (secStr, fracStr) = if (dotIdx >= 0) {
        secPart.substring(0, dotIdx) to secPart.substring(dotIdx + 1)
    } else {
        secPart to "0"
    }
    val secs = secStr.trim().toLongOrNull() ?: return null
    val f = fracStr.trim()
    val millis = when (f.length) {
        0 -> 0L
        1 -> (f.toLongOrNull() ?: return null) * 100L
        2 -> (f.toLongOrNull() ?: return null) * 10L
        else -> f.substring(0, 3).toLongOrNull() ?: return null
    }
    return (mins * 60L + secs) * 1000L + millis
}

private fun stringSimilarity(a: String, b: String): Double {
    val s1 = a.trim().lowercase()
    val s2 = b.trim().lowercase()
    if (s1.isEmpty() && s2.isEmpty()) return 1.0
    if (s1.isEmpty() || s2.isEmpty()) return 0.0
    if (s1 == s2) return 1.0
    if (s1.contains(s2) || s2.contains(s1)) return 0.8
    val dist = levenshtein(s1, s2)
    val maxLen = maxOf(s1.length, s2.length).toDouble()
    return 1.0 - (dist.toDouble() / maxLen)
}

private fun levenshtein(a: String, b: String): Int {
    var prev = IntArray(b.length + 1) { it }
    var curr = IntArray(b.length + 1)
    for (i in a.indices) {
        curr[0] = i + 1
        for (j in b.indices) {
            val cost = if (a[i] == b[j]) 0 else 1
            curr[j + 1] = minOf(prev[j + 1] + 1, curr[j] + 1, prev[j] + cost)
        }
        val tmp = prev
        prev = curr
        curr = tmp
    }
    return prev[b.length]
}
