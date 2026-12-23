use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsResult {
    pub synced: bool,
    pub lines: Vec<LyricLine>,
    pub plain: Option<String>,
    pub source: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibTrack {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    duration: f64,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

pub async fn fetch_lyrics(
    client: &reqwest::Client,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_secs: Option<i64>,
) -> Result<LyricsResult, String> {
    let clean_title = clean_track_title(title);
    let clean_artist = artist
        .split([',', '&', '•'])
        .next()
        .unwrap_or(artist)
        .trim();

    let mut req = client
        .get("https://lrclib.net/api/search")
        .timeout(Duration::from_secs(12))
        .query(&[
            ("track_name", clean_title.as_str()),
            ("artist_name", clean_artist),
        ]);
    if let Some(a) = album.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.query(&[("album_name", a)]);
    }

    let resp = req
        .send()
        .await
        .map_err(|e| format!("LrcLib request failed: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("LrcLib HTTP {}", resp.status()));
    }
    let tracks: Vec<LrcLibTrack> = resp
        .json()
        .await
        .map_err(|e| format!("LrcLib parse failed: {}", e))?;

    let usable: Vec<LrcLibTrack> = tracks
        .into_iter()
        .filter(|t| {
            t.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty())
                || t.plain_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty())
        })
        .collect();

    if usable.is_empty() {
        return Ok(LyricsResult {
            synced: false,
            lines: Vec::new(),
            plain: None,
            source: "LrcLib".into(),
        });
    }

    let best = pick_best_track(&usable, &clean_title, clean_artist, duration_secs)
        .unwrap_or(&usable[0]);

    if let Some(raw_synced) = best.synced_lyrics.as_deref().filter(|s| !s.trim().is_empty()) {
        let lines = parse_lrc(raw_synced);
        if !lines.is_empty() {
            return Ok(LyricsResult {
                synced: true,
                lines,
                plain: best.plain_lyrics.clone(),
                source: "LrcLib".into(),
            });
        }
    }

    Ok(LyricsResult {
        synced: false,
        lines: Vec::new(),
        plain: best.plain_lyrics.clone(),
        source: "LrcLib".into(),
    })
}

fn clean_track_title(raw: &str) -> String {
    let mut out = raw.trim().to_string();
    for marker in ["(Official", "[Official", "(Lyrics", "[Lyrics", "(Audio", "[Audio"] {
        if let Some(idx) = out.find(marker) {
            out.truncate(idx);
        }
    }
    out.trim().to_string()
}

fn pick_best_track<'a>(
    tracks: &'a [LrcLibTrack],
    title: &str,
    artist: &str,
    duration_secs: Option<i64>,
) -> Option<&'a LrcLibTrack> {
    let target_dur = duration_secs.filter(|&d| d > 0);
    tracks
        .iter()
        .filter(|t| match target_dur {
            Some(d) => (t.duration.round() as i64 - d).abs() <= 4 || t.duration <= 0.0,
            None => true,
        })
        .max_by(|a, b| score_track(a, title, artist, target_dur).total_cmp(&score_track(b, title, artist, target_dur)))
        .or_else(|| {
            tracks.iter().max_by(|a, b| {
                score_track(a, title, artist, target_dur).total_cmp(&score_track(b, title, artist, target_dur))
            })
        })
}

fn score_track(track: &LrcLibTrack, title: &str, artist: &str, target_dur: Option<i64>) -> f64 {
    let mut score = 0.0;
    if track.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        score += 1.5;
    }
    if let Some(d) = target_dur {
        let diff = (track.duration.round() as i64 - d).abs();
        if diff <= 2 {
            score += 1.2 - (diff as f64) * 0.2;
        }
    }
    score += string_similarity(title, &track.track_name);
    score += string_similarity(artist, &track.artist_name);
    score
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            if let Some(end) = rest.find(']') {
                let tag = &rest[1..end];
                if let Some(ms) = parse_lrc_timestamp(tag) {
                    timestamps.push(ms);
                    rest = rest[end + 1..].trim_start();
                    continue;
                }
            }
            break;
        }
        let text = rest.trim().to_string();
        for time_ms in timestamps {
            out.push(LyricLine {
                time_ms,
                text: text.clone(),
            });
        }
    }
    out.sort_by_key(|l| l.time_ms);
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (min_str, sec_part) = tag.split_once(':')?;
    let mins: u64 = min_str.trim().parse().ok()?;
    let (sec_str, frac_str) = match sec_part.split_once('.').or_else(|| sec_part.split_once(':')) {
        Some((s, f)) => (s, f),
        None => (sec_part, "0"),
    };
    let secs: u64 = sec_str.trim().parse().ok()?;
    let f = frac_str.trim();
    let millis: u64 = match f.len() {
        0 => 0,
        1 => f.parse::<u64>().ok()? * 100,
        2 => f.parse::<u64>().ok()? * 10,
        _ => f[..3].parse::<u64>().ok()?,
    };
    Some((mins * 60 + secs) * 1000 + millis)
}

fn string_similarity(a: &str, b: &str) -> f64 {
    let s1: Vec<char> = a.trim().to_lowercase().chars().collect();
    let s2: Vec<char> = b.trim().to_lowercase().chars().collect();
    if s1.is_empty() && s2.is_empty() {
        return 1.0;
    }
    if s1.is_empty() || s2.is_empty() {
        return 0.0;
    }
    let s1_str: String = s1.iter().collect();
    let s2_str: String = s2.iter().collect();
    if s1_str == s2_str {
        return 1.0;
    }
    if s1_str.contains(&s2_str) || s2_str.contains(&s1_str) {
        return 0.8;
    }
    let dist = levenshtein(&s1, &s2);
    let max_len = s1.len().max(s2.len()) as f64;
    1.0 - (dist as f64 / max_len)
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lrc_handles_multi_timestamps_and_sorting() {
        let sample = "[00:15.50][01:05.200]Chorus line\n[00:05.00]First line\n[ar:Artist]";
        let lines = parse_lrc(sample);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].time_ms, 5000);
        assert_eq!(lines[0].text, "First line");
        assert_eq!(lines[1].time_ms, 15500);
        assert_eq!(lines[2].time_ms, 65200);
    }

    #[tokio::test]
    async fn live_lrclib_search_returns_lyrics() {
        let client = reqwest::Client::new();
        let res = fetch_lyrics(&client, "Never Gonna Give You Up", "Rick Astley", None, Some(213))
            .await
            .expect("lrclib fetch");
        assert!(res.synced || res.plain.is_some());
    }
}
