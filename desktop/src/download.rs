use crate::db::{Db, DownloadRecord, StoredTrack};
use crate::innertube::InnerTubeClient;
use crate::stream::StreamResolver;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;

const CHUNK_SIZE: u64 = 2 * 1024 * 1024; // 2 MB ranged chunks

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub video_id: String,
    pub title: String,
    pub media_type: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: u8,
    pub active: bool,
    pub error: Option<String>,
}

pub type DownloadProgressMap = Arc<Mutex<HashMap<String, DownloadProgress>>>;

pub fn sanitize_filename(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    out = out.trim().trim_matches('.').to_string();
    if out.len() > 64 {
        out.truncate(64);
        out = out.trim().to_string();
    }
    if out.is_empty() {
        "Track".to_string()
    } else {
        out
    }
}

pub fn safe_video_id(video_id: &str) -> String {
    let clean: String = video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if clean.is_empty() {
        "track".to_string()
    } else {
        clean
    }
}

pub fn covers_cache_dir() -> PathBuf {
    let base = crate::db::app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("Morible-Desktop"));
    let dir = base.join("covers");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn local_cover_path(video_id: &str) -> PathBuf {
    covers_cache_dir().join(format!("{}.jpg", safe_video_id(video_id)))
}

pub async fn download_cover_if_missing(http: &reqwest::Client, video_id: &str, thumb_url: &str) {
    let url = thumb_url.trim();
    if url.is_empty() {
        return;
    }
    let dest = local_cover_path(video_id);
    if dest.is_file() && std::fs::metadata(&dest).is_ok_and(|m| m.len() > 200) {
        return;
    }
    let Ok(resp) = http.get(url).timeout(Duration::from_secs(10)).send().await else {
        return;
    };
    if !resp.status().is_success() {
        return;
    }
    let Ok(bytes) = resp.bytes().await else {
        return;
    };
    if bytes.len() < 128 {
        return;
    }
    let tmp = dest.with_extension("jpg.part");
    if tokio::fs::write(&tmp, &bytes).await.is_ok() {
        if dest.exists() {
            let _ = tokio::fs::remove_file(&dest).await;
        }
        let _ = tokio::fs::rename(&tmp, &dest).await;
    }
}

pub fn safe_delete_local_cover(db: &Db, video_id: &str) {
    if !db.is_video_referenced_locally(video_id).unwrap_or(true) {
        let _ = std::fs::remove_file(local_cover_path(video_id));
    }
}

pub async fn download_media_to_disk(
    progress_map: &DownloadProgressMap,
    http: &reqwest::Client,
    yt: &InnerTubeClient,
    resolver: &StreamResolver,
    db: &Db,
    track: &StoredTrack,
    media_type: &str,
    quality: &str,
) -> Result<DownloadRecord, String> {
    let is_video = media_type.eq_ignore_ascii_case("video");
    let media_label = if is_video { "video" } else { "audio" };

    set_progress(
        progress_map,
        DownloadProgress {
            video_id: track.video_id.clone(),
            title: track.title.clone(),
            media_type: media_label.to_string(),
            downloaded_bytes: 0,
            total_bytes: None,
            percent: 0,
            active: true,
            error: None,
        },
    );

    let res = download_inner(
        progress_map,
        http,
        yt,
        resolver,
        db,
        track,
        is_video,
        media_label,
        quality,
    )
    .await;

    match &res {
        Ok(rec) => {
            set_progress(
                progress_map,
                DownloadProgress {
                    video_id: track.video_id.clone(),
                    title: track.title.clone(),
                    media_type: media_label.to_string(),
                    downloaded_bytes: rec.size_bytes.max(0) as u64,
                    total_bytes: Some(rec.size_bytes.max(0) as u64),
                    percent: 100,
                    active: false,
                    error: None,
                },
            );
        }
        Err(err) => {
            set_progress(
                progress_map,
                DownloadProgress {
                    video_id: track.video_id.clone(),
                    title: track.title.clone(),
                    media_type: media_label.to_string(),
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: 0,
                    active: false,
                    error: Some(err.clone()),
                },
            );
        }
    }

    res
}

#[allow(clippy::too_many_arguments)]
async fn download_inner(
    progress_map: &DownloadProgressMap,
    http: &reqwest::Client,
    yt: &InnerTubeClient,
    resolver: &StreamResolver,
    db: &Db,
    track: &StoredTrack,
    is_video: bool,
    media_label: &str,
    quality: &str,
) -> Result<DownloadRecord, String> {
    let dir = db.get_download_dir()?;
    let safe_id: String = track
        .video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let safe_title = sanitize_filename(&track.title);

    let (final_path, size_bytes, mime_type) = if is_video {
        let final_path = dir.join(format!("{} - {}.mp4", safe_title, safe_id));
        let tmp_path = dir.join(format!("{} - {}.mp4.part", safe_title, safe_id));
        let (audio_s, video_opt) = resolver
            .resolve_video_with_fallback(yt, &track.video_id, &track.title, &track.artist, quality)
            .await?;
        if let Some(video_s) = video_opt {
            let sidecar_ext = crate::stream::audio_ext_for_mime(&audio_s.mime_type);
            let sidecar_path = final_path.with_extension(sidecar_ext);
            let sidecar_tmp = final_path.with_extension(format!("{}.part", sidecar_ext));
            let total_est = video_s.content_length.unwrap_or(0) + audio_s.content_length.unwrap_or(0);
            let dl_v = Arc::new(AtomicU64::new(0));
            let dl_a = Arc::new(AtomicU64::new(0));
            let dl_v2 = dl_v.clone();
            let dl_a2 = dl_a.clone();
            let dl_v_cb = dl_v.clone();
            let dl_a_cb = dl_a.clone();

            let report_comb = |vid: &str, ttl: &str, cur_v: u64, cur_a: u64| {
                let sum = cur_v + cur_a;
                let pct = if total_est > 0 {
                    ((sum as f64 / total_est as f64) * 100.0).min(100.0) as u8
                } else {
                    0
                };
                set_progress(
                    progress_map,
                    DownloadProgress {
                        video_id: vid.to_string(),
                        title: ttl.to_string(),
                        media_type: media_label.to_string(),
                        downloaded_bytes: sum,
                        total_bytes: (total_est > 0).then_some(total_est),
                        percent: pct,
                        active: true,
                        error: None,
                    },
                );
            };

            let f_vid = download_ranged_to_path(
                http,
                &video_s.url,
                &video_s.user_agent,
                video_s.content_length,
                &tmp_path,
                &final_path,
                move |downloaded, _| {
                    dl_v_cb.store(downloaded, Ordering::Relaxed);
                    report_comb(&track.video_id, &track.title, downloaded, dl_a2.load(Ordering::Relaxed));
                },
            );
            let f_aud = download_ranged_to_path(
                http,
                &audio_s.url,
                &audio_s.user_agent,
                audio_s.content_length,
                &sidecar_tmp,
                &sidecar_path,
                move |downloaded, _| {
                    dl_a_cb.store(downloaded, Ordering::Relaxed);
                    report_comb(&track.video_id, &track.title, dl_v2.load(Ordering::Relaxed), downloaded);
                },
            );
            if let Err(e) = tokio::try_join!(f_vid, f_aud) {
                let _ = tokio::fs::remove_file(&final_path).await;
                let _ = tokio::fs::remove_file(&tmp_path).await;
                let _ = tokio::fs::remove_file(&sidecar_path).await;
                let _ = tokio::fs::remove_file(&sidecar_tmp).await;
                return Err(e);
            }
            let sz = std::fs::metadata(&final_path).map(|m| m.len() as i64).unwrap_or(0)
                + std::fs::metadata(&sidecar_path).map(|m| m.len() as i64).unwrap_or(0);
            (final_path, sz, video_s.mime_type)
        } else {
            download_ranged_to_path(
                http,
                &audio_s.url,
                &audio_s.user_agent,
                audio_s.content_length,
                &tmp_path,
                &final_path,
                |downloaded, total| {
                    let pct = total
                        .filter(|&t| t > 0)
                        .map(|t| ((downloaded as f64 / t as f64) * 100.0).min(100.0) as u8)
                        .unwrap_or(0);
                    set_progress(
                        progress_map,
                        DownloadProgress {
                            video_id: track.video_id.clone(),
                            title: track.title.clone(),
                            media_type: media_label.to_string(),
                            downloaded_bytes: downloaded,
                            total_bytes: total,
                            percent: pct,
                            active: true,
                            error: None,
                        },
                    );
                },
            )
            .await?;
            let sz = std::fs::metadata(&final_path).map(|m| m.len() as i64).unwrap_or(0);
            (final_path, sz, audio_s.mime_type)
        }
    } else {
        let resolved = resolver
            .resolve_with_fallback(yt, &track.video_id, &track.title, &track.artist, quality)
            .await?;
        let aud_ext = crate::stream::audio_ext_for_mime(&resolved.mime_type);
        let final_path = dir.join(format!("{} - {}.{}", safe_title, safe_id, aud_ext));
        let tmp_path = dir.join(format!("{} - {}.{}.part", safe_title, safe_id, aud_ext));
        download_ranged_to_path(
            http,
            &resolved.url,
            &resolved.user_agent,
            resolved.content_length,
            &tmp_path,
            &final_path,
            |downloaded, total| {
                let pct = total
                    .filter(|&t| t > 0)
                    .map(|t| ((downloaded as f64 / t as f64) * 100.0).min(100.0) as u8)
                    .unwrap_or(0);
                set_progress(
                    progress_map,
                    DownloadProgress {
                        video_id: track.video_id.clone(),
                        title: track.title.clone(),
                        media_type: media_label.to_string(),
                        downloaded_bytes: downloaded,
                        total_bytes: total,
                        percent: pct,
                        active: true,
                        error: None,
                    },
                );
            },
        )
        .await?;
        let sz = std::fs::metadata(&final_path).map(|m| m.len() as i64).unwrap_or(0);
        (final_path, sz, resolved.mime_type)
    };

    let downloaded_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let record = DownloadRecord {
        video_id: track.video_id.clone(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        thumbnail: track.thumbnail.clone(),
        duration_secs: track.duration_secs,
        file_path: final_path.to_string_lossy().to_string(),
        mime_type,
        media_type: media_label.to_string(),
        size_bytes,
        downloaded_at,
    };

    db.upsert_download(&record)?;
    download_cover_if_missing(http, &track.video_id, &track.thumbnail).await;
    Ok(record)
}

pub async fn download_ranged_to_path<F>(
    http: &reqwest::Client,
    url: &str,
    user_agent: &str,
    content_length: Option<u64>,
    tmp_path: &Path,
    final_path: &Path,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(u64, Option<u64>),
{
    if let Some(parent) = final_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Dir create error: {}", e))?;
    }
    let mut file = tokio::fs::File::create(tmp_path)
        .await
        .map_err(|e| format!("Failed to create file: {}", e))?;

    let mut downloaded_bytes: u64 = 0;
    let total_bytes = content_length.filter(|&len| len > 0);

    if let Some(total) = total_bytes {
        while downloaded_bytes < total {
            let end = (downloaded_bytes + CHUNK_SIZE - 1).min(total - 1);
            let range = format!("bytes={}-{}", downloaded_bytes, end);
            let mut last_err = None;
            let mut chunk_bytes = None;

            for attempt in 0..3 {
                match async {
                    let resp = http
                        .get(url)
                        .timeout(Duration::from_secs(45))
                        .header("User-Agent", user_agent)
                        .header("Range", &range)
                        .send()
                        .await
                        .map_err(|e| format!("Stream chunk failed: {}", e))?;

                    let code = resp.status().as_u16();
                    if !(200..300).contains(&code) {
                        return Err(format!("Stream HTTP {}", code));
                    }
                    resp.bytes()
                        .await
                        .map_err(|e| format!("Chunk read error: {}", e))
                }
                .await
                {
                    Ok(b) => {
                        chunk_bytes = Some(b);
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        if attempt < 2 {
                            let delay_ms = if attempt == 0 { 300 } else { 900 };
                            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        }
                    }
                }
            }

            let Some(bytes) = chunk_bytes else {
                let _ = tokio::fs::remove_file(tmp_path).await;
                return Err(last_err.unwrap_or_else(|| "Stream chunk error".to_string()));
            };
            if bytes.is_empty() {
                break;
            }
            file.write_all(&bytes)
                .await
                .map_err(|e| format!("Disk write error: {}", e))?;
            downloaded_bytes += bytes.len() as u64;
            on_progress(downloaded_bytes, Some(total));
        }
    } else {
        let resp = http
            .get(url)
            .timeout(Duration::from_secs(120))
            .header("User-Agent", user_agent)
            .send()
            .await
            .map_err(|e| format!("Stream request failed: {}", e))?;
        if !resp.status().is_success() {
            let _ = tokio::fs::remove_file(tmp_path).await;
            return Err(format!("Stream HTTP {}", resp.status().as_u16()));
        }
        let header_total = resp.content_length();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let bytes = chunk.map_err(|e| format!("Stream read error: {}", e))?;
            file.write_all(&bytes)
                .await
                .map_err(|e| format!("Disk write error: {}", e))?;
            downloaded_bytes += bytes.len() as u64;
            on_progress(downloaded_bytes, header_total);
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("File flush error: {}", e))?;
    drop(file);

    if final_path.exists() {
        let _ = tokio::fs::remove_file(final_path).await;
    }
    tokio::fs::rename(tmp_path, final_path)
        .await
        .map_err(|e| format!("Failed to finalize file: {}", e))?;
    Ok(())
}

fn set_progress(map: &DownloadProgressMap, item: DownloadProgress) {
    if let Ok(mut guard) = map.lock() {
        guard.insert(item.video_id.clone(), item);
    }
}

pub fn stream_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("morible-stream-cache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn prune_stream_cache(keep_files: &[&Path]) {
    let dir = stream_cache_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if keep_files.iter().any(|k| *k == p.as_path()) || !p.is_file() {
                return None;
            }
            // Keep `<stem>.flat.mp4` companion files if `<stem>.mp4` is kept.
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                if let Some(stem) = name.strip_suffix(".flat.mp4") {
                    let orig = p.with_file_name(format!("{stem}.mp4"));
                    if keep_files.iter().any(|k| *k == orig.as_path()) {
                        return None;
                    }
                }
            }
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((p, modified))
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1));
    for (p, _) in files.into_iter().skip(2) {
        let _ = std::fs::remove_file(p);
    }
}

pub fn open_folder_in_explorer(path: &Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(path).spawn();

    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();

    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(path).spawn();
}
