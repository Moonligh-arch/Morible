package com.shina.morible.core.network

import com.shina.morible.core.model.BrowseCard
import com.shina.morible.core.model.CollectionPage
import com.shina.morible.core.model.HomeItem
import com.shina.morible.core.model.HomeSection
import com.shina.morible.core.model.PersonalizedHome
import com.shina.morible.core.model.SearchResults
import com.shina.morible.core.model.TasteDataSource
import com.shina.morible.core.model.TasteProfile
import com.shina.morible.core.model.TrackItem
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

private val INNERTUBE_JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
private val PLACEHOLDER_EXACT = setOf(
    "",
    "-",
    "song",
    "video",
    "ep",
    "single",
    "album",
    "unknown artist",
    "youtube music",
    "audio",
    "playlist",
    "podcast",
    "live",
)
private val VIEW_MARKERS = listOf(
    "views",
    "view",
    "plays",
    "play",
    "watching",
    "listeners",
    "penayangan",
    "ditonton",
    "kali diputar",
    "diputar",
    "pendengar",
)

private fun hasWordMarker(haystack: String, needle: String): Boolean {
    var start = 0
    while (true) {
        val idx = haystack.indexOf(needle, start)
        if (idx < 0) return false
        val end = idx + needle.length
        val leftOk = idx == 0 || !haystack[idx - 1].isLetterOrDigit()
        val rightOk = end == haystack.length || !haystack[end].isLetterOrDigit()
        if (leftOk && rightOk) return true
        start = idx + 1
    }
}

fun isPlaceholderArtist(raw: String): Boolean {
    val s = raw.trim().lowercase()
    if (s in PLACEHOLDER_EXACT) return true
    val first = s.firstOrNull()
    if (first != null && first in '0'..'9') {
        return VIEW_MARKERS.any { hasWordMarker(s, it) }
    }
    return false
}

fun sanitizeArtistFromParts(parts: Sequence<String>): String =
    parts.map { it.trim() }
        .firstOrNull { it.isNotEmpty() && !looksLikeDuration(it) && !isPlaceholderArtist(it) }
        ?: "-"

fun cleanPrimaryArtistName(raw: String): String {
    var s = raw.trim()
    if (s.endsWith(" - Topic")) {
        s = s.removeSuffix(" - Topic").trim()
    }
    for (sep in listOf(" • ", "•", " & ", ", ", " feat. ", " ft. ", " Feat. ", " Ft. ")) {
        val idx = s.indexOf(sep)
        if (idx >= 0) {
            s = s.substring(0, idx).trim()
        }
    }
    val low = s.lowercase()
    return if (isPlaceholderArtist(s) || low == "you") "" else s
}

fun parseDurationSecs(text: String): Long {
    val parts = text.trim().split(':')
    return when (parts.size) {
        2 -> {
            val m = parts[0].toLongOrNull() ?: 0L
            val s = parts[1].toLongOrNull() ?: 0L
            m * 60L + s
        }
        3 -> {
            val h = parts[0].toLongOrNull() ?: 0L
            val m = parts[1].toLongOrNull() ?: 0L
            val s = parts[2].toLongOrNull() ?: 0L
            h * 3600L + m * 60L + s
        }
        else -> 0L
    }
}

fun formatDurationSecs(secs: Long): String {
    if (secs <= 0L) return ""
    val h = secs / 3600L
    val m = (secs % 3600L) / 60L
    val s = secs % 60L
    return if (h > 0L) {
        "%d:%02d:%02d".format(h, m, s)
    } else {
        "%d:%02d".format(m, s)
    }
}

fun looksLikeDuration(text: String): Boolean {
    val trimmed = text.trim()
    val parts = trimmed.split(':')
    return (parts.size == 2 || parts.size == 3) &&
        parts.all { p -> p.isNotEmpty() && p.all { it in '0'..'9' } }
}

private fun shufflePool(pool: MutableList<TrackItem>, seed: Long) {
    if (pool.size <= 1) return
    var rng = seed or 1L
    for (i in pool.lastIndex downTo 1) {
        rng = rng xor (rng shl 13)
        rng = rng xor (rng ushr 7)
        rng = rng xor (rng shl 17)
        val j = ((rng ushr 1) % (i + 1).toLong()).toInt()
        val tmp = pool[i]
        pool[i] = pool[j]
        pool[j] = tmp
    }
}

private fun mixArtistKey(track: TrackItem): String {
    val cleaned = cleanPrimaryArtistName(track.artist).lowercase()
    return cleaned.ifEmpty { "vid:${track.videoId}" }
}

/**
 * 70% familiar / 30% discovery mix with Artist Diversity Cap and 3-pass cooldown fallback.
 */
fun buildDiverseMix(
    familiar: List<TrackItem>,
    discovery: List<TrackItem>,
    excludeIds: Set<String>,
    cooldownIds: Set<String>,
    target: Int,
    maxPerArtist: Int,
    seed: Long,
): List<TrackItem> {
    if (target <= 0) return emptyList()
    val famPool = familiar.toMutableList().also { shufflePool(it, seed) }
    val discPool = discovery.toMutableList().also {
        shufflePool(it, seed.rotateLeft(17) xor 0x9E3779B97F4A7C15UL.toLong())
    }

    val familiarQuota = (target * 70 + 50) / 100
    val discoveryQuota = (target - familiarQuota).coerceAtLeast(0)

    val seenIds = excludeIds.toMutableSet()
    val artistCounts = HashMap<String, Int>()
    val famPicked = ArrayList<TrackItem>(familiarQuota)
    val discPicked = ArrayList<TrackItem>(discoveryQuota)

    fun tryTake(t: TrackItem, respectCooldown: Boolean): Boolean {
        if (t.videoId in seenIds) return false
        if (respectCooldown && t.videoId in cooldownIds) return false
        val key = mixArtistKey(t)
        val cnt = artistCounts[key] ?: 0
        if (cnt >= maxPerArtist) return false
        seenIds.add(t.videoId)
        artistCounts[key] = cnt + 1
        return true
    }

    for (t in famPool) {
        if (famPicked.size >= familiarQuota) break
        if (tryTake(t, true)) famPicked.add(t)
    }
    for (t in discPool) {
        if (discPicked.size >= discoveryQuota) break
        if (tryTake(t, true)) discPicked.add(t)
    }

    val out = ArrayList<TrackItem>(target)
    var fi = 0
    var di = 0
    while (fi < famPicked.size || di < discPicked.size) {
        repeat(2) {
            if (fi < famPicked.size) out.add(famPicked[fi++])
        }
        if (di < discPicked.size) out.add(discPicked[di++])
    }

    if (out.size < target) {
        for (t in famPool.asSequence() + discPool.asSequence()) {
            if (out.size >= target) break
            if (tryTake(t, true)) out.add(t)
        }
    }
    if (out.size < target) {
        for (t in famPool.asSequence() + discPool.asSequence()) {
            if (out.size >= target) break
            if (tryTake(t, false)) out.add(t)
        }
    }
    return out
}

class InnerTubeClient(private val http: OkHttpClient) {
    @Volatile
    private var visitorData: String? = null
    @Volatile
    private var region: String = "US"

    fun setRegion(code: String) {
        region = when (code.trim().uppercase()) {
            "ID" -> "ID"
            "JP" -> "JP"
            "KR" -> "KR"
            "GB" -> "GB"
            else -> "US"
        }
    }

    fun regionCode(): String = region

    private suspend fun postWebRemix(
        endpoint: String,
        bodyBuilder: MutableMap<String, JsonElement>.() -> Unit,
        cookie: String? = null,
    ): JsonElement = withContext(Dispatchers.IO) {
        val vd = visitorData
        val gl = region
        val bodyMap = linkedMapOf<String, JsonElement>().apply(bodyBuilder)
        bodyMap["context"] = YouTubeClients.WEB_REMIX.buildContext(vd, gl, "en")
        val payloadStr = JsonObject(bodyMap).toString()

        val url = "${YouTubeClients.WEB_REMIX.apiUrl(endpoint)}?prettyPrint=false"
        val req = YouTubeClients.WEB_REMIX
            .applyHeaders(Request.Builder().url(url), cookie, vd)
            .post(payloadStr.toRequestBody(INNERTUBE_JSON_MEDIA_TYPE))
            .build()

        val raw = http.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) error("InnerTube $endpoint HTTP ${resp.code}")
            resp.body?.string().orEmpty()
        }
        val json = MoribleJson.parseToJsonElement(raw)
        val newVd = json.pointer("/responseContext/visitorData").strOrNull()
        if (!newVd.isNullOrEmpty() && visitorData == null) {
            visitorData = newVd
        }
        json
    }

    suspend fun getHome(cookie: String? = null): Result<List<HomeSection>> = runCatching {
        val json = postWebRemix("browse", { put("browseId", JsonPrimitive("FEmusic_home")) }, cookie)
        val sections = mutableListOf<HomeSection>()
        collectSections(json, sections)
        sections
    }

    suspend fun getPersonalizedHome(
        db: TasteDataSource,
        cookie: String? = null,
        includeEditorial: Boolean = false,
    ): Result<PersonalizedHome> = runCatching {
        val taste = db.getTasteProfile()
        val disliked = db.listDislikedIds()
        val cooldownIds = db.listRecentPlayedIds(3L * 3600L)
        val gl = region
        val rot = (System.currentTimeMillis() / 30_000L).toInt()

        val seedPoolLen = minOf(taste.seedTracks.size, 4)
        val seedVid = if (seedPoolLen > 0) taste.seedTracks[rot % seedPoolLen].videoId else null
        val topArtist1 = taste.topArtists.firstOrNull()?.name
        val topArtist2 = if (taste.topArtists.size > 2) {
            val tail = taste.topArtists.drop(1)
            tail[rot % tail.size].name
        } else {
            taste.topArtists.getOrNull(1)?.name
        }

        val coldQuery = when (gl) {
            "ID" -> "top hits Indonesia"
            "JP" -> "top hits Japan"
            "KR" -> "K-Pop top hits"
            else -> "top music hits"
        }
        val discQuery = topArtist1?.let { "$it mix" } ?: coldQuery

        coroutineScope {
            val quickDef = async {
                val upNext = seedVid?.let { getUpNext(it, null, cookie).getOrNull() }.orEmpty()
                if (upNext.isNotEmpty()) upNext else search(coldQuery, "songs", cookie).getOrNull()?.tracks.orEmpty()
            }
            val art1Def = async {
                topArtist1?.let { a -> search(a, "songs", cookie).getOrNull()?.let { a to it.tracks } }
            }
            val art2Def = async {
                topArtist2?.let { a -> search(a, "songs", cookie).getOrNull()?.let { a to it.tracks } }
            }
            val discDef = async {
                search(discQuery, "songs", cookie).getOrNull()?.tracks.orEmpty()
            }
            val edDef = async {
                if (includeEditorial) getHome(cookie).getOrDefault(emptyList()) else emptyList()
            }

            val quickRes = quickDef.await()
            val art1Res = art1Def.await()
            val art2Res = art2Def.await()
            val discTracks = discDef.await()
            val editorial = edDef.await()

            val familiarPool = mutableListOf<TrackItem>()
            familiarPool.addAll(quickRes.filter { it.thumbnail.isNotEmpty() })
            listOfNotNull(art1Res, art2Res).forEach { (_, tracks) ->
                familiarPool.addAll(tracks.filter { it.thumbnail.isNotEmpty() })
            }

            val top3Lower = taste.topArtists.take(3).map { it.name.lowercase() }.toSet()
            val discoveryPool = discTracks.filter {
                it.thumbnail.isNotEmpty() && cleanPrimaryArtistName(it.artist).lowercase() !in top3Lower
            }.toMutableList()
            if (discoveryPool.size < 8) {
                val extra = search(coldQuery, "songs", cookie).getOrNull()?.tracks.orEmpty()
                discoveryPool.addAll(extra.filter { it.thumbnail.isNotEmpty() })
            }

            val quickPicks = buildDiverseMix(
                familiar = familiarPool,
                discovery = discoveryPool,
                excludeIds = disliked,
                cooldownIds = cooldownIds,
                target = 20,
                maxPerArtist = 2,
                seed = rot.toLong(),
            )
            val seenQuick = quickPicks.map { it.videoId }.toSet()

            val becauseYouLiked = mutableListOf<HomeSection>()
            for ((artistName, tracks) in listOfNotNull(art1Res, art2Res)) {
                val items = tracks.asSequence()
                    .filter { it.thumbnail.isNotEmpty() && it.videoId !in disliked && it.videoId !in seenQuick }
                    .take(12)
                    .map { HomeItem.Track(it) }
                    .toList()
                if (items.isNotEmpty()) {
                    becauseYouLiked.add(HomeSection("Because you like $artistName", items))
                }
            }

            PersonalizedHome(
                taste = taste,
                quickPicks = quickPicks,
                becauseYouLiked = becauseYouLiked,
                editorialSections = editorial,
            )
        }
    }

    suspend fun getAutoplayTracks(
        seedVideoId: String,
        excludeIds: Set<String>,
        cooldownIds: Set<String>,
        taste: TasteProfile,
        cookie: String? = null,
    ): Result<List<TrackItem>> = runCatching {
        val familiar = getUpNext(seedVideoId, null, cookie).getOrDefault(emptyList()).toMutableList()
        val seedNum = System.currentTimeMillis()
        val discovery = mutableListOf<TrackItem>()

        if (taste.topArtists.isNotEmpty()) {
            val n = taste.topArtists.size
            val idx = ((seedNum / 3L) % n.toLong()).toInt()
            taste.topArtists.getOrNull(idx)?.let { art ->
                search(art.name, "songs", cookie).getOrNull()?.tracks?.let { familiar.addAll(it) }
            }
            taste.topArtists.getOrNull((idx + 1) % n)?.let { discArt ->
                search("${discArt.name} mix", "songs", cookie).getOrNull()?.tracks?.let {
                    discovery.addAll(it)
                }
            }
        } else {
            search("top music hits", "songs", cookie).getOrNull()?.tracks?.let { discovery.addAll(it) }
        }

        buildDiverseMix(
            familiar = familiar,
            discovery = discovery,
            excludeIds = excludeIds,
            cooldownIds = cooldownIds,
            target = 15,
            maxPerArtist = 2,
            seed = seedNum,
        ).map { it.copy(isAutoplay = true) }
    }

    suspend fun search(
        query: String,
        filter: String = "songs",
        cookie: String? = null,
    ): Result<SearchResults> = runCatching {
        val params = when (filter) {
            "songs" -> "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"
            "albums" -> "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D"
            "artists" -> "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D"
            "playlists" -> "EgeKAQQoAEABagoQAxAEEAoQCRAF"
            else -> null
        }
        val json = postWebRemix(
            "search",
            {
                put("query", kotlinx.serialization.json.JsonPrimitive(query))
                if (params != null) put("params", kotlinx.serialization.json.JsonPrimitive(params))
            },
            cookie,
        )
        val tracks = mutableListOf<TrackItem>()
        val cards = mutableListOf<BrowseCard>()
        collectSearchItems(json, tracks, cards)
        SearchResults(tracks, cards)
    }

    suspend fun searchSuggestions(query: String, cookie: String? = null): Result<List<String>> = runCatching {
        if (query.isBlank()) return@runCatching emptyList()
        val json = postWebRemix(
            "music/get_search_suggestions",
            { put("input", kotlinx.serialization.json.JsonPrimitive(query)) },
            cookie,
        )
        val out = mutableListOf<String>()
        collectSuggestions(json, out)
        out.distinct().take(10)
    }

    suspend fun getCollection(browseId: String, cookie: String? = null): Result<CollectionPage> = runCatching {
        val json = postWebRemix(
            "browse",
            { put("browseId", kotlinx.serialization.json.JsonPrimitive(browseId)) },
            cookie,
        )
        val (title, subtitle, desc, thumb) = extractCollectionHeader(json)
        val tracks = mutableListOf<TrackItem>()
        collectCollectionTracks(json, thumb, tracks)
        val sections = mutableListOf<HomeSection>()
        collectCarouselSections(json, sections)
        CollectionPage(
            browseId = browseId,
            title = title.ifEmpty { browseId },
            subtitle = subtitle,
            description = desc,
            thumbnail = thumb,
            tracks = tracks,
            sections = sections,
        )
    }

    suspend fun getUpNext(
        videoId: String,
        playlistId: String? = null,
        cookie: String? = null,
    ): Result<List<TrackItem>> = runCatching {
        val radioId = playlistId?.takeIf { it.isNotBlank() } ?: "RDAMVM$videoId"
        val json = postWebRemix(
            "next",
            {
                put("videoId", kotlinx.serialization.json.JsonPrimitive(videoId))
                put("playlistId", kotlinx.serialization.json.JsonPrimitive(radioId))
                put("enablePersistentPlaylistPanel", kotlinx.serialization.json.JsonPrimitive(true))
            },
            cookie,
        )
        val tracks = mutableListOf<TrackItem>()
        collectPanelTracks(json, tracks)
        tracks
    }

    suspend fun resolveArtistBrowseId(artistName: String, cookie: String? = null): String? {
        val cleaned = cleanPrimaryArtistName(artistName)
        if (cleaned.isEmpty()) return null
        val sr = search(cleaned, "artists", cookie).getOrNull() ?: return null
        val low = cleaned.lowercase()
        return sr.cards.firstOrNull {
            (it.cardType == "artist" || it.id.startsWith("UC")) && it.title.trim().lowercase() == low
        }?.id ?: sr.cards.firstOrNull {
            it.cardType == "artist" || it.id.startsWith("UC")
        }?.id
    }
}

private fun JsonElement?.extractArtistIdFromRuns(): String? {
    val runs = asObjectOrNull()?.get("runs").asArrayOrNull() ?: return null
    for (r in runs) {
        val bid = r.pointer("/navigationEndpoint/browseEndpoint/browseId").strOrNull() ?: continue
        val pt = r.pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType").strOrNull().orEmpty()
        if (pt == "MUSIC_PAGE_TYPE_ARTIST" || bid.startsWith("UC")) return bid
    }
    return null
}

private fun parseResponsiveItem(renderer: JsonElement, fallbackThumb: String): HomeItem? {
    val flex = renderer.asObjectOrNull()?.get("flexColumns").asArrayOrNull() ?: return null
    val title = flex.firstOrNull()
        ?.pointer("/musicResponsiveListItemFlexColumnRenderer/text")
        .runsText()
    if (title.isBlank()) return null

    var thumb = renderer.pointer("/thumbnail/musicThumbnailRenderer/thumbnail").bestThumbnail()
    if (thumb.isEmpty() && fallbackThumb.isNotEmpty()) thumb = fallbackThumb

    val videoId = renderer.pointer("/playlistItemData/videoId").strOrNull()
        ?: renderer.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId").strOrNull()
        ?: renderer.pointer("/navigationEndpoint/watchEndpoint/videoId").strOrNull()

    val browseId = renderer.pointer("/navigationEndpoint/browseEndpoint/browseId").strOrNull()
    val pageType = renderer.pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType").strOrNull().orEmpty()

    val artists = mutableListOf<String>()
    var artistId: String? = null
    var album = ""
    var albumId: String? = null
    var durationText = ""
    val subtitleParts = mutableListOf<String>()

    for (col in flex.drop(1)) {
        val runs = col.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs").asArrayOrNull() ?: continue
        for (r in runs) {
            val text = r.asObjectOrNull()?.get("text").strOrNull()?.trim().orEmpty()
            if (text.isEmpty() || text == "•" || text == "&" || text == ",") continue
            subtitleParts.add(text)
            if (looksLikeDuration(text)) {
                durationText = text
                continue
            }
            val bid = r.pointer("/navigationEndpoint/browseEndpoint/browseId").strOrNull()
            val pt = r.pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType").strOrNull().orEmpty()
            if (pt == "MUSIC_PAGE_TYPE_ARTIST" || (bid != null && bid.startsWith("UC"))) {
                artists.add(text)
                if (artistId == null) artistId = bid
            } else if (pt == "MUSIC_PAGE_TYPE_ALBUM" || (bid != null && bid.startsWith("MPREb_"))) {
                if (album.isEmpty()) {
                    album = text
                    albumId = bid
                }
            }
        }
    }

    if (durationText.isEmpty()) {
        val fixed = renderer.asObjectOrNull()?.get("fixedColumns").asArrayOrNull().orEmpty()
        for (col in fixed) {
            val t = col.pointer("/musicResponsiveListItemFixedColumnRenderer/text").runsText()
            if (looksLikeDuration(t)) {
                durationText = t.trim()
                break
            }
        }
    }

    if (videoId != null) {
        val cleanArtists = artists.map { it.trim() }.filter { !isPlaceholderArtist(it) }
        val artistStr = if (cleanArtists.isNotEmpty()) {
            cleanArtists.joinToString(", ")
        } else {
            sanitizeArtistFromParts(subtitleParts.asSequence())
        }
        val durationSecs = parseDurationSecs(durationText)
        return HomeItem.Track(
            TrackItem(
                videoId = videoId,
                title = title,
                artist = artistStr,
                artistId = artistId,
                album = album,
                albumId = albumId,
                thumbnail = thumb,
                durationSecs = durationSecs,
                durationText = durationText.ifEmpty { formatDurationSecs(durationSecs) },
            ),
        )
    }

    if (browseId != null) {
        val cardType = when {
            pageType == "MUSIC_PAGE_TYPE_ARTIST" || browseId.startsWith("UC") -> "artist"
            pageType == "MUSIC_PAGE_TYPE_ALBUM" || browseId.startsWith("MPREb_") -> "album"
            else -> "playlist"
        }
        return HomeItem.Card(
            BrowseCard(
                id = browseId,
                cardType = cardType,
                title = title,
                subtitle = subtitleParts.joinToString(" • "),
                thumbnail = thumb,
            ),
        )
    }
    return null
}

private fun parseTwoRowItem(renderer: JsonElement): HomeItem? {
    val obj = renderer.asObjectOrNull() ?: return null
    val title = obj["title"].runsText()
    if (title.isBlank()) return null
    val subtitle = obj["subtitle"].runsText()
    val thumb = renderer.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail").bestThumbnail()
    if (thumb.isEmpty()) return null

    val vid = renderer.pointer("/navigationEndpoint/watchEndpoint/videoId").strOrNull()
    if (vid != null) {
        val cleanArtist = sanitizeArtistFromParts(subtitle.split('•').asSequence())
        val artistId = obj["subtitle"].extractArtistIdFromRuns()
        return HomeItem.Track(
            TrackItem(
                videoId = vid,
                title = title,
                artist = cleanArtist,
                artistId = artistId,
                thumbnail = thumb,
            ),
        )
    }

    val bid = renderer.pointer("/navigationEndpoint/browseEndpoint/browseId").strOrNull() ?: return null
    val pt = renderer.pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType").strOrNull().orEmpty()
    val cardType = when {
        pt == "MUSIC_PAGE_TYPE_ARTIST" || bid.startsWith("UC") -> "artist"
        pt == "MUSIC_PAGE_TYPE_ALBUM" || bid.startsWith("MPREb_") -> "album"
        else -> "playlist"
    }
    return HomeItem.Card(
        BrowseCard(
            id = bid,
            cardType = cardType,
            title = title,
            subtitle = subtitle,
            thumbnail = thumb,
        ),
    )
}

private fun collectSections(valNode: JsonElement, out: MutableList<HomeSection>) {
    when (valNode) {
        is JsonObject -> {
            valNode["musicCarouselShelfRenderer"]?.let { carousel ->
                val title = carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title").runsText()
                val contents = carousel.asObjectOrNull()?.get("contents").asArrayOrNull().orEmpty()
                val items = contents.mapNotNull { c ->
                    c.asObjectOrNull()?.get("musicTwoRowItemRenderer")?.let(::parseTwoRowItem)
                        ?: c.asObjectOrNull()?.get("musicResponsiveListItemRenderer")?.let { parseResponsiveItem(it, "") }
                }
                if (title.isNotEmpty() && items.isNotEmpty()) out.add(HomeSection(title, items))
                return
            }
            valNode["musicShelfRenderer"]?.let { shelf ->
                val title = shelf.asObjectOrNull()?.get("title").runsText()
                val contents = shelf.asObjectOrNull()?.get("contents").asArrayOrNull().orEmpty()
                val items = contents.mapNotNull { c ->
                    c.asObjectOrNull()?.get("musicResponsiveListItemRenderer")?.let { parseResponsiveItem(it, "") }
                }
                if (title.isNotEmpty() && items.isNotEmpty()) out.add(HomeSection(title, items))
                return
            }
            for (child in valNode.values) collectSections(child, out)
        }
        is JsonArray -> for (child in valNode) collectSections(child, out)
        else -> Unit
    }
}

private fun collectCarouselSections(valNode: JsonElement, out: MutableList<HomeSection>) {
    when (valNode) {
        is JsonObject -> {
            valNode["musicCarouselShelfRenderer"]?.let { carousel ->
                val title = carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title").runsText()
                val contents = carousel.asObjectOrNull()?.get("contents").asArrayOrNull().orEmpty()
                val items = contents.mapNotNull { c ->
                    c.asObjectOrNull()?.get("musicTwoRowItemRenderer")?.let(::parseTwoRowItem)
                        ?: c.asObjectOrNull()?.get("musicResponsiveListItemRenderer")?.let { parseResponsiveItem(it, "") }
                }
                if (title.isNotEmpty() && items.isNotEmpty()) out.add(HomeSection(title, items))
                return
            }
            for (child in valNode.values) collectCarouselSections(child, out)
        }
        is JsonArray -> for (child in valNode) collectCarouselSections(child, out)
        else -> Unit
    }
}

private fun collectSearchItems(
    valNode: JsonElement,
    tracks: MutableList<TrackItem>,
    cards: MutableList<BrowseCard>,
) {
    when (valNode) {
        is JsonObject -> {
            valNode["musicResponsiveListItemRenderer"]?.let { r ->
                when (val item = parseResponsiveItem(r, "")) {
                    is HomeItem.Track -> tracks.add(item.track)
                    is HomeItem.Card -> cards.add(item.card)
                    null -> Unit
                }
                return
            }
            valNode["musicCardShelfRenderer"]?.let { cs ->
                val title = cs.asObjectOrNull()?.get("title").runsText()
                val subtitle = cs.asObjectOrNull()?.get("subtitle").runsText()
                val thumb = cs.pointer("/thumbnail/musicThumbnailRenderer/thumbnail").bestThumbnail()
                val vid = cs.pointer("/onTap/watchEndpoint/videoId").strOrNull()
                if (vid != null) {
                    tracks.add(
                        TrackItem(
                            videoId = vid,
                            title = title,
                            artist = sanitizeArtistFromParts(subtitle.split('•').asSequence()),
                            thumbnail = thumb,
                        ),
                    )
                } else {
                    val bid = cs.pointer("/onTap/browseEndpoint/browseId").strOrNull()
                    if (bid != null) {
                        val cardType = when {
                            bid.startsWith("UC") -> "artist"
                            bid.startsWith("MPREb_") -> "album"
                            else -> "playlist"
                        }
                        cards.add(BrowseCard(bid, cardType, title, subtitle, thumb))
                    }
                }
                val contents = cs.asObjectOrNull()?.get("contents").asArrayOrNull().orEmpty()
                for (c in contents) collectSearchItems(c, tracks, cards)
                return
            }
            for (child in valNode.values) collectSearchItems(child, tracks, cards)
        }
        is JsonArray -> for (child in valNode) collectSearchItems(child, tracks, cards)
        else -> Unit
    }
}

private fun collectSuggestions(valNode: JsonElement, out: MutableList<String>) {
    when (valNode) {
        is JsonObject -> {
            valNode["searchSuggestionRenderer"]?.let { r ->
                val text = r.asObjectOrNull()?.get("suggestion").runsText().trim()
                if (text.isNotEmpty()) out.add(text)
                return
            }
            for (child in valNode.values) collectSuggestions(child, out)
        }
        is JsonArray -> for (child in valNode) collectSuggestions(child, out)
        else -> Unit
    }
}

private data class CollectionHeader(
    val title: String = "",
    val subtitle: String = "",
    val description: String = "",
    val thumbnail: String = "",
)

private val HEADER_KEYS = listOf(
    "musicResponsiveHeaderRenderer",
    "musicDetailHeaderRenderer",
    "musicImmersiveHeaderRenderer",
    "musicVisualHeaderRenderer",
)

private fun extractCollectionHeader(valNode: JsonElement): CollectionHeader =
    findHeader(valNode) ?: CollectionHeader()

private fun findHeader(valNode: JsonElement): CollectionHeader? {
    when (valNode) {
        is JsonObject -> {
            for (key in HEADER_KEYS) {
                val h = valNode[key] ?: continue
                val title = h.asObjectOrNull()?.get("title").runsText()
                val subtitle = h.asObjectOrNull()?.get("subtitle").runsText()
                val desc = (h.pointer("/description/musicDescriptionShelfRenderer/description")
                    ?: h.asObjectOrNull()?.get("description")).runsText()
                val thumb = (h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail")
                    ?: h.pointer("/foregroundThumbnail/musicThumbnailRenderer/thumbnail")).bestThumbnail()
                return CollectionHeader(title, subtitle, desc, thumb)
            }
            for (child in valNode.values) {
                findHeader(child)?.let { return it }
            }
        }
        is JsonArray -> {
            for (child in valNode) {
                findHeader(child)?.let { return it }
            }
        }
        else -> Unit
    }
    return null
}

private fun collectCollectionTracks(valNode: JsonElement, fallbackThumb: String, out: MutableList<TrackItem>) {
    when (valNode) {
        is JsonObject -> {
            if ("musicCarouselShelfRenderer" in valNode) return
            valNode["musicResponsiveListItemRenderer"]?.let { r ->
                val item = parseResponsiveItem(r, fallbackThumb)
                if (item is HomeItem.Track) out.add(item.track)
                return
            }
            for (child in valNode.values) collectCollectionTracks(child, fallbackThumb, out)
        }
        is JsonArray -> for (child in valNode) collectCollectionTracks(child, fallbackThumb, out)
        else -> Unit
    }
}

private fun parsePanelVideoRenderer(r: JsonElement): TrackItem? {
    val obj = r.asObjectOrNull() ?: return null
    val videoId = obj["videoId"].strOrNull().orEmpty()
    val title = obj["title"].runsText()
    if (videoId.isEmpty() || title.isEmpty()) return null
    val bylineVal = obj["longBylineText"] ?: obj["shortBylineText"]
    val artistId = bylineVal.extractArtistIdFromRuns()
    val byline = bylineVal.runsText()
    val parts = byline.split('•').map { it.trim() }
    val artist = sanitizeArtistFromParts(parts.asSequence())
    val album = parts.dropWhile { it != artist }
        .drop(1)
        .firstOrNull { it.isNotEmpty() && !looksLikeDuration(it) && !isPlaceholderArtist(it) }
        .orEmpty()
    val durationText = obj["lengthText"].runsText()
    val durationSecs = parseDurationSecs(durationText)
    val thumb = obj["thumbnail"].bestThumbnail()
    return TrackItem(
        videoId = videoId,
        title = title,
        artist = artist,
        artistId = artistId,
        album = album,
        thumbnail = thumb,
        durationSecs = durationSecs,
        durationText = durationText,
    )
}

private fun collectPanelTracks(valNode: JsonElement, out: MutableList<TrackItem>) {
    when (valNode) {
        is JsonObject -> {
            valNode["playlistPanelVideoWrapperRenderer"]?.let { wrapper ->
                wrapper.pointer("/primaryRenderer/playlistPanelVideoRenderer")?.let { primary ->
                    parsePanelVideoRenderer(primary)?.let { out.add(it) }
                }
                return
            }
            valNode["playlistPanelVideoRenderer"]?.let { r ->
                parsePanelVideoRenderer(r)?.let { out.add(it) }
                return
            }
            for (child in valNode.values) collectPanelTracks(child, out)
        }
        is JsonArray -> for (child in valNode) collectPanelTracks(child, out)
        else -> Unit
    }
}
