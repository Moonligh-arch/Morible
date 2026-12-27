use crate::clients::WEB_REMIX;
use crate::db::{Db, TasteProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackItem {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: Option<String>,
    pub album: String,
    pub album_id: Option<String>,
    pub thumbnail: String,
    pub duration_secs: i64,
    pub duration_text: String,
    #[serde(default)]
    pub is_video: bool,
    #[serde(default)]
    pub is_autoplay: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HomeItem {
    Track(TrackItem),
    Card(BrowseCard),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowseCard {
    pub id: String,
    pub card_type: String, // "album" | "artist" | "playlist"
    pub title: String,
    pub subtitle: String,
    pub thumbnail: String,
    pub video_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HomeSection {
    pub title: String,
    pub items: Vec<HomeItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersonalizedHome {
    pub taste: TasteProfile,
    pub quick_picks: Vec<TrackItem>,
    pub because_you_liked: Vec<HomeSection>,
    pub recommended_videos: Vec<TrackItem>,
    pub editorial_sections: Vec<HomeSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackItem>,
    pub cards: Vec<BrowseCard>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionPage {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub description: String,
    pub thumbnail: String,
    pub tracks: Vec<TrackItem>,
    pub sections: Vec<HomeSection>,
}

pub struct InnerTubeClient {
    http: reqwest::Client,
    visitor_data: RwLock<Option<String>>,
    region: RwLock<String>,
}

fn shuffle_pool(pool: &mut [TrackItem], seed: u64) {
    if pool.len() <= 1 {
        return;
    }
    let mut rng = seed | 1;
    for i in (1..pool.len()).rev() {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let j = rng as usize % (i + 1);
        pool.swap(i, j);
    }
}

fn mix_artist_key(track: &TrackItem) -> String {
    let cleaned = clean_primary_artist_name(&track.artist).to_ascii_lowercase();
    if cleaned.is_empty() {
        format!("vid:{}", track.video_id)
    } else {
        cleaned
    }
}

/// Builds a 70/30 familiar-vs-discovery mix with strict Artist Diversity Cap and 3-pass fallback:
/// Pass 1: up to 70% familiar + 30% discovery respecting `exclude_ids`, `cooldown_ids`, and `max_per_artist`.
/// Pass 2: backfill any shortfall from remaining familiar/discovery still respecting `cooldown_ids` and `max_per_artist`.
/// Pass 3: if still below `target`, relax `cooldown_ids` while keeping `exclude_ids` and `max_per_artist`.
pub fn build_diverse_mix(
    mut familiar: Vec<TrackItem>,
    mut discovery: Vec<TrackItem>,
    exclude_ids: &HashSet<String>,
    cooldown_ids: &HashSet<String>,
    target: usize,
    max_per_artist: usize,
    seed: u64,
) -> Vec<TrackItem> {
    if target == 0 {
        return Vec::new();
    }
    shuffle_pool(&mut familiar, seed);
    shuffle_pool(&mut discovery, seed.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15);

    let familiar_quota = (target * 70 + 50) / 100;
    let discovery_quota = target.saturating_sub(familiar_quota);

    let mut seen_ids: HashSet<String> = exclude_ids.clone();
    let mut artist_counts: HashMap<String, usize> = HashMap::new();
    let mut fam_picked: Vec<TrackItem> = Vec::with_capacity(familiar_quota);
    let mut disc_picked: Vec<TrackItem> = Vec::with_capacity(discovery_quota);

    let mut try_take = |t: &TrackItem, respect_cooldown: bool| -> bool {
        if seen_ids.contains(&t.video_id) {
            return false;
        }
        if respect_cooldown && cooldown_ids.contains(&t.video_id) {
            return false;
        }
        let akey = mix_artist_key(t);
        let cnt = artist_counts.get(&akey).copied().unwrap_or(0);
        if cnt >= max_per_artist {
            return false;
        }
        seen_ids.insert(t.video_id.clone());
        artist_counts.insert(akey, cnt + 1);
        true
    };

    // Pass 1: 70/30 quotas with cooldown & artist cap
    for t in &familiar {
        if fam_picked.len() >= familiar_quota {
            break;
        }
        if try_take(t, true) {
            fam_picked.push(t.clone());
        }
    }
    for t in &discovery {
        if disc_picked.len() >= discovery_quota {
            break;
        }
        if try_take(t, true) {
            disc_picked.push(t.clone());
        }
    }

    // Interleave familiar & discovery cleanly (approx every 2-3 familiar tracks, 1 discovery)
    let mut out = Vec::with_capacity(target);
    let mut fi = 0usize;
    let mut di = 0usize;
    while fi < fam_picked.len() || di < disc_picked.len() {
        for _ in 0..2 {
            if fi < fam_picked.len() {
                out.push(fam_picked[fi].clone());
                fi += 1;
            }
        }
        if di < disc_picked.len() {
            out.push(disc_picked[di].clone());
            di += 1;
        }
    }

    // Pass 2: backfill shortfall within cooldown & artist cap
    if out.len() < target {
        for t in familiar.iter().chain(discovery.iter()) {
            if out.len() >= target {
                break;
            }
            if try_take(t, true) {
                out.push(t.clone());
            }
        }
    }

    // Pass 3: relax cooldown if candidate pool was smaller than target
    if out.len() < target {
        for t in familiar.iter().chain(discovery.iter()) {
            if out.len() >= target {
                break;
            }
            if try_take(t, false) {
                out.push(t.clone());
            }
        }
    }

    out
}

impl InnerTubeClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            visitor_data: RwLock::new(None),
            region: RwLock::new("US".to_string()),
        }
    }

    pub fn set_region(&self, code: &str) {
        let gl = match code.trim().to_ascii_uppercase().as_str() {
            "ID" => "ID",
            "JP" => "JP",
            "KR" => "KR",
            "GB" => "GB",
            _ => "US",
        };
        if let Ok(mut g) = self.region.try_write() {
            *g = gl.to_string();
        }
    }

    pub fn region_code(&self) -> String {
        self.region
            .try_read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "US".to_string())
    }

    async fn post_web_remix(
        &self,
        endpoint: &str,
        mut body: Value,
        cookie: Option<&str>,
    ) -> Result<Value, String> {
        let vd = self.visitor_data.read().await.clone();
        let gl = self.region_code();
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "context".into(),
                WEB_REMIX.build_context(vd.as_deref(), &gl, "en"),
            );
        }
        let url = format!("{}?prettyPrint=false", WEB_REMIX.api_url(endpoint));
        let resp = WEB_REMIX
            .apply_headers(self.http.post(&url), cookie, vd.as_deref())
            .timeout(Duration::from_secs(15))
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("InnerTube {} failed: {}", endpoint, e))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(format!("InnerTube {} HTTP {}", endpoint, status.as_u16()));
        }

        let json: Value = resp
            .json()
            .await
            .map_err(|e| format!("InnerTube {} invalid JSON: {}", endpoint, e))?;

        if let Some(new_vd) = json
            .pointer("/responseContext/visitorData")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let mut guard = self.visitor_data.write().await;
            if guard.is_none() {
                *guard = Some(new_vd.to_string());
            }
        }

        Ok(json)
    }

    pub async fn get_home(&self, cookie: Option<&str>) -> Result<Vec<HomeSection>, String> {
        let json = self
            .post_web_remix("browse", json!({ "browseId": "FEmusic_home" }), cookie)
            .await?;
        let mut sections = Vec::new();
        collect_sections(&json, &mut sections);
        Ok(sections)
    }

    pub async fn get_personalized_home(
        &self,
        db: &Db,
        cookie: Option<&str>,
        include_editorial: bool,
    ) -> Result<PersonalizedHome, String> {
        let taste = db.get_taste_profile()?;
        let disliked = db.list_disliked_ids()?;
        let cooldown_ids = db.list_recent_played_ids(3 * 3600).unwrap_or_default();
        let gl = self.region_code();

        let rot = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| (d.as_secs() / 30) as usize)
            .unwrap_or(0);

        let seed_pool_len = taste.seed_tracks.len().min(4);
        let seed_vid = if seed_pool_len > 0 {
            taste
                .seed_tracks
                .get(rot % seed_pool_len)
                .map(|t| t.video_id.clone())
        } else {
            None
        };
        let top_artist_1 = taste.top_artists.first().map(|a| a.name.clone());
        let top_artist_2 = if taste.top_artists.len() > 2 {
            let tail = &taste.top_artists[1..];
            Some(tail[rot % tail.len()].name.clone())
        } else {
            taste.top_artists.get(1).map(|a| a.name.clone())
        };

        let cold_query = match gl.as_str() {
            "ID" => "top hits Indonesia",
            "JP" => "top hits Japan",
            "KR" => "K-Pop top hits",
            _ => "top music hits",
        };
        let disc_query = match top_artist_1.as_deref() {
            Some(a) => format!("{} mix", a),
            None => cold_query.to_string(),
        };

        let quick_fut = async {
            if let Some(ref vid) = seed_vid {
                if let Ok(list) = self.get_up_next(vid, None, cookie).await {
                    if !list.is_empty() {
                        return Ok(list);
                    }
                }
            }
            self.search(cold_query, "songs", cookie)
                .await
                .map(|r| r.tracks)
        };

        let video_query = top_artist_1
            .as_deref()
            .map(|a| format!("{} official music video", a))
            .unwrap_or_else(|| match gl.as_str() {
                "ID" => "musik video resmi indonesia".to_string(),
                _ => "official music video".to_string(),
            });
        let videos_fut = self.search(&video_query, "videos", cookie);

        let artist1_fut = async {
            match top_artist_1.as_deref() {
                Some(a) => self.search(a, "songs", cookie).await.ok().map(|r| (a.to_string(), r.tracks)),
                None => None,
            }
        };
        let artist2_fut = async {
            match top_artist_2.as_deref() {
                Some(a) => self.search(a, "songs", cookie).await.ok().map(|r| (a.to_string(), r.tracks)),
                None => None,
            }
        };
        let discovery_fut = async {
            self.search(&disc_query, "songs", cookie)
                .await
                .map(|r| r.tracks)
                .unwrap_or_default()
        };
        let editorial_fut = async {
            if include_editorial {
                self.get_home(cookie).await.unwrap_or_default()
            } else {
                Vec::new()
            }
        };

        let (quick_res, videos_res, art1_res, art2_res, disc_tracks, editorial_sections) =
            tokio::join!(quick_fut, videos_fut, artist1_fut, artist2_fut, discovery_fut, editorial_fut);

        let mut familiar_pool: Vec<TrackItem> = quick_res
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.thumbnail.is_empty())
            .collect();
        for (_, tracks) in [&art1_res, &art2_res].into_iter().flatten() {
            familiar_pool.extend(tracks.iter().filter(|t| !t.thumbnail.is_empty()).cloned());
        }

        let top3_lower: HashSet<String> = taste
            .top_artists
            .iter()
            .take(3)
            .map(|a| a.name.to_ascii_lowercase())
            .collect();
        let mut discovery_pool: Vec<TrackItem> = disc_tracks
            .into_iter()
            .filter(|t| {
                !t.thumbnail.is_empty()
                    && !top3_lower.contains(&clean_primary_artist_name(&t.artist).to_ascii_lowercase())
            })
            .collect();
        if discovery_pool.len() < 8 {
            if let Ok(sr) = self.search(cold_query, "songs", cookie).await {
                discovery_pool.extend(sr.tracks.into_iter().filter(|t| !t.thumbnail.is_empty()));
            }
        }

        let quick_picks = build_diverse_mix(
            familiar_pool,
            discovery_pool,
            &disliked,
            &cooldown_ids,
            20,
            2,
            rot as u64,
        );
        let seen_quick: HashSet<String> =
            quick_picks.iter().map(|t| t.video_id.clone()).collect();

        let recommended_videos: Vec<TrackItem> = videos_res
            .map(|r| r.tracks)
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.thumbnail.is_empty() && !disliked.contains(&t.video_id))
            .map(|mut t| {
                t.is_video = true;
                t
            })
            .take(12)
            .collect();

        let mut because_you_liked = Vec::new();
        for res in [art1_res, art2_res].into_iter().flatten() {
            let (artist_name, tracks) = res;
            let items: Vec<HomeItem> = tracks
                .into_iter()
                .filter(|t| {
                    !t.thumbnail.is_empty()
                        && !disliked.contains(&t.video_id)
                        && !seen_quick.contains(&t.video_id)
                })
                .take(12)
                .map(HomeItem::Track)
                .collect();
            if !items.is_empty() {
                because_you_liked.push(HomeSection {
                    title: format!("Because you like {}", artist_name),
                    items,
                });
            }
        }

        Ok(PersonalizedHome {
            taste,
            quick_picks,
            because_you_liked,
            recommended_videos,
            editorial_sections,
        })
    }

    pub async fn get_autoplay_tracks(
        &self,
        seed_video_id: &str,
        exclude_ids: &HashSet<String>,
        cooldown_ids: &HashSet<String>,
        taste: &TasteProfile,
        cookie: Option<&str>,
    ) -> Result<Vec<TrackItem>, String> {
        let mut familiar = self
            .get_up_next(seed_video_id, None, cookie)
            .await
            .unwrap_or_default();

        let seed_num = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);

        let mut discovery = Vec::new();
        if !taste.top_artists.is_empty() {
            let n_art = taste.top_artists.len();
            let idx = (seed_num as usize / 3) % n_art;
            if let Some(artist) = taste.top_artists.get(idx) {
                if let Ok(sr) = self.search(&artist.name, "songs", cookie).await {
                    familiar.extend(sr.tracks);
                }
            }
            if let Some(disc_artist) = taste.top_artists.get((idx + 1) % n_art) {
                let q = format!("{} mix", disc_artist.name);
                if let Ok(sr) = self.search(&q, "songs", cookie).await {
                    discovery.extend(sr.tracks);
                }
            }
        } else if let Ok(sr) = self.search("top music hits", "songs", cookie).await {
            discovery.extend(sr.tracks);
        }

        let mut mixed = build_diverse_mix(
            familiar,
            discovery,
            exclude_ids,
            cooldown_ids,
            15,
            2,
            seed_num,
        );
        for t in &mut mixed {
            t.is_autoplay = true;
        }
        Ok(mixed)
    }

    pub async fn search(
        &self,
        query: &str,
        filter: &str,
        cookie: Option<&str>,
    ) -> Result<SearchResults, String> {
        let params = match filter {
            "songs" => Some("EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"),
            "videos" => Some("EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D"),
            "albums" => Some("EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D"),
            "artists" => Some("EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D"),
            "playlists" => Some("EgeKAQQoAEABagoQAxAEEAoQCRAF"),
            _ => None,
        };
        let mut body = json!({ "query": query });
        if let Some(p) = params {
            body["params"] = json!(p);
        }
        let json = self.post_web_remix("search", body, cookie).await?;
        let mut tracks = Vec::new();
        let mut cards = Vec::new();
        collect_search_items(&json, &mut tracks, &mut cards);
        if filter == "videos" {
            for t in &mut tracks {
                t.is_video = true;
            }
        }
        Ok(SearchResults { tracks, cards })
    }

    pub async fn search_suggestions(
        &self,
        query: &str,
        cookie: Option<&str>,
    ) -> Result<Vec<String>, String> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let json = self
            .post_web_remix(
                "music/get_search_suggestions",
                json!({ "input": query }),
                cookie,
            )
            .await?;
        let mut out = Vec::new();
        collect_suggestions(&json, &mut out);
        out.dedup();
        out.truncate(10);
        Ok(out)
    }

    pub async fn get_collection(
        &self,
        browse_id: &str,
        cookie: Option<&str>,
    ) -> Result<CollectionPage, String> {
        let json = self
            .post_web_remix("browse", json!({ "browseId": browse_id }), cookie)
            .await?;

        let (title, subtitle, description, thumbnail) = extract_collection_header(&json);
        let mut tracks = Vec::new();
        collect_collection_tracks(&json, &thumbnail, &mut tracks);

        let mut sections = Vec::new();
        collect_carousel_sections(&json, &mut sections);

        Ok(CollectionPage {
            browse_id: browse_id.to_string(),
            title: if title.is_empty() {
                browse_id.to_string()
            } else {
                title
            },
            subtitle,
            description,
            thumbnail,
            tracks,
            sections,
        })
    }

    pub async fn get_up_next(
        &self,
        video_id: &str,
        playlist_id: Option<&str>,
        cookie: Option<&str>,
    ) -> Result<Vec<TrackItem>, String> {
        let radio_id = playlist_id
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("RDAMVM{video_id}"));
        let body = json!({
            "videoId": video_id,
            "playlistId": radio_id,
            "enablePersistentPlaylistPanel": true,
        });
        let json = self.post_web_remix("next", body, cookie).await?;
        let mut tracks = Vec::new();
        collect_panel_tracks(&json, &mut tracks);
        Ok(tracks)
    }

    /// Look up an official music video (`counterpart` OMV/UGC) for an Art Track (`ATV`).
    /// Returns `None` when the track has no official video counterpart on YouTube Music.
    pub async fn get_official_video_counterpart(
        &self,
        video_id: &str,
        cookie: Option<&str>,
    ) -> Option<String> {
        let body = json!({
            "videoId": video_id,
            "enablePersistentPlaylistPanel": true,
        });
        let json = self.post_web_remix("next", body, cookie).await.ok()?;
        extract_official_counterpart(&json, video_id)
    }

    pub async fn resolve_artist_browse_id(
        &self,
        artist_name: &str,
        cookie: Option<&str>,
    ) -> Option<String> {
        let cleaned = clean_primary_artist_name(artist_name);
        if cleaned.is_empty() {
            return None;
        }
        let sr = self.search(&cleaned, "artists", cookie).await.ok()?;
        let low = cleaned.to_ascii_lowercase();
        sr.cards
            .iter()
            .find(|c| (c.card_type == "artist" || c.id.starts_with("UC")) && c.title.trim().to_ascii_lowercase() == low)
            .or_else(|| {
                sr.cards
                    .iter()
                    .find(|c| c.card_type == "artist" || c.id.starts_with("UC"))
            })
            .map(|c| c.id.clone())
    }
}

fn has_word_marker(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = haystack[start..].find(needle) {
        let idx = start + rel;
        let end = idx + needle.len();
        let left_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

pub fn is_placeholder_artist(raw: &str) -> bool {
    let s = raw.trim().to_ascii_lowercase();
    if matches!(
        s.as_str(),
        "" | "-"
            | "song"
            | "video"
            | "ep"
            | "single"
            | "album"
            | "unknown artist"
            | "youtube music"
            | "audio"
            | "playlist"
            | "podcast"
            | "live"
    ) {
        return true;
    }
    if s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        const VIEW_MARKERS: [&str; 11] = [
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
        ];
        return VIEW_MARKERS.iter().any(|m| has_word_marker(&s, m));
    }
    false
}

pub fn sanitize_artist_from_parts<'a, I: IntoIterator<Item = &'a str>>(parts: I) -> String {
    parts
        .into_iter()
        .map(str::trim)
        .find(|part| !part.is_empty() && !looks_like_duration(part) && !is_placeholder_artist(part))
        .map(str::to_string)
        .unwrap_or_else(|| "-".to_string())
}

pub fn clean_primary_artist_name(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_suffix(" - Topic") {
        s = stripped.trim();
    }
    for sep in [" • ", "•", " & ", ", ", " feat. ", " ft. ", " Feat. ", " Ft. "] {
        if let Some((head, _)) = s.split_once(sep) {
            s = head.trim();
        }
    }
    let low = s.to_ascii_lowercase();
    if is_placeholder_artist(s) || low == "you" {
        String::new()
    } else {
        s.to_string()
    }
}

fn extract_artist_id_from_runs(val: Option<&Value>) -> Option<String> {
    let runs = val?.get("runs")?.as_array()?;
    for r in runs {
        let bid = r
            .pointer("/navigationEndpoint/browseEndpoint/browseId")
            .and_then(Value::as_str);
        let pt = r
            .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if let Some(b) = bid {
            if pt == "MUSIC_PAGE_TYPE_ARTIST" || b.starts_with("UC") {
                return Some(b.to_string());
            }
        }
    }
    None
}

fn runs_text(val: Option<&Value>) -> String {
    val.and_then(|v| v.get("runs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

fn best_thumbnail(val: Option<&Value>) -> String {
    val.and_then(|v| v.get("thumbnails"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(normalize_thumb_url)
        .unwrap_or_default()
}

fn normalize_thumb_url(raw: &str) -> String {
    if raw.starts_with("//") {
        format!("https:{}", raw)
    } else {
        raw.to_string()
    }
}

pub fn parse_duration_secs(text: &str) -> i64 {
    let parts: Vec<&str> = text.trim().split(':').collect();
    match parts.len() {
        2 => {
            let m: i64 = parts[0].parse().unwrap_or(0);
            let s: i64 = parts[1].parse().unwrap_or(0);
            m * 60 + s
        }
        3 => {
            let h: i64 = parts[0].parse().unwrap_or(0);
            let m: i64 = parts[1].parse().unwrap_or(0);
            let s: i64 = parts[2].parse().unwrap_or(0);
            h * 3600 + m * 60 + s
        }
        _ => 0,
    }
}

fn format_duration_secs(secs: i64) -> String {
    if secs <= 0 {
        return String::new();
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{}:{:02}:{:02}", h, m, s)
    } else {
        format!("{}:{:02}", m, s)
    }
}

fn looks_like_duration(text: &str) -> bool {
    let trimmed = text.trim();
    let parts: Vec<&str> = trimmed.split(':').collect();
    (parts.len() == 2 || parts.len() == 3)
        && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn parse_responsive_item(renderer: &Value, fallback_thumb: &str) -> Option<HomeItem> {
    let flex = renderer.get("flexColumns").and_then(Value::as_array)?;
    let title = flex
        .first()
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .map(|r| runs_text(r.get("text")))
        .unwrap_or_default();
    if title.trim().is_empty() {
        return None;
    }

    let mut thumb = best_thumbnail(renderer.pointer("/thumbnail/musicThumbnailRenderer/thumbnail"));
    if thumb.is_empty() && !fallback_thumb.is_empty() {
        thumb = fallback_thumb.to_string();
    }

    let video_id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer
                .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })
        .or_else(|| {
            renderer
                .pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })
        .map(str::to_string);

    let browse_id = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let page_type = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        .and_then(Value::as_str)
        .unwrap_or("");

    let video_type = renderer
        .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer
                .pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
                .and_then(Value::as_str)
        })
        .unwrap_or("");

    let mut artists: Vec<String> = Vec::new();
    let mut artist_id: Option<String> = None;
    let mut album = String::new();
    let mut album_id: Option<String> = None;
    let mut duration_text = String::new();
    let mut subtitle_parts: Vec<String> = Vec::new();

    for col in flex.iter().skip(1) {
        if let Some(runs) = col
            .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
            .and_then(Value::as_array)
        {
            for r in runs {
                let text = r.get("text").and_then(Value::as_str).unwrap_or("").trim();
                if text.is_empty() || text == " • " || text == "•" || text == " & " || text == ", " {
                    continue;
                }
                subtitle_parts.push(text.to_string());
                if looks_like_duration(text) {
                    duration_text = text.to_string();
                    continue;
                }
                let bid = r
                    .pointer("/navigationEndpoint/browseEndpoint/browseId")
                    .and_then(Value::as_str);
                let pt = r
                    .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if pt == "MUSIC_PAGE_TYPE_ARTIST" || (bid.is_some_and(|b| b.starts_with("UC"))) {
                    artists.push(text.to_string());
                    if artist_id.is_none() {
                        artist_id = bid.map(str::to_string);
                    }
                } else if pt == "MUSIC_PAGE_TYPE_ALBUM"
                    || (bid.is_some_and(|b| b.starts_with("MPREb_")))
                {
                    if album.is_empty() {
                        album = text.to_string();
                        album_id = bid.map(str::to_string);
                    }
                }
            }
        }
    }

    if duration_text.is_empty() {
        if let Some(fixed) = renderer.get("fixedColumns").and_then(Value::as_array) {
            for col in fixed {
                let t = runs_text(col.pointer("/musicResponsiveListItemFixedColumnRenderer/text"));
                if looks_like_duration(&t) {
                    duration_text = t.trim().to_string();
                    break;
                }
            }
        }
    }

    if let Some(vid) = video_id {
        let is_video = video_type == "MUSIC_VIDEO_TYPE_OMV"
            || video_type == "MUSIC_VIDEO_TYPE_UGC"
            || subtitle_parts.iter().any(|s| s.eq_ignore_ascii_case("Video"));
        let clean_artists: Vec<String> = artists
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !is_placeholder_artist(a))
            .collect();
        let artist_str = if !clean_artists.is_empty() {
            clean_artists.join(", ")
        } else {
            sanitize_artist_from_parts(subtitle_parts.iter().map(String::as_str))
        };
        let duration_secs = parse_duration_secs(&duration_text);
        return Some(HomeItem::Track(TrackItem {
            video_id: vid,
            title,
            artist: artist_str,
            artist_id,
            album,
            album_id,
            thumbnail: thumb,
            duration_secs,
            duration_text: if duration_text.is_empty() {
                format_duration_secs(duration_secs)
            } else {
                duration_text
            },
            is_video,
            is_autoplay: false,
        }));
    }

    if let Some(bid) = browse_id {
        let card_type = if page_type == "MUSIC_PAGE_TYPE_ARTIST" || bid.starts_with("UC") {
            "artist"
        } else if page_type == "MUSIC_PAGE_TYPE_ALBUM" || bid.starts_with("MPREb_") {
            "album"
        } else {
            "playlist"
        };
        return Some(HomeItem::Card(BrowseCard {
            id: bid,
            card_type: card_type.to_string(),
            title,
            subtitle: subtitle_parts.join(" • "),
            thumbnail: thumb,
            video_id: None,
        }));
    }

    None
}

fn parse_two_row_item(renderer: &Value) -> Option<HomeItem> {
    let title = runs_text(renderer.get("title"));
    if title.trim().is_empty() {
        return None;
    }
    let subtitle = runs_text(renderer.get("subtitle"));
    let thumb = best_thumbnail(
        renderer.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail"),
    );
    if thumb.is_empty() {
        return None;
    }

    if let Some(vid) = renderer
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
    {
        let video_type = renderer
            .pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
            .and_then(Value::as_str)
            .unwrap_or("");
        let sub_low = subtitle.to_ascii_lowercase();
        let is_video = video_type == "MUSIC_VIDEO_TYPE_OMV"
            || video_type == "MUSIC_VIDEO_TYPE_UGC"
            || sub_low.contains("views")
            || sub_low.contains("penayangan")
            || sub_low.contains("ditonton");
        let clean_artist = sanitize_artist_from_parts(subtitle.split('•'));
        let artist_id = extract_artist_id_from_runs(renderer.get("subtitle"));
        return Some(HomeItem::Track(TrackItem {
            video_id: vid.to_string(),
            title,
            artist: clean_artist,
            artist_id,
            album: String::new(),
            album_id: None,
            thumbnail: thumb,
            duration_secs: 0,
            duration_text: String::new(),
            is_video,
            is_autoplay: false,
        }));
    }

    let bid = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseId")
        .and_then(Value::as_str)?;
    let page_type = renderer
        .pointer("/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let card_type = if page_type == "MUSIC_PAGE_TYPE_ARTIST" || bid.starts_with("UC") {
        "artist"
    } else if page_type == "MUSIC_PAGE_TYPE_ALBUM" || bid.starts_with("MPREb_") {
        "album"
    } else {
        "playlist"
    };

    Some(HomeItem::Card(BrowseCard {
        id: bid.to_string(),
        card_type: card_type.to_string(),
        title,
        subtitle,
        thumbnail: thumb,
        video_id: None,
    }))
}

fn collect_sections(val: &Value, out: &mut Vec<HomeSection>) {
    match val {
        Value::Object(map) => {
            if let Some(carousel) = map.get("musicCarouselShelfRenderer") {
                let title = runs_text(
                    carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title"),
                );
                if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
                    let items: Vec<HomeItem> = contents
                        .iter()
                        .filter_map(|c| {
                            c.get("musicTwoRowItemRenderer")
                                .and_then(parse_two_row_item)
                                .or_else(|| {
                                    c.get("musicResponsiveListItemRenderer")
                                        .and_then(|r| parse_responsive_item(r, ""))
                                })
                        })
                        .collect();
                    if !title.is_empty() && !items.is_empty() {
                        out.push(HomeSection { title, items });
                    }
                }
                return;
            }
            if let Some(shelf) = map.get("musicShelfRenderer") {
                let title = runs_text(shelf.get("title"));
                if let Some(contents) = shelf.get("contents").and_then(Value::as_array) {
                    let items: Vec<HomeItem> = contents
                        .iter()
                        .filter_map(|c| {
                            c.get("musicResponsiveListItemRenderer")
                                .and_then(|r| parse_responsive_item(r, ""))
                        })
                        .collect();
                    if !title.is_empty() && !items.is_empty() {
                        out.push(HomeSection { title, items });
                    }
                }
                return;
            }
            for child in map.values() {
                collect_sections(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_sections(child, out);
            }
        }
        _ => {}
    }
}

fn collect_carousel_sections(val: &Value, out: &mut Vec<HomeSection>) {
    match val {
        Value::Object(map) => {
            if let Some(carousel) = map.get("musicCarouselShelfRenderer") {
                let title = runs_text(
                    carousel.pointer("/header/musicCarouselShelfBasicHeaderRenderer/title"),
                );
                if let Some(contents) = carousel.get("contents").and_then(Value::as_array) {
                    let items: Vec<HomeItem> = contents
                        .iter()
                        .filter_map(|c| {
                            c.get("musicTwoRowItemRenderer")
                                .and_then(parse_two_row_item)
                                .or_else(|| {
                                    c.get("musicResponsiveListItemRenderer")
                                        .and_then(|r| parse_responsive_item(r, ""))
                                })
                        })
                        .collect();
                    if !title.is_empty() && !items.is_empty() {
                        out.push(HomeSection { title, items });
                    }
                }
                return;
            }
            for child in map.values() {
                collect_carousel_sections(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_carousel_sections(child, out);
            }
        }
        _ => {}
    }
}

fn collect_search_items(val: &Value, tracks: &mut Vec<TrackItem>, cards: &mut Vec<BrowseCard>) {
    match val {
        Value::Object(map) => {
            if let Some(r) = map.get("musicResponsiveListItemRenderer") {
                if let Some(item) = parse_responsive_item(r, "") {
                    match item {
                        HomeItem::Track(t) => tracks.push(t),
                        HomeItem::Card(c) => cards.push(c),
                    }
                }
                return;
            }
            if let Some(card_shelf) = map.get("musicCardShelfRenderer") {
                let title = runs_text(card_shelf.get("title"));
                let subtitle = runs_text(card_shelf.get("subtitle"));
                let thumb = best_thumbnail(
                    card_shelf.pointer("/thumbnail/musicThumbnailRenderer/thumbnail"),
                );
                if let Some(vid) = card_shelf
                    .pointer("/onTap/watchEndpoint/videoId")
                    .and_then(Value::as_str)
                {
                    let mv_type = card_shelf
                        .pointer("/onTap/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let sub_low = subtitle.to_ascii_lowercase();
                    let is_video = mv_type == "MUSIC_VIDEO_TYPE_OMV"
                        || mv_type == "MUSIC_VIDEO_TYPE_UGC"
                        || sub_low.contains("video")
                        || sub_low.contains("views")
                        || sub_low.contains("penayangan")
                        || sub_low.contains("ditonton");
                    tracks.push(TrackItem {
                        video_id: vid.to_string(),
                        title,
                        artist: sanitize_artist_from_parts(subtitle.split('•')),
                        artist_id: None,
                        album: String::new(),
                        album_id: None,
                        thumbnail: thumb,
                        duration_secs: 0,
                        duration_text: String::new(),
                        is_video,
                        is_autoplay: false,
                    });
                } else if let Some(bid) = card_shelf
                    .pointer("/onTap/browseEndpoint/browseId")
                    .and_then(Value::as_str)
                {
                    let card_type = if bid.starts_with("UC") {
                        "artist"
                    } else if bid.starts_with("MPREb_") {
                        "album"
                    } else {
                        "playlist"
                    };
                    cards.push(BrowseCard {
                        id: bid.to_string(),
                        card_type: card_type.to_string(),
                        title,
                        subtitle,
                        thumbnail: thumb,
                        video_id: None,
                    });
                }
                if let Some(contents) = card_shelf.get("contents").and_then(Value::as_array) {
                    for c in contents {
                        collect_search_items(c, tracks, cards);
                    }
                }
                return;
            }
            for child in map.values() {
                collect_search_items(child, tracks, cards);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_search_items(child, tracks, cards);
            }
        }
        _ => {}
    }
}

fn collect_suggestions(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            if let Some(r) = map.get("searchSuggestionRenderer") {
                let text = runs_text(r.get("suggestion"));
                if !text.trim().is_empty() {
                    out.push(text.trim().to_string());
                }
                return;
            }
            for child in map.values() {
                collect_suggestions(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_suggestions(child, out);
            }
        }
        _ => {}
    }
}

fn extract_collection_header(val: &Value) -> (String, String, String, String) {
    let mut found = None;
    find_header(val, &mut found);
    found.unwrap_or_default()
}

fn find_header(val: &Value, out: &mut Option<(String, String, String, String)>) {
    if out.is_some() {
        return;
    }
    match val {
        Value::Object(map) => {
            for key in [
                "musicResponsiveHeaderRenderer",
                "musicDetailHeaderRenderer",
                "musicImmersiveHeaderRenderer",
                "musicVisualHeaderRenderer",
            ] {
                if let Some(h) = map.get(key) {
                    let title = runs_text(h.get("title"));
                    let subtitle = runs_text(h.get("subtitle"));
                    let desc = runs_text(
                        h.pointer("/description/musicDescriptionShelfRenderer/description")
                            .or_else(|| h.get("description")),
                    );
                    let thumb = best_thumbnail(
                        h.pointer("/thumbnail/musicThumbnailRenderer/thumbnail")
                            .or_else(|| h.pointer("/foregroundThumbnail/musicThumbnailRenderer/thumbnail")),
                    );
                    *out = Some((title, subtitle, desc, thumb));
                    return;
                }
            }
            for child in map.values() {
                find_header(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                find_header(child, out);
            }
        }
        _ => {}
    }
}

fn collect_collection_tracks(val: &Value, fallback_thumb: &str, out: &mut Vec<TrackItem>) {
    match val {
        Value::Object(map) => {
            if map.contains_key("musicCarouselShelfRenderer") {
                return;
            }
            if let Some(r) = map.get("musicResponsiveListItemRenderer") {
                if let Some(HomeItem::Track(t)) = parse_responsive_item(r, fallback_thumb) {
                    out.push(t);
                }
                return;
            }
            for child in map.values() {
                collect_collection_tracks(child, fallback_thumb, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_collection_tracks(child, fallback_thumb, out);
            }
        }
        _ => {}
    }
}

fn parse_panel_video_renderer(r: &Value) -> Option<TrackItem> {
    let video_id = r
        .get("videoId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let title = runs_text(r.get("title"));
    if video_id.is_empty() || title.is_empty() {
        return None;
    }
    let byline_val = r.get("longBylineText").or_else(|| r.get("shortBylineText"));
    let artist_id = extract_artist_id_from_runs(byline_val);
    let byline = runs_text(byline_val);
    let parts: Vec<&str> = byline.split('•').map(str::trim).collect();
    let artist = sanitize_artist_from_parts(parts.iter().copied());
    let album = parts
        .iter()
        .copied()
        .skip_while(|&p| p != artist.as_str())
        .skip(1)
        .find(|p| !p.is_empty() && !looks_like_duration(p) && !is_placeholder_artist(p))
        .unwrap_or("")
        .to_string();
    let duration_text = runs_text(r.get("lengthText"));
    let duration_secs = parse_duration_secs(&duration_text);
    let thumbnail = best_thumbnail(r.get("thumbnail"));
    let mv_type = r
        .pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
        .and_then(Value::as_str)
        .unwrap_or("");
    let byline_low = byline.to_ascii_lowercase();
    let is_video = mv_type == "MUSIC_VIDEO_TYPE_OMV"
        || mv_type == "MUSIC_VIDEO_TYPE_UGC"
        || byline_low.contains("views")
        || byline_low.contains("penayangan")
        || byline_low.contains("ditonton");
    Some(TrackItem {
        video_id,
        title,
        artist,
        artist_id,
        album,
        album_id: None,
        thumbnail,
        duration_secs,
        duration_text,
        is_video,
        is_autoplay: false,
    })
}

fn find_non_atv_counterpart_id(wrapper: &Value, primary_vid: &str) -> Option<String> {
    let arr = wrapper.get("counterpart")?.as_array()?;
    for c in arr {
        let Some(r) = c
            .get("counterpartRenderer")
            .and_then(|cr| cr.get("playlistPanelVideoRenderer"))
        else {
            continue;
        };
        let vid = r.get("videoId").and_then(Value::as_str).unwrap_or("").trim();
        if vid.is_empty() || vid == primary_vid {
            continue;
        }
        let mv_type = r
            .pointer("/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if mv_type != "MUSIC_VIDEO_TYPE_ATV" {
            return Some(vid.to_string());
        }
    }
    None
}

fn extract_official_counterpart(val: &Value, target_video_id: &str) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(wrapper) = map.get("playlistPanelVideoWrapperRenderer") {
                if let Some(primary) = wrapper
                    .get("primaryRenderer")
                    .and_then(|p| p.get("playlistPanelVideoRenderer"))
                {
                    let pvid = primary
                        .get("videoId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if pvid == target_video_id {
                        if let Some(cp) = find_non_atv_counterpart_id(wrapper, pvid) {
                            return Some(cp);
                        }
                    }
                }
                return None;
            }
            for child in map.values() {
                if let Some(cp) = extract_official_counterpart(child, target_video_id) {
                    return Some(cp);
                }
            }
            None
        }
        Value::Array(arr) => {
            for child in arr {
                if let Some(cp) = extract_official_counterpart(child, target_video_id) {
                    return Some(cp);
                }
            }
            None
        }
        _ => None,
    }
}

fn collect_panel_tracks(val: &Value, out: &mut Vec<TrackItem>) {
    match val {
        Value::Object(map) => {
            if let Some(wrapper) = map.get("playlistPanelVideoWrapperRenderer") {
                if let Some(primary) = wrapper
                    .get("primaryRenderer")
                    .and_then(|p| p.get("playlistPanelVideoRenderer"))
                {
                    if let Some(mut track) = parse_panel_video_renderer(primary) {
                        if find_non_atv_counterpart_id(wrapper, &track.video_id).is_some() {
                            track.is_video = true;
                        }
                        out.push(track);
                    }
                }
                return;
            }
            if let Some(r) = map.get("playlistPanelVideoRenderer") {
                if let Some(track) = parse_panel_video_renderer(r) {
                    out.push(track);
                }
                return;
            }
            for child in map.values() {
                collect_panel_tracks(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_panel_tracks(child, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_counterpart_finds_omv_from_wrapper_json() {
        let sample = json!({
            "contents": {
                "playlistPanelRenderer": {
                    "contents": [
                        {
                            "playlistPanelVideoWrapperRenderer": {
                                "primaryRenderer": {
                                    "playlistPanelVideoRenderer": {
                                        "videoId": "atv_song_123",
                                        "title": {"runs": [{"text": "Sample Song"}]},
                                        "longBylineText": {"runs": [{"text": "Artist • Album"}]},
                                        "lengthText": {"runs": [{"text": "3:45"}]},
                                        "navigationEndpoint": {
                                            "watchEndpoint": {
                                                "watchEndpointMusicSupportedConfigs": {
                                                    "watchEndpointMusicConfig": {
                                                        "musicVideoType": "MUSIC_VIDEO_TYPE_ATV"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                },
                                "counterpart": [
                                    {
                                        "counterpartRenderer": {
                                            "playlistPanelVideoRenderer": {
                                                "videoId": "omv_video_999",
                                                "title": {"runs": [{"text": "Sample Song MV"}]},
                                                "navigationEndpoint": {
                                                    "watchEndpoint": {
                                                        "watchEndpointMusicSupportedConfigs": {
                                                            "watchEndpointMusicConfig": {
                                                                "musicVideoType": "MUSIC_VIDEO_TYPE_OMV"
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                ]
                            }
                        }
                    ]
                }
            }
        });

        let cp = extract_official_counterpart(&sample, "atv_song_123");
        assert_eq!(cp.as_deref(), Some("omv_video_999"));

        let mut panel_tracks = Vec::new();
        collect_panel_tracks(&sample, &mut panel_tracks);
        assert_eq!(panel_tracks.len(), 1);
        assert_eq!(panel_tracks[0].video_id, "atv_song_123");
        assert!(panel_tracks[0].is_video);
    }

    #[test]
    fn placeholder_artist_handles_case_spaces_english_and_indonesian_views() {
        for bad in [
            "",
            "   ",
            "-",
            "  Song  ",
            "VIDEO",
            "Album",
            "Ep",
            "Single",
            "Unknown Artist",
            "YouTube Music",
            "Audio",
            "Playlist",
            "Podcast",
            "Live",
            "41M views",
            "1.2K plays",
            "900 watching",
            "1,2 rb penayangan",
            "450 rb x ditonton",
            "12 jt kali diputar",
            "2,4 jt pendengar",
        ] {
            assert!(is_placeholder_artist(bad), "expected placeholder for {:?}", bad);
        }

        for real in [
            "Dendi Nata",
            "Rony Parulian",
            "21 Savage",
            "5 Seconds of Summer",
            "100 gecs",
            "Coldplay",
        ] {
            assert!(!is_placeholder_artist(real), "false positive on real artist {:?}", real);
        }
    }

    #[test]
    fn parsers_skip_song_video_labels_and_fallback_to_dash() {
        let two_row_song = json!({
            "title": {"runs": [{"text": "Tak Ada Ujungnya"}]},
            "subtitle": {"runs": [{"text": "Song • Rony Parulian"}]},
            "thumbnailRenderer": {
                "musicThumbnailRenderer": {
                    "thumbnail": {"thumbnails": [{"url": "https://img.test/a.jpg", "width": 120, "height": 120}]}
                }
            },
            "navigationEndpoint": {"watchEndpoint": {"videoId": "vid1"}}
        });
        let Some(HomeItem::Track(t1)) = parse_two_row_item(&two_row_song) else {
            panic!("expected TrackItem");
        };
        assert_eq!(t1.artist, "Rony Parulian");

        let two_row_views = json!({
            "title": {"runs": [{"text": "Sambutlah"}]},
            "subtitle": {"runs": [{"text": "Video • 41M views"}]},
            "thumbnailRenderer": {
                "musicThumbnailRenderer": {
                    "thumbnail": {"thumbnails": [{"url": "https://img.test/b.jpg", "width": 120, "height": 120}]}
                }
            },
            "navigationEndpoint": {"watchEndpoint": {"videoId": "vid2"}}
        });
        let Some(HomeItem::Track(t2)) = parse_two_row_item(&two_row_views) else {
            panic!("expected TrackItem");
        };
        assert_eq!(t2.artist, "-");
        assert!(t2.is_video);

        let panel_id_views = json!({
            "videoId": "vid3",
            "title": {"runs": [{"text": "Lagu"}]},
            "longBylineText": {"runs": [{"text": "Video • 1,2 rb penayangan"}]},
            "lengthText": {"runs": [{"text": "3:20"}]}
        });
        let t3 = parse_panel_video_renderer(&panel_id_views).expect("panel track");
        assert_eq!(t3.artist, "-");
        assert_eq!(t3.album, "");
        assert!(t3.is_video);

        let panel_empty = json!({
            "videoId": "vid4",
            "title": {"runs": [{"text": "Tanpa Sub"}]},
            "longBylineText": {"runs": []}
        });
        let t4 = parse_panel_video_renderer(&panel_empty).expect("panel track");
        assert_eq!(t4.artist, "-");
    }

    #[test]
    fn diverse_mix_enforces_70_30_artist_cap_and_cooldown_fallback() {
        let mk = |id: &str, artist: &str| TrackItem {
            video_id: id.into(),
            title: id.into(),
            artist: artist.into(),
            artist_id: None,
            album: String::new(),
            album_id: None,
            thumbnail: "https://t/a.jpg".into(),
            duration_secs: 200,
            duration_text: "3:20".into(),
            is_video: false,
            is_autoplay: false,
        };

        let mut familiar = Vec::new();
        for i in 0..5 {
            familiar.push(mk(&format!("spam_{}", i), "Spam Artist"));
        }
        for i in 0..16 {
            familiar.push(mk(&format!("fam_{}", i), &format!("FamArtist{}", i % 10)));
        }
        let mut discovery = Vec::new();
        for i in 0..10 {
            discovery.push(mk(&format!("disc_{}", i), &format!("DiscArtist{}", i)));
        }

        let exclude: HashSet<String> = ["fam_0"].into_iter().map(str::to_string).collect();
        let cooldown: HashSet<String> = ["disc_0"].into_iter().map(str::to_string).collect();

        let mix = build_diverse_mix(familiar, discovery, &exclude, &cooldown, 20, 2, 42);
        assert_eq!(mix.len(), 20);
        assert!(!mix.iter().any(|t| t.video_id == "fam_0"));
        assert!(!mix.iter().any(|t| t.video_id == "disc_0"));

        let spam_count = mix.iter().filter(|t| t.artist == "Spam Artist").count();
        assert!(spam_count <= 2, "artist diversity cap violated: {}", spam_count);
        let disc_count = mix.iter().filter(|t| t.video_id.starts_with("disc_")).count();
        assert_eq!(disc_count, 6);

        // Cooldown fallback relaxes cooldown when pool is small
        let small_fam = vec![mk("c1", "A"), mk("c2", "B")];
        let small_disc = vec![mk("c3", "C")];
        let full_cd: HashSet<String> = ["c1", "c2", "c3"].into_iter().map(str::to_string).collect();
        let relaxed = build_diverse_mix(small_fam, small_disc, &HashSet::new(), &full_cd, 3, 2, 7);
        assert_eq!(relaxed.len(), 3);
    }

    #[tokio::test]
    async fn live_innertube_home_and_search_return_items() {
        let http = reqwest::Client::builder()
            .gzip(true)
            .deflate(true)
            .connect_timeout(Duration::from_secs(12))
            .build()
            .unwrap();
        let yt = InnerTubeClient::new(http);

        let home = yt.get_home(None).await.expect("get_home");
        assert!(!home.is_empty(), "home sections should not be empty");

        let search = yt.search("lofi hip hop", "songs", None).await.expect("search");
        assert!(!search.tracks.is_empty(), "search tracks should not be empty");
    }
}
