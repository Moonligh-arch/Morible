use crate::db::{downloads_dir, Db, DownloadRecord, StoredTrack};
use crate::stream::StreamResolver;
use futures_util::StreamExt;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;

pub async fn download_track_to_disk(
    http: &reqwest::Client,
    resolver: &StreamResolver,
    db: &Db,
    track: &StoredTrack,
    quality: &str,
) -> Result<DownloadRecord, String> {
    let resolved = resolver.resolve(&track.video_id, quality).await?;
    let ext = if resolved.mime_type.contains("mp4") || resolved.mime_type.contains("m4a") {
        "m4a"
    } else {
        "webm"
    };

    let dir = downloads_dir()?;
    let safe_id: String = track
        .video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let final_path = dir.join(format!("{}.{}", safe_id, ext));
    let tmp_path = dir.join(format!("{}.{}.part", safe_id, ext));

    let resp = http
        .get(&resolved.url)
        .header("User-Agent", &resolved.user_agent)
        .send()
        .await
        .map_err(|e| format!("Download request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Download HTTP {}", resp.status().as_u16()));
    }

    let mut file = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(|e| format!("Failed to create download file: {}", e))?;

    let mut stream = resp.bytes_stream();
    let mut size_bytes: i64 = 0;
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| format!("Download stream error: {}", e))?;
        file.write_all(&bytes)
            .await
            .map_err(|e| format!("Disk write error: {}", e))?;
        size_bytes += bytes.len() as i64;
    }
    file.flush()
        .await
        .map_err(|e| format!("File flush error: {}", e))?;
    drop(file);

    tokio::fs::rename(&tmp_path, &final_path)
        .await
        .map_err(|e| format!("Failed to finalize download: {}", e))?;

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
        mime_type: resolved.mime_type,
        size_bytes,
        downloaded_at,
    };

    db.upsert_download(&record)?;
    Ok(record)
}
