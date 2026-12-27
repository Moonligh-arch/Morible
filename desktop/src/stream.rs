use crate::clients::{YouTubeClientProfile, PLAYBACK_FALLBACK_CLIENTS, WEB_REMIX};
use crate::innertube::InnerTubeClient;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use url::Url;

const EXPIRY_SAFETY_MS: u64 = 60_000;
const DEFAULT_EXPIRE_SECS: u64 = 300;
const CLIENT_COOLDOWN: Duration = Duration::from_secs(10 * 60);
const MAX_STREAM_CACHE: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub url: String,
    pub mime_type: String,
    pub bitrate: u64,
    pub itag: i64,
    pub content_length: Option<u64>,
    pub user_agent: String,
    pub client_key: String,
    pub expires_at_ms: u64,
    pub has_audio: bool,
    #[serde(default)]
    pub has_video: bool,
    pub resolved_video_id: String,
    #[serde(default)]
    pub author: Option<String>,
}

pub fn audio_ext_for_mime(mime: &str) -> &'static str {
    let low = mime.to_ascii_lowercase();
    if low.contains("webm") {
        "webm"
    } else if low.contains("mpeg") {
        "mp3"
    } else if low.contains("flac") {
        "flac"
    } else {
        "m4a"
    }
}

pub fn codec_tag_from_mime(mime: &str, itag: i64) -> &'static str {
    let low = mime.to_ascii_lowercase();
    if low.contains("opus") || matches!(itag, 774 | 251 | 250 | 249) || low.contains("webm") {
        "Opus"
    } else if low.contains("mp4a")
        || low.starts_with("audio/mp4")
        || matches!(itag, 141 | 140 | 139)
    {
        "AAC"
    } else if low.contains("mpeg") {
        "MP3"
    } else if low.starts_with("video/mp4") {
        "MP4-Muxed"
    } else {
        "Audio"
    }
}

impl ResolvedStream {
    pub fn format_summary(&self) -> String {
        format!(
            "{} itag={} {}kbps ({})",
            codec_tag_from_mime(&self.mime_type, self.itag),
            self.itag,
            self.bitrate / 1000,
            self.client_key
        )
    }
}

pub fn clean_stream_author(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_suffix(" - Topic") {
        s = stripped.trim();
    }
    if s.is_empty() || crate::innertube::is_placeholder_artist(s) {
        None
    } else {
        Some(s.to_string())
    }
}

pub struct StreamResolver {
    http: reqwest::Client,
    cache: Mutex<HashMap<(String, String), ResolvedStream>>,
    failed_clients: Mutex<HashMap<String, Instant>>,
    last_successful_client: Mutex<Option<String>>,
    visitor_data: RwLock<Option<String>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl StreamResolver {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            cache: Mutex::new(HashMap::new()),
            failed_clients: Mutex::new(HashMap::new()),
            last_successful_client: Mutex::new(None),
            visitor_data: RwLock::new(None),
        }
    }

    async fn ensure_visitor_data(&self, force_refresh: bool) -> Result<String, String> {
        if !force_refresh {
            if let Some(cached) = self.visitor_data.read().await.clone() {
                return Ok(cached);
            }
        }

        let url = format!("{}?prettyPrint=false", WEB_REMIX.api_url("browse"));
        let body = json!({
            "context": WEB_REMIX.build_context(None, "US", "en"),
            "browseId": "FEmusic_home"
        });
        let resp = WEB_REMIX
            .apply_headers(self.http.post(&url), None, None)
            .timeout(Duration::from_secs(12))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("visitorData fetch failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("visitorData HTTP {}", resp.status().as_u16()));
        }
        let payload: Value = resp
            .json()
            .await
            .map_err(|e| format!("visitorData invalid JSON: {}", e))?;
        let vd = payload
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "visitorData missing in browse response".to_string())?
            .to_string();

        *self.visitor_data.write().await = Some(vd.clone());
        Ok(vd)
    }

    pub async fn resolve(&self, video_id: &str, quality: &str) -> Result<ResolvedStream, String> {
        let q = if quality.eq_ignore_ascii_case("low") {
            "low"
        } else {
            "high"
        };
        self.resolve_kind(video_id, q, false).await
    }

    pub async fn resolve_video_with_quality(
        &self,
        video_id: &str,
        max_height: u64,
    ) -> Result<ResolvedStream, String> {
        let tag = format!("video_{}", max_height);
        self.resolve_kind(video_id, &tag, true).await
    }

    #[allow(dead_code)]
    pub async fn resolve_video(&self, video_id: &str) -> Result<ResolvedStream, String> {
        self.resolve_video_with_quality(video_id, 480).await
    }

    pub fn invalidate(&self, video_id: &str) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.retain(|(vid, _), _| vid != video_id);
        }
    }

    pub async fn resolve_native_video_pair(
        &self,
        video_id: &str,
        quality: &str,
        max_video_height: u64,
    ) -> Result<(ResolvedStream, Option<ResolvedStream>), String> {
        let q_tag = if quality.eq_ignore_ascii_case("low") {
            "low"
        } else {
            "high"
        };
        let audio = self.resolve(video_id, q_tag).await?;
        if !audio.has_video {
            return Err("Track has no native MP4 video".into());
        }
        let vs = self
            .resolve_video_with_quality(video_id, max_video_height)
            .await?;
        if vs.has_audio {
            Ok((vs, None))
        } else {
            Ok((audio, Some(vs)))
        }
    }

    pub async fn resolve_with_fallback(
        &self,
        yt: &InnerTubeClient,
        video_id: &str,
        title: &str,
        artist: &str,
        quality: &str,
    ) -> Result<ResolvedStream, String> {
        let q_tag = if quality.eq_ignore_ascii_case("low") {
            "low"
        } else {
            "high"
        };
        match self.resolve(video_id, q_tag).await {
            Ok(resolved) => Ok(resolved),
            Err(primary_err) => {
                if title.trim().is_empty() {
                    return Err(primary_err);
                }
                let query = format!("{} {}", title.trim(), artist.trim());
                let mut candidates = Vec::new();
                if let Ok(sr) = yt.search(&query, "videos", None).await {
                    candidates.extend(sr.tracks);
                }
                if candidates.len() < 3 {
                    if let Ok(sr2) = yt.search(&query, "songs", None).await {
                        candidates.extend(sr2.tracks);
                    }
                }
                let mut tried = HashSet::new();
                tried.insert(video_id.to_string());
                let mut attempts = 0usize;
                for cand in candidates {
                    if !tried.insert(cand.video_id.clone()) {
                        continue;
                    }
                    attempts += 1;
                    if let Ok(resolved) = self.resolve(&cand.video_id, q_tag).await {
                        if let Ok(mut cache) = self.cache.lock() {
                            if cache.len() >= MAX_STREAM_CACHE {
                                cache.clear();
                            }
                            cache.insert(
                                (video_id.to_string(), q_tag.to_string()),
                                resolved.clone(),
                            );
                        }
                        return Ok(resolved);
                    }
                    if attempts >= 3 {
                        break;
                    }
                }
                Err(primary_err)
            }
        }
    }

    async fn resolve_video_pair(
        &self,
        video_id: &str,
        quality: &str,
    ) -> Result<(ResolvedStream, Option<ResolvedStream>), String> {
        let vs = self.resolve_video(video_id).await?;
        if vs.has_audio {
            Ok((vs, None))
        } else {
            let aud = self.resolve(video_id, quality).await?;
            Ok((aud, Some(vs)))
        }
    }

    pub async fn resolve_video_with_fallback(
        &self,
        yt: &InnerTubeClient,
        video_id: &str,
        title: &str,
        artist: &str,
        quality: &str,
    ) -> Result<(ResolvedStream, Option<ResolvedStream>), String> {
        match self.resolve_video_pair(video_id, quality).await {
            Ok(pair) => Ok(pair),
            Err(primary_err) => {
                if title.trim().is_empty() {
                    return Err(primary_err);
                }
                let query = format!("{} {}", title.trim(), artist.trim());
                let candidates = yt
                    .search(&query, "videos", None)
                    .await
                    .map(|sr| sr.tracks)
                    .unwrap_or_default();
                let mut tried = HashSet::new();
                tried.insert(video_id.to_string());
                let mut attempts = 0usize;
                for cand in candidates {
                    if !tried.insert(cand.video_id.clone()) {
                        continue;
                    }
                    attempts += 1;
                    if let Ok(pair) = self.resolve_video_pair(&cand.video_id, quality).await {
                        return Ok(pair);
                    }
                    if attempts >= 3 {
                        break;
                    }
                }
                Err(primary_err)
            }
        }
    }

    async fn resolve_kind(
        &self,
        video_id: &str,
        cache_tag: &str,
        want_video: bool,
    ) -> Result<ResolvedStream, String> {
        let key = (video_id.to_string(), cache_tag.to_string());

        if let Ok(cache) = self.cache.lock() {
            if let Some(cached) = cache.get(&key) {
                if cached.expires_at_ms > now_ms() + EXPIRY_SAFETY_MS {
                    return Ok(cached.clone());
                }
            }
        }

        let mut errors = Vec::new();
        for refresh in [false, true] {
            let vd = self.ensure_visitor_data(refresh).await.ok();
            let ordered = self.ordered_clients();
            let mut pass_errors = Vec::new();

            for client in ordered {
                match self
                    .try_client(video_id, cache_tag, want_video, client, vd.as_deref())
                    .await
                {
                    Ok(resolved) => {
                        if let Ok(mut last) = self.last_successful_client.lock() {
                            *last = Some(client.key.to_string());
                        }
                        if let Ok(mut cache) = self.cache.lock() {
                            if cache.len() >= MAX_STREAM_CACHE {
                                cache.clear();
                            }
                            cache.insert(key, resolved.clone());
                        }
                        return Ok(resolved);
                    }
                    Err(err) => {
                        pass_errors.push(format!("{}: {}", client.key, err));
                    }
                }
            }
            errors = pass_errors;
            if let Ok(mut failed) = self.failed_clients.lock() {
                failed.clear();
            }
        }

        Err(format!(
            "All playback clients failed for {} ({}): {}",
            video_id,
            cache_tag,
            errors.join(" | ")
        ))
    }

    fn ordered_clients(&self) -> Vec<YouTubeClientProfile> {
        let now = Instant::now();
        let preferred = self
            .last_successful_client
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let failed = self
            .failed_clients
            .lock()
            .ok()
            .map(|g| g.clone())
            .unwrap_or_default();

        let mut active: Vec<YouTubeClientProfile> = Vec::new();
        let mut cooled: Vec<YouTubeClientProfile> = Vec::new();

        for &c in PLAYBACK_FALLBACK_CLIENTS {
            let is_failed = failed.get(c.key).is_some_and(|until| *until > now);
            if is_failed {
                cooled.push(c);
            } else {
                active.push(c);
            }
        }

        if let Some(pref) = preferred {
            if let Some(pos) = active.iter().position(|c| c.key == pref) {
                let first = active.remove(pos);
                active.insert(0, first);
            }
        }

        active.extend(cooled);
        active
    }

    async fn try_client(
        &self,
        video_id: &str,
        quality: &str,
        want_video: bool,
        client: YouTubeClientProfile,
        visitor_data: Option<&str>,
    ) -> Result<ResolvedStream, String> {
        let url = format!("{}?prettyPrint=false", client.api_url("player"));
        let body = json!({
            "context": client.build_context(visitor_data, "US", "en"),
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true,
        });

        let req = client
            .apply_headers(self.http.post(&url), None, visitor_data)
            .timeout(Duration::from_secs(14))
            .json(&body);

        let resp = req
            .send()
            .await
            .map_err(|e| format!("player request failed: {}", e))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!("player HTTP {}", status.as_u16()));
        }

        let payload: Value = resp
            .json()
            .await
            .map_err(|e| format!("invalid player JSON: {}", e))?;

        let playability = payload
            .pointer("/playabilityStatus/status")
            .and_then(Value::as_str)
            .unwrap_or("");
        if playability != "OK" {
            let reason = payload
                .pointer("/playabilityStatus/reason")
                .and_then(Value::as_str)
                .unwrap_or("unplayable");
            return Err(format!("playability={} ({})", playability, reason));
        }

        let mv_type = payload
            .pointer("/videoDetails/musicVideoType")
            .and_then(Value::as_str)
            .unwrap_or("");
        let author = payload
            .pointer("/videoDetails/author")
            .and_then(Value::as_str)
            .unwrap_or("");
        let max_video_height = quality
            .strip_prefix("video_")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(480);
        let is_art_track =
            mv_type == "MUSIC_VIDEO_TYPE_ATV" || author.trim_end().ends_with(" - Topic");
        let has_video = !is_art_track && pick_best_video_format(&payload, max_video_height).is_some();

        let format = if want_video {
            if is_art_track {
                return Err("track is audio-only art track".into());
            }
            pick_best_video_format(&payload, max_video_height)
                .ok_or_else(|| "no direct MP4 video format URL".to_string())?
        } else {
            pick_best_audio_format(&payload, quality)
                .ok_or_else(|| "no direct Opus/AAC/MP4 audio format URL".to_string())?
        };

        let probe_status = self
            .probe_stream(&format.url, client.user_agent, format.content_length)
            .await?;
        if matches!(probe_status, 403 | 404 | 410 | 416) {
            if let Ok(mut failed) = self.failed_clients.lock() {
                failed.insert(client.key.to_string(), Instant::now() + CLIENT_COOLDOWN);
            }
            return Err(format!("probe HTTP {}", probe_status));
        }
        if !(200..300).contains(&probe_status) {
            return Err(format!("unexpected probe HTTP {}", probe_status));
        }

        let api_expire = payload
            .pointer("/streamingData/expiresInSeconds")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        let expires_at_ms = resolve_expiry_ms(&format.url, api_expire);

        let resolved = ResolvedStream {
            url: format.url,
            mime_type: format.mime_type,
            bitrate: format.bitrate,
            itag: format.itag,
            content_length: format.content_length,
            user_agent: client.user_agent.to_string(),
            client_key: client.key.to_string(),
            expires_at_ms,
            has_audio: format.has_audio,
            has_video,
            resolved_video_id: video_id.to_string(),
            author: clean_stream_author(author),
        };
        #[cfg(debug_assertions)]
        eprintln!(
            "[Morible][stream] {} -> {} [{}]",
            video_id,
            resolved.format_summary(),
            resolved.mime_type
        );
        Ok(resolved)
    }

    async fn probe_stream(
        &self,
        stream_url: &str,
        user_agent: &str,
        content_length: Option<u64>,
    ) -> Result<u16, String> {
        let range = if let Some(len) = content_length.filter(|&l| l > 1_100_000) {
            format!("bytes={}-{}", len - 65536, len - 1)
        } else {
            "bytes=0-65535".to_string()
        };
        let resp = self
            .http
            .get(stream_url)
            .timeout(Duration::from_secs(10))
            .header("User-Agent", user_agent)
            .header("Range", range)
            .send()
            .await
            .map_err(|e| format!("probe error: {}", e))?;
        Ok(resp.status().as_u16())
    }
}

struct SelectedFormat {
    url: String,
    mime_type: String,
    bitrate: u64,
    itag: i64,
    content_length: Option<u64>,
    height: u64,
    has_audio: bool,
    is_avc1: bool,
}

fn pick_best_audio_format(payload: &Value, quality: &str) -> Option<SelectedFormat> {
    let adaptive = payload
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let regular = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut opus_candidates: Vec<SelectedFormat> = Vec::new();
    let mut aac_candidates: Vec<SelectedFormat> = Vec::new();

    for item in adaptive.into_iter().chain(regular) {
        let Some(mime) = item.get("mimeType").and_then(Value::as_str) else {
            continue;
        };
        let mime_low = mime.to_ascii_lowercase();
        let Some(url) = item.get("url").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if url.is_empty() {
            continue;
        }
        let bitrate = item.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
        let itag = item.get("itag").and_then(Value::as_i64).unwrap_or(0);
        let content_length = item
            .get("contentLength")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        let clean_mime = mime
            .split(';')
            .next()
            .unwrap_or("audio/mp4")
            .trim()
            .to_string();

        let is_opus_itag = matches!(itag, 774 | 251 | 250 | 249);
        if mime_low.starts_with("audio/webm")
            && (mime_low.contains("opus") || is_opus_itag)
            && !mime_low.contains("vorbis")
        {
            opus_candidates.push(SelectedFormat {
                url: url.to_string(),
                mime_type: clean_mime,
                bitrate,
                itag,
                content_length,
                height: 0,
                has_audio: true,
                is_avc1: false,
            });
        } else if mime_low.starts_with("audio/mp4") || mime_low.starts_with("audio/mpeg") {
            aac_candidates.push(SelectedFormat {
                url: url.to_string(),
                mime_type: clean_mime,
                bitrate,
                itag,
                content_length,
                height: 0,
                has_audio: true,
                is_avc1: false,
            });
        }
    }

    if quality.eq_ignore_ascii_case("low") {
        let mut all: Vec<(bool, SelectedFormat)> = opus_candidates
            .into_iter()
            .map(|c| (true, c))
            .chain(aac_candidates.into_iter().map(|c| (false, c)))
            .collect();
        if all.is_empty() {
            return pick_best_video_format(payload, 480);
        }
        all.sort_by_key(|(is_opus, c)| (c.bitrate < 40_000, c.bitrate, !*is_opus));
        return all.into_iter().next().map(|(_, c)| c);
    }

    if !opus_candidates.is_empty() {
        opus_candidates.sort_by(|a, b| b.bitrate.cmp(&a.bitrate));
        return opus_candidates.into_iter().next();
    }

    if !aac_candidates.is_empty() {
        aac_candidates.sort_by(|a, b| b.bitrate.cmp(&a.bitrate));
        return aac_candidates.into_iter().next();
    }

    pick_best_video_format(payload, 480)
}

pub fn parse_video_max_height(video_quality: &str, low_ram: bool) -> u64 {
    match video_quality.trim().to_ascii_lowercase().as_str() {
        "144" | "144p" => 144,
        "240" | "240p" => 240,
        "360" | "360p" => 360,
        "480" | "480p" => 480,
        "720" | "720p" => 720,
        _ => {
            if low_ram {
                360
            } else {
                480
            }
        }
    }
}

fn pick_best_video_format(payload: &Value, max_height: u64) -> Option<SelectedFormat> {
    let regular = payload
        .pointer("/streamingData/formats")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut muxed: Vec<SelectedFormat> = regular
        .into_iter()
        .filter_map(|item| {
            let mime = item.get("mimeType")?.as_str()?;
            if !mime.starts_with("video/mp4") {
                return None;
            }
            let url = item.get("url")?.as_str()?.trim();
            if url.is_empty() {
                return None;
            }
            let bitrate = item.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
            let itag = item.get("itag").and_then(Value::as_i64).unwrap_or(0);
            let height = item.get("height").and_then(Value::as_u64).unwrap_or(0);
            let content_length = item
                .get("contentLength")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
            Some(SelectedFormat {
                url: url.to_string(),
                mime_type: "video/mp4".to_string(),
                bitrate,
                itag,
                content_length,
                height,
                has_audio: true,
                is_avc1: mime.contains("avc1"),
            })
        })
        .collect();

    muxed.sort_by(|a, b| {
        let within_a = a.height > 0 && a.height <= max_height;
        let within_b = b.height > 0 && b.height <= max_height;
        (within_b, b.height, b.bitrate).cmp(&(within_a, a.height, a.bitrate))
    });

    // If capped at 360p and a muxed MP4 matches directly, use the fast single-file muxed stream.
    if max_height == 360 {
        if let Some(best_m) = muxed.iter().find(|f| f.height > 0 && f.height <= 360) {
            return Some(SelectedFormat {
                url: best_m.url.clone(),
                mime_type: best_m.mime_type.clone(),
                bitrate: best_m.bitrate,
                itag: best_m.itag,
                content_length: best_m.content_length,
                height: best_m.height,
                has_audio: best_m.has_audio,
                is_avc1: best_m.is_avc1,
            });
        }
    }

    let adaptive = payload
        .pointer("/streamingData/adaptiveFormats")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut adaptive_vids: Vec<SelectedFormat> = adaptive
        .into_iter()
        .filter_map(|item| {
            let mime = item.get("mimeType")?.as_str()?;
            if !mime.starts_with("video/mp4") {
                return None;
            }
            let url = item.get("url")?.as_str()?.trim();
            if url.is_empty() {
                return None;
            }
            let bitrate = item.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
            let itag = item.get("itag").and_then(Value::as_i64).unwrap_or(0);
            let height = item.get("height").and_then(Value::as_u64).unwrap_or(0);
            let content_length = item
                .get("contentLength")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
            Some(SelectedFormat {
                url: url.to_string(),
                mime_type: "video/mp4".to_string(),
                bitrate,
                itag,
                content_length,
                height,
                has_audio: false,
                is_avc1: mime.contains("avc1"),
            })
        })
        .collect();

    if adaptive_vids.is_empty() {
        return muxed.into_iter().next();
    }

    adaptive_vids.sort_by(|a, b| {
        let rank = |f: &SelectedFormat| {
            let le_cap = f.height > 0 && f.height <= max_height;
            let h_score = if le_cap {
                f.height
            } else {
                10_000u64.saturating_sub(f.height)
            };
            (f.is_avc1, le_cap, h_score, f.bitrate)
        };
        rank(b).cmp(&rank(a))
    });
    adaptive_vids.into_iter().next()
}

fn resolve_expiry_ms(stream_url: &str, api_expire: Option<u64>) -> u64 {
    if let Ok(parsed) = Url::parse(stream_url) {
        if let Some((_, val)) = parsed.query_pairs().find(|(k, _)| k == "expire") {
            if let Ok(epoch_secs) = val.parse::<u64>() {
                return epoch_secs * 1000;
            }
        }
    }
    now_ms() + api_expire.unwrap_or(DEFAULT_EXPIRE_SECS).max(1) * 1000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::innertube::InnerTubeClient;

    #[test]
    fn pick_best_video_format_respects_144_360_480_720_caps() {
        let payload = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {"mimeType": "video/mp4; codecs=\"avc1.4d400c\"", "url": "https://x/144", "height": 144, "bitrate": 120000, "itag": 160},
                    {"mimeType": "video/mp4; codecs=\"avc1.4d401e\"", "url": "https://x/360", "height": 360, "bitrate": 500000, "itag": 134},
                    {"mimeType": "video/mp4; codecs=\"avc1.4d401f\"", "url": "https://x/480", "height": 480, "bitrate": 900000, "itag": 135},
                    {"mimeType": "video/mp4; codecs=\"avc1.4d401f\"", "url": "https://x/720", "height": 720, "bitrate": 1800000, "itag": 136}
                ]
            }
        });
        assert_eq!(pick_best_video_format(&payload, 144).unwrap().height, 144);
        assert_eq!(pick_best_video_format(&payload, 360).unwrap().height, 360);
        assert_eq!(pick_best_video_format(&payload, 480).unwrap().height, 480);
        assert_eq!(pick_best_video_format(&payload, 720).unwrap().height, 720);
        assert_eq!(parse_video_max_height("auto", false), 480);
        assert_eq!(parse_video_max_height("auto", true), 360);
        assert_eq!(parse_video_max_height("144", false), 144);
    }

    #[test]
    fn pick_best_audio_prefers_opus_then_falls_back_to_aac_then_muxed() {
        let with_opus = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac", "bitrate": 129000, "itag": 140},
                    {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus50", "bitrate": 52000, "itag": 249},
                    {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus160", "bitrate": 158000, "itag": 251}
                ]
            }
        });
        let picked = pick_best_audio_format(&with_opus, "high").expect("pick opus");
        assert_eq!(picked.itag, 251);
        assert_eq!(picked.mime_type, "audio/webm");

        let with_premium_opus = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus160", "bitrate": 158000, "itag": 251},
                    {"mimeType": "audio/webm; codecs=\"opus\"", "url": "https://x/opus256", "bitrate": 256000, "itag": 774},
                    {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac", "bitrate": 129000, "itag": 140}
                ]
            }
        });
        assert_eq!(pick_best_audio_format(&with_premium_opus, "high").unwrap().itag, 774);

        let aac_only = serde_json::json!({
            "streamingData": {
                "adaptiveFormats": [
                    {"mimeType": "audio/mp4; codecs=\"mp4a.40.5\"", "url": "https://x/aac48", "bitrate": 48000, "itag": 139},
                    {"mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "url": "https://x/aac128", "bitrate": 129000, "itag": 140}
                ]
            }
        });
        let aac = pick_best_audio_format(&aac_only, "high").expect("fallback aac");
        assert_eq!(aac.itag, 140);
        assert_eq!(aac.mime_type, "audio/mp4");

        let muxed_only = serde_json::json!({
            "streamingData": {
                "formats": [
                    {"mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"", "url": "https://x/mp4", "height": 360, "bitrate": 450000, "itag": 18}
                ]
            }
        });
        let muxed = pick_best_audio_format(&muxed_only, "high").expect("fallback muxed");
        assert_eq!(muxed.itag, 18);
        assert_eq!(muxed.mime_type, "video/mp4");

        // Data Saver selects lowest usable bitrate >= 40kbps
        let low_pick = pick_best_audio_format(&with_opus, "low").expect("low pick");
        assert_eq!(low_pick.itag, 249);
    }

    #[test]
    fn audio_ext_for_mime_maps_containers_correctly() {
        assert_eq!(audio_ext_for_mime("audio/webm"), "webm");
        assert_eq!(audio_ext_for_mime("audio/webm; codecs=\"opus\""), "webm");
        assert_eq!(audio_ext_for_mime("audio/mp4"), "m4a");
        assert_eq!(audio_ext_for_mime("audio/mpeg"), "mp3");
        assert_eq!(audio_ext_for_mime("audio/flac"), "flac");
        assert_eq!(codec_tag_from_mime("audio/webm", 251), "Opus");
        assert_eq!(codec_tag_from_mime("audio/mp4", 140), "AAC");
    }

    #[tokio::test]
    async fn live_anti_403_stream_resolution_succeeds() {
        let http = reqwest::Client::builder()
            .gzip(true)
            .deflate(true)
            .connect_timeout(Duration::from_secs(12))
            .build()
            .unwrap();
        let yt = InnerTubeClient::new(http.clone());
        let results = yt
            .search("never gonna give you up", "songs", None)
            .await
            .expect("search track");
        let track = results.tracks.first().expect("at least one song result");
        let resolver = StreamResolver::new(http);
        let stream = resolver
            .resolve(&track.video_id, "high")
            .await
            .expect("resolve live audio stream");
        assert!(stream.url.starts_with("https://"));
        assert!(stream.bitrate > 0);
    }

    #[tokio::test]
    async fn live_full_download_and_rodio_decode_succeeds() {
        let http = reqwest::Client::builder()
            .gzip(true)
            .deflate(true)
            .connect_timeout(Duration::from_secs(12))
            .build()
            .unwrap();
        let yt = InnerTubeClient::new(http.clone());
        let resolver = StreamResolver::new(http.clone());

        let resolved = resolver
            .resolve_with_fallback(&yt, "dQw4w9WgXcQ", "Never Gonna Give You Up", "Rick Astley", "high")
            .await
            .expect("resolve live VISIONOS audio stream");
        assert!(resolved.url.starts_with("https://"));

        let dest = std::env::temp_dir().join("morible_test_e2e.m4a");
        let tmp = dest.with_extension("part");
        let _ = std::fs::remove_file(&dest);
        let _ = std::fs::remove_file(&tmp);

        crate::download::download_ranged_to_path(
            &http,
            &resolved.url,
            &resolved.user_agent,
            resolved.content_length,
            &tmp,
            &dest,
            |_, _| {},
        )
        .await
        .expect("full audio download past 1MB");

        let meta = std::fs::metadata(&dest).expect("downloaded file exists");
        assert!(meta.len() > 1_200_000, "downloaded size {} <= 1.2MB", meta.len());

        use rodio::Source;
        let mut source =
            crate::audio::SymphoniaFileSource::open(&dest).expect("symphonia decode m4a");
        assert!(source.channels() >= 1);
        assert!(source.sample_rate() >= 8000);
        assert!(source.total_duration().is_some());
        let head: Vec<f32> = source.by_ref().take(4096).collect();
        assert_eq!(head.len(), 4096, "expected 4096 decoded PCM samples");
        assert!(
            head.iter().any(|&s| s.abs() > 1e-5),
            "expected non-silent PCM samples"
        );
        source
            .try_seek(Duration::from_secs(30))
            .expect("seek to 30s");
        let mid: Vec<f32> = source.take(2048).collect();
        assert_eq!(mid.len(), 2048, "expected 2048 PCM samples after seek");

        let _ = std::fs::remove_file(&dest);
    }
}
