package com.shina.morible.core.model

import kotlinx.serialization.Serializable

@Serializable
data class TrackItem(
    val videoId: String,
    val title: String,
    val artist: String,
    val artistId: String? = null,
    val album: String = "",
    val albumId: String? = null,
    val thumbnail: String = "",
    val durationSecs: Long = 0L,
    val durationText: String = "",
    val isAutoplay: Boolean = false,
)

@Serializable
sealed interface HomeItem {
    @Serializable
    data class Track(val track: TrackItem) : HomeItem

    @Serializable
    data class Card(val card: BrowseCard) : HomeItem
}

@Serializable
data class BrowseCard(
    val id: String,
    val cardType: String, // "album" | "artist" | "playlist"
    val title: String,
    val subtitle: String,
    val thumbnail: String,
    val videoId: String? = null,
)

@Serializable
data class HomeSection(
    val title: String,
    val items: List<HomeItem>,
)

@Serializable
data class StoredTrack(
    val videoId: String,
    val title: String,
    val artist: String,
    val album: String = "",
    val thumbnail: String = "",
    val durationSecs: Long = 0L,
    val timestamp: Long = 0L,
)

@Serializable
data class PlaylistSummary(
    val id: Long,
    val name: String,
    val createdAt: Long,
    val trackCount: Long,
    val thumbnail: String? = null,
    val coverThumbnails: List<String> = emptyList(),
)

@Serializable
data class DownloadRecord(
    val videoId: String,
    val title: String,
    val artist: String,
    val album: String,
    val thumbnail: String,
    val durationSecs: Long,
    val filePath: String,
    val mimeType: String,
    val mediaType: String = "audio",
    val sizeBytes: Long,
    val downloadedAt: Long,
)

@Serializable
data class ArtistAffinity(
    val name: String,
    val score: Long,
)

@Serializable
data class TasteProfile(
    val totalLikes: Long,
    val totalPlays: Long,
    val topArtists: List<ArtistAffinity>,
    val seedTracks: List<StoredTrack>,
)

@Serializable
data class PersonalizedHome(
    val taste: TasteProfile,
    val quickPicks: List<TrackItem>,
    val becauseYouLiked: List<HomeSection>,
    val editorialSections: List<HomeSection>,
)

@Serializable
data class SearchResults(
    val tracks: List<TrackItem>,
    val cards: List<BrowseCard>,
)

@Serializable
data class CollectionPage(
    val browseId: String,
    val title: String,
    val subtitle: String,
    val description: String,
    val thumbnail: String,
    val tracks: List<TrackItem>,
    val sections: List<HomeSection>,
)

@Serializable
data class ResolvedStream(
    val url: String,
    val mimeType: String,
    val bitrate: Long,
    val itag: Long,
    val contentLength: Long? = null,
    val userAgent: String,
    val clientKey: String,
    val expiresAtMs: Long,
    val hasAudio: Boolean,
    val resolvedVideoId: String,
    val author: String? = null,
) {
    fun formatSummary(codecTag: String): String =
        "$codecTag itag=$itag ${bitrate / 1000}kbps ($clientKey)"
}

@Serializable
data class LyricLine(
    val timeMs: Long,
    val text: String,
)

@Serializable
data class LyricsResult(
    val synced: Boolean,
    val lines: List<LyricLine>,
    val plain: String? = null,
    val source: String = "LrcLib",
)

interface TasteDataSource {
    fun getTasteProfile(): TasteProfile
    fun listDislikedIds(): Set<String>
    fun listRecentPlayedIds(withinSecs: Long): Set<String>
}
