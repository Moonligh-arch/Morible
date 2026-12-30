package com.shina.morible.core.network

import com.shina.morible.core.model.ResolvedStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.util.concurrent.ConcurrentHashMap

private const val EXPIRY_SAFETY_MS = 60_000L
private const val DEFAULT_EXPIRE_SECS = 300L
private const val CLIENT_COOLDOWN_MS = 10L * 60L * 1000L
private const val MAX_STREAM_CACHE = 32
private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
private val OPUS_ITAGS = setOf(774L, 251L, 250L, 249L)

data class SelectedAudioFormat(
    val url: String,
    val mimeType: String,
    val bitrate: Long,
    val itag: Long,
    val contentLength: Long?,
    val hasAudio: Boolean,
)

fun audioExtForMime(mime: String): String {
    val low = mime.lowercase()
    return when {
        low.contains("webm") -> "webm"
        low.contains("mpeg") -> "mp3"
        low.contains("flac") -> "flac"
        else -> "m4a"
    }
}

fun codecTagFromMime(mime: String, itag: Long): String {
    val low = mime.lowercase()
    return when {
        low.contains("opus") || itag in OPUS_ITAGS || low.contains("webm") -> "Opus"
        low.contains("mp4a") || low.startsWith("audio/mp4") || itag in setOf(141L, 140L, 139L) -> "AAC"
        low.contains("mpeg") -> "MP3"
        low.startsWith("video/mp4") -> "MP4-Muxed"
        else -> "Audio"
    }
}

fun cleanStreamAuthor(raw: String): String? {
    var s = raw.trim()
    if (s.endsWith(" - Topic")) {
        s = s.removeSuffix(" - Topic").trim()
    }
    return if (s.isEmpty() || isPlaceholderArtist(s)) null else s
}

/**
 * Selects the best Audio-Only stream from an InnerTube `/player` JSON payload.
 * Order for `high`: best Opus (webm) -> best AAC (mp4/mpeg) -> muxed MP4 fallback.
 * Order for `low` (Data Saver): lowest bitrate >= 40 kbps (preferring Opus over AAC).
 */
fun pickBestAudioFormat(payload: JsonElement, quality: String): SelectedAudioFormat? {
    val adaptive = payload.pointer("/streamingData/adaptiveFormats").asArrayOrNull().orEmpty()
    val regular = payload.pointer("/streamingData/formats").asArrayOrNull().orEmpty()

    val opus = mutableListOf<SelectedAudioFormat>()
    val aac = mutableListOf<SelectedAudioFormat>()
    val muxedFallback = mutableListOf<SelectedAudioFormat>()

    for (item in adaptive.asSequence() + regular.asSequence()) {
        val obj = item.asObjectOrNull() ?: continue
        val mime = obj["mimeType"].strOrNull() ?: continue
        val mimeLow = mime.lowercase()
        val url = obj["url"].strOrNull()?.trim().orEmpty()
        if (url.isEmpty()) continue
        val bitrate = obj["bitrate"].longOrNull() ?: 0L
        val itag = obj["itag"].longOrNull() ?: 0L
        val contentLength = obj["contentLength"].longOrNull()
        val cleanMime = mime.substringBefore(';').trim().ifEmpty { "audio/mp4" }

        val isOpusItag = itag in OPUS_ITAGS
        when {
            mimeLow.startsWith("audio/webm") &&
                (mimeLow.contains("opus") || isOpusItag) &&
                !mimeLow.contains("vorbis") -> {
                opus.add(
                    SelectedAudioFormat(
                        url = url,
                        mimeType = cleanMime,
                        bitrate = bitrate,
                        itag = itag,
                        contentLength = contentLength,
                        hasAudio = true,
                    ),
                )
            }
            mimeLow.startsWith("audio/mp4") || mimeLow.startsWith("audio/mpeg") -> {
                aac.add(
                    SelectedAudioFormat(
                        url = url,
                        mimeType = cleanMime,
                        bitrate = bitrate,
                        itag = itag,
                        contentLength = contentLength,
                        hasAudio = true,
                    ),
                )
            }
            mimeLow.startsWith("video/mp4") -> {
                val height = obj["height"].longOrNull() ?: 0L
                if (item in regular) {
                    muxedFallback.add(
                        SelectedAudioFormat(
                            url = url,
                            mimeType = cleanMime,
                            bitrate = if (height > 0) bitrate else bitrate,
                            itag = itag,
                            contentLength = contentLength,
                            hasAudio = true,
                        ),
                    )
                }
            }
        }
    }

    if (quality.equals("low", ignoreCase = true)) {
        val tagged = opus.map { true to it } + aac.map { false to it }
        if (tagged.isNotEmpty()) {
            return tagged.minWithOrNull(
                compareBy<Pair<Boolean, SelectedAudioFormat>>(
                    { it.second.bitrate < 40_000L },
                    { it.second.bitrate },
                    { !it.first },
                ),
            )?.second
        }
        return muxedFallback.minByOrNull { it.bitrate }
    }

    opus.maxByOrNull { it.bitrate }?.let { return it }
    aac.maxByOrNull { it.bitrate }?.let { return it }
    return muxedFallback.maxByOrNull { it.bitrate }
}

fun resolveExpiryMs(streamUrl: String, apiExpireSecs: Long?, nowMs: Long = System.currentTimeMillis()): Long {
    val expireParam = streamUrl.toHttpUrlOrNull()?.queryParameter("expire")?.toLongOrNull()
    if (expireParam != null && expireParam > 0L) {
        return expireParam * 1000L
    }
    val secs = (apiExpireSecs ?: DEFAULT_EXPIRE_SECS).coerceAtLeast(1L)
    return nowMs + secs * 1000L
}

class StreamResolver(private val http: OkHttpClient) {
    private val cache = ConcurrentHashMap<Pair<String, String>, ResolvedStream>()
    private val failedClients = ConcurrentHashMap<String, Long>()
    @Volatile
    private var lastSuccessfulClient: String? = null
    private val visitorMutex = Mutex()
    @Volatile
    private var visitorData: String? = null

    fun invalidate(videoId: String) {
        cache.keys.filter { it.first == videoId }.forEach { cache.remove(it) }
    }

    suspend fun resolve(videoId: String, quality: String = "high"): Result<ResolvedStream> {
        val qTag = if (quality.equals("low", ignoreCase = true)) "low" else "high"
        return resolveKind(videoId, qTag)
    }

    suspend fun resolveWithFallback(
        yt: InnerTubeClient,
        videoId: String,
        title: String,
        artist: String,
        quality: String = "high",
    ): Result<ResolvedStream> {
        val qTag = if (quality.equals("low", ignoreCase = true)) "low" else "high"
        val primary = resolve(videoId, qTag)
        if (primary.isSuccess || title.isBlank()) return primary

        val query = "${title.trim()} ${artist.trim()}".trim()
        val candidates = yt.search(query, "songs", null).getOrNull()?.tracks.orEmpty()
        val tried = hashSetOf(videoId)
        var attempts = 0
        for (cand in candidates) {
            if (!tried.add(cand.videoId)) continue
            attempts++
            val res = resolve(cand.videoId, qTag)
            if (res.isSuccess) {
                val stream = res.getOrThrow()
                putCached(videoId to qTag, stream)
                return Result.success(stream)
            }
            if (attempts >= 3) break
        }
        return primary
    }

    private suspend fun resolveKind(videoId: String, cacheTag: String): Result<ResolvedStream> {
        val key = videoId to cacheTag
        cache[key]?.let { cached ->
            if (cached.expiresAtMs > System.currentTimeMillis() + EXPIRY_SAFETY_MS) {
                return Result.success(cached)
            }
        }

        var lastErrors = emptyList<String>()
        for (refresh in listOf(false, true)) {
            val vd = ensureVisitorData(refresh).getOrNull()
            val ordered = orderedClients()
            val passErrors = mutableListOf<String>()

            for (client in ordered) {
                val attempt = tryClient(videoId, cacheTag, client, vd)
                if (attempt.isSuccess) {
                    val resolved = attempt.getOrThrow()
                    lastSuccessfulClient = client.key
                    putCached(key, resolved)
                    return Result.success(resolved)
                }
                passErrors.add("${client.key}: ${attempt.exceptionOrNull()?.message ?: "unknown"}")
            }
            lastErrors = passErrors
            failedClients.clear()
        }

        return Result.failure(
            IllegalStateException(
                "All playback clients failed for $videoId ($cacheTag): ${lastErrors.joinToString(" | ")}",
            ),
        )
    }

    private fun putCached(key: Pair<String, String>, stream: ResolvedStream) {
        if (cache.size >= MAX_STREAM_CACHE) {
            cache.clear()
        }
        cache[key] = stream
    }

    private fun orderedClients(): List<YouTubeClientProfile> {
        val now = System.currentTimeMillis()
        val active = mutableListOf<YouTubeClientProfile>()
        val cooled = mutableListOf<YouTubeClientProfile>()
        for (c in YouTubeClients.PLAYBACK_FALLBACK_CLIENTS) {
            val until = failedClients[c.key] ?: 0L
            if (until > now) cooled.add(c) else active.add(c)
        }
        val pref = lastSuccessfulClient
        if (pref != null) {
            val idx = active.indexOfFirst { it.key == pref }
            if (idx > 0) {
                val picked = active.removeAt(idx)
                active.add(0, picked)
            }
        }
        return active + cooled
    }

    private suspend fun ensureVisitorData(forceRefresh: Boolean): Result<String> =
        visitorMutex.withLock {
            if (!forceRefresh) {
                visitorData?.let { return Result.success(it) }
            }
            withContext(Dispatchers.IO) {
                runCatching {
                    val url = "${YouTubeClients.WEB_REMIX.apiUrl("browse")}?prettyPrint=false"
                    val bodyObj = buildJsonObject {
                        put("context", YouTubeClients.WEB_REMIX.buildContext(null, "US", "en"))
                        put("browseId", "FEmusic_home")
                    }
                    val req = YouTubeClients.WEB_REMIX
                        .applyHeaders(Request.Builder().url(url), null, null)
                        .post(bodyObj.toString().toRequestBody(JSON_MEDIA_TYPE))
                        .build()
                    val text = http.newCall(req).execute().use { resp ->
                        if (!resp.isSuccessful) error("visitorData HTTP ${resp.code}")
                        resp.body?.string().orEmpty()
                    }
                    val payload = MoribleJson.parseToJsonElement(text)
                    val vd = payload.pointer("/responseContext/visitorData").strOrNull()?.trim()
                        ?.takeIf { it.isNotEmpty() }
                        ?: error("visitorData missing in browse response")
                    visitorData = vd
                    vd
                }
            }
        }

    private suspend fun tryClient(
        videoId: String,
        quality: String,
        client: YouTubeClientProfile,
        visitorData: String?,
    ): Result<ResolvedStream> = withContext(Dispatchers.IO) {
        runCatching {
            val url = "${client.apiUrl("player")}?prettyPrint=false"
            val bodyObj = buildJsonObject {
                put("context", client.buildContext(visitorData, "US", "en"))
                put("videoId", videoId)
                put("contentCheckOk", true)
                put("racyCheckOk", true)
            }
            val req = client
                .applyHeaders(Request.Builder().url(url), null, visitorData)
                .post(bodyObj.toString().toRequestBody(JSON_MEDIA_TYPE))
                .build()

            val rawJson = http.newCall(req).execute().use { resp ->
                if (!resp.isSuccessful) error("player HTTP ${resp.code}")
                resp.body?.string().orEmpty()
            }
            val payload = MoribleJson.parseToJsonElement(rawJson)
            val playability = payload.pointer("/playabilityStatus/status").strOrNull().orEmpty()
            if (playability != "OK") {
                val reason = payload.pointer("/playabilityStatus/reason").strOrNull() ?: "unplayable"
                error("playability=$playability ($reason)")
            }

            val format = pickBestAudioFormat(payload, quality)
                ?: error("no direct Opus/AAC/MP4 audio format URL")

            val probeStatus = probeStream(format.url, client.userAgent, format.contentLength)
            if (probeStatus in setOf(403, 404, 410, 416)) {
                failedClients[client.key] = System.currentTimeMillis() + CLIENT_COOLDOWN_MS
                error("probe HTTP $probeStatus")
            }
            if (probeStatus !in 200..299) {
                error("unexpected probe HTTP $probeStatus")
            }

            val author = payload.pointer("/videoDetails/author").strOrNull().orEmpty()
            val apiExpire = payload.pointer("/streamingData/expiresInSeconds").longOrNull()
            ResolvedStream(
                url = format.url,
                mimeType = format.mimeType,
                bitrate = format.bitrate,
                itag = format.itag,
                contentLength = format.contentLength,
                userAgent = client.userAgent,
                clientKey = client.key,
                expiresAtMs = resolveExpiryMs(format.url, apiExpire),
                hasAudio = format.hasAudio,
                resolvedVideoId = videoId,
                author = cleanStreamAuthor(author),
            )
        }
    }

    private fun probeStream(streamUrl: String, userAgent: String, contentLength: Long?): Int {
        val range = if (contentLength != null && contentLength > 1_100_000L) {
            "bytes=${contentLength - 65_536L}-${contentLength - 1L}"
        } else {
            "bytes=0-65535"
        }
        val req = Request.Builder()
            .url(streamUrl)
            .header("User-Agent", userAgent)
            .header("Range", range)
            .get()
            .build()
        return http.newCall(req).execute().use { it.code }
    }
}
