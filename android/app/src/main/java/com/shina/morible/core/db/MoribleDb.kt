package com.shina.morible.core.db

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import com.shina.morible.core.model.ArtistAffinity
import com.shina.morible.core.model.DownloadRecord
import com.shina.morible.core.model.PlaylistSummary
import com.shina.morible.core.model.StoredTrack
import com.shina.morible.core.model.TasteDataSource
import com.shina.morible.core.model.TasteProfile
import com.shina.morible.core.network.isPlaceholderArtist

private const val DB_NAME = "morible.db"
private const val DB_VERSION = 1

class MoribleDb(context: Context) :
    SQLiteOpenHelper(context.applicationContext, DB_NAME, null, DB_VERSION),
    TasteDataSource {

    override fun onConfigure(db: SQLiteDatabase) {
        super.onConfigure(db)
        db.enableWriteAheadLogging()
        db.setForeignKeyConstraintsEnabled(true)
    }

    override fun onCreate(db: SQLiteDatabase) {
        val statements = listOf(
            """
            CREATE TABLE IF NOT EXISTS liked_songs (
                video_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                liked_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                video_id TEXT NOT NULL,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                played_at INTEGER NOT NULL
            )
            """.trimIndent(),
            "CREATE INDEX IF NOT EXISTS idx_history_played_at ON history(played_at DESC)",
            """
            CREATE TABLE IF NOT EXISTS playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                created_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS playlist_tracks (
                playlist_id INTEGER NOT NULL,
                video_id TEXT NOT NULL,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                position INTEGER NOT NULL,
                PRIMARY KEY (playlist_id, video_id),
                FOREIGN KEY (playlist_id) REFERENCES playlists(id) ON DELETE CASCADE
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS downloads (
                video_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                file_path TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                media_type TEXT NOT NULL DEFAULT 'audio',
                size_bytes INTEGER NOT NULL,
                downloaded_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS track_stats (
                video_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                play_count INTEGER NOT NULL DEFAULT 1,
                completed_count INTEGER NOT NULL DEFAULT 0,
                skip_count INTEGER NOT NULL DEFAULT 0,
                last_played_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS disliked_songs (
                video_id TEXT PRIMARY KEY,
                artist TEXT NOT NULL DEFAULT '',
                disliked_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS search_history (
                query TEXT PRIMARY KEY,
                searched_at INTEGER NOT NULL
            )
            """.trimIndent(),
            """
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )
            """.trimIndent(),
        )
        for (sql in statements) {
            db.execSQL(sql)
        }
        seedDefaultSettings(db)
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) = Unit

    private fun seedDefaultSettings(db: SQLiteDatabase) {
        val defaults = listOf(
            "theme_mode" to "pure_black",
            "dynamic_color" to "false",
            "audio_quality" to "high",
            "autoplay_enabled" to "true",
            "low_ram_mode" to "true",
            "music_region" to "GLOBAL",
        )
        for ((k, v) in defaults) {
            db.execSQL("INSERT OR IGNORE INTO settings (key, value) VALUES (?, ?)", arrayOf(k, v))
        }
    }

    private fun nowUnix(): Long = System.currentTimeMillis() / 1000L

    @Synchronized
    fun isLiked(videoId: String): Boolean =
        readableDatabase.rawQuery(
            "SELECT 1 FROM liked_songs WHERE video_id = ?",
            arrayOf(videoId),
        ).use { it.moveToFirst() }

    @Synchronized
    fun toggleLike(track: StoredTrack): Boolean {
        val db = writableDatabase
        val exists = db.rawQuery(
            "SELECT 1 FROM liked_songs WHERE video_id = ?",
            arrayOf(track.videoId),
        ).use { it.moveToFirst() }
        if (exists) {
            db.delete("liked_songs", "video_id = ?", arrayOf(track.videoId))
            return false
        }
        val cv = ContentValues().apply {
            put("video_id", track.videoId)
            put("title", track.title)
            put("artist", track.artist)
            put("album", track.album)
            put("thumbnail", track.thumbnail)
            put("duration_secs", track.durationSecs)
            put("liked_at", nowUnix())
        }
        db.insert("liked_songs", null, cv)
        return true
    }

    @Synchronized
    fun listLiked(): List<StoredTrack> {
        val out = mutableListOf<StoredTrack>()
        readableDatabase.rawQuery(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, liked_at FROM liked_songs ORDER BY liked_at DESC",
            null,
        ).use { c ->
            while (c.moveToNext()) {
                out.add(
                    StoredTrack(
                        videoId = c.getString(0),
                        title = c.getString(1),
                        artist = c.getString(2),
                        album = c.getString(3),
                        thumbnail = c.getString(4),
                        durationSecs = c.getLong(5),
                        timestamp = c.getLong(6),
                    ),
                )
            }
        }
        return out
    }

    @Synchronized
    fun toggleDislike(videoId: String, artist: String): Boolean {
        val db = writableDatabase
        val exists = db.rawQuery(
            "SELECT 1 FROM disliked_songs WHERE video_id = ?",
            arrayOf(videoId),
        ).use { it.moveToFirst() }
        if (exists) {
            db.delete("disliked_songs", "video_id = ?", arrayOf(videoId))
            return false
        }
        db.delete("liked_songs", "video_id = ?", arrayOf(videoId))
        val cv = ContentValues().apply {
            put("video_id", videoId)
            put("artist", artist)
            put("disliked_at", nowUnix())
        }
        db.insert("disliked_songs", null, cv)
        return true
    }

    @Synchronized
    override fun listDislikedIds(): Set<String> {
        val out = HashSet<String>()
        readableDatabase.rawQuery("SELECT video_id FROM disliked_songs", null).use { c ->
            while (c.moveToNext()) out.add(c.getString(0))
        }
        return out
    }

    @Synchronized
    fun clearDislikes() {
        writableDatabase.delete("disliked_songs", null, null)
    }

    @Synchronized
    fun recordHistory(track: StoredTrack) {
        val now = nowUnix()
        val db = writableDatabase
        db.delete("history", "video_id = ?", arrayOf(track.videoId))
        val cv = ContentValues().apply {
            put("video_id", track.videoId)
            put("title", track.title)
            put("artist", track.artist)
            put("album", track.album)
            put("thumbnail", track.thumbnail)
            put("duration_secs", track.durationSecs)
            put("played_at", now)
        }
        db.insert("history", null, cv)
        db.execSQL(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY played_at DESC LIMIT 200)",
        )
        db.execSQL(
            """
            INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, last_played_at)
            VALUES (?, ?, ?, ?, ?, ?, 1, ?)
            ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                album = excluded.album,
                thumbnail = CASE WHEN excluded.thumbnail != '' THEN excluded.thumbnail ELSE track_stats.thumbnail END,
                duration_secs = CASE WHEN excluded.duration_secs > 0 THEN excluded.duration_secs ELSE track_stats.duration_secs END,
                play_count = track_stats.play_count + 1,
                last_played_at = excluded.last_played_at
            """.trimIndent(),
            arrayOf(
                track.videoId,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.durationSecs,
                now,
            ),
        )
    }

    @Synchronized
    fun recordTrackCompletion(track: StoredTrack) {
        val now = nowUnix()
        writableDatabase.execSQL(
            """
            INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at)
            VALUES (?, ?, ?, ?, ?, ?, 1, 1, 0, ?)
            ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                completed_count = track_stats.completed_count + 1,
                last_played_at = excluded.last_played_at
            """.trimIndent(),
            arrayOf(
                track.videoId,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.durationSecs,
                now,
            ),
        )
    }

    @Synchronized
    fun recordTrackSkip(track: StoredTrack) {
        val now = nowUnix()
        writableDatabase.execSQL(
            """
            INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at)
            VALUES (?, ?, ?, ?, ?, ?, 1, 0, 1, ?)
            ON CONFLICT(video_id) DO UPDATE SET
                skip_count = track_stats.skip_count + 1,
                last_played_at = excluded.last_played_at
            """.trimIndent(),
            arrayOf(
                track.videoId,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.durationSecs,
                now,
            ),
        )
    }

    @Synchronized
    override fun listRecentPlayedIds(withinSecs: Long): Set<String> {
        val cutoff = (nowUnix() - withinSecs.coerceAtLeast(0L)).coerceAtLeast(0L)
        val out = HashSet<String>()
        readableDatabase.rawQuery(
            "SELECT DISTINCT video_id FROM history WHERE played_at >= ?",
            arrayOf(cutoff.toString()),
        ).use { c ->
            while (c.moveToNext()) out.add(c.getString(0))
        }
        return out
    }

    @Synchronized
    override fun getTasteProfile(): TasteProfile {
        val liked = listLiked()
        val disliked = listDislikedIds()
        val db = readableDatabase

        data class StatRow(
            val track: StoredTrack,
            val plays: Long,
            val completed: Long,
            val skips: Long,
        )

        val stats = mutableListOf<StatRow>()
        db.rawQuery(
            """
            SELECT video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at
            FROM track_stats
            ORDER BY (play_count + completed_count * 3 - skip_count) DESC, last_played_at DESC
            LIMIT 60
            """.trimIndent(),
            null,
        ).use { c ->
            while (c.moveToNext()) {
                stats.add(
                    StatRow(
                        track = StoredTrack(
                            videoId = c.getString(0),
                            title = c.getString(1),
                            artist = c.getString(2),
                            album = c.getString(3),
                            thumbnail = c.getString(4),
                            durationSecs = c.getLong(5),
                            timestamp = c.getLong(9),
                        ),
                        plays = c.getLong(6),
                        completed = c.getLong(7),
                        skips = c.getLong(8),
                    ),
                )
            }
        }

        val totalPlays = db.rawQuery(
            "SELECT COALESCE(SUM(play_count), 0) FROM track_stats",
            null,
        ).use { c -> if (c.moveToFirst()) c.getLong(0) else 0L }

        val artistScores = HashMap<String, Long>()
        fun addArtistWeight(raw: String, weight: Long) {
            for (part in raw.split(',', '&', '•')) {
                val name = part.trim()
                if (name.isEmpty() || isPlaceholderArtist(name)) continue
                artistScores[name] = (artistScores[name] ?: 0L) + weight
            }
        }

        val now = nowUnix()
        for (t in liked) {
            if (t.videoId !in disliked) addArtistWeight(t.artist, 4L)
        }
        for ((t, plays, completed, skips) in stats) {
            if (t.videoId in disliked) continue
            val base = (minOf(plays, 8L) + minOf(completed, 10L) * 3L - minOf(skips, 8L)).coerceAtLeast(0L)
            val age = (now - t.timestamp).coerceAtLeast(0L)
            val recency = when {
                age <= 7L * 86_400L -> base * 2L
                age <= 21L * 86_400L -> (base * 3L) / 2L
                else -> base
            }
            if (recency > 0L) addArtistWeight(t.artist, recency)
        }

        val topArtists = artistScores.entries
            .filter { it.value > 0L }
            .sortedWith(compareByDescending<Map.Entry<String, Long>> { it.value }.thenBy { it.key })
            .take(8)
            .map { ArtistAffinity(it.key, it.value) }

        val recentStats = stats.filter { it.track.videoId !in disliked }
            .sortedWith(
                compareByDescending<StatRow> { row ->
                    val age = (now - row.track.timestamp).coerceAtLeast(0L)
                    val boost = when {
                        age <= 3L * 86_400L -> 12L
                        age <= 14L * 86_400L -> 6L
                        else -> 0L
                    }
                    minOf(row.completed, 10L) * 3L + minOf(row.plays, 8L) - minOf(row.skips, 8L) * 2L + boost
                }.thenByDescending { it.track.timestamp },
            )

        val seenSeeds = HashSet<String>()
        val seedTracks = mutableListOf<StoredTrack>()
        var ri = 0
        var li = 0
        while (seedTracks.size < 8 && (ri < recentStats.size || li < liked.size)) {
            if (ri < recentStats.size) {
                val t = recentStats[ri++].track
                if (t.videoId !in disliked && seenSeeds.add(t.videoId)) seedTracks.add(t)
            }
            if (seedTracks.size >= 8) break
            if (li < liked.size) {
                val t = liked[li++]
                if (t.videoId !in disliked && seenSeeds.add(t.videoId)) seedTracks.add(t)
            }
        }

        return TasteProfile(
            totalLikes = liked.size.toLong(),
            totalPlays = totalPlays,
            topArtists = topArtists,
            seedTracks = seedTracks,
        )
    }

    @Synchronized
    fun listHistory(limit: Long = 80L): List<StoredTrack> {
        val out = mutableListOf<StoredTrack>()
        readableDatabase.rawQuery(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, played_at FROM history ORDER BY played_at DESC LIMIT ?",
            arrayOf(limit.coerceAtLeast(1L).toString()),
        ).use { c ->
            while (c.moveToNext()) {
                out.add(
                    StoredTrack(
                        videoId = c.getString(0),
                        title = c.getString(1),
                        artist = c.getString(2),
                        album = c.getString(3),
                        thumbnail = c.getString(4),
                        durationSecs = c.getLong(5),
                        timestamp = c.getLong(6),
                    ),
                )
            }
        }
        return out
    }

    @Synchronized
    fun clearHistory() {
        writableDatabase.delete("history", null, null)
    }

    @Synchronized
    fun listPlaylists(): List<PlaylistSummary> {
        val db = readableDatabase
        data class BasePl(val id: Long, val name: String, val createdAt: Long, val count: Long)
        val rows = mutableListOf<BasePl>()
        db.rawQuery(
            """
            SELECT p.id, p.name, p.created_at, COUNT(pt.video_id)
            FROM playlists p
            LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
            GROUP BY p.id
            ORDER BY p.created_at DESC
            """.trimIndent(),
            null,
        ).use { c ->
            while (c.moveToNext()) {
                rows.add(BasePl(c.getLong(0), c.getString(1), c.getLong(2), c.getLong(3)))
            }
        }

        return rows.map { pl ->
            val covers = mutableListOf<String>()
            db.rawQuery(
                "SELECT thumbnail FROM playlist_tracks WHERE playlist_id = ? AND TRIM(thumbnail) != '' ORDER BY position ASC LIMIT 4",
                arrayOf(pl.id.toString()),
            ).use { c ->
                while (c.moveToNext()) covers.add(c.getString(0))
            }
            PlaylistSummary(
                id = pl.id,
                name = pl.name,
                createdAt = pl.createdAt,
                trackCount = pl.count,
                thumbnail = covers.firstOrNull(),
                coverThumbnails = covers,
            )
        }
    }

    @Synchronized
    fun createPlaylist(name: String): PlaylistSummary {
        val clean = name.trim()
        require(clean.isNotEmpty()) { "Playlist name cannot be empty" }
        val ts = nowUnix()
        val cv = ContentValues().apply {
            put("name", clean)
            put("created_at", ts)
        }
        val id = writableDatabase.insertOrThrow("playlists", null, cv)
        return PlaylistSummary(id = id, name = clean, createdAt = ts, trackCount = 0L)
    }

    @Synchronized
    fun deletePlaylist(playlistId: Long) {
        writableDatabase.delete("playlists", "id = ?", arrayOf(playlistId.toString()))
    }

    @Synchronized
    fun addToPlaylist(playlistId: Long, track: StoredTrack) {
        val db = writableDatabase
        val nextPos = db.rawQuery(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks WHERE playlist_id = ?",
            arrayOf(playlistId.toString()),
        ).use { c -> if (c.moveToFirst()) c.getLong(0) else 0L }

        val cv = ContentValues().apply {
            put("playlist_id", playlistId)
            put("video_id", track.videoId)
            put("title", track.title)
            put("artist", track.artist)
            put("album", track.album)
            put("thumbnail", track.thumbnail)
            put("duration_secs", track.durationSecs)
            put("position", nextPos)
        }
        db.insertWithOnConflict("playlist_tracks", null, cv, SQLiteDatabase.CONFLICT_REPLACE)
    }

    @Synchronized
    fun removeFromPlaylist(playlistId: Long, videoId: String) {
        writableDatabase.delete(
            "playlist_tracks",
            "playlist_id = ? AND video_id = ?",
            arrayOf(playlistId.toString(), videoId),
        )
    }

    @Synchronized
    fun getPlaylistTracks(playlistId: Long): List<StoredTrack> {
        val out = mutableListOf<StoredTrack>()
        readableDatabase.rawQuery(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, position FROM playlist_tracks WHERE playlist_id = ? ORDER BY position ASC",
            arrayOf(playlistId.toString()),
        ).use { c ->
            while (c.moveToNext()) {
                out.add(
                    StoredTrack(
                        videoId = c.getString(0),
                        title = c.getString(1),
                        artist = c.getString(2),
                        album = c.getString(3),
                        thumbnail = c.getString(4),
                        durationSecs = c.getLong(5),
                        timestamp = c.getLong(6),
                    ),
                )
            }
        }
        return out
    }

    @Synchronized
    fun isVideoReferencedLocally(videoId: String): Boolean =
        readableDatabase.rawQuery(
            """
            SELECT 1 FROM downloads WHERE video_id = ?
            UNION ALL
            SELECT 1 FROM liked_songs WHERE video_id = ?
            UNION ALL
            SELECT 1 FROM playlist_tracks WHERE video_id = ?
            LIMIT 1
            """.trimIndent(),
            arrayOf(videoId, videoId, videoId),
        ).use { it.moveToFirst() }

    @Synchronized
    fun getDownload(videoId: String): DownloadRecord? =
        readableDatabase.rawQuery(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, media_type, size_bytes, downloaded_at FROM downloads WHERE video_id = ?",
            arrayOf(videoId),
        ).use { c ->
            if (c.moveToFirst()) {
                DownloadRecord(
                    videoId = c.getString(0),
                    title = c.getString(1),
                    artist = c.getString(2),
                    album = c.getString(3),
                    thumbnail = c.getString(4),
                    durationSecs = c.getLong(5),
                    filePath = c.getString(6),
                    mimeType = c.getString(7),
                    mediaType = c.getString(8),
                    sizeBytes = c.getLong(9),
                    downloadedAt = c.getLong(10),
                )
            } else {
                null
            }
        }

    @Synchronized
    fun upsertDownload(rec: DownloadRecord) {
        val cv = ContentValues().apply {
            put("video_id", rec.videoId)
            put("title", rec.title)
            put("artist", rec.artist)
            put("album", rec.album)
            put("thumbnail", rec.thumbnail)
            put("duration_secs", rec.durationSecs)
            put("file_path", rec.filePath)
            put("mime_type", rec.mimeType)
            put("media_type", rec.mediaType)
            put("size_bytes", rec.sizeBytes)
            put("downloaded_at", rec.downloadedAt)
        }
        writableDatabase.insertWithOnConflict("downloads", null, cv, SQLiteDatabase.CONFLICT_REPLACE)
    }

    @Synchronized
    fun listDownloads(): List<DownloadRecord> {
        val out = mutableListOf<DownloadRecord>()
        readableDatabase.rawQuery(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, media_type, size_bytes, downloaded_at FROM downloads ORDER BY downloaded_at DESC",
            null,
        ).use { c ->
            while (c.moveToNext()) {
                out.add(
                    DownloadRecord(
                        videoId = c.getString(0),
                        title = c.getString(1),
                        artist = c.getString(2),
                        album = c.getString(3),
                        thumbnail = c.getString(4),
                        durationSecs = c.getLong(5),
                        filePath = c.getString(6),
                        mimeType = c.getString(7),
                        mediaType = c.getString(8),
                        sizeBytes = c.getLong(9),
                        downloadedAt = c.getLong(10),
                    ),
                )
            }
        }
        return out
    }

    @Synchronized
    fun deleteDownload(videoId: String): String? {
        val existing = getDownload(videoId)
        writableDatabase.delete("downloads", "video_id = ?", arrayOf(videoId))
        return existing?.filePath
    }

    @Synchronized
    fun getAllSettings(): Map<String, String> {
        val map = HashMap<String, String>()
        readableDatabase.rawQuery("SELECT key, value FROM settings", null).use { c ->
            while (c.moveToNext()) map[c.getString(0)] = c.getString(1)
        }
        return map
    }

    @Synchronized
    fun getSetting(key: String): String? =
        readableDatabase.rawQuery(
            "SELECT value FROM settings WHERE key = ?",
            arrayOf(key),
        ).use { c -> if (c.moveToFirst()) c.getString(0) else null }

    @Synchronized
    fun setSetting(key: String, value: String) {
        val cv = ContentValues().apply {
            put("key", key)
            put("value", value)
        }
        writableDatabase.insertWithOnConflict("settings", null, cv, SQLiteDatabase.CONFLICT_REPLACE)
    }

    @Synchronized
    fun recordSearchHistory(query: String) {
        val clean = query.trim()
        if (clean.isEmpty()) return
        val db = writableDatabase
        val cv = ContentValues().apply {
            put("query", clean)
            put("searched_at", nowUnix())
        }
        db.insertWithOnConflict("search_history", null, cv, SQLiteDatabase.CONFLICT_REPLACE)
        db.execSQL(
            "DELETE FROM search_history WHERE query NOT IN (SELECT query FROM search_history ORDER BY searched_at DESC LIMIT 30)",
        )
    }

    @Synchronized
    fun listSearchHistory(limit: Int = 10): List<String> {
        val out = mutableListOf<String>()
        readableDatabase.rawQuery(
            "SELECT query FROM search_history ORDER BY searched_at DESC LIMIT ?",
            arrayOf(limit.coerceAtLeast(1).toString()),
        ).use { c ->
            while (c.moveToNext()) out.add(c.getString(0))
        }
        return out
    }

    @Synchronized
    fun deleteSearchHistory(query: String) {
        writableDatabase.delete("search_history", "query = ?", arrayOf(query))
    }
}
