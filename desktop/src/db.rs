use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTrack {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub thumbnail: String,
    pub duration_secs: i64,
    #[serde(default)]
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub created_at: i64,
    pub track_count: i64,
    pub thumbnail: Option<String>,
    pub cover_thumbnails: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub thumbnail: String,
    pub duration_secs: i64,
    pub file_path: String,
    pub mime_type: String,
    pub media_type: String, // "audio" | "video"
    pub size_bytes: i64,
    pub downloaded_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedDownload {
    pub record: DownloadRecord,
    pub exists: bool,
    pub actual_size_bytes: u64,
    pub status: String, // "ok" | "missing" | "corrupt"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistAffinity {
    pub name: String,
    pub score: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TasteProfile {
    pub total_likes: i64,
    pub total_plays: i64,
    pub top_artists: Vec<ArtistAffinity>,
    pub seed_tracks: Vec<StoredTrack>,
}

pub struct Db {
    conn: Mutex<Connection>,
}

pub fn app_data_dir() -> Result<PathBuf, String> {
    let base =
        dirs::data_local_dir().ok_or_else(|| "Cannot locate LOCALAPPDATA directory".to_string())?;
    let dir = base.join("Morible-Desktop");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create app data dir: {}", e))?;
    Ok(dir)
}

pub fn default_download_dir() -> Result<PathBuf, String> {
    let dir = dirs::download_dir()
        .unwrap_or_else(|| app_data_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join("Morible");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create downloads dir: {}", e))?;
    Ok(dir)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn table_has_column(conn: &Connection, table: &str, col: &str) -> Result<bool, String> {
    let sql = format!("PRAGMA table_info({})", table);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?;
    for r in rows {
        if r.map_err(|e| e.to_string())? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Db {
    pub fn open_default() -> Result<Self, String> {
        let dir = app_data_dir()?;
        let path = dir.join("morible.db");
        if !path.exists() {
            if let Some(base) = dirs::data_local_dir() {
                let legacy_dir = base.join("ArchiveTune-Desktop");
                let legacy_db = legacy_dir.join("archivetune.db");
                if legacy_db.exists() {
                    let _ = std::fs::copy(&legacy_db, &path);
                    for suffix in ["-wal", "-shm"] {
                        let leg_extra = legacy_dir.join(format!("archivetune.db{}", suffix));
                        if leg_extra.exists() {
                            let _ = std::fs::copy(&leg_extra, dir.join(format!("morible.db{}", suffix)));
                        }
                    }
                }
            }
        }
        Self::open_at(&path)
    }

    pub fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create db dir: {}", e))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("Failed to open SQLite: {}", e))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA cache_size = -2000;

            CREATE TABLE IF NOT EXISTS liked_songs (
                video_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                liked_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                video_id TEXT NOT NULL,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL DEFAULT '',
                thumbnail TEXT NOT NULL DEFAULT '',
                duration_secs INTEGER NOT NULL DEFAULT 0,
                played_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_history_played_at ON history(played_at DESC);

            CREATE TABLE IF NOT EXISTS playlists (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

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
            );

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
            );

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
            );

            CREATE TABLE IF NOT EXISTS disliked_songs (
                video_id TEXT PRIMARY KEY,
                artist TEXT NOT NULL DEFAULT '',
                disliked_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS search_history (
                query TEXT PRIMARY KEY,
                searched_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| format!("Failed to initialize SQLite schema: {}", e))?;

        if !table_has_column(&conn, "downloads", "media_type")? {
            let _ = conn.execute(
                "ALTER TABLE downloads ADD COLUMN media_type TEXT NOT NULL DEFAULT 'audio'",
                [],
            );
        }

        let need_completed = !table_has_column(&conn, "track_stats", "completed_count")?;
        let need_skip = !table_has_column(&conn, "track_stats", "skip_count")?;
        if need_completed || need_skip {
            if path.is_file() && std::fs::metadata(path).is_ok_and(|m| m.len() > 0) {
                let backup = path.with_file_name("morible.db.bak-v1.3");
                if !backup.exists() {
                    let _ = std::fs::copy(path, &backup);
                }
            }
            if need_completed {
                conn.execute(
                    "ALTER TABLE track_stats ADD COLUMN completed_count INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("Migration completed_count failed: {}", e))?;
            }
            if need_skip {
                conn.execute(
                    "ALTER TABLE track_stats ADD COLUMN skip_count INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| format!("Migration skip_count failed: {}", e))?;
            }
        }

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.seed_default_settings()?;
        Ok(db)
    }

    fn seed_default_settings(&self) -> Result<(), String> {
        let dl_default = default_download_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .to_string();
        let defaults = [
            ("theme_mode", "dark"),
            ("dynamic_color", "true"),
            ("audio_quality", "high"),
            ("eq_gains", "[0,0,0,0,0]"),
            ("eq_preset", "flat"),
            ("yt_cookie", ""),
            ("show_editorial_playlists", "false"),
            ("download_dir", dl_default.as_str()),
            ("default_video_mode", "auto"),
            ("autoplay_enabled", "true"),
            ("low_ram_mode", "true"),
            ("music_region", "GLOBAL"),
        ];
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        for (k, v) in defaults {
            conn.execute(
                "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            )
            .map_err(|e| format!("Failed to seed setting {}: {}", k, e))?;
        }
        Ok(())
    }

    pub fn get_download_dir(&self) -> Result<PathBuf, String> {
        let custom = self
            .get_setting("download_dir")?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let path = match custom {
            Some(p) => PathBuf::from(p),
            None => default_download_dir()?,
        };
        std::fs::create_dir_all(&path)
            .map_err(|e| format!("Failed to ensure download directory '{}': {}", path.display(), e))?;
        Ok(path)
    }

    #[allow(dead_code)]
    pub fn is_liked(&self, video_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM liked_songs WHERE video_id = ?1",
                params![video_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(exists.is_some())
    }

    pub fn toggle_like(&self, track: &StoredTrack) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM liked_songs WHERE video_id = ?1",
                params![track.video_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if exists.is_some() {
            conn.execute(
                "DELETE FROM liked_songs WHERE video_id = ?1",
                params![track.video_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            conn.execute(
                "DELETE FROM disliked_songs WHERE video_id = ?1",
                params![track.video_id],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO liked_songs (video_id, title, artist, album, thumbnail, duration_secs, liked_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    track.video_id,
                    track.title,
                    track.artist,
                    track.album,
                    track.thumbnail,
                    track.duration_secs,
                    now_unix()
                ],
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        }
    }

    pub fn list_liked(&self) -> Result<Vec<StoredTrack>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, liked_at
                 FROM liked_songs ORDER BY liked_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(StoredTrack {
                    video_id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    thumbnail: row.get(4)?,
                    duration_secs: row.get(5)?,
                    timestamp: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn toggle_dislike(&self, video_id: &str, artist: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM disliked_songs WHERE video_id = ?1",
                params![video_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if exists.is_some() {
            conn.execute(
                "DELETE FROM disliked_songs WHERE video_id = ?1",
                params![video_id],
            )
            .map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            conn.execute(
                "DELETE FROM liked_songs WHERE video_id = ?1",
                params![video_id],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO disliked_songs (video_id, artist, disliked_at) VALUES (?1, ?2, ?3)",
                params![video_id, artist, now_unix()],
            )
            .map_err(|e| e.to_string())?;
            Ok(true)
        }
    }

    pub fn list_disliked_ids(&self) -> Result<HashSet<String>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare("SELECT video_id FROM disliked_songs")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut set = HashSet::new();
        for item in rows {
            set.insert(item.map_err(|e| e.to_string())?);
        }
        Ok(set)
    }

    pub fn clear_dislikes(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM disliked_songs", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record_history(&self, track: &StoredTrack) -> Result<(), String> {
        let now = now_unix();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "DELETE FROM history WHERE video_id = ?1",
            params![track.video_id],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO history (video_id, title, artist, album, thumbnail, duration_secs, played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                track.video_id,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.duration_secs,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY played_at DESC LIMIT 200)",
            [],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, last_played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
             ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                album = excluded.album,
                thumbnail = CASE WHEN excluded.thumbnail != '' THEN excluded.thumbnail ELSE track_stats.thumbnail END,
                duration_secs = CASE WHEN excluded.duration_secs > 0 THEN excluded.duration_secs ELSE track_stats.duration_secs END,
                play_count = track_stats.play_count + 1,
                last_played_at = excluded.last_played_at",
            params![
                track.video_id,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.duration_secs,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record_track_completion(&self, track: &StoredTrack) -> Result<(), String> {
        let now = now_unix();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, 0, ?7)
             ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artist = excluded.artist,
                completed_count = track_stats.completed_count + 1,
                last_played_at = excluded.last_played_at",
            params![
                track.video_id,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.duration_secs,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record_track_skip(&self, track: &StoredTrack) -> Result<(), String> {
        let now = now_unix();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO track_stats (video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 0, 1, ?7)
             ON CONFLICT(video_id) DO UPDATE SET
                skip_count = track_stats.skip_count + 1,
                last_played_at = excluded.last_played_at",
            params![
                track.video_id,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.duration_secs,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_recent_played_ids(&self, within_secs: i64) -> Result<HashSet<String>, String> {
        let cutoff = now_unix().saturating_sub(within_secs.max(0));
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare("SELECT DISTINCT video_id FROM history WHERE played_at >= ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![cutoff], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut set = HashSet::new();
        for item in rows {
            set.insert(item.map_err(|e| e.to_string())?);
        }
        Ok(set)
    }

    pub fn get_taste_profile(&self) -> Result<TasteProfile, String> {
        let liked = self.list_liked()?;
        let disliked = self.list_disliked_ids()?;

        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, play_count, completed_count, skip_count, last_played_at
                 FROM track_stats
                 ORDER BY (play_count + completed_count * 3 - skip_count) DESC, last_played_at DESC
                 LIMIT 60",
            )
            .map_err(|e| e.to_string())?;
        let stat_rows = stmt
            .query_map([], |row| {
                Ok((
                    StoredTrack {
                        video_id: row.get(0)?,
                        title: row.get(1)?,
                        artist: row.get(2)?,
                        album: row.get(3)?,
                        thumbnail: row.get(4)?,
                        duration_secs: row.get(5)?,
                        timestamp: row.get(9)?,
                    },
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let stats: Vec<(StoredTrack, i64, i64, i64)> = stat_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let total_plays: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(play_count), 0) FROM track_stats",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        let mut artist_scores: HashMap<String, i64> = HashMap::new();
        let mut add_artist_weight = |raw_artist: &str, weight: i64| {
            for part in raw_artist.split([',', '&', '•']) {
                let name = part.trim();
                if name.is_empty() || crate::innertube::is_placeholder_artist(name) {
                    continue;
                }
                *artist_scores.entry(name.to_string()).or_insert(0) += weight;
            }
        };

        let now = now_unix();
        for t in &liked {
            if !disliked.contains(&t.video_id) {
                add_artist_weight(&t.artist, 4);
            }
        }
        for (t, plays, completed, skips) in &stats {
            if !disliked.contains(&t.video_id) {
                let base = ((*plays).min(8) + (*completed).min(10) * 3 - (*skips).min(8)).max(0);
                let age_secs = now.saturating_sub(t.timestamp);
                let recency_weight = if age_secs <= 7 * 86_400 {
                    base * 2
                } else if age_secs <= 21 * 86_400 {
                    base * 3 / 2
                } else {
                    base
                };
                if recency_weight > 0 {
                    add_artist_weight(&t.artist, recency_weight);
                }
            }
        }

        let mut top_artists: Vec<ArtistAffinity> = artist_scores
            .into_iter()
            .filter(|(_, score)| *score > 0)
            .map(|(name, score)| ArtistAffinity { name, score })
            .collect();
        top_artists.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
        top_artists.truncate(8);

        let mut recent_stats: Vec<(StoredTrack, i64, i64, i64)> = stats
            .iter()
            .filter(|(t, _, _, _)| !disliked.contains(&t.video_id))
            .cloned()
            .collect();
        recent_stats.sort_by(|(ta, pa, ca, sa), (tb, pb, cb, sb)| {
            let score = |t: &StoredTrack, p: i64, c: i64, s: i64| -> i64 {
                let age = now.saturating_sub(t.timestamp);
                let boost = if age <= 3 * 86_400 {
                    12
                } else if age <= 14 * 86_400 {
                    6
                } else {
                    0
                };
                c.min(10) * 3 + p.min(8) - s.min(8) * 2 + boost
            };
            score(tb, *pb, *cb, *sb)
                .cmp(&score(ta, *pa, *ca, *sa))
                .then_with(|| tb.timestamp.cmp(&ta.timestamp))
        });

        let mut seen_seeds = HashSet::new();
        let mut seed_tracks = Vec::new();
        let mut ri = 0usize;
        let mut li = 0usize;
        while seed_tracks.len() < 8 && (ri < recent_stats.len() || li < liked.len()) {
            if ri < recent_stats.len() {
                let t = &recent_stats[ri].0;
                ri += 1;
                if !disliked.contains(&t.video_id) && seen_seeds.insert(t.video_id.clone()) {
                    seed_tracks.push(t.clone());
                }
            }
            if seed_tracks.len() >= 8 {
                break;
            }
            if li < liked.len() {
                let t = &liked[li];
                li += 1;
                if !disliked.contains(&t.video_id) && seen_seeds.insert(t.video_id.clone()) {
                    seed_tracks.push(t.clone());
                }
            }
        }

        Ok(TasteProfile {
            total_likes: liked.len() as i64,
            total_plays,
            top_artists,
            seed_tracks,
        })
    }

    pub fn list_history(&self, limit: i64) -> Result<Vec<StoredTrack>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, played_at
                 FROM history ORDER BY played_at DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit.max(1)], |row| {
                Ok(StoredTrack {
                    video_id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    thumbnail: row.get(4)?,
                    duration_secs: row.get(5)?,
                    timestamp: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn clear_history(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM history", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<PlaylistSummary>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.name, p.created_at, COUNT(pt.video_id) AS track_count
                 FROM playlists p
                 LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
                 GROUP BY p.id
                 ORDER BY p.created_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let base_rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut thumb_stmt = conn
            .prepare(
                "SELECT thumbnail FROM playlist_tracks
                 WHERE playlist_id = ?1 AND TRIM(thumbnail) != ''
                 ORDER BY position ASC
                 LIMIT 4",
            )
            .map_err(|e| e.to_string())?;

        let mut out = Vec::with_capacity(base_rows.len());
        for (id, name, created_at, track_count) in base_rows {
            let covers: Vec<String> = thumb_stmt
                .query_map(params![id], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            let thumbnail = covers.first().cloned();
            out.push(PlaylistSummary {
                id,
                name,
                created_at,
                track_count,
                thumbnail,
                cover_thumbnails: covers,
            });
        }
        Ok(out)
    }

    pub fn create_playlist(&self, name: &str) -> Result<PlaylistSummary, String> {
        let clean = name.trim();
        if clean.is_empty() {
            return Err("Playlist name cannot be empty".to_string());
        }
        let ts = now_unix();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT INTO playlists (name, created_at) VALUES (?1, ?2)",
            params![clean, ts],
        )
        .map_err(|e| e.to_string())?;
        let id = conn.last_insert_rowid();
        Ok(PlaylistSummary {
            id,
            name: clean.to_string(),
            created_at: ts,
            track_count: 0,
            thumbnail: None,
            cover_thumbnails: Vec::new(),
        })
    }

    pub fn delete_playlist(&self, playlist_id: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM playlists WHERE id = ?1", params![playlist_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn add_to_playlist(&self, playlist_id: i64, track: &StoredTrack) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let next_pos: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
                params![playlist_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO playlist_tracks
             (playlist_id, video_id, title, artist, album, thumbnail, duration_secs, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                playlist_id,
                track.video_id,
                track.title,
                track.artist,
                track.album,
                track.thumbnail,
                track.duration_secs,
                next_pos
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn remove_from_playlist(&self, playlist_id: i64, video_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND video_id = ?2",
            params![playlist_id, video_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<StoredTrack>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, position
                 FROM playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![playlist_id], |row| {
                Ok(StoredTrack {
                    video_id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    thumbnail: row.get(4)?,
                    duration_secs: row.get(5)?,
                    timestamp: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn is_video_referenced_locally(&self, video_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM downloads WHERE video_id = ?1
                 UNION ALL
                 SELECT 1 FROM liked_songs WHERE video_id = ?1
                 UNION ALL
                 SELECT 1 FROM playlist_tracks WHERE video_id = ?1
                 LIMIT 1",
                params![video_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        Ok(exists.is_some())
    }

    pub fn get_download(&self, video_id: &str) -> Result<Option<DownloadRecord>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, media_type, size_bytes, downloaded_at
             FROM downloads WHERE video_id = ?1",
            params![video_id],
            |row| {
                Ok(DownloadRecord {
                    video_id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    thumbnail: row.get(4)?,
                    duration_secs: row.get(5)?,
                    file_path: row.get(6)?,
                    mime_type: row.get(7)?,
                    media_type: row.get(8)?,
                    size_bytes: row.get(9)?,
                    downloaded_at: row.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn get_download_by_type(
        &self,
        video_id: &str,
        media_type: &str,
    ) -> Result<Option<DownloadRecord>, String> {
        let rec = self.get_download(video_id)?;
        Ok(rec.filter(|r| r.media_type == media_type))
    }

    pub fn upsert_download(&self, rec: &DownloadRecord) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO downloads
             (video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, media_type, size_bytes, downloaded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                rec.video_id,
                rec.title,
                rec.artist,
                rec.album,
                rec.thumbnail,
                rec.duration_secs,
                rec.file_path,
                rec.mime_type,
                rec.media_type,
                rec.size_bytes,
                rec.downloaded_at
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_downloads(&self) -> Result<Vec<DownloadRecord>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, media_type, size_bytes, downloaded_at
                 FROM downloads ORDER BY downloaded_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(DownloadRecord {
                    video_id: row.get(0)?,
                    title: row.get(1)?,
                    artist: row.get(2)?,
                    album: row.get(3)?,
                    thumbnail: row.get(4)?,
                    duration_secs: row.get(5)?,
                    file_path: row.get(6)?,
                    mime_type: row.get(7)?,
                    media_type: row.get(8)?,
                    size_bytes: row.get(9)?,
                    downloaded_at: row.get(10)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn verify_downloads(&self) -> Result<Vec<VerifiedDownload>, String> {
        let list = self.list_downloads()?;
        Ok(list
            .into_iter()
            .map(|record| {
                let meta = std::fs::metadata(&record.file_path);
                match meta {
                    Ok(m) if m.is_file() && m.len() > 0 => {
                        let actual = m.len();
                        let status = if record.size_bytes > 0 && actual != record.size_bytes as u64 {
                            "corrupt".to_string()
                        } else {
                            "ok".to_string()
                        };
                        VerifiedDownload {
                            record,
                            exists: true,
                            actual_size_bytes: actual,
                            status,
                        }
                    }
                    _ => VerifiedDownload {
                        record,
                        exists: false,
                        actual_size_bytes: 0,
                        status: "missing".to_string(),
                    },
                }
            })
            .collect())
    }

    pub fn clean_missing_downloads(&self) -> Result<usize, String> {
        let verified = self.verify_downloads()?;
        let missing_ids: Vec<String> = verified
            .into_iter()
            .filter(|v| !v.exists)
            .map(|v| v.record.video_id)
            .collect();
        let count = missing_ids.len();
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        for id in missing_ids {
            conn.execute("DELETE FROM downloads WHERE video_id = ?1", params![id])
                .map_err(|e| e.to_string())?;
        }
        Ok(count)
    }

    pub fn delete_download(&self, video_id: &str) -> Result<Option<String>, String> {
        let existing = self.get_download(video_id)?;
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM downloads WHERE video_id = ?1", params![video_id])
            .map_err(|e| e.to_string())?;
        Ok(existing.map(|r| r.file_path))
    }

    pub fn get_all_settings(&self) -> Result<HashMap<String, String>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare("SELECT key, value FROM settings")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut map = HashMap::new();
        for pair in rows {
            let (k, v) = pair.map_err(|e| e.to_string())?;
            map.insert(k, v);
        }
        Ok(map)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn record_search_history(&self, query: &str) -> Result<(), String> {
        let clean = query.trim();
        if clean.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO search_history (query, searched_at) VALUES (?1, ?2)",
            params![clean, now_unix()],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM search_history WHERE query NOT IN (
                SELECT query FROM search_history ORDER BY searched_at DESC LIMIT 30
            )",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_search_history(&self, limit: usize) -> Result<Vec<String>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare("SELECT query FROM search_history ORDER BY searched_at DESC LIMIT ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn delete_search_history(&self, query: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM search_history WHERE query = ?1", params![query])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn clear_search_history(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute("DELETE FROM search_history", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_crud_roundtrip() {
        let mut path = std::env::temp_dir();
        path.push(format!("morible_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let db = Db::open_at(&path).expect("open db");
        let track = StoredTrack {
            video_id: "abc123".into(),
            title: "Midnight City".into(),
            artist: "M83".into(),
            album: "Hurry Up".into(),
            thumbnail: "https://i.ytimg.com/vi/abc123/hqdefault.jpg".into(),
            duration_secs: 243,
            timestamp: 0,
        };

        assert!(!db.is_liked("abc123").unwrap());
        assert!(db.toggle_like(&track).unwrap());
        assert!(db.is_liked("abc123").unwrap());
        assert_eq!(db.list_liked().unwrap().len(), 1);

        db.record_history(&track).unwrap();
        let taste = db.get_taste_profile().unwrap();
        assert_eq!(taste.total_likes, 1);
        assert_eq!(taste.total_plays, 1);
        assert_eq!(taste.top_artists[0].name, "M83");

        assert!(db.toggle_dislike("abc123", "M83").unwrap());
        assert!(!db.is_liked("abc123").unwrap());
        assert!(db.list_disliked_ids().unwrap().contains("abc123"));
        db.clear_dislikes().unwrap();

        let pl = db.create_playlist("Chill").unwrap();
        db.add_to_playlist(pl.id, &track).unwrap();
        assert_eq!(db.get_playlist_tracks(pl.id).unwrap().len(), 1);
        let listed = db.list_playlists().unwrap();
        assert_eq!(listed[0].cover_thumbnails, vec![track.thumbnail.clone()]);
        db.remove_from_playlist(pl.id, "abc123").unwrap();
        assert!(db.get_playlist_tracks(pl.id).unwrap().is_empty());
        db.delete_playlist(pl.id).unwrap();

        db.upsert_download(&DownloadRecord {
            video_id: "abc123".into(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            thumbnail: track.thumbnail.clone(),
            duration_secs: 243,
            file_path: "Z:\\nonexistent\\abc123.mp4".into(),
            mime_type: "video/mp4".into(),
            media_type: "video".into(),
            size_bytes: 1000,
            downloaded_at: 1,
        })
        .unwrap();
        let ver = db.verify_downloads().unwrap();
        assert_eq!(ver.len(), 1);
        assert!(!ver[0].exists);
        assert_eq!(ver[0].status, "missing");
        assert_eq!(db.clean_missing_downloads().unwrap(), 1);

        assert_eq!(
            db.get_setting("music_region").unwrap().as_deref(),
            Some("GLOBAL")
        );
        db.set_setting("theme_mode", "pure_black").unwrap();
        assert_eq!(
            db.get_setting("theme_mode").unwrap().as_deref(),
            Some("pure_black")
        );

        db.record_search_history("Rony Parulian").unwrap();
        db.record_search_history("Dendi Nata").unwrap();
        let sh = db.list_search_history(10).unwrap();
        assert_eq!(sh.len(), 2);
        assert!(sh.contains(&"Rony Parulian".to_string()));
        db.delete_search_history("Dendi Nata").unwrap();
        assert_eq!(db.list_search_history(10).unwrap().len(), 1);
        db.clear_search_history().unwrap();
        assert!(db.list_search_history(10).unwrap().is_empty());

        drop(db);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn idempotent_migration_adds_columns_and_creates_backup() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("morible_mig_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("morible.db");
        let bak_path = dir.join("morible.db.bak-v1.3");

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE track_stats (
                    video_id TEXT PRIMARY KEY,
                    title TEXT NOT NULL,
                    artist TEXT NOT NULL,
                    album TEXT NOT NULL DEFAULT '',
                    thumbnail TEXT NOT NULL DEFAULT '',
                    duration_secs INTEGER NOT NULL DEFAULT 0,
                    play_count INTEGER NOT NULL DEFAULT 1,
                    last_played_at INTEGER NOT NULL
                );
                INSERT INTO track_stats VALUES ('v1', 'Old Song', 'Old Artist', '', '', 200, 2, 100);",
            )
            .unwrap();
        }

        // First open: creates .bak-v1.3 and adds completed_count + skip_count
        let db1 = Db::open_at(&db_path).expect("first migration open");
        assert!(bak_path.is_file(), "backup morible.db.bak-v1.3 should exist");
        drop(db1);

        // Second open: strictly idempotent (no error)
        let db2 = Db::open_at(&db_path).expect("second idempotent open");
        let t_good = StoredTrack {
            video_id: "v_good".into(),
            title: "Good".into(),
            artist: "Rony Parulian".into(),
            album: String::new(),
            thumbnail: String::new(),
            duration_secs: 210,
            timestamp: 0,
        };
        let t_skip = StoredTrack {
            video_id: "v_skip".into(),
            title: "Skip".into(),
            artist: "Skipped Artist".into(),
            album: String::new(),
            thumbnail: String::new(),
            duration_secs: 210,
            timestamp: 0,
        };

        db2.record_track_completion(&t_good).unwrap();
        // Completion MUST NOT auto-like the song
        assert!(!db2.is_liked("v_good").unwrap());

        db2.record_track_skip(&t_skip).unwrap();
        db2.record_track_skip(&t_skip).unwrap();
        db2.record_history(&t_good).unwrap();

        let taste = db2.get_taste_profile().unwrap();
        assert!(taste.top_artists.iter().any(|a| a.name == "Rony Parulian"));
        assert!(!taste.top_artists.iter().any(|a| a.name == "Skipped Artist"));

        let recent = db2.list_recent_played_ids(10_800).unwrap();
        assert!(recent.contains("v_good"));

        drop(db2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_video_referenced_locally_protects_shared_covers() {
        let mut path = std::env::temp_dir();
        path.push(format!("morible_ref_test_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = Db::open_at(&path).unwrap();

        let track = StoredTrack {
            video_id: "vid_cov_1".into(),
            title: "Cover Song".into(),
            artist: "Artist".into(),
            album: String::new(),
            thumbnail: String::new(),
            duration_secs: 180,
            timestamp: 0,
        };
        assert!(!db.is_video_referenced_locally("vid_cov_1").unwrap());

        db.upsert_download(&DownloadRecord {
            video_id: "vid_cov_1".into(),
            title: "Cover Song".into(),
            artist: "Artist".into(),
            album: String::new(),
            thumbnail: String::new(),
            duration_secs: 180,
            file_path: "Z:\\dummy.webm".into(),
            mime_type: "audio/webm".into(),
            media_type: "audio".into(),
            size_bytes: 1234,
            downloaded_at: 1,
        })
        .unwrap();
        db.toggle_like(&track).unwrap();
        let pl = db.create_playlist("Keep").unwrap();
        db.add_to_playlist(pl.id, &track).unwrap();

        // Still liked & in playlist after deleting download -> MUST stay protected
        db.delete_download("vid_cov_1").unwrap();
        assert!(db.is_video_referenced_locally("vid_cov_1").unwrap());

        // Unlike, still in playlist -> STILL protected
        db.toggle_like(&track).unwrap();
        assert!(db.is_video_referenced_locally("vid_cov_1").unwrap());

        // Remove from playlist -> now safe to remove cover
        db.remove_from_playlist(pl.id, "vid_cov_1").unwrap();
        assert!(!db.is_video_referenced_locally("vid_cov_1").unwrap());

        drop(db);
        let _ = std::fs::remove_file(&path);
    }
}
