use crate::clients::{YouTubeClientProfile, PLAYBACK_FALLBACK_CLIENTS, WEB_REMIX};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use url::Url;

const EXPIRY_SAFETY_MS: u64 = 60_000;
const DEFAULT_EXPIRE_SECS: u64 = 300;
const CLIENT_COOLDOWN: Duration = Duration::from_secs(10 * 60);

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

    pub fn invalidate_and_mark_failed(&self, video_id: &str, client_key: &str) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.retain(|(vid, _), _| vid != video_id);
        }
        if !client_key.is_empty() {
            if let Ok(mut failed) = self.failed_clients.lock() {
                failed.insert(client_key.to_string(), Instant::now() + CLIENT_COOLDOWN);
            }
        }
    }

    pub async fn resolve(&self, video_id: &str, quality: &str) -> Result<ResolvedStream, String> {
        let q = if quality.eq_ignore_ascii_case("low") {
            "low".to_string()
        } else {
            "high".to_string()
        };
        let key = (video_id.to_string(), q.clone());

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
                match self.try_client(video_id, &q, client, vd.as_deref()).await {
                    Ok(resolved) => {
                        if let Ok(mut last) = self.last_successful_client.lock() {
                            *last = Some(client.key.to_string());
                        }
                        if let Ok(mut cache) = self.cache.lock() {
                            if cache.len() > 128 {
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
            "All playback clients failed for {}: {}",
            video_id,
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

        let format = pick_best_audio_format(&payload, quality)
            .ok_or_else(|| "no direct audio format URL".to_string())?;

        let probe_status = self.probe_stream(&format.url, client.user_agent).await?;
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

        Ok(ResolvedStream {
            url: format.url,
            mime_type: format.mime_type,
            bitrate: format.bitrate,
            itag: format.itag,
            content_length: format.content_length,
            user_agent: client.user_agent.to_string(),
            client_key: client.key.to_string(),
            expires_at_ms,
        })
    }

    async fn probe_stream(&self, stream_url: &str, user_agent: &str) -> Result<u16, String> {
        let resp = self
            .http
            .get(stream_url)
            .timeout(Duration::from_secs(8))
            .header("User-Agent", user_agent)
            .header("Range", "bytes=0-65535")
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

    let mut candidates: Vec<SelectedFormat> = adaptive
        .into_iter()
        .chain(regular)
        .filter_map(|item| {
            let mime = item.get("mimeType")?.as_str()?;
            if !mime.starts_with("audio/") {
                return None;
            }
            let url = item.get("url")?.as_str()?.trim();
            if url.is_empty() {
                return None;
            }
            let bitrate = item.get("bitrate").and_then(Value::as_u64).unwrap_or(0);
            let itag = item.get("itag").and_then(Value::as_i64).unwrap_or(0);
            let content_length = item
                .get("contentLength")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
            let clean_mime = mime.split(';').next().unwrap_or("audio/webm").trim().to_string();
            Some(SelectedFormat {
                url: url.to_string(),
                mime_type: clean_mime,
                bitrate,
                itag,
                content_length,
            })
        })
        .collect();

    if candidates.is_empty() {
        return None;
    }

    if quality == "low" {
        candidates.sort_by_key(|c| (c.bitrate < 40_000, c.bitrate));
    } else {
        candidates.sort_by(|a, b| {
            let a_opus = a.mime_type.contains("webm");
            let b_opus = b.mime_type.contains("webm");
            b.bitrate.cmp(&a.bitrate).then_with(|| b_opus.cmp(&a_opus))
        });
    }

    candidates.into_iter().next()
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

    #[tokio::test]
    async fn live_anti_403_stream_resolution_succeeds() {
        let http = reqwest::Client::builder()
            .gzip(true)
            .deflate(true)
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let yt = InnerTubeClient::new(http.clone());
        let results = yt.search("never gonna give you up", "songs", None).await.expect("search track");
        let track = results.tracks.first().expect("at least one song result");
        let resolver = StreamResolver::new(http);
        let stream = resolver
            .resolve(&track.video_id, "high")
            .await
            .expect("resolve live audio stream");
        assert!(stream.url.starts_with("https://"));
        assert!(stream.bitrate > 0);
    }
}
