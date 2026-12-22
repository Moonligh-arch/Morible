mod clients;
mod db;
mod download;
mod innertube;
mod lyrics;
mod proxy;
mod stream;

use db::{Db, DownloadRecord, PlaylistSummary, StoredTrack};
use innertube::{CollectionPage, HomeSection, InnerTubeClient, SearchResults, TrackItem};
use lyrics::LyricsResult;
use proxy::{start_proxy_server, ProxyState};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use stream::StreamResolver;
use tauri::{Manager, State};

pub struct AppState {
    pub http: reqwest::Client,
    pub innertube: InnerTubeClient,
    pub stream: Arc<StreamResolver>,
    pub db: Arc<Db>,
    pub proxy_port: u16,
}

fn cookie_from_db(db: &Db) -> Option<String> {
    db.get_setting("yt_cookie")
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[tauri::command]
fn get_proxy_port(state: State<AppState>) -> u16 {
    state.proxy_port
}

#[tauri::command]
async fn get_home(state: State<'_, AppState>) -> Result<Vec<HomeSection>, String> {
    let cookie = cookie_from_db(&state.db);
    state.innertube.get_home(cookie.as_deref()).await
}

#[tauri::command]
async fn search_music(
    state: State<'_, AppState>,
    query: String,
    filter: Option<String>,
) -> Result<SearchResults, String> {
    let cookie = cookie_from_db(&state.db);
    state
        .innertube
        .search(&query, filter.as_deref().unwrap_or("all"), cookie.as_deref())
        .await
}

#[tauri::command]
async fn search_suggestions(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<String>, String> {
    let cookie = cookie_from_db(&state.db);
    state
        .innertube
        .search_suggestions(&query, cookie.as_deref())
        .await
}

#[tauri::command]
async fn get_collection(
    state: State<'_, AppState>,
    browse_id: String,
) -> Result<CollectionPage, String> {
    let cookie = cookie_from_db(&state.db);
    state
        .innertube
        .get_collection(&browse_id, cookie.as_deref())
        .await
}

#[tauri::command]
async fn get_up_next(
    state: State<'_, AppState>,
    video_id: String,
    playlist_id: Option<String>,
) -> Result<Vec<TrackItem>, String> {
    let cookie = cookie_from_db(&state.db);
    state
        .innertube
        .get_up_next(&video_id, playlist_id.as_deref(), cookie.as_deref())
        .await
}

#[tauri::command]
async fn get_lyrics(
    state: State<'_, AppState>,
    title: String,
    artist: String,
    album: Option<String>,
    duration_secs: Option<i64>,
) -> Result<LyricsResult, String> {
    lyrics::fetch_lyrics(&state.http, &title, &artist, album.as_deref(), duration_secs).await
}

#[tauri::command]
fn is_liked(state: State<AppState>, video_id: String) -> Result<bool, String> {
    state.db.is_liked(&video_id)
}

#[tauri::command]
fn toggle_like(state: State<AppState>, track: StoredTrack) -> Result<bool, String> {
    state.db.toggle_like(&track)
}

#[tauri::command]
fn list_liked(state: State<AppState>) -> Result<Vec<StoredTrack>, String> {
    state.db.list_liked()
}

#[tauri::command]
fn record_history(state: State<AppState>, track: StoredTrack) -> Result<(), String> {
    state.db.record_history(&track)
}

#[tauri::command]
fn list_history(state: State<AppState>, limit: Option<i64>) -> Result<Vec<StoredTrack>, String> {
    state.db.list_history(limit.unwrap_or(50))
}

#[tauri::command]
fn clear_history(state: State<AppState>) -> Result<(), String> {
    state.db.clear_history()
}

#[tauri::command]
fn list_playlists(state: State<AppState>) -> Result<Vec<PlaylistSummary>, String> {
    state.db.list_playlists()
}

#[tauri::command]
fn create_playlist(state: State<AppState>, name: String) -> Result<PlaylistSummary, String> {
    state.db.create_playlist(&name)
}

#[tauri::command]
fn delete_playlist(state: State<AppState>, playlist_id: i64) -> Result<(), String> {
    state.db.delete_playlist(playlist_id)
}

#[tauri::command]
fn add_to_playlist(
    state: State<AppState>,
    playlist_id: i64,
    track: StoredTrack,
) -> Result<(), String> {
    state.db.add_to_playlist(playlist_id, &track)
}

#[tauri::command]
fn remove_from_playlist(
    state: State<AppState>,
    playlist_id: i64,
    video_id: String,
) -> Result<(), String> {
    state.db.remove_from_playlist(playlist_id, &video_id)
}

#[tauri::command]
fn get_playlist_tracks(
    state: State<AppState>,
    playlist_id: i64,
) -> Result<Vec<StoredTrack>, String> {
    state.db.get_playlist_tracks(playlist_id)
}

#[tauri::command]
async fn download_track(
    state: State<'_, AppState>,
    track: StoredTrack,
) -> Result<DownloadRecord, String> {
    let quality = state
        .db
        .get_setting("audio_quality")
        .ok()
        .flatten()
        .unwrap_or_else(|| "high".to_string());
    download::download_track_to_disk(&state.http, &state.stream, &state.db, &track, &quality).await
}

#[tauri::command]
fn list_downloads(state: State<AppState>) -> Result<Vec<DownloadRecord>, String> {
    state.db.list_downloads()
}

#[tauri::command]
fn delete_download(state: State<AppState>, video_id: String) -> Result<(), String> {
    if let Some(path) = state.db.delete_download(&video_id)? {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<HashMap<String, String>, String> {
    state.db.get_all_settings()
}

#[tauri::command]
fn save_setting(state: State<AppState>, key: String, value: String) -> Result<(), String> {
    state.db.set_setting(&key, &value)
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let http = reqwest::Client::builder()
                .gzip(true)
                .deflate(true)
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;

            let db = Arc::new(Db::open_default().map_err(std::io::Error::other)?);
            let stream = Arc::new(StreamResolver::new(http.clone()));
            let innertube = InnerTubeClient::new(http.clone());

            let proxy_port = tauri::async_runtime::block_on(start_proxy_server(ProxyState {
                http: http.clone(),
                stream: stream.clone(),
                db: db.clone(),
            }))
            .map_err(std::io::Error::other)?;

            app.manage(AppState {
                http,
                innertube,
                stream,
                db,
                proxy_port,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_proxy_port,
            get_home,
            search_music,
            search_suggestions,
            get_collection,
            get_up_next,
            get_lyrics,
            is_liked,
            toggle_like,
            list_liked,
            record_history,
            list_history,
            clear_history,
            list_playlists,
            create_playlist,
            delete_playlist,
            add_to_playlist,
            remove_from_playlist,
            get_playlist_tracks,
            download_track,
            list_downloads,
            delete_download,
            get_settings,
            save_setting,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ArchiveTune Desktop");
}
