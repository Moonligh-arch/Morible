use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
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
    pub size_bytes: i64,
    pub downloaded_at: i64,
}

pub struct Db {
    conn: Mutex<Connection>,
}

pub fn app_data_dir() -> Result<PathBuf, String> {
    let base = dirs::data_local_dir().ok_or_else(|| "Cannot locate LOCALAPPDATA directory".to_string())?;
    let dir = base.join("ArchiveTune-Desktop");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create app data dir: {}", e))?;
    Ok(dir)
}

pub fn downloads_dir() -> Result<PathBuf, String> {
    let dir = app_data_dir()?.join("downloads");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create downloads dir: {}", e))?;
    Ok(dir)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl Db {
    pub fn open_default() -> Result<Self, String> {
        let path = app_data_dir()?.join("archivetune.db");
        Self::open_at(&path)
    }

    pub fn open_at(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create db dir: {}", e))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("Failed to open SQLite: {}", e))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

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
                size_bytes INTEGER NOT NULL,
                downloaded_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )
        .map_err(|e| format!("Failed to initialize SQLite schema: {}", e))?;

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.seed_default_settings()?;
        Ok(db)
    }

    fn seed_default_settings(&self) -> Result<(), String> {
        let defaults = [
            ("theme_mode", "dark"),
            ("dynamic_color", "true"),
            ("audio_quality", "high"),
            ("eq_gains", "[0,0,0,0,0]"),
            ("yt_cookie", ""),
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

    pub fn record_history(&self, track: &StoredTrack) -> Result<(), String> {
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
                now_unix()
            ],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY played_at DESC LIMIT 200)",
            [],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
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
        conn.execute("DELETE FROM history", []).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<PlaylistSummary>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.name, p.created_at,
                        COUNT(pt.video_id) AS track_count,
                        (SELECT thumbnail FROM playlist_tracks WHERE playlist_id = p.id ORDER BY position ASC LIMIT 1) AS thumb
                 FROM playlists p
                 LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
                 GROUP BY p.id
                 ORDER BY p.created_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(PlaylistSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created_at: row.get(2)?,
                    track_count: row.get(3)?,
                    thumbnail: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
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

    pub fn get_download(&self, video_id: &str) -> Result<Option<DownloadRecord>, String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.query_row(
            "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, size_bytes, downloaded_at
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
                    size_bytes: row.get(8)?,
                    downloaded_at: row.get(9)?,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn upsert_download(&self, rec: &DownloadRecord) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|_| "DB lock poisoned".to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO downloads
             (video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, size_bytes, downloaded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rec.video_id,
                rec.title,
                rec.artist,
                rec.album,
                rec.thumbnail,
                rec.duration_secs,
                rec.file_path,
                rec.mime_type,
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
                "SELECT video_id, title, artist, album, thumbnail, duration_secs, file_path, mime_type, size_bytes, downloaded_at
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
                    size_bytes: row.get(8)?,
                    downloaded_at: row.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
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
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_crud_roundtrip() {
        let mut path = std::env::temp_dir();
        path.push(format!("archivetune_test_{}.db", std::process::id()));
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
        assert!(!db.toggle_like(&track).unwrap());
        assert!(db.list_liked().unwrap().is_empty());

        db.record_history(&track).unwrap();
        assert_eq!(db.list_history(10).unwrap().len(), 1);

        let pl = db.create_playlist("Chill").unwrap();
        db.add_to_playlist(pl.id, &track).unwrap();
        assert_eq!(db.get_playlist_tracks(pl.id).unwrap().len(), 1);
        db.remove_from_playlist(pl.id, "abc123").unwrap();
        assert!(db.get_playlist_tracks(pl.id).unwrap().is_empty());
        db.delete_playlist(pl.id).unwrap();

        db.set_setting("theme_mode", "pure_black").unwrap();
        assert_eq!(
            db.get_setting("theme_mode").unwrap().as_deref(),
            Some("pure_black")
        );

        drop(db);
        let _ = std::fs::remove_file(&path);
    }
}
