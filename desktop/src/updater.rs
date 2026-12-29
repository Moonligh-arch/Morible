use futures_util::StreamExt;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_OWNER: &str = "Moonligh-arch";
pub const REPO_NAME: &str = "Morible";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Moonligh-arch/Morible/releases";

#[derive(Clone, Debug)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub published_at: String,
    pub download_url: Option<String>,
    pub asset_name: Option<String>,
    pub asset_size: u64,
}

#[derive(Clone, Debug)]
pub enum UpdateCheckResult {
    UpToDate {
        current: String,
        latest: Option<String>,
    },
    UpdateAvailable(ReleaseInfo),
    NoDesktopReleaseYet,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    html_url: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Parses a tag or version string such as `desktop-v0.2.1`, `v0.2.0`, or `0.3`
/// into `(major, minor, patch)`.
pub fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let mut s = raw.trim();
    for prefix in ["desktop-v", "desktop-", "v", "V"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    let core = s.split(['-', '+']).next()?.trim();
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let major = parts[0].parse::<u64>().ok()?;
    let minor = parts[1].parse::<u64>().ok()?;
    let patch = if parts.len() == 3 {
        parts[2].parse::<u64>().ok()?
    } else {
        0
    };
    Some((major, minor, patch))
}

pub fn display_version(raw: &str) -> String {
    match parse_version(raw) {
        Some((maj, min, 0)) => format!("{}.{}", maj, min),
        Some((maj, min, pat)) => format!("{}.{}.{}", maj, min, pat),
        None => raw.trim().to_string(),
    }
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

fn select_windows_exe_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    let exe_assets: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        .collect();
    if exe_assets.is_empty() {
        return None;
    }
    if let Some(best) = exe_assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower.contains("desktop") && lower.contains("windows")
    }) {
        return Some(*best);
    }
    if let Some(desk) = exe_assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().contains("desktop"))
    {
        return Some(*desk);
    }
    exe_assets.into_iter().next()
}

fn select_linux_binary_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    assets.iter().find(|a| {
        let lower = a.name.to_ascii_lowercase();
        lower.contains("desktop")
            && lower.contains("linux")
            && !lower.ends_with(".tar.gz")
            && !lower.ends_with(".tgz")
            && !lower.ends_with(".zip")
            && !lower.ends_with(".sha256")
            && !lower.ends_with(".txt")
            && !lower.ends_with(".sig")
            && !lower.ends_with(".exe")
            && !lower.ends_with(".apk")
    })
}

fn select_platform_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    #[cfg(target_os = "windows")]
    {
        select_windows_exe_asset(assets)
    }
    #[cfg(target_os = "linux")]
    {
        select_linux_binary_asset(assets)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = assets;
        None
    }
}

pub fn is_valid_executable_header(magic: &[u8], is_windows: bool) -> bool {
    if is_windows {
        magic.len() >= 2 && &magic[..2] == b"MZ"
    } else {
        magic.len() >= 4 && &magic[..4] == b"\x7fELF"
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AtomEntry {
    tag: String,
    version: String,
    ver_tuple: (u64, u64, u64),
    title: String,
    html_url: String,
    updated: String,
}

fn extract_xml_tag(block: &str, tag: &str) -> String {
    let open = format!("<{}", tag);
    let close = format!("</{}>", tag);
    let Some(start) = block.find(&open) else {
        return String::new();
    };
    let rest = &block[start + open.len()..];
    let Some(gt) = rest.find('>') else {
        return String::new();
    };
    let after = &rest[gt + 1..];
    let Some(end) = after.find(&close) else {
        return String::new();
    };
    after[..end].trim().to_string()
}

fn extract_release_href(block: &str) -> Option<String> {
    let mut search = block;
    while let Some(idx) = search.find("href=\"") {
        let rest = &search[idx + 6..];
        if let Some(end) = rest.find('"') {
            let href = &rest[..end];
            if href.contains("/releases/tag/") {
                return Some(href.to_string());
            }
            search = &rest[end + 1..];
        } else {
            break;
        }
    }
    None
}

fn parse_releases_atom(xml: &str) -> Vec<AtomEntry> {
    let mut out = Vec::new();
    for chunk in xml.split("<entry>").skip(1) {
        let block = chunk.split("</entry>").next().unwrap_or(chunk);
        let Some(href) = extract_release_href(block) else {
            continue;
        };
        let raw_tag = href
            .rsplit("/releases/tag/")
            .next()
            .unwrap_or("")
            .split(['?', '#'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if !raw_tag.to_ascii_lowercase().starts_with("desktop") {
            continue;
        }
        let Some(ver_tuple) = parse_version(&raw_tag) else {
            continue;
        };
        let version = display_version(&raw_tag);
        let title = extract_xml_tag(block, "title");
        let updated = extract_xml_tag(block, "updated");
        let html_url = if href.starts_with("https://") || href.starts_with("http://") {
            href
        } else {
            format!("https://github.com{}", href)
        };
        out.push(AtomEntry {
            tag: raw_tag.clone(),
            version,
            ver_tuple,
            title: if title.is_empty() { raw_tag } else { title },
            html_url,
            updated,
        });
    }
    out
}

async fn check_via_atom_feed(http: &reqwest::Client) -> Result<UpdateCheckResult, String> {
    let feed_url = format!(
        "https://github.com/{}/{}/releases.atom",
        REPO_OWNER, REPO_NAME
    );
    let resp = http
        .get(&feed_url)
        .header("User-Agent", format!("Morible-Desktop/{}", CURRENT_VERSION))
        .header("Accept", "application/atom+xml, application/xml, text/xml")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| format!("Network error while checking releases feed: {}", e))?;

    let status = resp.status();
    if status.as_u16() == 404 {
        return Err(
            "Releases page unavailable (if the repository is Private, make it Public for in-app updates)."
                .into(),
        );
    }
    if !status.is_success() {
        return Err(format!("GitHub releases feed error: HTTP {}", status));
    }

    let xml = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading releases feed: {}", e))?;

    let entries = parse_releases_atom(&xml);
    let Some(best) = entries.into_iter().max_by_key(|e| e.ver_tuple) else {
        return Ok(UpdateCheckResult::NoDesktopReleaseYet);
    };

    if is_newer(&best.version, CURRENT_VERSION) {
        let mut candidates = if cfg!(target_os = "windows") {
            let mut c = vec![format!("Morible-Desktop-v{}-windows-x64.exe", best.version)];
            if best.ver_tuple.2 == 0 {
                c.push(format!(
                    "Morible-Desktop-v{}.{}.0-windows-x64.exe",
                    best.ver_tuple.0, best.ver_tuple.1
                ));
            }
            c
        } else if cfg!(target_os = "linux") {
            let mut c = vec![format!("Morible-Desktop-v{}-linux-x64", best.version)];
            if best.ver_tuple.2 == 0 {
                c.push(format!(
                    "Morible-Desktop-v{}.{}.0-linux-x64",
                    best.ver_tuple.0, best.ver_tuple.1
                ));
            }
            c
        } else {
            Vec::new()
        };
        let _ = &mut candidates;

        let mut found: (Option<String>, Option<String>, u64) = (None, None, 0);
        for candidate_name in candidates {
            let candidate_url = format!(
                "https://github.com/{}/{}/releases/download/{}/{}",
                REPO_OWNER, REPO_NAME, best.tag, candidate_name
            );
            if let Ok(head) = http
                .head(&candidate_url)
                .header("User-Agent", format!("Morible-Desktop/{}", CURRENT_VERSION))
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                if head.status().is_success() {
                    let sz = head.content_length().unwrap_or(0);
                    found = (Some(candidate_url), Some(candidate_name), sz);
                    break;
                }
            }
        }
        let (download_url, asset_name, asset_size) = found;

        Ok(UpdateCheckResult::UpdateAvailable(ReleaseInfo {
            tag: best.tag,
            version: best.version,
            name: best.title,
            body: String::new(),
            html_url: best.html_url,
            published_at: best.updated,
            download_url,
            asset_name,
            asset_size,
        }))
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current: display_version(CURRENT_VERSION),
            latest: Some(best.version),
        })
    }
}

pub async fn check_for_updates(http: &reqwest::Client) -> Result<UpdateCheckResult, String> {
    let api_url = format!(
        "https://api.github.com/repos/{}/{}/releases?per_page=20",
        REPO_OWNER, REPO_NAME
    );
    let resp = http
        .get(&api_url)
        .header("User-Agent", format!("Morible-Desktop/{}", CURRENT_VERSION))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(12))
        .send()
        .await;

    let resp = match resp {
        Ok(r) => r,
        Err(_) => return check_via_atom_feed(http).await,
    };

    let status = resp.status();
    if status.as_u16() == 404 || status.as_u16() == 403 || status.as_u16() == 429 {
        return check_via_atom_feed(http).await;
    }
    if !status.is_success() {
        return Err(format!("GitHub API error: HTTP {}", status));
    }

    let releases: Vec<GhRelease> = resp
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub release payload: {}", e))?;

    let mut best: Option<((u64, u64, u64), String, GhRelease)> = None;
    for r in releases {
        if r.draft {
            continue;
        }
        let is_desktop = r.tag_name.to_ascii_lowercase().starts_with("desktop")
            || select_windows_exe_asset(&r.assets).is_some()
            || select_linux_binary_asset(&r.assets).is_some();
        if !is_desktop {
            continue;
        }
        let parsed = parse_version(&r.tag_name).or_else(|| parse_version(&r.name));
        let Some(ver_tuple) = parsed else {
            continue;
        };
        let ver_str = display_version(&format!(
            "{}.{}.{}",
            ver_tuple.0, ver_tuple.1, ver_tuple.2
        ));
        let replace = match &best {
            None => true,
            Some((best_ver, _, _)) => ver_tuple > *best_ver,
        };
        if replace {
            best = Some((ver_tuple, ver_str, r));
        }
    }

    let Some((_, best_ver, rel)) = best else {
        return Ok(UpdateCheckResult::NoDesktopReleaseYet);
    };

    if is_newer(&best_ver, CURRENT_VERSION) {
        let asset = select_platform_asset(&rel.assets);
        let info = ReleaseInfo {
            tag: rel.tag_name.clone(),
            version: best_ver,
            name: if rel.name.trim().is_empty() {
                rel.tag_name
            } else {
                rel.name
            },
            body: rel.body,
            html_url: rel.html_url,
            published_at: rel.published_at,
            download_url: asset.map(|a| a.browser_download_url.clone()),
            asset_name: asset.map(|a| a.name.clone()),
            asset_size: asset.map(|a| a.size).unwrap_or(0),
        };
        Ok(UpdateCheckResult::UpdateAvailable(info))
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current: display_version(CURRENT_VERSION),
            latest: Some(best_ver),
        })
    }
}

pub async fn download_update_exe(
    http: &reqwest::Client,
    info: &ReleaseInfo,
    progress: Arc<Mutex<(u64, u64)>>,
) -> Result<PathBuf, String> {
    let url = info
        .download_url
        .as_deref()
        .ok_or_else(|| "No compatible desktop binary asset attached to this release".to_string())?;

    let dest_name = if cfg!(target_os = "windows") {
        format!("Morible-Desktop-update-{}.exe", info.version)
    } else {
        format!("Morible-Desktop-update-{}", info.version)
    };
    let dest = std::env::temp_dir().join(dest_name);
    let _ = std::fs::remove_file(&dest);

    let resp = http
        .get(url)
        .header("User-Agent", format!("Morible-Desktop/{}", CURRENT_VERSION))
        .timeout(Duration::from_secs(300))
        .send()
        .await
        .map_err(|e| format!("Download request failed: {}", e))?;

    if !resp.status().is_success() {
        return Err(format!("Download failed: HTTP {}", resp.status()));
    }

    let total = resp.content_length().unwrap_or(info.asset_size);
    if let Ok(mut g) = progress.lock() {
        *g = (0, total);
    }

    let mut file = tokio::fs::File::create(&dest)
        .await
        .map_err(|e| format!("Failed to create temp update file: {}", e))?;

    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&dest);
                return Err(format!("Stream error while downloading update: {}", e));
            }
        };
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = std::fs::remove_file(&dest);
            return Err(format!("Failed writing update file: {}", e));
        }
        downloaded += chunk.len() as u64;
        if let Ok(mut g) = progress.lock() {
            *g = (downloaded, total.max(downloaded));
        }
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = std::fs::remove_file(&dest);
        return Err(format!("Failed flushing update file: {}", e));
    }
    drop(file);

    if downloaded < 100_000 {
        let _ = std::fs::remove_file(&dest);
        return Err("Downloaded update file is unexpectedly small (< 100 KB)".into());
    }
    if info.asset_size > 0 && downloaded != info.asset_size {
        let _ = std::fs::remove_file(&dest);
        return Err(format!(
            "Downloaded size mismatch ({} of {} bytes)",
            downloaded, info.asset_size
        ));
    }

    let mut magic = [0u8; 4];
    let mut f = std::fs::File::open(&dest).map_err(|e| e.to_string())?;
    let read_n = f.read(&mut magic).unwrap_or(0);
    if !is_valid_executable_header(&magic[..read_n], cfg!(target_os = "windows")) {
        drop(f);
        let _ = std::fs::remove_file(&dest);
        return Err("Downloaded file is not a valid executable for this platform".into());
    }
    drop(f);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&dest)
            .map_err(|e| e.to_string())?
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&dest, perms).map_err(|e| e.to_string())?;
    }

    Ok(dest)
}

pub fn is_dev_build() -> bool {
    if cfg!(debug_assertions) {
        return true;
    }
    std::env::current_exe()
        .map(|p| {
            let low = p.to_string_lossy().to_ascii_lowercase();
            low.contains("\\target\\debug\\") || low.contains("/target/debug/")
        })
        .unwrap_or(false)
}

pub fn cleanup_old_binary() {
    if let Ok(cur_exe) = std::env::current_exe() {
        let mut old_os = cur_exe.into_os_string();
        old_os.push(".old");
        let old_path = PathBuf::from(old_os);
        if old_path.exists() {
            let _ = std::fs::remove_file(old_path);
        }
    }
}

pub fn launch_self_replace_and_restart(new_exe: &Path) -> Result<(), String> {
    let cur_exe = std::env::current_exe().map_err(|e| format!("Cannot locate current exe: {}", e))?;
    let mut backup_os = cur_exe.as_os_str().to_os_string();
    backup_os.push(".old");
    let backup_exe = PathBuf::from(backup_os);
    let pid = std::process::id();

    #[cfg(target_os = "windows")]
    {
        let script_path = std::env::temp_dir().join("morible_updater.cmd");
        let script = format!(
            "@echo off\r\n\
             set \"PID={pid}\"\r\n\
             set \"OLD={old}\"\r\n\
             set \"NEW={new}\"\r\n\
             set \"BAK={bak}\"\r\n\
             set /a RETRIES=0\r\n\
             :waitloop\r\n\
             tasklist /FI \"PID eq %PID%\" 2>NUL | find \"%PID%\" >NUL\r\n\
             if not errorlevel 1 (\r\n\
                 set /a RETRIES+=1\r\n\
                 if %RETRIES% GTR 40 goto replace\r\n\
                 ping 127.0.0.1 -n 2 >NUL\r\n\
                 goto waitloop\r\n\
             )\r\n\
             :replace\r\n\
             if exist \"%BAK%\" del /F /Q \"%BAK%\" >NUL 2>&1\r\n\
             move /Y \"%OLD%\" \"%BAK%\" >NUL 2>&1\r\n\
             move /Y \"%NEW%\" \"%OLD%\" >NUL 2>&1\r\n\
             if errorlevel 1 (\r\n\
                 if exist \"%BAK%\" move /Y \"%BAK%\" \"%OLD%\" >NUL 2>&1\r\n\
                 goto cleanup\r\n\
             )\r\n\
             start \"\" \"%OLD%\"\r\n\
             :cleanup\r\n\
             del /F /Q \"%~f0\" >NUL 2>&1\r\n",
            pid = pid,
            old = cur_exe.display(),
            new = new_exe.display(),
            bak = backup_exe.display()
        );

        std::fs::write(&script_path, script)
            .map_err(|e| format!("Failed writing updater helper script: {}", e))?;

        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("cmd")
            .args(["/C", &script_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed launching updater script: {}", e))?;
    }

    #[cfg(unix)]
    {
        let script_path = std::env::temp_dir().join("morible_updater.sh");
        let esc = |p: &Path| p.to_string_lossy().replace('\'', "'\"'\"'");
        let script = format!(
            "#!/bin/sh\n\
             PID='{pid}'\n\
             OLD='{old}'\n\
             NEW='{new}'\n\
             BAK='{bak}'\n\
             i=0\n\
             while kill -0 \"$PID\" 2>/dev/null && [ \"$i\" -lt 40 ]; do\n\
                 i=$((i + 1))\n\
                 sleep 1\n\
             done\n\
             rm -f \"$BAK\"\n\
             mv -f \"$OLD\" \"$BAK\" 2>/dev/null || true\n\
             if mv -f \"$NEW\" \"$OLD\"; then\n\
                 chmod +x \"$OLD\" 2>/dev/null || true\n\
                 nohup \"$OLD\" >/dev/null 2>&1 &\n\
             else\n\
                 [ -f \"$BAK\" ] && mv -f \"$BAK\" \"$OLD\" 2>/dev/null || true\n\
             fi\n\
             rm -f -- \"$0\"\n",
            pid = pid,
            old = esc(&cur_exe),
            new = esc(new_exe),
            bak = esc(&backup_exe),
        );

        std::fs::write(&script_path, script)
            .map_err(|e| format!("Failed writing updater helper script: {}", e))?;

        std::process::Command::new("sh")
            .arg(&script_path)
            .spawn()
            .map_err(|e| format!("Failed launching updater script: {}", e))?;
    }

    Ok(())
}

pub fn open_url_in_browser(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_version_handles_desktop_and_v_tags() {
        assert_eq!(parse_version("desktop-v0.2.1"), Some((0, 2, 1)));
        assert_eq!(parse_version("desktop-1.4.0-beta.1"), Some((1, 4, 0)));
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("2.5"), Some((2, 5, 0)));
        assert_eq!(parse_version("invalid"), None);
    }

    #[test]
    fn is_newer_compares_semver_correctly() {
        assert!(is_newer("desktop-v0.2.1", "0.2.0"));
        assert!(is_newer("v0.3.0", "0.2.9"));
        assert!(is_newer("1.2", "1.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert_eq!(display_version("1.2.0"), "1.2");
        assert_eq!(display_version("desktop-v0.2.2"), "0.2.2");
    }

    #[test]
    fn select_windows_exe_prefers_desktop_exe() {
        let assets = vec![
            GhAsset {
                name: "app-gms-universal.apk".into(),
                browser_download_url: "https://example.com/app.apk".into(),
                size: 100,
            },
            GhAsset {
                name: "helper.exe".into(),
                browser_download_url: "https://example.com/helper.exe".into(),
                size: 200,
            },
            GhAsset {
                name: "Morible-Desktop-v0.3.0-windows-x64.exe".into(),
                browser_download_url: "https://example.com/desktop.exe".into(),
                size: 300,
            },
        ];
        let picked = select_windows_exe_asset(&assets).unwrap();
        assert_eq!(picked.name, "Morible-Desktop-v0.3.0-windows-x64.exe");
    }

    #[test]
    fn parse_atom_feed_extracts_latest_desktop_release() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <title>ArchiveTune v16.1.0 Personal</title>
    <updated>2026-12-18T13:33:16Z</updated>
    <link rel="alternate" type="text/html" href="https://github.com/Moonligh-arch/Morible/releases/tag/v16.1.0-personal.1"/>
  </entry>
  <entry>
    <title>Morible Desktop v0.2.0</title>
    <updated>2026-12-23T07:06:01Z</updated>
    <link rel="alternate" type="text/html" href="/Moonligh-arch/Morible/releases/tag/desktop-v0.2.0"/>
  </entry>
  <entry>
    <title>Morible Desktop v0.2.2</title>
    <updated>2026-12-23T13:00:00Z</updated>
    <link rel="alternate" type="text/html" href="https://github.com/Moonligh-arch/Morible/releases/tag/desktop-v0.2.2"/>
  </entry>
</feed>"#;
        let entries = parse_releases_atom(xml);
        assert_eq!(entries.len(), 2);
        let best = entries.into_iter().max_by_key(|e| e.ver_tuple).unwrap();
        assert_eq!(best.tag, "desktop-v0.2.2");
        assert_eq!(best.version, "0.2.2");
        assert_eq!(
            best.html_url,
            "https://github.com/Moonligh-arch/Morible/releases/tag/desktop-v0.2.2"
        );
    }

    #[test]
    fn select_linux_binary_prefers_raw_linux_x64() {
        let assets = vec![
            GhAsset {
                name: "Morible-Desktop-v1.4-linux-x64.tar.gz".into(),
                browser_download_url: "https://example.com/tar".into(),
                size: 100,
            },
            GhAsset {
                name: "Morible-Desktop-v1.4-windows-x64.exe".into(),
                browser_download_url: "https://example.com/exe".into(),
                size: 200,
            },
            GhAsset {
                name: "Morible-Desktop-v1.4-linux-x64".into(),
                browser_download_url: "https://example.com/bin".into(),
                size: 300,
            },
        ];
        let picked = select_linux_binary_asset(&assets).unwrap();
        assert_eq!(picked.name, "Morible-Desktop-v1.4-linux-x64");
    }

    #[test]
    fn validates_pe_and_elf_headers() {
        assert!(is_valid_executable_header(b"MZ\x90\x00", true));
        assert!(!is_valid_executable_header(b"\x7fELF", true));
        assert!(is_valid_executable_header(b"\x7fELF", false));
        assert!(!is_valid_executable_header(b"MZ", false));
    }
}
