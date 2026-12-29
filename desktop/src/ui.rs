use crate::audio::{self, AudioEngine, EQ_LABELS};
use crate::db::{
    Db, DownloadRecord, PlaylistSummary, StoredTrack, TasteProfile, VerifiedDownload,
};
use crate::download::{
    download_media_to_disk, open_folder_in_explorer, prune_stream_cache, stream_cache_dir,
    DownloadProgressMap,
};
use crate::innertube::{
    CollectionPage, HomeItem, InnerTubeClient, PersonalizedHome, SearchResults, TrackItem,
};
use crate::lyrics::{fetch_lyrics, LyricsResult};
use crate::stream::StreamResolver;
use crate::theme::{
    extract_seed_from_image, resolve_accent_seed, ThemeTokens, ACCENT_PRESETS, DEFAULT_SEED_RGB,
};
use crate::updater::{
    self, ReleaseInfo, UpdateCheckResult, CURRENT_VERSION, RELEASES_PAGE_URL,
};
use crate::video::VideoDecoder;
use crate::widgets::{
    artwork_box, fab_play_button, icon_button, m3_button, m3_chip, m3_menu_item, m3_playlist_row,
    m3_setting_divider, m3_switch, m3_volume_slider, paint_artwork, paint_icon,
    paint_playlist_cover, wavy_slider, IconKind, ProgressBarStyle, ThumbStyle, HAS_FLUENT_ICONS,
};
use eframe::egui::{
    self, vec2, Align, Align2, Color32, ColorImage, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Key, Layout, Margin, Mesh, Pos2, Rect, RichText, ScrollArea, Sense,
    Stroke, TextStyle, TextureHandle, TextureOptions, Ui, Vec2,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Home,
    Search,
    Library,
    Downloads,
    Settings,
    Collection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibrarySubTab {
    Liked,
    Playlists,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadsSubTab {
    All,
    Audio,
    Video,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadSort {
    Newest,
    Title,
    Size,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NpRightTab {
    Queue,
    Lyrics,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatMode {
    Off,
    All,
    One,
}

enum BgEvent {
    HomeLoaded(Result<PersonalizedHome, String>),
    SearchLoaded(Result<SearchResults, String>),
    SuggestionsLoaded(Vec<String>),
    CollectionLoaded(Result<CollectionPage, String>),
    MediaReady {
        video_id: String,
        audio_path: PathBuf,
        video_path: Option<PathBuf>,
        seq: u64,
        has_video: bool,
        is_video_active: bool,
        resolved_author: Option<String>,
        stream_format: Option<String>,
    },
    MediaFailed {
        seq: u64,
        err: String,
    },
    AutoplayLoaded {
        autoplay_seq: u64,
        tracks: Vec<TrackItem>,
    },
    LyricsLoaded {
        video_id: String,
        res: LyricsResult,
    },
    ImageLoaded {
        url: String,
        size: [usize; 2],
        rgba: Vec<u8>,
        seed: Option<[u8; 3]>,
    },
    ImageFailed(String),
    DownloadFinished(Result<DownloadRecord, String>),
    UpdateChecked {
        res: Result<UpdateCheckResult, String>,
        manual: bool,
    },
    UpdateDownloaded(Result<PathBuf, String>),
    AudioDeviceProbed {
        target: Option<String>,
    },
    AudioDevicesListed(Vec<String>),
}

struct TexEntry {
    handle: TextureHandle,
    seed: Option<[u8; 3]>,
}

struct TexCache {
    entries: HashMap<String, TexEntry>,
    order: VecDeque<String>,
    pending: HashSet<String>,
    failed: HashMap<String, Instant>,
    max_items: usize,
}

impl TexCache {
    fn new(max_items: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            failed: HashMap::new(),
            max_items: max_items.max(24),
        }
    }

    fn set_limit(&mut self, max_items: usize) {
        self.max_items = max_items.max(24);
        while self.order.len() > self.max_items {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    fn clear_all(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.pending.clear();
    }

    fn get(&mut self, url: &str) -> Option<&TexEntry> {
        if self.entries.contains_key(url) {
            self.order.retain(|u| u != url);
            self.order.push_back(url.to_string());
        }
        self.entries.get(url)
    }

    fn insert(&mut self, ctx: &egui::Context, url: String, size: [usize; 2], rgba: Vec<u8>, seed: Option<[u8; 3]>) {
        self.pending.remove(&url);
        self.failed.remove(&url);
        let img = ColorImage::from_rgba_unmultiplied(size, &rgba);
        let handle = ctx.load_texture(&url, img, TextureOptions::LINEAR);
        self.entries.insert(url.clone(), TexEntry { handle, seed });
        self.order.retain(|u| u != &url);
        self.order.push_back(url);
        while self.order.len() > self.max_items {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }
}

pub struct MoribleApp {
    rt: tokio::runtime::Handle,
    http: reqwest::Client,
    db: Arc<Db>,
    innertube: Arc<InnerTubeClient>,
    resolver: Arc<StreamResolver>,
    audio: Arc<AudioEngine>,
    video: VideoDecoder,
    dl_progress: DownloadProgressMap,

    tx: Sender<BgEvent>,
    rx: Receiver<BgEvent>,

    tab: NavTab,
    prev_tab: NavTab,
    lib_tab: LibrarySubTab,
    dl_tab: DownloadsSubTab,
    dl_sort: DownloadSort,
    np_open: bool,
    np_right_tab: NpRightTab,
    video_fullscreen: bool,

    settings: HashMap<String, String>,
    download_dir_input: String,
    cookie_input: String,
    eq_gains: [f32; 5],
    tokens: ThemeTokens,
    seed_rgb: [u8; 3],

    search_query: String,
    search_filter: String,
    search_history: Vec<String>,
    suggestions: Vec<String>,
    show_suggestions: bool,
    last_sug_query: String,
    selected_suggestion: Option<usize>,

    home: Option<PersonalizedHome>,
    home_loading: bool,
    home_error: Option<String>,

    search_results: Option<SearchResults>,
    search_loading: bool,

    collection: Option<CollectionPage>,
    local_playlist_id: Option<i64>,
    collection_loading: bool,

    liked_ids: HashSet<String>,
    liked_list: Vec<StoredTrack>,
    history_list: Vec<StoredTrack>,
    playlists: Vec<PlaylistSummary>,
    downloads: Vec<DownloadRecord>,
    verified_downloads: Option<Vec<VerifiedDownload>>,

    queue: Vec<TrackItem>,
    queue_idx: Option<usize>,
    queue_source_label: String,
    queue_unshuffled_order: Vec<String>,
    autoplay_seq: u64,
    autoplay_last_req: Instant,
    play_seq: u64,
    video_mode: bool,
    current_track_has_video: bool,
    pending_seek: Option<(u64, Duration, bool)>,
    seamless_switch_vid: Option<String>,
    mini_scrub_preview: Option<f32>,
    np_scrub_preview: Option<f32>,
    media_loading: bool,
    media_error: Option<String>,
    current_stream_format: String,
    active_listen_track: Option<TrackItem>,
    active_listen_recorded: bool,
    stream_load_pct: Arc<AtomicU8>,
    shuffle: bool,
    repeat: RepeatMode,
    volume: f32,
    autoplay_inflight: bool,

    lyrics: Option<LyricsResult>,
    lyrics_loading: bool,
    last_lyric_idx: Option<usize>,
    sleep_until: Option<Instant>,
    sleep_mins_label: u64,

    tex_cache: TexCache,
    video_tex: Option<TextureHandle>,
    video_last_seq: u64,
    wallpaper_tex: Option<TextureHandle>,
    wallpaper_loaded_path: String,
    custom_font_input: String,
    wallpaper_path_input: String,

    action_track: Option<TrackItem>,
    playlist_modal_track: Option<TrackItem>,
    new_playlist_name: String,

    toast: Option<(String, Instant)>,
    wave_phase: f64,
    focus_search_next: bool,
    sidebar_creating_playlist: bool,
    sidebar_new_playlist_name: String,

    update_checking: bool,
    update_downloading: bool,
    update_progress: Arc<Mutex<(u64, u64)>>,
    update_status: Option<String>,
    available_update: Option<ReleaseInfo>,
    update_banner_dismissed: bool,
    downloaded_update_path: Option<PathBuf>,

    audio_devices: Vec<String>,
    last_audio_poll: Instant,
    audio_probe_inflight: bool,
    modal_was_open: bool,
    cached_download_dir: String,
    cached_taste_counts: (i64, i64),
    volume_dirty: bool,
    was_minimized: bool,
    live_ram_mb: f64,
    is_offline: bool,
    quick_picks_scroll_x: f32,
}

impl MoribleApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: tokio::runtime::Handle,
        http: reqwest::Client,
        db: Arc<Db>,
        innertube: Arc<InnerTubeClient>,
        resolver: Arc<StreamResolver>,
        audio: Arc<AudioEngine>,
    ) -> Self {
        load_windows_fonts(&cc.egui_ctx);
        let (tx, rx) = mpsc::channel();
        let video = VideoDecoder::new();
        let dl_progress: DownloadProgressMap = Arc::new(Mutex::new(HashMap::new()));

        let settings = db.get_all_settings().unwrap_or_default();
        let pure_black = settings.get("theme_mode").is_some_and(|v| v == "pure_black");
        let low_ram = settings
            .get("low_ram_mode")
            .map(|v| v == "true")
            .unwrap_or(true);
        let download_dir_input = settings
            .get("download_dir")
            .cloned()
            .unwrap_or_else(|| db.get_download_dir().map(|p| p.to_string_lossy().to_string()).unwrap_or_default());
        let cookie_input = settings.get("yt_cookie").cloned().unwrap_or_default();
        let eq_gains: [f32; 5] = settings
            .get("eq_gains")
            .and_then(|s| serde_json::from_str::<[f32; 5]>(s).ok())
            .unwrap_or([0.0; 5]);
        audio.set_eq_gains(&eq_gains);
        let volume = settings
            .get("volume")
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.85)
            .clamp(0.0, 1.0);
        audio.set_volume(volume);
        if let Some(pref_dev) = settings
            .get("audio_output_device")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            let _ = audio.set_preferred_device(Some(pref_dev.to_string()));
        }
        let cached_download_dir = db
            .get_download_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| download_dir_input.clone());
        let cached_taste_counts = db
            .get_taste_profile()
            .map(|t| (t.total_likes, t.total_plays))
            .unwrap_or((0, 0));

        let liked_list = db.list_liked().unwrap_or_default();
        let liked_ids = liked_list.iter().map(|t| t.video_id.clone()).collect();
        let history_list = db.list_history(80).unwrap_or_default();
        let search_history = db.list_search_history(10).unwrap_or_default();
        let playlists = db.list_playlists().unwrap_or_default();
        let downloads = db.list_downloads().unwrap_or_default();

        let custom_font_input = settings.get("custom_font_path").cloned().unwrap_or_default();
        let wallpaper_path_input = settings.get("wallpaper_path").cloned().unwrap_or_default();
        let tokens = ThemeTokens::from_seed(DEFAULT_SEED_RGB, pure_black);
        apply_egui_visuals(&cc.egui_ctx, &tokens, 1.0, "comfortable");

        let mut app = Self {
            rt,
            http,
            db,
            innertube,
            resolver,
            audio,
            video,
            dl_progress,
            tx,
            rx,
            tab: NavTab::Home,
            prev_tab: NavTab::Home,
            lib_tab: LibrarySubTab::Liked,
            dl_tab: DownloadsSubTab::All,
            dl_sort: DownloadSort::Newest,
            np_open: false,
            np_right_tab: NpRightTab::Queue,
            video_fullscreen: false,
            settings,
            download_dir_input,
            cookie_input,
            eq_gains,
            tokens,
            seed_rgb: DEFAULT_SEED_RGB,
            search_query: String::new(),
            search_filter: "all".into(),
            search_history,
            suggestions: Vec::new(),
            show_suggestions: false,
            last_sug_query: String::new(),
            selected_suggestion: None,
            home: None,
            home_loading: false,
            home_error: None,
            search_results: None,
            search_loading: false,
            collection: None,
            local_playlist_id: None,
            collection_loading: false,
            liked_ids,
            liked_list,
            history_list,
            playlists,
            downloads,
            verified_downloads: None,
            queue: Vec::new(),
            queue_idx: None,
            queue_source_label: "QUEUE".into(),
            queue_unshuffled_order: Vec::new(),
            autoplay_seq: 0,
            autoplay_last_req: Instant::now() - Duration::from_secs(10),
            play_seq: 0,
            video_mode: false,
            current_track_has_video: false,
            pending_seek: None,
            seamless_switch_vid: None,
            mini_scrub_preview: None,
            np_scrub_preview: None,
            media_loading: false,
            media_error: None,
            current_stream_format: "None".into(),
            active_listen_track: None,
            active_listen_recorded: false,
            stream_load_pct: Arc::new(AtomicU8::new(0)),
            shuffle: false,
            repeat: RepeatMode::Off,
            volume,
            autoplay_inflight: false,
            lyrics: None,
            lyrics_loading: false,
            last_lyric_idx: None,
            sleep_until: None,
            sleep_mins_label: 0,
            tex_cache: TexCache::new(if low_ram { 48 } else { 240 }),
            video_tex: None,
            video_last_seq: 0,
            wallpaper_tex: None,
            wallpaper_loaded_path: String::new(),
            custom_font_input,
            wallpaper_path_input,
            action_track: None,
            playlist_modal_track: None,
            new_playlist_name: String::new(),
            toast: None,
            wave_phase: 0.0,
            focus_search_next: false,
            sidebar_creating_playlist: false,
            sidebar_new_playlist_name: String::new(),
            update_checking: false,
            update_downloading: false,
            update_progress: Arc::new(Mutex::new((0, 0))),
            update_status: None,
            available_update: None,
            update_banner_dismissed: false,
            downloaded_update_path: None,
            audio_devices: Vec::new(),
            last_audio_poll: Instant::now(),
            audio_probe_inflight: false,
            modal_was_open: false,
            cached_download_dir,
            cached_taste_counts,
            volume_dirty: false,
            was_minimized: false,
            live_ram_mb: crate::mem::current_working_set_mb(),
            is_offline: false,
            quick_picks_scroll_x: 0.0,
        };
        let tx_dev = app.tx.clone();
        app.rt.spawn_blocking(move || {
            let list = AudioEngine::list_output_devices();
            let _ = tx_dev.send(BgEvent::AudioDevicesListed(list));
        });
        let region = app
            .settings
            .get("music_region")
            .cloned()
            .unwrap_or_else(|| "GLOBAL".into());
        app.innertube.set_region(&region);
        app.apply_customization(&cc.egui_ctx, !low_ram);
        app.refresh_home();
        if app.bool_setting("auto_check_updates", true) {
            app.check_for_updates(false);
        }
        app
    }

    fn cookie(&self) -> Option<String> {
        self.settings
            .get("yt_cookie")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn bool_setting(&self, key: &str, default: bool) -> bool {
        self.settings
            .get(key)
            .map(|v| v == "true")
            .unwrap_or(default)
    }

    fn current_diagnostics(&self) -> String {
        let ver = updater::display_version(CURRENT_VERSION);
        let vmode = self
            .settings
            .get("default_video_mode")
            .map(String::as_str)
            .unwrap_or("auto");
        let vqual = self
            .settings
            .get("video_quality")
            .map(String::as_str)
            .unwrap_or("auto");
        let aqual = self
            .settings
            .get("audio_quality")
            .map(String::as_str)
            .unwrap_or("high");
        let low_ram = self.bool_setting("low_ram_mode", true);
        let region = self
            .settings
            .get("music_region")
            .map(String::as_str)
            .unwrap_or("GLOBAL");
        let dev = self
            .audio
            .active_device_name()
            .unwrap_or_else(|| "System Default".into());
        let verr = self.video.last_error();
        let last_err = self.media_error.as_deref().or(verr.as_deref());
        let seek_calls = self.audio.seek_count();
        let audio_fmt = format!(
            "{} | Decoded: {}",
            self.current_stream_format,
            self.audio.active_format_label()
        );
        let ram_mb = if self.live_ram_mb > 0.0 {
            self.live_ram_mb
        } else {
            crate::mem::current_working_set_mb()
        };
        build_bug_report_diagnostics(
            &ver, vmode, vqual, aqual, low_ram, ram_mb, region, &dev, &audio_fmt, seek_calls, last_err,
        )
    }

    fn save_setting(&mut self, key: &str, value: &str) {
        self.settings.insert(key.to_string(), value.to_string());
        let _ = self.db.set_setting(key, value);
    }

    fn rebuild_theme(&mut self, ctx: &egui::Context) {
        let low_ram = self.bool_setting("low_ram_mode", true);
        let bg_style = self
            .settings
            .get("bg_style")
            .map(String::as_str)
            .unwrap_or("solid");
        let pure_black = self.settings.get("theme_mode").is_some_and(|v| v == "pure_black")
            || (!low_ram && bg_style == "pure_black");
        let dyn_col = self.bool_setting("dynamic_color", true);
        let seed = if low_ram {
            if dyn_col {
                self.seed_rgb
            } else {
                DEFAULT_SEED_RGB
            }
        } else {
            let preset = self
                .settings
                .get("accent_preset")
                .map(String::as_str)
                .unwrap_or("dynamic");
            resolve_accent_seed(preset, self.seed_rgb, dyn_col)
        };
        let font_scale = if low_ram {
            1.0
        } else {
            self.settings
                .get("font_scale")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(1.0)
                .clamp(0.85, 1.30)
        };
        let density = if low_ram {
            "comfortable"
        } else {
            self.settings
                .get("ui_density")
                .map(String::as_str)
                .unwrap_or("comfortable")
        };
        self.tokens = ThemeTokens::from_seed(seed, pure_black);
        apply_egui_visuals(ctx, &self.tokens, font_scale, density);
    }

    fn apply_customization(&mut self, ctx: &egui::Context, reload_fonts: bool) {
        let low_ram = self.bool_setting("low_ram_mode", true);
        if low_ram {
            self.wallpaper_tex = None;
            self.wallpaper_loaded_path.clear();
            if reload_fonts {
                load_windows_fonts_custom(ctx, None);
            }
            self.rebuild_theme(ctx);
            return;
        }

        if reload_fonts {
            let choice = self
                .settings
                .get("font_family")
                .map(String::as_str)
                .unwrap_or("Segoe UI");
            let custom = font_path_for_choice(choice, &self.custom_font_input);
            load_windows_fonts_custom(ctx, custom.as_deref());
        }

        let bg_style = self
            .settings
            .get("bg_style")
            .map(String::as_str)
            .unwrap_or("solid");
        if bg_style == "wallpaper" {
            let path = self.wallpaper_path_input.trim().to_string();
            if path.is_empty() {
                self.wallpaper_tex = None;
                self.wallpaper_loaded_path.clear();
            } else if self.wallpaper_loaded_path != path || self.wallpaper_tex.is_none() {
                if let Ok(img) = image::open(&path) {
                    let resized = img.thumbnail(1920, 1080).to_rgba8();
                    let ci = ColorImage::from_rgba_unmultiplied(
                        [resized.width() as usize, resized.height() as usize],
                        resized.as_raw(),
                    );
                    self.wallpaper_tex =
                        Some(ctx.load_texture("studio_wallpaper", ci, TextureOptions::LINEAR));
                    self.wallpaper_loaded_path = path;
                } else {
                    self.wallpaper_tex = None;
                    self.wallpaper_loaded_path.clear();
                }
            }
        } else {
            self.wallpaper_tex = None;
            self.wallpaper_loaded_path.clear();
        }
        self.rebuild_theme(ctx);
    }

    fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
    }

    fn refresh_local_lists(&mut self) {
        self.liked_list = self.db.list_liked().unwrap_or_default();
        self.liked_ids = self.liked_list.iter().map(|t| t.video_id.clone()).collect();
        self.history_list = self.db.list_history(80).unwrap_or_default();
        self.playlists = self.db.list_playlists().unwrap_or_default();
        self.downloads = self.db.list_downloads().unwrap_or_default();
        if let Ok(t) = self.db.get_taste_profile() {
            self.cached_taste_counts = (t.total_likes, t.total_plays);
        }
    }

    fn refresh_home(&mut self) {
        self.home_loading = true;
        self.home_error = None;
        let yt = self.innertube.clone();
        let db = self.db.clone();
        let cookie = self.cookie();
        let include_ed = self.bool_setting("show_editorial_playlists", false);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = yt.get_personalized_home(&db, cookie.as_deref(), include_ed).await;
            let _ = tx.send(BgEvent::HomeLoaded(res));
        });
    }

    fn check_for_updates(&mut self, manual: bool) {
        if self.update_checking || self.update_downloading {
            return;
        }
        self.update_checking = true;
        if manual {
            self.update_status = Some("Checking GitHub Releases...".into());
        }
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = updater::check_for_updates(&http).await;
            let _ = tx.send(BgEvent::UpdateChecked { res, manual });
        });
    }

    fn start_update_download(&mut self, info: ReleaseInfo) {
        if self.update_downloading {
            return;
        }
        self.update_downloading = true;
        self.downloaded_update_path = None;
        self.update_status = Some(format!("Downloading v{}...", info.version));
        if let Ok(mut g) = self.update_progress.lock() {
            *g = (0, info.asset_size);
        }
        let http = self.http.clone();
        let prog = self.update_progress.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = updater::download_update_exe(&http, &info, prog).await;
            let _ = tx.send(BgEvent::UpdateDownloaded(res));
        });
    }

    fn run_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let _ = self.db.record_search_history(&q);
        self.search_history = self.db.list_search_history(10).unwrap_or_default();
        self.tab = NavTab::Search;
        self.show_suggestions = false;
        self.selected_suggestion = None;
        self.search_loading = true;
        let yt = self.innertube.clone();
        let filter = self.search_filter.clone();
        let cookie = self.cookie();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = yt.search(&q, &filter, cookie.as_deref()).await;
            let _ = tx.send(BgEvent::SearchLoaded(res));
        });
    }

    fn open_collection(&mut self, browse_id: String) {
        if self.tab != NavTab::Collection {
            self.prev_tab = self.tab;
        }
        self.tab = NavTab::Collection;
        self.local_playlist_id = None;
        self.collection = None;
        self.collection_loading = true;
        let yt = self.innertube.clone();
        let cookie = self.cookie();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = yt.get_collection(&browse_id, cookie.as_deref()).await;
            let _ = tx.send(BgEvent::CollectionLoaded(res));
        });
    }

    fn open_artist(&mut self, artist_name: String, artist_id: Option<String>) {
        self.np_open = false;
        self.video_fullscreen = false;
        if let Some(aid) = artist_id.filter(|s| !s.trim().is_empty()) {
            self.open_collection(aid);
            return;
        }
        let clean = crate::innertube::clean_primary_artist_name(&artist_name);
        if clean.is_empty() {
            self.notify("Artist profile unavailable for this track");
            return;
        }
        if self.tab != NavTab::Collection {
            self.prev_tab = self.tab;
        }
        self.tab = NavTab::Collection;
        self.local_playlist_id = None;
        self.collection = None;
        self.collection_loading = true;
        let yt = self.innertube.clone();
        let cookie = self.cookie();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = match yt.resolve_artist_browse_id(&clean, cookie.as_deref()).await {
                Some(bid) => yt.get_collection(&bid, cookie.as_deref()).await,
                None => Err(format!("Artist '{}' not found on YouTube Music", clean)),
            };
            let _ = tx.send(BgEvent::CollectionLoaded(res));
        });
    }

    fn select_queue_item(&mut self, idx: usize) {
        self.queue_idx = promote_queue_selection(&mut self.queue, self.queue_idx, idx);
        self.start_current_track();
    }

    fn open_local_playlist(&mut self, pl: &PlaylistSummary) {
        if self.tab != NavTab::Collection {
            self.prev_tab = self.tab;
        }
        self.tab = NavTab::Collection;
        self.local_playlist_id = Some(pl.id);
        self.collection_loading = false;
        let tracks: Vec<TrackItem> = self
            .db
            .get_playlist_tracks(pl.id)
            .unwrap_or_default()
            .into_iter()
            .map(stored_to_track)
            .collect();
        let thumb = tracks.first().map(|t| t.thumbnail.clone()).unwrap_or_default();
        self.collection = Some(CollectionPage {
            browse_id: format!("local:{}", pl.id),
            title: pl.name.clone(),
            subtitle: format!("{} tracks • Local Playlist", tracks.len()),
            description: String::new(),
            thumbnail: thumb,
            tracks,
            sections: Vec::new(),
        });
    }

    fn current_track(&self) -> Option<&TrackItem> {
        self.queue_idx.and_then(|i| self.queue.get(i))
    }

    fn play_track(&mut self, track: TrackItem, list: Option<Vec<TrackItem>>, idx: usize, force_video: Option<bool>) {
        self.play_track_from_source(track, list, idx, force_video, None);
    }

    fn play_track_from_source(
        &mut self,
        track: TrackItem,
        list: Option<Vec<TrackItem>>,
        idx: usize,
        force_video: Option<bool>,
        source_label: Option<String>,
    ) {
        self.queue_unshuffled_order.clear();
        let mut active_track = track.clone();
        if let Some(items) = list {
            if !items.is_empty() {
                self.queue = items;
                self.queue_idx = Some(idx.min(self.queue.len() - 1));
                self.queue_source_label = source_label.unwrap_or_else(|| "QUEUE".into());
                if self.shuffle && self.queue.len() > 1 {
                    let seed = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(1);
                    let (orig, new_cur) = shuffle_main_queue(&mut self.queue, self.queue_idx, seed);
                    self.queue_unshuffled_order = orig;
                    self.queue_idx = new_cur;
                    if let Some(cur_t) = self.queue_idx.and_then(|i| self.queue.get(i)) {
                        active_track = cur_t.clone();
                    }
                }
            } else {
                self.queue = vec![track.clone()];
                self.queue_idx = Some(0);
                self.queue_source_label =
                    source_label.unwrap_or_else(|| format!("RADIO MIX • {}", track.title));
            }
        } else {
            self.queue = vec![track.clone()];
            self.queue_idx = Some(0);
            self.queue_source_label =
                source_label.unwrap_or_else(|| format!("RADIO MIX • {}", track.title));
        }

        self.autoplay_seq += 1;
        self.autoplay_inflight = false;

        let default_mode = self
            .settings
            .get("default_video_mode")
            .map(String::as_str)
            .unwrap_or("auto");
        let prefer_video = default_mode != "audio_only";
        let explicit_video = force_video == Some(true);
        self.video_mode = force_video.unwrap_or_else(|| prefer_video && active_track.is_video);
        self.current_track_has_video = active_track.is_video || explicit_video;
        if explicit_video {
            self.np_open = true;
        }
        self.start_current_track_inner(false, force_video);
    }

    fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.shuffle {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(1);
            let (orig, new_cur) = shuffle_main_queue(&mut self.queue, self.queue_idx, seed);
            self.queue_unshuffled_order = orig;
            self.queue_idx = new_cur;
        } else if !self.queue_unshuffled_order.is_empty() {
            let orig = std::mem::take(&mut self.queue_unshuffled_order);
            self.queue_idx = unshuffle_main_queue(&mut self.queue, self.queue_idx, &orig);
        }
    }

    fn sync_autoplay_queue_policy(&mut self) {
        let allow_recs = self.bool_setting("autoplay_enabled", true) && self.repeat != RepeatMode::All;
        if !allow_recs {
            let cur_idx = self.queue_idx;
            let mut new_cur = None;
            let mut kept = Vec::with_capacity(self.queue.len());
            for (i, item) in self.queue.drain(..).enumerate() {
                let is_cur = cur_idx == Some(i);
                if !item.is_autoplay || is_cur {
                    if is_cur {
                        new_cur = Some(kept.len());
                    }
                    kept.push(item);
                }
            }
            self.queue = kept;
            self.queue_idx = new_cur.or_else(|| if self.queue.is_empty() { None } else { Some(0) });
            self.autoplay_seq += 1;
            self.autoplay_inflight = false;
        } else {
            self.maybe_fetch_autoplay_ex(false);
        }
    }

    fn start_current_track(&mut self) {
        let default_mode = self
            .settings
            .get("default_video_mode")
            .map(String::as_str)
            .unwrap_or("auto");
        let prefer_video = default_mode != "audio_only";
        let track_hint = self.current_track().is_some_and(|t| t.is_video);
        self.video_mode = prefer_video && track_hint;
        self.current_track_has_video = track_hint;
        self.start_current_track_inner(false, None);
    }

    fn start_current_track_inner(&mut self, seamless: bool, force_video: Option<bool>) {
        let Some(track) = self.current_track().cloned() else {
            return;
        };
        self.play_seq += 1;
        let seq = self.play_seq;
        self.media_loading = true;
        self.media_error = None;
        self.stream_load_pct.store(0, Ordering::Relaxed);

        if seamless {
            let pos = self.audio.position();
            let was_playing = self.audio.is_playing();
            self.pending_seek = Some((seq, pos, was_playing));
            self.seamless_switch_vid = Some(track.video_id.clone());
        } else {
            self.flush_listen_outcome(false);
            self.active_listen_track = Some(track.clone());
            self.active_listen_recorded = false;
            self.pending_seek = None;
            self.seamless_switch_vid = None;
            self.mini_scrub_preview = None;
            self.np_scrub_preview = None;
            self.last_lyric_idx = None;
            self.video.stop();
            self.video_tex = None;
            self.audio.stop();

            let _ = self.db.record_history(&track_to_stored(&track));
            self.history_list = self.db.list_history(80).unwrap_or_default();
            self.cached_taste_counts.1 += 1;

            // Update dynamic seed if cached
            if self.bool_setting("dynamic_color", true) {
                let large_url = size_thumb_url(&track.thumbnail, true);
                if let Some(entry) = self.tex_cache.entries.get(&large_url) {
                    if let Some(seed) = entry.seed {
                        self.seed_rgb = seed;
                    }
                }
            }

            // Load lyrics
            self.lyrics = None;
            self.lyrics_loading = true;
            let http = self.http.clone();
            let tx = self.tx.clone();
            let vid_lyr = track.video_id.clone();
            let t_title = track.title.clone();
            let t_artist = track.artist.clone();
            let t_album = if track.album.is_empty() { None } else { Some(track.album.clone()) };
            let t_dur = if track.duration_secs > 0 { Some(track.duration_secs) } else { None };
            self.rt.spawn(async move {
                let res = fetch_lyrics(&http, &t_title, &t_artist, t_album.as_deref(), t_dur)
                    .await
                    .unwrap_or(LyricsResult {
                        synced: false,
                        lines: Vec::new(),
                        plain: None,
                        source: "LrcLib".into(),
                    });
                let _ = tx.send(BgEvent::LyricsLoaded { video_id: vid_lyr, res });
            });
        }

        // Resolve & prepare local/cached media file
        let explicit_video = force_video == Some(true) || (seamless && self.video_mode);
        let default_mode = self
            .settings
            .get("default_video_mode")
            .map(String::as_str)
            .unwrap_or("auto");
        let prefer_video = force_video.unwrap_or_else(|| default_mode != "audio_only");
        let quality = self
            .settings
            .get("audio_quality")
            .cloned()
            .unwrap_or_else(|| "high".into());
        let video_q = self
            .settings
            .get("video_quality")
            .cloned()
            .unwrap_or_else(|| "auto".into());
        let low_ram = self.bool_setting("low_ram_mode", true);
        let max_vh = crate::stream::parse_video_max_height(&video_q, low_ram);
        let yt_cookie = self.cookie();
        let db = self.db.clone();
        let yt = self.innertube.clone();
        let resolver = self.resolver.clone();
        let http2 = self.http.clone();
        let tx2 = self.tx.clone();
        let vid = track.video_id.clone();
        let tr_title = track.title.clone();
        let tr_artist = track.artist.clone();
        let track_hint_video = track.is_video;
        let load_pct = self.stream_load_pct.clone();

        self.rt.spawn(async move {
            // 1. Check offline video first if video is prioritized or requested
            if prefer_video || explicit_video {
                if let Ok(Some(dl)) = db.get_download_by_type(&vid, "video") {
                    let p = PathBuf::from(&dl.file_path);
                    if p.is_file() {
                        let audio_path = ["webm", "m4a"]
                            .into_iter()
                            .map(|ext| p.with_extension(ext))
                            .find(|sp| sp.is_file())
                            .unwrap_or_else(|| p.clone());
                        let _ = tx2.send(BgEvent::MediaReady {
                            video_id: vid,
                            audio_path,
                            video_path: Some(p),
                            seq,
                            has_video: true,
                            is_video_active: true,
                            resolved_author: None,
                            stream_format: None,
                        });
                        return;
                    }
                }
            }

            // 2. If not explicitly asking for Video (MP4), use offline audio if already saved
            if !explicit_video {
                if let Ok(Some(dl)) = db.get_download(&vid) {
                    let p = PathBuf::from(&dl.file_path);
                    let sidecar = ["webm", "m4a"]
                        .into_iter()
                        .map(|ext| p.with_extension(ext))
                        .find(|sp| sp.is_file());
                    let has_vid = dl.media_type == "video" && p.is_file();
                    let audio_path = if dl.media_type == "video" && sidecar.is_some() {
                        sidecar
                    } else if p.is_file() {
                        Some(p)
                    } else {
                        None
                    };
                    if let Some(ap) = audio_path {
                        let _ = tx2.send(BgEvent::MediaReady {
                            video_id: vid,
                            audio_path: ap,
                            video_path: None,
                            seq,
                            has_video: has_vid || track_hint_video,
                            is_video_active: false,
                            resolved_author: None,
                            stream_format: None,
                        });
                        return;
                    }
                }
            }

            let cache_dir = stream_cache_dir();

            // 3. Prioritize or load native Video (MP4) when enabled & track genuinely has video
            if prefer_video || explicit_video {
                let mux_path = cache_dir.join(format!("{}_v_{}.mp4", vid, max_vh));
                if mux_path.is_file() && std::fs::metadata(&mux_path).is_ok_and(|m| m.len() > 16_000) {
                    prune_stream_cache(&[&mux_path]);
                    let _ = tx2.send(BgEvent::MediaReady {
                        video_id: vid,
                        audio_path: mux_path.clone(),
                        video_path: Some(mux_path),
                        seq,
                        has_video: true,
                        is_video_active: true,
                        resolved_author: None,
                        stream_format: None,
                    });
                    return;
                }

                let vv_path = cache_dir.join(format!("{}_vv_{}.mp4", vid, max_vh));
                let cached_va = ["webm", "m4a"]
                    .into_iter()
                    .map(|ext| cache_dir.join(format!("{}_va.{}", vid, ext)))
                    .find(|p| p.is_file() && std::fs::metadata(p).is_ok_and(|m| m.len() > 16_000));
                if let Some(va_path) = cached_va {
                    if vv_path.is_file()
                        && std::fs::metadata(&vv_path).is_ok_and(|m| m.len() > 16_000)
                    {
                        prune_stream_cache(&[&va_path, &vv_path]);
                        let _ = tx2.send(BgEvent::MediaReady {
                            video_id: vid,
                            audio_path: va_path,
                            video_path: Some(vv_path),
                            seq,
                            has_video: true,
                            is_video_active: true,
                            resolved_author: None,
                            stream_format: None,
                        });
                        return;
                    }
                }

                let resolved_pair = match resolver.resolve_native_video_pair(&vid, &quality, max_vh).await {
                    Ok(pair) => Ok((vid.clone(), pair)),
                    Err(e) => {
                        if let Some(omv_id) = yt
                            .get_official_video_counterpart(&vid, yt_cookie.as_deref())
                            .await
                        {
                            resolver
                                .resolve_native_video_pair(&omv_id, &quality, max_vh)
                                .await
                                .map(|pair| (omv_id, pair))
                        } else {
                            Err(e)
                        }
                    }
                };

                if let Ok((effective_vid, pair)) = resolved_pair {
                    let mut video_ok = false;
                    for retry in 0..2 {
                        let (audio_s, video_opt) = if retry == 0 {
                            pair.clone()
                        } else {
                            resolver.invalidate(&effective_vid);
                            match resolver
                                .resolve_native_video_pair(&effective_vid, &quality, max_vh)
                                .await
                            {
                                Ok(p) => p,
                                Err(_) => break,
                            }
                        };

                        if let Some(video_s) = video_opt {
                            let va_ext = crate::stream::audio_ext_for_mime(&audio_s.mime_type);
                            let va_path = cache_dir.join(format!("{}_va.{}", vid, va_ext));
                            let va_tmp = va_path.with_extension("part");
                            let vv_tmp = vv_path.with_extension("part");
                            let total_est = audio_s.content_length.unwrap_or(0)
                                + video_s.content_length.unwrap_or(0);
                            let dl_a = Arc::new(AtomicU64::new(0));
                            let dl_v = Arc::new(AtomicU64::new(0));
                            let dl_a2 = dl_a.clone();
                            let dl_v2 = dl_v.clone();
                            let dl_a_cb = dl_a.clone();
                            let dl_v_cb = dl_v.clone();
                            let lp_a = load_pct.clone();
                            let lp_v = load_pct.clone();

                            let f_aud = crate::download::download_ranged_to_path(
                                &http2,
                                &audio_s.url,
                                &audio_s.user_agent,
                                audio_s.content_length,
                                &va_tmp,
                                &va_path,
                                move |dl, _| {
                                    dl_a_cb.store(dl, Ordering::Relaxed);
                                    if total_est > 0 {
                                        let sum = dl + dl_v2.load(Ordering::Relaxed);
                                        let p = ((sum as f64 / total_est as f64) * 100.0).min(100.0) as u8;
                                        lp_a.store(p, Ordering::Relaxed);
                                    }
                                },
                            );
                            let f_vid = crate::download::download_ranged_to_path(
                                &http2,
                                &video_s.url,
                                &video_s.user_agent,
                                video_s.content_length,
                                &vv_tmp,
                                &vv_path,
                                move |dl, _| {
                                    dl_v_cb.store(dl, Ordering::Relaxed);
                                    if total_est > 0 {
                                        let sum = dl + dl_a2.load(Ordering::Relaxed);
                                        let p = ((sum as f64 / total_est as f64) * 100.0).min(100.0) as u8;
                                        lp_v.store(p, Ordering::Relaxed);
                                    }
                                },
                            );

                            if tokio::try_join!(f_aud, f_vid).is_ok() {
                                prune_stream_cache(&[&va_path, &vv_path]);
                                let resolved_author = audio_s.author.clone().or_else(|| video_s.author.clone());
                                let fmt_summary = audio_s.format_summary();
                                let _ = tx2.send(BgEvent::MediaReady {
                                    video_id: vid.clone(),
                                    audio_path: va_path.clone(),
                                    video_path: Some(vv_path.clone()),
                                    seq,
                                    has_video: true,
                                    is_video_active: true,
                                    resolved_author,
                                    stream_format: Some(fmt_summary),
                                });
                                video_ok = true;
                                break;
                            } else {
                                let _ = std::fs::remove_file(&va_path);
                                let _ = std::fs::remove_file(&vv_path);
                                let _ = std::fs::remove_file(&va_tmp);
                                let _ = std::fs::remove_file(&vv_tmp);
                            }
                        } else {
                            let tmp = mux_path.with_extension("part");
                            if crate::download::download_ranged_to_path(
                                &http2,
                                &audio_s.url,
                                &audio_s.user_agent,
                                audio_s.content_length,
                                &tmp,
                                &mux_path,
                                |dl, total| {
                                    if let Some(t) = total.filter(|&x| x > 0) {
                                        let p = ((dl as f64 / t as f64) * 100.0).min(100.0) as u8;
                                        load_pct.store(p, Ordering::Relaxed);
                                    }
                                },
                            )
                            .await
                            .is_ok()
                            {
                                prune_stream_cache(&[&mux_path]);
                                let fmt_summary = audio_s.format_summary();
                                let _ = tx2.send(BgEvent::MediaReady {
                                    video_id: vid.clone(),
                                    audio_path: mux_path.clone(),
                                    video_path: Some(mux_path.clone()),
                                    seq,
                                    has_video: true,
                                    is_video_active: true,
                                    resolved_author: audio_s.author.clone(),
                                    stream_format: Some(fmt_summary),
                                });
                                video_ok = true;
                                break;
                            }
                        }
                    }
                    if video_ok {
                        return;
                    }
                }
            }

            // 4. Audio-only path (also clean fallback if MP4 stream failed)
            let cached_audio = ["webm", "m4a", "mp3", "flac"]
                .into_iter()
                .map(|ext| cache_dir.join(format!("{}_a.{}", vid, ext)))
                .find(|p| p.is_file() && std::fs::metadata(p).is_ok_and(|m| m.len() > 16_000));
            if let Some(cache_path) = cached_audio {
                prune_stream_cache(&[&cache_path]);
                let _ = tx2.send(BgEvent::MediaReady {
                    video_id: vid,
                    audio_path: cache_path,
                    video_path: None,
                    seq,
                    has_video: track_hint_video,
                    is_video_active: false,
                    resolved_author: None,
                    stream_format: None,
                });
                return;
            }

            let mut last_err = String::new();
            for retry in 0..2 {
                if retry > 0 {
                    resolver.invalidate(&vid);
                }
                let stream = match resolver
                    .resolve_with_fallback(&yt, &vid, &tr_title, &tr_artist, &quality)
                    .await
                {
                    Ok(s) => s,
                    Err(e) => {
                        last_err = e;
                        break;
                    }
                };

                let aud_ext = crate::stream::audio_ext_for_mime(&stream.mime_type);
                let cache_path = cache_dir.join(format!("{}_a.{}", vid, aud_ext));
                let tmp = cache_path.with_extension("part");
                match crate::download::download_ranged_to_path(
                    &http2,
                    &stream.url,
                    &stream.user_agent,
                    stream.content_length,
                    &tmp,
                    &cache_path,
                    |dl, total| {
                        if let Some(t) = total.filter(|&x| x > 0) {
                            let p = ((dl as f64 / t as f64) * 100.0).min(100.0) as u8;
                            load_pct.store(p, Ordering::Relaxed);
                        }
                    },
                )
                .await
                {
                    Ok(()) => {
                        prune_stream_cache(&[&cache_path]);
                        let fmt_summary = stream.format_summary();
                        let _ = tx2.send(BgEvent::MediaReady {
                            video_id: vid,
                            audio_path: cache_path,
                            video_path: None,
                            seq,
                            has_video: stream.has_video,
                            is_video_active: false,
                            resolved_author: stream.author.clone(),
                            stream_format: Some(fmt_summary),
                        });
                        return;
                    }
                    Err(e) => {
                        last_err = e;
                        let _ = std::fs::remove_file(&tmp);
                        let _ = std::fs::remove_file(&cache_path);
                    }
                }
            }
            let _ = tx2.send(BgEvent::MediaFailed {
                seq,
                err: last_err,
            });
        });

        if !seamless {
            self.maybe_fetch_autoplay();
        }
    }

    fn flush_listen_outcome(&mut self, track_ended: bool) {
        if self.active_listen_recorded {
            return;
        }
        let Some(track) = self.active_listen_track.clone() else {
            return;
        };
        let listened_secs = self.audio.position().as_secs_f32();
        let dur_secs = self
            .audio
            .duration()
            .map(|d| d.as_secs_f32())
            .filter(|&s| s > 0.0)
            .unwrap_or(track.duration_secs.max(0) as f32);

        if (track_ended && dur_secs >= 30.0)
            || classify_listen_outcome(listened_secs, dur_secs) == ListenOutcome::Completed
        {
            let _ = self.db.record_track_completion(&track_to_stored(&track));
            self.active_listen_recorded = true;
        } else if !track_ended
            && classify_listen_outcome(listened_secs, dur_secs) == ListenOutcome::Skipped
        {
            let _ = self.db.record_track_skip(&track_to_stored(&track));
            self.active_listen_recorded = true;
        }
    }

    fn maybe_fetch_autoplay(&mut self) {
        self.maybe_fetch_autoplay_ex(false);
    }

    fn maybe_fetch_autoplay_ex(&mut self, force_tail_extend: bool) {
        if !self.bool_setting("autoplay_enabled", true)
            || self.repeat == RepeatMode::All
            || self.autoplay_inflight
            || self.queue.len() >= 150
        {
            return;
        }
        let Some(idx) = self.queue_idx else {
            return;
        };
        if !force_tail_extend && idx + 6 < self.queue.len() {
            return;
        }
        if force_tail_extend && self.autoplay_last_req.elapsed() < Duration::from_millis(1200) {
            return;
        }
        let Some(seed) = self
            .queue
            .last()
            .cloned()
            .or_else(|| self.queue.get(idx).cloned())
        else {
            return;
        };
        self.autoplay_inflight = true;
        self.autoplay_last_req = Instant::now();
        let ap_seq = self.autoplay_seq;
        let mut exclude: HashSet<String> = self.queue.iter().map(|t| t.video_id.clone()).collect();
        if let Ok(dis) = self.db.list_disliked_ids() {
            exclude.extend(dis);
        }
        let cooldown_ids = self.db.list_recent_played_ids(3 * 3600).unwrap_or_default();
        let taste = self.db.get_taste_profile().unwrap_or(TasteProfile {
            total_likes: 0,
            total_plays: 0,
            top_artists: Vec::new(),
            seed_tracks: Vec::new(),
        });
        let yt = self.innertube.clone();
        let cookie = self.cookie();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let tracks = yt
                .get_autoplay_tracks(
                    &seed.video_id,
                    &exclude,
                    &cooldown_ids,
                    &taste,
                    cookie.as_deref(),
                )
                .await
                .unwrap_or_default();
            let _ = tx.send(BgEvent::AutoplayLoaded {
                autoplay_seq: ap_seq,
                tracks,
            });
        });
    }

    fn play_next(&mut self) {
        self.play_next_inner(false);
    }

    fn play_next_inner(&mut self, from_track_end: bool) {
        if self.queue.is_empty() {
            return;
        }
        if from_track_end && self.repeat == RepeatMode::One {
            self.start_current_track();
            return;
        }
        let Some(idx) = self.queue_idx else {
            return;
        };
        if idx + 1 < self.queue.len() {
            self.queue_idx = Some(idx + 1);
            self.start_current_track();
        } else if self.repeat == RepeatMode::All {
            self.queue_idx = Some(0);
            self.start_current_track();
        }
    }

    fn play_prev(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.audio.position().as_secs() > 4 {
            let _ = self.audio.seek(Duration::ZERO);
            self.video.seek(Duration::ZERO);
            return;
        }
        if let Some(idx) = self.queue_idx {
            if idx > 0 {
                self.queue_idx = Some(idx - 1);
                self.start_current_track();
            } else if self.repeat == RepeatMode::All {
                self.queue_idx = Some(self.queue.len() - 1);
                self.start_current_track();
            }
        }
    }

    fn toggle_like(&mut self, track: &TrackItem) {
        let st = track_to_stored(track);
        match self.db.toggle_like(&st) {
            Ok(liked) => {
                if liked {
                    self.liked_ids.insert(track.video_id.clone());
                    self.notify(format!("Liked \"{}\"", track.title));
                } else {
                    self.liked_ids.remove(&track.video_id);
                    self.notify(format!("Removed like for \"{}\"", track.title));
                }
                self.liked_list = self.db.list_liked().unwrap_or_default();
                self.cached_taste_counts.0 = self.liked_list.len() as i64;
            }
            Err(e) => self.notify(format!("Like error: {}", e)),
        }
    }

    fn dislike_track(&mut self, track: &TrackItem) {
        if let Ok(disliked) = self.db.toggle_dislike(&track.video_id, &track.artist) {
            if disliked {
                self.liked_ids.remove(&track.video_id);
                self.notify(format!("Excluded \"{}\" from recommendations", track.title));
                if self.current_track().is_some_and(|c| c.video_id == track.video_id) {
                    self.play_next();
                }
            }
        }
    }

    fn start_download(&mut self, track: TrackItem, media_type: &str) {
        let label = if media_type == "video" { "Video MP4" } else { "Audio" };
        self.notify(format!("Downloading {} for \"{}\"...", label, track.title));
        let prog = self.dl_progress.clone();
        let http = self.http.clone();
        let yt = self.innertube.clone();
        let resolver = self.resolver.clone();
        let db = self.db.clone();
        let quality = self
            .settings
            .get("audio_quality")
            .cloned()
            .unwrap_or_else(|| "high".into());
        let mt = media_type.to_string();
        let st = track_to_stored(&track);
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = download_media_to_disk(&prog, &http, &yt, &resolver, &db, &st, &mt, &quality).await;
            let _ = tx.send(BgEvent::DownloadFinished(res));
        });
    }

    fn request_track_thumb(
        &mut self,
        video_id: &str,
        url: &str,
        large: bool,
    ) -> Option<&TextureHandle> {
        let local_cover = crate::download::local_cover_path(video_id);
        let has_local = local_cover.is_file();
        let sized = size_thumb_url(url, large);
        let key = if sized.is_empty() {
            if has_local {
                format!("local:{}:{}", video_id, if large { "lg" } else { "sm" })
            } else {
                return None;
            }
        } else {
            sized
        };
        if self.tex_cache.entries.contains_key(&key) {
            return self.tex_cache.get(&key).map(|e| &e.handle);
        }
        if self
            .tex_cache
            .failed
            .get(&key)
            .is_some_and(|until| *until > Instant::now())
        {
            return None;
        }
        if !self.tex_cache.pending.contains(&key) {
            self.tex_cache.pending.insert(key.clone());
            let http = self.http.clone();
            let tx = self.tx.clone();
            let k = key.clone();
            let low_ram = self.bool_setting("low_ram_mode", true);
            let local_opt = has_local.then_some(local_cover);
            let fetch_url = if key.starts_with("local:") {
                String::new()
            } else {
                key
            };
            self.rt.spawn(async move {
                match fetch_image_rgba(&http, &fetch_url, local_opt, large, low_ram).await {
                    Ok((size, rgba, seed)) => {
                        let _ = tx.send(BgEvent::ImageLoaded {
                            url: k,
                            size,
                            rgba,
                            seed,
                        });
                    }
                    Err(_) => {
                        let _ = tx.send(BgEvent::ImageFailed(k));
                    }
                }
            });
        }
        None
    }

    fn request_thumb(&mut self, url: &str, large: bool) -> Option<&TextureHandle> {
        let sized = size_thumb_url(url, large);
        if sized.is_empty() {
            return None;
        }
        if self.tex_cache.entries.contains_key(&sized) {
            return self.tex_cache.get(&sized).map(|e| &e.handle);
        }
        if self
            .tex_cache
            .failed
            .get(&sized)
            .is_some_and(|until| *until > Instant::now())
        {
            return None;
        }
        if !self.tex_cache.pending.contains(&sized) {
            self.tex_cache.pending.insert(sized.clone());
            let http = self.http.clone();
            let tx = self.tx.clone();
            let u = sized.clone();
            let low_ram = self.bool_setting("low_ram_mode", true);
            self.rt.spawn(async move {
                match fetch_image_rgba(&http, &u, None, large, low_ram).await {
                    Ok((size, rgba, seed)) => {
                        let _ = tx.send(BgEvent::ImageLoaded {
                            url: u,
                            size,
                            rgba,
                            seed,
                        });
                    }
                    Err(_) => {
                        let _ = tx.send(BgEvent::ImageFailed(u));
                    }
                }
            });
        }
        None
    }

    fn remove_offline_download(&mut self, video_id: &str) {
        if let Ok(Some(path)) = self.db.delete_download(video_id) {
            let p = PathBuf::from(&path);
            let _ = std::fs::remove_file(&p);
            for ext in ["webm", "m4a"] {
                let sidecar = p.with_extension(ext);
                let _ = std::fs::remove_file(sidecar);
            }
        }
        crate::download::safe_delete_local_cover(&self.db, video_id);
        self.refresh_local_lists();
        self.verified_downloads = self.db.verify_downloads().ok();
    }

    fn request_playlist_covers(&mut self, urls: &[String]) -> Vec<TextureHandle> {
        urls.iter()
            .take(4)
            .filter_map(|u| self.request_thumb(u, false).cloned())
            .collect()
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                BgEvent::HomeLoaded(res) => {
                    self.home_loading = false;
                    match res {
                        Ok(h) => {
                            self.is_offline = false;
                            self.home_error = None;
                            self.home = Some(h);
                        }
                        Err(e) => {
                            self.is_offline = true;
                            self.home = None;
                            self.home_error = Some(e);
                        }
                    }
                }
                BgEvent::SearchLoaded(res) => {
                    self.search_loading = false;
                    match res {
                        Ok(sr) => {
                            self.is_offline = false;
                            self.search_results = Some(sr);
                        }
                        Err(e) => self.notify(format!("Search failed: {}", e)),
                    }
                }
                BgEvent::SuggestionsLoaded(list) => {
                    self.suggestions = list;
                    self.selected_suggestion = None;
                }
                BgEvent::CollectionLoaded(res) => {
                    self.collection_loading = false;
                    match res {
                        Ok(col) => self.collection = Some(col),
                        Err(e) => self.notify(format!("Failed to load page: {}", e)),
                    }
                }
                BgEvent::MediaReady {
                    video_id,
                    audio_path,
                    video_path,
                    seq,
                    has_video,
                    is_video_active,
                    resolved_author,
                    stream_format,
                } => {
                    if seq == self.play_seq {
                        self.media_loading = false;
                        self.current_track_has_video = has_video || video_path.is_some();
                        self.video_mode = is_video_active && video_path.is_some();
                        self.current_stream_format =
                            stream_format.unwrap_or_else(|| "Local/Cached".into());

                        if let Some(idx) = self.queue_idx {
                            if let Some(t) = self.queue.get_mut(idx) {
                                if t.video_id == video_id {
                                    let _ = maybe_heal_track_artist(
                                        &mut t.artist,
                                        resolved_author.as_deref(),
                                    );
                                }
                            }
                        }

                        let resume = if let Some((p_seq, fallback_pos, was_playing)) = self.pending_seek.take() {
                            if p_seq == seq {
                                let pos = if self.seamless_switch_vid.as_deref() == Some(video_id.as_str())
                                    && self.audio.is_playing()
                                {
                                    self.audio.position()
                                } else {
                                    fallback_pos
                                };
                                Some((pos, self.audio.is_playing() || was_playing))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        self.seamless_switch_vid = None;

                        match self.audio.play_file(&audio_path) {
                            Ok(dur) => {
                                self.media_error = None;
                                if let Some(d) = dur {
                                    if let Some(idx) = self.queue_idx {
                                        if let Some(t) = self.queue.get_mut(idx) {
                                            if t.duration_secs <= 0 && d.as_secs() > 0 {
                                                t.duration_secs = d.as_secs() as i64;
                                                t.duration_text = fmt_secs(t.duration_secs);
                                            }
                                        }
                                    }
                                }
                                if let Some((pos, should_play)) = resume {
                                    if pos > Duration::from_millis(200) {
                                        let _ = self.audio.seek(pos);
                                    }
                                    if !should_play {
                                        self.audio.pause();
                                    }
                                }
                                if let Some(vp) = video_path {
                                    self.video.load(vp);
                                    if let Some((pos, _)) = resume {
                                        if pos > Duration::from_millis(200) {
                                            self.video.seek(pos);
                                        }
                                    }
                                } else {
                                    self.video.stop();
                                    self.video_tex = None;
                                }
                            }
                            Err(e) => {
                                self.media_error = Some(e.clone());
                                self.notify(format!("Playback error: {}", e));
                            }
                        }
                    }
                }
                BgEvent::MediaFailed { seq, err } => {
                    if seq == self.play_seq {
                        self.media_loading = false;
                        self.pending_seek = None;
                        self.seamless_switch_vid = None;
                        self.media_error = Some(err.clone());
                        self.notify(format!("Stream error: {}", err));
                    }
                }
                BgEvent::AutoplayLoaded { autoplay_seq, tracks } => {
                    self.autoplay_inflight = false;
                    if autoplay_seq == self.autoplay_seq
                        && self.current_track().is_some()
                        && self.bool_setting("autoplay_enabled", true)
                        && self.repeat != RepeatMode::All
                    {
                        let existing: HashSet<String> =
                            self.queue.iter().map(|t| t.video_id.clone()).collect();
                        let fresh: Vec<TrackItem> = tracks
                            .into_iter()
                            .filter(|t| !existing.contains(&t.video_id))
                            .collect();
                        if !fresh.is_empty() {
                            self.queue.extend(fresh);
                        }
                    }
                }
                BgEvent::LyricsLoaded { video_id, res } => {
                    if self.current_track().is_some_and(|c| c.video_id == video_id) {
                        self.lyrics_loading = false;
                        self.lyrics = Some(res);
                    }
                }
                BgEvent::ImageLoaded {
                    url,
                    size,
                    rgba,
                    seed,
                } => {
                    let is_cur_art = self.current_track().is_some_and(|c| {
                        size_thumb_url(&c.thumbnail, true) == url
                            || url == format!("local:{}:lg", c.video_id)
                    });
                    if is_cur_art {
                        if let Some(s) = seed {
                            self.seed_rgb = s;
                            self.rebuild_theme(ctx);
                        }
                    }
                    self.tex_cache.insert(ctx, url, size, rgba, seed);
                }
                BgEvent::ImageFailed(url) => {
                    self.tex_cache.pending.remove(&url);
                    self.tex_cache
                        .failed
                        .insert(url, Instant::now() + Duration::from_secs(60));
                }
                BgEvent::DownloadFinished(res) => match res {
                    Ok(rec) => {
                        self.refresh_local_lists();
                        self.verified_downloads = None;
                        self.notify(format!("Saved offline ({}): {}", rec.media_type, rec.title));
                    }
                    Err(e) => self.notify(format!("Download failed: {}", e)),
                },
                BgEvent::UpdateChecked { res, manual } => {
                    self.update_checking = false;
                    match res {
                        Ok(UpdateCheckResult::UpdateAvailable(info)) => {
                            let ver = info.version.clone();
                            self.available_update = Some(info);
                            self.update_banner_dismissed = false;
                            self.update_status = Some(format!("Update available: v{}", ver));
                            self.notify(format!("Morible Desktop v{} is available!", ver));
                        }
                        Ok(UpdateCheckResult::UpToDate { current, latest }) => {
                            self.available_update = None;
                            let msg = match latest {
                                Some(l) => format!("You're up to date (v{}, latest v{})", current, l),
                                None => format!("You're up to date (v{})", current),
                            };
                            self.update_status = Some(msg.clone());
                            if manual {
                                self.notify(msg);
                            }
                        }
                        Ok(UpdateCheckResult::NoDesktopReleaseYet) => {
                            self.available_update = None;
                            let msg = "No Desktop release published on GitHub yet.".to_string();
                            if manual {
                                self.update_status = Some(msg.clone());
                                self.notify(msg);
                            }
                        }
                        Err(e) => {
                            if manual {
                                self.update_status = Some(format!("Update check failed: {}", e));
                                self.notify(format!("Update check failed: {}", e));
                            }
                        }
                    }
                }
                BgEvent::UpdateDownloaded(res) => {
                    self.update_downloading = false;
                    match res {
                        Ok(path) => {
                            if updater::is_dev_build() {
                                self.downloaded_update_path = Some(path.clone());
                                self.update_status = Some(
                                    "Update downloaded (dev mode — auto-replace skipped)".into(),
                                );
                                self.notify("Update downloaded to temp folder (dev mode)");
                            } else {
                                match updater::launch_self_replace_and_restart(&path) {
                                    Ok(()) => {
                                        self.update_status =
                                            Some("Installing update & restarting...".into());
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                    Err(e) => {
                                        self.update_status =
                                            Some(format!("Failed to install update: {}", e));
                                        self.notify(format!("Failed to install update: {}", e));
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            self.update_status = Some(format!("Update download failed: {}", e));
                            self.notify(format!("Update download failed: {}", e));
                        }
                    }
                }
                BgEvent::AudioDeviceProbed { target } => {
                    self.audio_probe_inflight = false;
                    if target != self.audio.active_device_name() {
                        if let Some(dev) = self.audio.sync_to_target_device(target.as_deref()) {
                            self.video.seek(self.audio.position());
                            self.notify(format!("Audio output: {}", dev));
                            let tx_dev = self.tx.clone();
                            self.rt.spawn_blocking(move || {
                                let list = AudioEngine::list_output_devices();
                                let _ = tx_dev.send(BgEvent::AudioDevicesListed(list));
                            });
                        }
                    }
                }
                BgEvent::AudioDevicesListed(list) => {
                    self.audio_devices = list;
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let wants_kb = ctx.wants_keyboard_input();
        ctx.input(|i| {
            if i.modifiers.ctrl && i.key_pressed(Key::K) {
                self.tab = NavTab::Search;
                self.np_open = false;
                self.focus_search_next = true;
            }
            if i.key_pressed(Key::Escape) {
                if self.action_track.is_some() {
                    self.action_track = None;
                } else if self.playlist_modal_track.is_some() {
                    self.playlist_modal_track = None;
                } else if self.video_fullscreen {
                    self.video_fullscreen = false;
                } else if self.np_open {
                    self.np_open = false;
                }
            }
        });

        if wants_kb {
            return;
        }

        let (space, right, left, key_l, key_q) = ctx.input(|i| {
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::L),
                i.key_pressed(Key::Q),
            )
        });
        if space {
            self.audio.toggle_pause();
        } else if right {
            self.play_next();
        } else if left {
            self.play_prev();
        } else if key_l {
            if let Some(t) = self.current_track().cloned() {
                self.toggle_like(&t);
            }
        } else if key_q {
            self.np_open = !self.np_open;
            self.np_right_tab = NpRightTab::Queue;
        }
    }

    fn download_badge_for(&self, video_id: &str) -> (bool, Option<u8>, Option<String>) {
        if let Ok(guard) = self.dl_progress.lock() {
            if let Some(p) = guard.get(video_id) {
                if p.active {
                    return (false, Some(p.percent), None);
                }
            }
        }
        if let Some(rec) = self.downloads.iter().find(|d| d.video_id == video_id) {
            return (true, None, Some(rec.media_type.clone()));
        }
        (false, None, None)
    }

    fn render_track_row(&mut self, ui: &mut Ui, track: &TrackItem, _queue_ctx: &[TrackItem], idx: usize, playlist_id: Option<i64>) {
        self.render_track_row_ex(ui, track, &[], idx, playlist_id, false, None, None);
    }

    fn render_track_row_list(&mut self, ui: &mut Ui, track: &TrackItem, queue_ctx: &[TrackItem], idx: usize, playlist_id: Option<i64>, source_label: &str) {
        self.render_track_row_ex(ui, track, queue_ctx, idx, playlist_id, false, Some(source_label), None);
    }

    fn render_track_row_numbered(&mut self, ui: &mut Ui, track: &TrackItem, queue_ctx: &[TrackItem], idx: usize, playlist_id: Option<i64>, source_label: &str) {
        self.render_track_row_ex(ui, track, queue_ctx, idx, playlist_id, false, Some(source_label), Some(idx + 1));
    }

    #[allow(clippy::too_many_arguments)]
    fn render_track_row_ex(
        &mut self,
        ui: &mut Ui,
        track: &TrackItem,
        queue_ctx: &[TrackItem],
        idx: usize,
        playlist_id: Option<i64>,
        compact: bool,
        source_label: Option<&str>,
        track_number: Option<usize>,
    ) {
        let is_playing = self.current_track().is_some_and(|c| c.video_id == track.video_id);
        let tokens = self.tokens;
        let bg = if is_playing {
            tokens.secondary_container
        } else {
            Color32::TRANSPARENT
        };

        let outer_w = ui.available_width().max(220.0);
        let inner_w = (outer_w - 20.0).max(200.0);
        let right_reserve = if compact {
            124.0
        } else {
            174.0 + if playlist_id.is_some() { 34.0 } else { 0.0 }
        };

        let num_reserve = if track_number.is_some() { 34.0 } else { 0.0 };
        let frame = Frame::NONE
            .fill(bg)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(10, 6));

        let row_resp = frame.show(ui, |ui| {
            ui.set_width(inner_w);
            ui.allocate_ui_with_layout(vec2(inner_w, 46.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_height(46.0);
                if let Some(num) = track_number {
                    let (n_rect, _) = ui.allocate_exact_size(vec2(28.0, 24.0), Sense::hover());
                    let n_txt = if is_playing { "▶".to_string() } else { format!("{}", num) };
                    let n_col = if is_playing { tokens.primary } else { tokens.on_surface_variant };
                    ui.painter().text(
                        n_rect.center(),
                        Align2::CENTER_CENTER,
                        n_txt,
                        FontId::proportional(12.5),
                        n_col,
                    );
                    ui.add_space(6.0);
                }
                let (art_rect, art_resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                let tex = if ui.is_rect_visible(art_rect.expand(160.0)) {
                    self.request_track_thumb(&track.video_id, &track.thumbnail, false).cloned()
                } else {
                    None
                };
                paint_artwork(ui, art_rect, 8.0, tex.as_ref(), &tokens);
                if track.is_video {
                    let badge_rect = Rect::from_min_size(
                        art_rect.right_bottom() - vec2(18.0, 14.0),
                        vec2(16.0, 12.0),
                    );
                    ui.painter().rect_filled(badge_rect, 3.0, Color32::from_black_alpha(190));
                    paint_icon(ui.painter(), badge_rect.shrink(2.0), IconKind::Video, tokens.primary);
                }

                ui.add_space(6.0);
                let avail = (inner_w - num_reserve - 44.0 - right_reserve - 10.0).max(70.0);
                let title_col = if is_playing { tokens.primary } else { tokens.on_surface };
                let sub_text = if track.album.is_empty() || compact {
                    track.artist.clone()
                } else {
                    format!("{} • {}", track.artist, track.album)
                };
                let can_artist = !crate::innertube::clean_primary_artist_name(&track.artist).is_empty();
                let mut row_clicked = art_resp.clicked();
                let mut artist_clicked = false;
                let mut row_right_clicked = art_resp.secondary_clicked();
                ui.allocate_ui_with_layout(
                    vec2(avail, 42.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(avail);
                        ui.set_max_width(avail);
                        let title_resp = ui.add(
                            egui::Label::new(RichText::new(&track.title).size(14.0).strong().color(title_col))
                                .truncate()
                                .selectable(false)
                                .sense(Sense::click()),
                        );
                        let sub_hover = can_artist
                            && ui.rect_contains_pointer(Rect::from_min_size(
                                ui.cursor().min,
                                vec2(avail, 18.0),
                            ));
                        let sub_rich = if sub_hover {
                            RichText::new(&sub_text)
                                .size(12.0)
                                .color(tokens.primary)
                                .underline()
                        } else {
                            RichText::new(&sub_text)
                                .size(12.0)
                                .color(tokens.on_surface_variant)
                        };
                        let mut sub_resp = ui.add(
                            egui::Label::new(sub_rich)
                                .truncate()
                                .selectable(false)
                                .sense(Sense::click()),
                        );
                        if can_artist {
                            sub_resp = sub_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        }
                        if title_resp.clicked() {
                            row_clicked = true;
                        }
                        if sub_resp.clicked() {
                            if can_artist {
                                artist_clicked = true;
                            } else {
                                row_clicked = true;
                            }
                        }
                        if title_resp.secondary_clicked() || sub_resp.secondary_clicked() {
                            row_right_clicked = true;
                        }
                    },
                );

                if artist_clicked {
                    self.open_artist(track.artist.clone(), track.artist_id.clone());
                } else if row_clicked {
                    if compact {
                        self.select_queue_item(idx);
                    } else if let Some(lbl) = source_label {
                        self.play_track_from_source(
                            track.clone(),
                            Some(queue_ctx.to_vec()),
                            idx,
                            None,
                            Some(lbl.to_string()),
                        );
                    } else {
                        self.play_track_from_source(
                            track.clone(),
                            None,
                            0,
                            None,
                            Some(format!("RADIO MIX • {}", track.title)),
                        );
                    }
                }
                if row_right_clicked {
                    self.action_track = Some(track.clone());
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, if compact { 28.0 } else { 30.0 }, IconKind::MoreVert, tokens.on_surface_variant, tokens.surface_container_high, "Options").clicked() {
                        self.action_track = Some(track.clone());
                    }

                    if !compact {
                        let (is_dl, pct_opt, dl_kind) = self.download_badge_for(&track.video_id);
                        if let Some(pct) = pct_opt {
                            ui.label(RichText::new(format!("{}%", pct)).size(11.0).color(tokens.primary));
                        } else if is_dl {
                            let tip = if dl_kind.as_deref() == Some("video") { "Saved Video (MP4)" } else { "Saved Offline" };
                            if icon_button(ui, 28.0, IconKind::Check, tokens.ok, tokens.surface_container_high, tip).clicked() {
                                self.action_track = Some(track.clone());
                            }
                        } else if icon_button(ui, 28.0, IconKind::Download, tokens.on_surface_variant, tokens.surface_container_high, "Download").clicked() {
                            self.start_download(track.clone(), if track.is_video { "video" } else { "audio" });
                        }
                    }

                    let liked = self.liked_ids.contains(&track.video_id);
                    let heart_icon = if liked { IconKind::Heart } else { IconKind::HeartOutline };
                    let heart_col = if liked { tokens.primary } else { tokens.on_surface_variant };
                    let heart_tip = if liked {
                        "Liked — click to remove"
                    } else {
                        "Add to Liked Songs"
                    };
                    if icon_button(ui, 28.0, heart_icon, heart_col, tokens.surface_container_high, heart_tip).clicked() {
                        self.toggle_like(track);
                    }

                    if !compact {
                        if let Some(pid) = playlist_id {
                            if icon_button(ui, 26.0, IconKind::Close, tokens.on_surface_variant, tokens.surface_container_high, "Remove from playlist").clicked() {
                                let _ = self.db.remove_from_playlist(pid, &track.video_id);
                                if let Some(pl) = self.playlists.iter().find(|p| p.id == pid).cloned() {
                                    self.open_local_playlist(&pl);
                                }
                            }
                        }
                    }

                    ui.allocate_ui_with_layout(vec2(38.0, 24.0), Layout::right_to_left(Align::Center), |ui| {
                        if !track.duration_text.is_empty() && track.duration_text != "0:00" {
                            ui.label(RichText::new(&track.duration_text).size(11.5).color(tokens.on_surface_variant));
                        }
                    });
                });
            });
        });

        if row_resp.response.hovered() && !is_playing {
            ui.painter().rect_stroke(
                row_resp.response.rect,
                CornerRadius::same(12),
                Stroke::new(1.0_f32, tokens.outline_variant),
                egui::StrokeKind::Inside,
            );
        }
        ui.add_space(2.0);
    }

    fn render_media_card(&mut self, ui: &mut Ui, item: &HomeItem, w: f32, img_h: f32, round_art: bool) {
        let tokens = self.tokens;
        let (title, sub, thumb, is_video) = match item {
            HomeItem::Track(t) => (t.title.as_str(), t.artist.as_str(), t.thumbnail.as_str(), t.is_video),
            HomeItem::Card(c) => (c.title.as_str(), c.subtitle.as_str(), c.thumbnail.as_str(), false),
        };
        let thumb_url = thumb.to_string();

        let card_resp = Frame::NONE
            .fill(tokens.surface_container)
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let inner_w = (w - 20.0).max(80.0);
                    ui.set_width(inner_w);
                    let (art_rect, resp) = ui.allocate_exact_size(vec2(inner_w, img_h), Sense::click());
                    let tex = if ui.is_rect_visible(art_rect.expand(160.0)) {
                        self.request_thumb(&thumb_url, false).cloned()
                    } else {
                        None
                    };
                    let rounding = if round_art { img_h * 0.5 } else { 12.0 };
                    paint_artwork(ui, art_rect, rounding, tex.as_ref(), &tokens);

                    if is_video {
                        let pill = Rect::from_min_size(art_rect.left_top() + vec2(8.0, 8.0), vec2(44.0, 18.0));
                        ui.painter().rect_filled(pill, 6.0, Color32::from_black_alpha(190));
                        ui.painter().text(pill.center(), Align2::CENTER_CENTER, "MP4", FontId::proportional(10.5), tokens.primary);
                    }

                    if resp.hovered() {
                        let fab = Rect::from_center_size(art_rect.right_bottom() - vec2(22.0, 22.0), vec2(34.0, 34.0));
                        ui.painter().circle_filled(fab.center(), 17.0, tokens.primary);
                        paint_icon(ui.painter(), Rect::from_center_size(fab.center(), vec2(16.0, 16.0)), IconKind::Play, tokens.on_primary);
                    }

                    ui.add_space(8.0);
                    ui.allocate_ui_with_layout(vec2(inner_w, 38.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_height(38.0);
                        let has_menu = matches!(item, HomeItem::Track(_));
                        let text_w = (inner_w - if has_menu { 30.0 } else { 0.0 }).max(60.0);
                        ui.allocate_ui_with_layout(vec2(text_w, 36.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(text_w);
                            ui.set_max_width(text_w);
                            ui.add(egui::Label::new(RichText::new(title).strong().size(13.5).color(tokens.on_surface)).truncate().selectable(false));
                            ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(tokens.on_surface_variant)).truncate().selectable(false));
                        });
                        if let HomeItem::Track(t) = item {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, 24.0, IconKind::MoreVert, tokens.on_surface_variant, tokens.surface_container_high, "Options").clicked() {
                                    self.action_track = Some(t.clone());
                                }
                            });
                        }
                    });

                    if resp.clicked() {
                        match item {
                            HomeItem::Track(t) => self.play_track_from_source(
                                t.clone(),
                                None,
                                0,
                                if t.is_video { Some(true) } else { None },
                                Some(format!("RADIO MIX • {}", t.title)),
                            ),
                            HomeItem::Card(c) => self.open_collection(c.id.clone()),
                        }
                    }
                    if resp.secondary_clicked() {
                        if let HomeItem::Track(t) = item {
                            self.action_track = Some(t.clone());
                        }
                    }
                });
            });

        if card_resp.response.hovered() {
            ui.painter().rect_stroke(
                card_resp.response.rect,
                CornerRadius::same(16),
                Stroke::new(1.0_f32, tokens.outline_variant),
                egui::StrokeKind::Inside,
            );
        }
    }

    fn render_home(&mut self, ui: &mut Ui) {
        let tokens = self.tokens;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Home").size(26.0).strong().color(tokens.on_surface));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, 34.0, IconKind::Refresh, tokens.on_surface, tokens.surface_container_high, "Refresh Mix").clicked() {
                    self.refresh_home();
                }
            });
        });
        ui.add_space(10.0);

        if self.is_offline {
            Frame::NONE
                .fill(tokens.surface_container_high)
                .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("● Offline")
                                .size(13.0)
                                .strong()
                                .color(tokens.warning),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("No internet connection — showing your saved offline library")
                                .size(13.5)
                                .color(tokens.on_surface),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if m3_button(ui, "Retry", true, &tokens).clicked() {
                                self.refresh_home();
                            }
                        });
                    });
                });
            ui.add_space(16.0);

            if !self.downloads.is_empty() {
                ui.label(RichText::new("Offline Downloads").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let offline_tracks: Vec<TrackItem> = self
                    .downloads
                    .iter()
                    .map(|d| TrackItem {
                        video_id: d.video_id.clone(),
                        title: d.title.clone(),
                        artist: d.artist.clone(),
                        artist_id: None,
                        album: d.album.clone(),
                        album_id: None,
                        thumbnail: d.thumbnail.clone(),
                        duration_secs: d.duration_secs,
                        duration_text: fmt_secs(d.duration_secs),
                        is_video: d.media_type == "video",
                        is_autoplay: false,
                    })
                    .collect();
                for (i, t) in offline_tracks.iter().enumerate() {
                    self.render_track_row_list(ui, t, &offline_tracks, i, None, "OFFLINE DOWNLOADS");
                }
                ui.add_space(14.0);
            } else {
                Frame::NONE
                    .fill(tokens.surface_container)
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("No offline downloads saved yet. Download songs while online to listen anytime.")
                                .size(13.5)
                                .color(tokens.on_surface_variant),
                        );
                    });
                ui.add_space(14.0);
            }

            if !self.playlists.is_empty() {
                ui.label(RichText::new("Your Local Playlists").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let pls = self.playlists.clone();
                ScrollArea::horizontal().id_salt("offline_home_pls").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for pl in &pls {
                            Frame::NONE
                                .fill(tokens.surface_container)
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(148.0);
                                        let (r, resp) = ui.allocate_exact_size(vec2(148.0, 148.0), Sense::click());
                                        let covers = if ui.is_rect_visible(r.expand(160.0)) {
                                            self.request_playlist_covers(&pl.cover_thumbnails)
                                        } else {
                                            Vec::new()
                                        };
                                        paint_playlist_cover(ui, r, 12.0, &covers, &tokens);
                                        ui.add_space(8.0);
                                        ui.label(RichText::new(truncate_str(&pl.name, 20)).strong().size(13.5));
                                        ui.label(RichText::new(format!("{} tracks", pl.track_count)).size(12.0).color(tokens.on_surface_variant));
                                        if resp.clicked() {
                                            self.open_local_playlist(pl);
                                        }
                                    });
                                });
                        }
                    });
                });
                ui.add_space(14.0);
            }

            let dl_ids: HashSet<String> = self.downloads.iter().map(|d| d.video_id.clone()).collect();
            let offline_recent: Vec<TrackItem> = self
                .history_list
                .iter()
                .filter(|h| dl_ids.contains(&h.video_id))
                .take(12)
                .cloned()
                .map(stored_to_track)
                .collect();
            if !offline_recent.is_empty() {
                ui.label(RichText::new("Recently Played (Offline Ready)").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                for (i, t) in offline_recent.iter().enumerate() {
                    self.render_track_row_list(ui, t, &offline_recent, i, None, "OFFLINE RECENT");
                }
            }
            return;
        }

        if let Some(home) = self.home.clone() {
            // Taste Profile summary bar
            if !home.taste.top_artists.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Your Taste:").size(13.0).color(tokens.on_surface_variant));
                    for artist in home.taste.top_artists.iter().take(6) {
                        if m3_chip(ui, &artist.name, false, &tokens).clicked() {
                            self.search_query = artist.name.clone();
                            self.search_filter = "songs".into();
                            self.run_search();
                        }
                    }
                });
                ui.add_space(12.0);
            }

            // Quick Picks (20 songs: up to 4 columns × 5 rows horizontal slider with ‹ › controls)
            if !home.quick_picks.is_empty() {
                let picks: Vec<TrackItem> = home.quick_picks.iter().take(20).cloned().collect();
                let avail_w = ui.available_width().max(320.0);
                let col_w = ((avail_w - 24.0) * 0.48).clamp(320.0, 440.0);
                let col_gap = 12.0_f32;
                let step_w = col_w + col_gap;
                let num_cols = picks.len().div_ceil(5).max(1);
                let total_content_w =
                    num_cols as f32 * col_w + (num_cols.saturating_sub(1)) as f32 * col_gap;
                let max_scroll = (total_content_w - avail_w).max(0.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Quick Picks for You")
                            .size(17.0)
                            .strong()
                            .color(tokens.on_surface),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let next_btn = egui::Button::new(RichText::new("›").size(16.0).strong())
                            .fill(tokens.surface_container_high)
                            .corner_radius(CornerRadius::same(14));
                        if ui
                            .add_enabled(self.quick_picks_scroll_x < max_scroll - 2.0, next_btn)
                            .clicked()
                        {
                            self.quick_picks_scroll_x =
                                (self.quick_picks_scroll_x + step_w).min(max_scroll);
                        }
                        let prev_btn = egui::Button::new(RichText::new("‹").size(16.0).strong())
                            .fill(tokens.surface_container_high)
                            .corner_radius(CornerRadius::same(14));
                        if ui
                            .add_enabled(self.quick_picks_scroll_x > 2.0, prev_btn)
                            .clicked()
                        {
                            self.quick_picks_scroll_x =
                                (self.quick_picks_scroll_x - step_w).max(0.0);
                        }
                    });
                });
                ui.add_space(6.0);
                let scroll_out = ScrollArea::horizontal()
                    .id_salt("quick_picks_slider")
                    .horizontal_scroll_offset(self.quick_picks_scroll_x)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = col_gap;
                            for (c_idx, chunk) in picks.chunks(5).enumerate() {
                                ui.allocate_ui_with_layout(
                                    vec2(col_w, 5.0 * 60.0),
                                    Layout::top_down(Align::LEFT),
                                    |ui| {
                                        ui.set_width(col_w);
                                        ui.set_max_width(col_w);
                                        for (r_idx, t) in chunk.iter().enumerate() {
                                            self.render_track_row(
                                                ui,
                                                t,
                                                &picks,
                                                c_idx * 5 + r_idx,
                                                None,
                                            );
                                        }
                                    },
                                );
                            }
                        });
                    });
                self.quick_picks_scroll_x = scroll_out.state.offset.x.clamp(0.0, max_scroll);
                ui.add_space(16.0);
            }

            // Because You Liked sections
            for sec in &home.because_you_liked {
                ui.label(RichText::new(&sec.title).size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                ScrollArea::horizontal().id_salt(&sec.title).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for item in &sec.items {
                            self.render_media_card(ui, item, 178.0, 158.0, false);
                        }
                    });
                });
                ui.add_space(14.0);
            }

            // Recommended Videos (MP4)
            if !home.recommended_videos.is_empty() {
                ui.label(RichText::new("Recommended Music Videos (MP4)").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let vids = home.recommended_videos.clone();
                ScrollArea::horizontal().id_salt("home_videos").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for v in &vids {
                            let item = HomeItem::Track(v.clone());
                            self.render_media_card(ui, &item, 244.0, 136.0, false);
                        }
                    });
                });
                ui.add_space(14.0);
            }

            // Recently Played
            if !self.history_list.is_empty() {
                ui.label(RichText::new("Recently Played").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let hist: Vec<TrackItem> = self.history_list.iter().take(12).cloned().map(stored_to_track).collect();
                ScrollArea::horizontal().id_salt("home_recent").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for t in &hist {
                            self.render_media_card(ui, &HomeItem::Track(t.clone()), 172.0, 152.0, false);
                        }
                    });
                });
                ui.add_space(14.0);
            }

            // Your Playlists
            if !self.playlists.is_empty() {
                ui.label(RichText::new("Your Playlists").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let pls = self.playlists.clone();
                ScrollArea::horizontal().id_salt("home_pls").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for pl in &pls {
                            Frame::NONE
                                .fill(tokens.surface_container)
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(148.0);
                                        let (r, resp) = ui.allocate_exact_size(vec2(148.0, 148.0), Sense::click());
                                        let covers = if ui.is_rect_visible(r.expand(160.0)) {
                                            self.request_playlist_covers(&pl.cover_thumbnails)
                                        } else {
                                            Vec::new()
                                        };
                                        paint_playlist_cover(ui, r, 12.0, &covers, &tokens);
                                        ui.add_space(8.0);
                                        ui.label(RichText::new(truncate_str(&pl.name, 20)).strong().size(13.5));
                                        ui.label(RichText::new(format!("{} tracks", pl.track_count)).size(12.0).color(tokens.on_surface_variant));
                                        if resp.clicked() {
                                            self.open_local_playlist(pl);
                                        }
                                    });
                                });
                        }
                    });
                });
                ui.add_space(14.0);
            }

            // Optional Editorial sections if user enabled them in Settings
            for sec in &home.editorial_sections {
                ui.label(RichText::new(&sec.title).size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                ScrollArea::horizontal().id_salt(&sec.title).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for item in &sec.items {
                            self.render_media_card(ui, item, 178.0, 158.0, false);
                        }
                    });
                });
                ui.add_space(14.0);
            }
        } else if self.home_loading {
            ui.spinner();
            ui.label(RichText::new("Loading personalized recommendations...").color(tokens.on_surface_variant));
        } else if let Some(ref err) = self.home_error {
            ui.label(RichText::new(format!("Could not load Home: {}", err)).color(tokens.error));
            ui.add_space(8.0);
            if m3_button(ui, "Retry", true, &tokens).clicked() {
                self.refresh_home();
            }
        }
    }

    fn render_search(&mut self, ui: &mut Ui) {
        let tokens = self.tokens;
        ui.label(RichText::new("Search").size(26.0).strong().color(tokens.on_surface));
        ui.add_space(10.0);

        let filters = [
            ("all", "All"),
            ("songs", "Songs"),
            ("videos", "Videos (MP4)"),
            ("albums", "Albums"),
            ("artists", "Artists"),
            ("playlists", "Playlists"),
        ];
        ui.horizontal_wrapped(|ui| {
            for (k, label) in filters {
                let active = self.search_filter == k;
                if m3_chip(ui, label, active, &tokens).clicked() {
                    self.search_filter = k.to_string();
                    if !self.search_query.trim().is_empty() {
                        self.run_search();
                    }
                }
            }
        });
        ui.add_space(14.0);

        if self.search_loading {
            ui.spinner();
            ui.label("Searching YouTube Music...");
            return;
        }

        if let Some(res) = self.search_results.clone() {
            if res.tracks.is_empty() && res.cards.is_empty() {
                Frame::NONE
                    .fill(tokens.surface_container)
                    .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(20))
                    .show(ui, |ui| {
                        ui.label(RichText::new("No results found.").size(14.0).color(tokens.on_surface_variant));
                    });
                return;
            }
            if !res.tracks.is_empty() {
                ui.label(RichText::new("Songs & Videos").size(18.0).strong());
                ui.add_space(6.0);
                for (i, t) in res.tracks.iter().enumerate() {
                    self.render_track_row(ui, t, &res.tracks, i, None);
                }
                ui.add_space(16.0);
            }
            if !res.cards.is_empty() {
                ui.label(RichText::new("Albums, Artists & Playlists").size(18.0).strong());
                ui.add_space(8.0);
                ScrollArea::horizontal().id_salt("search_cards").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for c in &res.cards {
                            let round = c.card_type == "artist";
                            self.render_media_card(ui, &HomeItem::Card(c.clone()), 160.0, 140.0, round);
                        }
                    });
                });
            }
        } else {
            if !self.search_history.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Recent Searches").size(17.0).strong().color(tokens.on_surface));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("Clear").size(12.0).color(tokens.on_surface_variant)).fill(Color32::TRANSPARENT)).clicked() {
                            let _ = self.db.clear_search_history();
                            self.search_history.clear();
                        }
                    });
                });
                ui.add_space(8.0);
                let sh = self.search_history.clone();
                ui.horizontal_wrapped(|ui| {
                    for q in sh {
                        if m3_chip(ui, &q, false, &tokens).clicked() {
                            self.search_query = q;
                            self.run_search();
                        }
                    }
                });
                ui.add_space(18.0);
            }

            ui.label(RichText::new("Quick Explore").size(17.0).strong().color(tokens.on_surface));
            ui.add_space(8.0);
            let genres = [
                "Pop Indonesia",
                "Indie Indonesia",
                "Acoustic Chill",
                "Lo-Fi Beats",
                "Rock Classics",
                "Anime OST",
                "Jazz Instrumental",
                "Viral Hits",
            ];
            ui.horizontal_wrapped(|ui| {
                for g in genres {
                    if m3_chip(ui, g, false, &tokens).clicked() {
                        self.search_query = g.to_string();
                        self.run_search();
                    }
                }
            });

            if let Some(ref home) = self.home.clone() {
                if !home.taste.top_artists.is_empty() {
                    ui.add_space(18.0);
                    ui.label(RichText::new("Your Favorite Artists").size(17.0).strong().color(tokens.on_surface));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        for a in home.taste.top_artists.iter().take(8) {
                            if m3_chip(ui, &a.name, false, &tokens).clicked() {
                                self.open_artist(a.name.clone(), None);
                            }
                        }
                    });
                }
            }

            if !self.history_list.is_empty() {
                ui.add_space(18.0);
                ui.label(RichText::new("Recently Played").size(17.0).strong().color(tokens.on_surface));
                ui.add_space(6.0);
                let recent: Vec<TrackItem> = self.history_list.iter().take(5).cloned().map(stored_to_track).collect();
                for (i, t) in recent.iter().enumerate() {
                    self.render_track_row(ui, t, &recent, i, None);
                }
            }
        }
    }

    fn render_library(&mut self, ui: &mut Ui) {
        let tokens = self.tokens;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Library").size(26.0).strong().color(tokens.on_surface));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.lib_tab == LibrarySubTab::History
                    && !self.history_list.is_empty()
                    && m3_button(ui, "Clear History", false, &tokens).clicked()
                {
                    let _ = self.db.clear_history();
                    self.history_list.clear();
                    self.cached_taste_counts.1 = 0;
                }
            });
        });
        ui.add_space(12.0);

        let liked_lbl = if self.liked_list.is_empty() {
            "Liked Songs".to_string()
        } else {
            format!("Liked Songs ({})", self.liked_list.len())
        };
        let pl_lbl = if self.playlists.is_empty() {
            "Playlists".to_string()
        } else {
            format!("Playlists ({})", self.playlists.len())
        };
        let hist_lbl = if self.history_list.is_empty() {
            "History".to_string()
        } else {
            format!("History ({})", self.history_list.len())
        };

        ui.horizontal_wrapped(|ui| {
            for (tab, label) in [
                (LibrarySubTab::Liked, liked_lbl),
                (LibrarySubTab::Playlists, pl_lbl),
                (LibrarySubTab::History, hist_lbl),
            ] {
                let active = self.lib_tab == tab;
                if m3_chip(ui, &label, active, &tokens).clicked() {
                    self.lib_tab = tab;
                    self.refresh_local_lists();
                }
            }
        });
        ui.add_space(16.0);

        match self.lib_tab {
            LibrarySubTab::Liked => {
                let list: Vec<TrackItem> = self.liked_list.iter().cloned().map(stored_to_track).collect();
                if list.is_empty() {
                    Frame::NONE
                        .fill(tokens.surface_container)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::same(28))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("No liked songs yet").size(16.0).strong().color(tokens.on_surface));
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Hit the heart icon on any track so recommendations learn your taste.")
                                        .size(13.5)
                                        .color(tokens.on_surface_variant),
                                );
                                ui.add_space(12.0);
                                if m3_button(ui, "Explore Home", false, &tokens).clicked() {
                                    self.tab = NavTab::Home;
                                }
                            });
                        });
                } else {
                    for (i, t) in list.iter().enumerate() {
                        self.render_track_row_list(ui, t, &list, i, None, "LIKED SONGS");
                    }
                }
            }
            LibrarySubTab::History => {
                let list: Vec<TrackItem> = self.history_list.iter().cloned().map(stored_to_track).collect();
                if list.is_empty() {
                    Frame::NONE
                        .fill(tokens.surface_container)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::same(28))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("No play history yet").size(16.0).strong().color(tokens.on_surface));
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Songs and music videos you play will appear here automatically.")
                                        .size(13.5)
                                        .color(tokens.on_surface_variant),
                                );
                                ui.add_space(12.0);
                                if m3_button(ui, "Explore Home", false, &tokens).clicked() {
                                    self.tab = NavTab::Home;
                                }
                            });
                        });
                } else {
                    for (i, t) in list.iter().enumerate() {
                        self.render_track_row_list(ui, t, &list, i, None, "HISTORY");
                    }
                }
            }
            LibrarySubTab::Playlists => {
                ui.horizontal(|ui| {
                    Frame::NONE
                        .fill(tokens.surface_container_high)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .corner_radius(CornerRadius::same(19))
                        .inner_margin(Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.new_playlist_name)
                                    .frame(false)
                                    .hint_text("New playlist name...")
                                    .desired_width(240.0),
                            );
                        });
                    if m3_button(ui, "Create Playlist", true, &tokens).clicked()
                        && !self.new_playlist_name.trim().is_empty()
                    {
                        let name = self.new_playlist_name.trim().to_string();
                        self.new_playlist_name.clear();
                        if self.db.create_playlist(&name).is_ok() {
                            self.playlists = self.db.list_playlists().unwrap_or_default();
                        }
                    }
                });
                ui.add_space(14.0);
                let pls = self.playlists.clone();
                if pls.is_empty() {
                    Frame::NONE
                        .fill(tokens.surface_container)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::same(28))
                        .show(ui, |ui| {
                            ui.label(RichText::new("No local playlists yet. Create your first one above.").size(14.0).color(tokens.on_surface_variant));
                        });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for pl in &pls {
                            Frame::NONE
                                .fill(tokens.surface_container)
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.set_width(152.0);
                                        let (r, resp) = ui.allocate_exact_size(vec2(152.0, 152.0), Sense::click());
                                        let covers = if ui.is_rect_visible(r.expand(160.0)) {
                                            self.request_playlist_covers(&pl.cover_thumbnails)
                                        } else {
                                            Vec::new()
                                        };
                                        paint_playlist_cover(ui, r, 12.0, &covers, &tokens);
                                        ui.add_space(8.0);
                                        ui.label(RichText::new(truncate_str(&pl.name, 20)).size(14.0).strong());
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(format!("{} tracks", pl.track_count)).size(12.0).color(tokens.on_surface_variant));
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let del_btn = egui::Button::new(RichText::new("Delete").size(12.0).color(tokens.error))
                                                    .fill(tokens.surface_container_high)
                                                    .corner_radius(CornerRadius::same(12));
                                                if ui.add(del_btn).clicked() {
                                                    let _ = self.db.delete_playlist(pl.id);
                                                    self.playlists = self.db.list_playlists().unwrap_or_default();
                                                }
                                            });
                                        });
                                        if resp.clicked() {
                                            self.open_local_playlist(pl);
                                        }
                                    });
                                });
                        }
                    });
                }
            }
        }
    }

    fn render_download_row(
        &mut self,
        ui: &mut Ui,
        dl: &DownloadRecord,
        track: &TrackItem,
        queue_ctx: &[TrackItem],
        idx: usize,
        v_status: Option<&VerifiedDownload>,
    ) {
        let is_playing = self.current_track().is_some_and(|c| c.video_id == track.video_id);
        let tokens = self.tokens;
        let bg = if is_playing {
            tokens.secondary_container
        } else {
            tokens.surface_container
        };

        let outer_w = ui.available_width().max(240.0);
        let inner_w = (outer_w - 24.0).max(220.0);
        let right_reserve = 148.0 + if v_status.is_some() { 68.0 } else { 0.0 };

        let frame = Frame::NONE
            .fill(bg)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 8));

        let row_resp = frame.show(ui, |ui| {
            ui.set_width(inner_w);
            ui.allocate_ui_with_layout(vec2(inner_w, 46.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_height(46.0);
                let (art_rect, art_resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                let tex = if ui.is_rect_visible(art_rect.expand(160.0)) {
                    self.request_track_thumb(&dl.video_id, &dl.thumbnail, false).cloned()
                } else {
                    None
                };
                paint_artwork(ui, art_rect, 8.0, tex.as_ref(), &tokens);
                if dl.media_type == "video" {
                    let badge_rect = Rect::from_min_size(
                        art_rect.right_bottom() - vec2(18.0, 14.0),
                        vec2(16.0, 12.0),
                    );
                    ui.painter().rect_filled(badge_rect, 3.0, Color32::from_black_alpha(190));
                    paint_icon(ui.painter(), badge_rect.shrink(2.0), IconKind::Video, tokens.primary);
                }

                ui.add_space(6.0);
                let avail = (inner_w - 44.0 - right_reserve - 10.0).max(70.0);
                let title_col = if is_playing { tokens.primary } else { tokens.on_surface };
                let fmt_tag = if dl.media_type == "video" {
                    "MP4"
                } else if dl.mime_type.contains("webm") {
                    "OPUS"
                } else {
                    "M4A"
                };
                let size_mb = dl.size_bytes.max(0) as f64 / (1024.0 * 1024.0);
                let sub_text = format!("{} • {} • {:.1} MB", dl.artist, fmt_tag, size_mb);
                let text_area = ui.allocate_ui_with_layout(
                    vec2(avail, 42.0),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        ui.set_width(avail);
                        ui.set_max_width(avail);
                        ui.add(
                            egui::Label::new(RichText::new(&dl.title).size(14.0).strong().color(title_col))
                                .truncate()
                                .selectable(false),
                        );
                        ui.add(
                            egui::Label::new(RichText::new(&sub_text).size(12.0).color(tokens.on_surface_variant))
                                .truncate()
                                .selectable(false),
                        );
                    },
                );
                let text_resp = ui.interact(
                    text_area.response.rect,
                    ui.id().with(("dl_row", idx, &dl.video_id)),
                    Sense::click(),
                );

                let force_v = (dl.media_type == "video").then_some(true);
                if text_resp.clicked() || art_resp.clicked() {
                    self.play_track_from_source(
                        track.clone(),
                        Some(queue_ctx.to_vec()),
                        idx,
                        force_v,
                        Some("OFFLINE DOWNLOADS".into()),
                    );
                }
                if text_resp.secondary_clicked() || art_resp.secondary_clicked() {
                    self.action_track = Some(track.clone());
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, 28.0, IconKind::MoreVert, tokens.on_surface_variant, tokens.surface_container_high, "Options").clicked() {
                        self.action_track = Some(track.clone());
                    }
                    if icon_button(ui, 28.0, IconKind::Close, tokens.on_surface_variant, tokens.surface_container_high, "Delete offline file").clicked() {
                        self.remove_offline_download(&dl.video_id);
                    }
                    if icon_button(ui, 30.0, IconKind::Play, tokens.primary, tokens.surface_container_high, "Play offline").clicked() {
                        self.play_track_from_source(
                            track.clone(),
                            Some(queue_ctx.to_vec()),
                            idx,
                            force_v,
                            Some("OFFLINE DOWNLOADS".into()),
                        );
                    }
                    if !track.duration_text.is_empty() && track.duration_text != "0:00" {
                        ui.label(RichText::new(&track.duration_text).size(11.5).color(tokens.on_surface_variant));
                    }
                    if let Some(vs) = v_status {
                        let col = if vs.status == "ok" {
                            tokens.ok
                        } else if vs.status == "corrupt" {
                            tokens.warning
                        } else {
                            tokens.error
                        };
                        ui.label(RichText::new(vs.status.to_uppercase()).size(11.0).strong().color(col));
                    }
                });
            });
        });

        if row_resp.response.hovered() && !is_playing {
            ui.painter().rect_stroke(
                row_resp.response.rect,
                CornerRadius::same(12),
                Stroke::new(1.0_f32, tokens.outline_variant),
                egui::StrokeKind::Inside,
            );
        }
        ui.add_space(4.0);
    }

    fn render_downloads(&mut self, ui: &mut Ui) {
        let tokens = self.tokens;
        let dl_dir = self.cached_download_dir.clone();
        let audio_count = self.downloads.iter().filter(|d| d.media_type != "video").count();
        let video_count = self.downloads.iter().filter(|d| d.media_type == "video").count();
        let total_mb: f64 = self.downloads.iter().map(|d| d.size_bytes.max(0) as f64).sum::<f64>() / (1024.0 * 1024.0);

        ui.horizontal(|ui| {
            ui.label(RichText::new("Offline Downloads").size(26.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, 34.0, IconKind::Folder, tokens.on_surface, tokens.surface_container_high, "Open Download Folder").clicked() {
                    if let Ok(p) = self.db.get_download_dir() {
                        open_folder_in_explorer(&p);
                    }
                }
                if m3_button(ui, "Verify Offline Files", false, &tokens).clicked() {
                    self.verified_downloads = self.db.verify_downloads().ok();
                    self.notify("Offline integrity check finished");
                }
                if self.verified_downloads.as_ref().is_some_and(|v| v.iter().any(|x| !x.exists))
                    && m3_button(ui, "Clean Missing", true, &tokens).clicked()
                {
                    let removed = self.db.clean_missing_downloads().unwrap_or(0);
                    self.refresh_local_lists();
                    self.verified_downloads = self.db.verify_downloads().ok();
                    self.notify(format!("Cleaned {} missing records", removed));
                }
            });
        });
        ui.add_space(6.0);
        Frame::NONE
            .fill(tokens.surface_container)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(14, 9))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Folder: {}  •  {} Audio, {} Video MP4  •  {:.1} MB",
                        dl_dir, audio_count, video_count, total_mb
                    ))
                    .size(12.5)
                    .color(tokens.on_surface_variant),
                );
            });
        ui.add_space(12.0);

        ui.horizontal_wrapped(|ui| {
            for (tab, label) in [
                (DownloadsSubTab::All, "All Offline"),
                (DownloadsSubTab::Audio, "Audio Offline"),
                (DownloadsSubTab::Video, "Video Offline (MP4)"),
            ] {
                let active = self.dl_tab == tab;
                if m3_chip(ui, label, active, &tokens).clicked() {
                    self.dl_tab = tab;
                }
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Sort:").size(12.5).color(tokens.on_surface_variant));
            for (sort, label) in [
                (DownloadSort::Newest, "Terbaru"),
                (DownloadSort::Title, "Judul A-Z"),
                (DownloadSort::Size, "Terbesar"),
            ] {
                if m3_chip(ui, label, self.dl_sort == sort, &tokens).clicked() {
                    self.dl_sort = sort;
                }
            }
        });
        ui.add_space(14.0);

        let verify_map: HashMap<String, VerifiedDownload> = self
            .verified_downloads
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|v| (v.record.video_id.clone(), v))
            .collect();

        let mut filtered: Vec<DownloadRecord> = self
            .downloads
            .iter()
            .filter(|d| match self.dl_tab {
                DownloadsSubTab::All => true,
                DownloadsSubTab::Audio => d.media_type != "video",
                DownloadsSubTab::Video => d.media_type == "video",
            })
            .cloned()
            .collect();

        match self.dl_sort {
            DownloadSort::Newest => filtered.sort_by(|a, b| b.downloaded_at.cmp(&a.downloaded_at)),
            DownloadSort::Title => filtered.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
            DownloadSort::Size => filtered.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes)),
        }

        if filtered.is_empty() {
            Frame::NONE
                .fill(tokens.surface_container)
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("No offline files in this tab yet. Click Download or ⋮ on any track/video.")
                            .size(14.0)
                            .color(tokens.on_surface_variant),
                    );
                });
            return;
        }

        let as_tracks: Vec<TrackItem> = filtered
            .iter()
            .map(|d| TrackItem {
                video_id: d.video_id.clone(),
                title: d.title.clone(),
                artist: d.artist.clone(),
                artist_id: None,
                album: d.album.clone(),
                album_id: None,
                thumbnail: d.thumbnail.clone(),
                duration_secs: d.duration_secs,
                duration_text: fmt_secs(d.duration_secs),
                is_video: d.media_type == "video",
                is_autoplay: false,
            })
            .collect();

        if self.dl_tab == DownloadsSubTab::Video {
            ui.horizontal_wrapped(|ui| {
                for (i, d) in filtered.iter().enumerate() {
                    let v_status = verify_map.get(&d.video_id);
                    Frame::NONE
                        .fill(tokens.surface_container)
                        .corner_radius(CornerRadius::same(16))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(224.0);
                                let (r, resp) = ui.allocate_exact_size(vec2(224.0, 126.0), Sense::click());
                                let tex = if ui.is_rect_visible(r.expand(160.0)) {
                                    self.request_track_thumb(&d.video_id, &d.thumbnail, false).cloned()
                                } else {
                                    None
                                };
                                paint_artwork(ui, r, 10.0, tex.as_ref(), &tokens);
                                ui.add_space(8.0);
                                ui.label(RichText::new(truncate_str(&d.title, 26)).size(14.0).strong());
                                ui.label(
                                    RichText::new(format!(
                                        "{} • {:.1} MB",
                                        d.artist,
                                        d.size_bytes as f64 / (1024.0 * 1024.0)
                                    ))
                                    .size(12.0)
                                    .color(tokens.on_surface_variant),
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if let Some(vs) = v_status {
                                        let col = if vs.status == "ok" {
                                            tokens.ok
                                        } else if vs.status == "corrupt" {
                                            tokens.warning
                                        } else {
                                            tokens.error
                                        };
                                        ui.label(RichText::new(vs.status.to_uppercase()).size(11.5).strong().color(col));
                                    }
                                    if m3_button(ui, "Watch", true, &tokens).clicked() || resp.clicked() {
                                        self.play_track_from_source(
                                            as_tracks[i].clone(),
                                            Some(as_tracks.clone()),
                                            i,
                                            Some(true),
                                            Some("OFFLINE DOWNLOADS".into()),
                                        );
                                    }
                                    if m3_button(ui, "Delete", false, &tokens).clicked() {
                                        self.remove_offline_download(&d.video_id);
                                    }
                                });
                            });
                        });
                }
            });
        } else {
            for (i, d) in filtered.iter().enumerate() {
                self.render_download_row(
                    ui,
                    d,
                    &as_tracks[i],
                    &as_tracks,
                    i,
                    verify_map.get(&d.video_id),
                );
            }
        }
    }

    fn render_collection(&mut self, ui: &mut Ui) {
        let tokens = self.tokens;
        if self.collection_loading {
            ui.spinner();
            return;
        }
        let Some(col) = self.collection.clone() else {
            return;
        };

        let blend = |a: Color32, b: Color32, t: f32| -> Color32 {
            let inv = 1.0 - t;
            Color32::from_rgb(
                (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
                (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
                (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
            )
        };
        let hero_top = blend(tokens.surface, tokens.primary_container, 0.42);
        let hero_w = ui.available_width().max(360.0);
        let hero_h = 204.0_f32;
        let (hero_rect, _) = ui.allocate_exact_size(vec2(hero_w, hero_h), Sense::hover());
        let mut mesh = Mesh::default();
        mesh.colored_vertex(hero_rect.left_top(), hero_top);
        mesh.colored_vertex(hero_rect.right_top(), hero_top);
        mesh.colored_vertex(hero_rect.right_bottom(), tokens.surface);
        mesh.colored_vertex(hero_rect.left_bottom(), tokens.surface);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));

        let col_source = if self.local_playlist_id.is_some() {
            format!("PLAYLIST • {}", col.title)
        } else {
            format!("COLLECTION • {}", col.title)
        };
        let kind_badge = if self.local_playlist_id.is_some() {
            "LOCAL PLAYLIST"
        } else if col.browse_id.starts_with("UC") {
            "ARTIST"
        } else if col.browse_id.starts_with("MPREb_") {
            "ALBUM"
        } else {
            "PLAYLIST"
        };
        let total_secs: i64 = col.tracks.iter().map(|t| t.duration_secs.max(0)).sum();
        let meta_line = if !col.tracks.is_empty() && total_secs > 0 {
            let mins = total_secs / 60;
            if col.subtitle.is_empty() {
                format!("{} tracks • {} min", col.tracks.len(), mins)
            } else {
                format!("{} • {} tracks • {} min", col.subtitle, col.tracks.len(), mins)
            }
        } else {
            col.subtitle.clone()
        };

        let inner_hero = hero_rect.shrink2(vec2(16.0, 18.0));
        let mut hero_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_hero)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if let Some(pid) = self.local_playlist_id {
            let urls = self
                .playlists
                .iter()
                .find(|p| p.id == pid)
                .map(|p| p.cover_thumbnails.clone())
                .unwrap_or_default();
            let covers = self.request_playlist_covers(&urls);
            let (r, _) = hero_ui.allocate_exact_size(vec2(168.0, 168.0), Sense::hover());
            paint_playlist_cover(&mut hero_ui, r, 14.0, &covers, &tokens);
        } else {
            let tex = self.request_thumb(&col.thumbnail, true).cloned();
            artwork_box(&mut hero_ui, vec2(168.0, 168.0), 14.0, tex.as_ref(), &tokens);
        }
        hero_ui.add_space(20.0);
        hero_ui.vertical(|ui| {
            ui.label(
                RichText::new(kind_badge)
                    .size(11.0)
                    .strong()
                    .color(tokens.primary),
            );
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&col.title)
                        .size(28.0)
                        .strong()
                        .color(tokens.on_surface),
                )
                .truncate()
                .selectable(false),
            );
            if !meta_line.is_empty() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(meta_line)
                        .size(13.0)
                        .color(tokens.on_surface_variant),
                );
            }
            if !col.tracks.is_empty() {
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if fab_play_button(ui, 44.0, false, &tokens).clicked() {
                        self.shuffle = false;
                        self.play_track_from_source(
                            col.tracks[0].clone(),
                            Some(col.tracks.clone()),
                            0,
                            None,
                            Some(col_source.clone()),
                        );
                    }
                    ui.add_space(4.0);
                    if m3_button(ui, "Shuffle", false, &tokens).clicked() {
                        self.shuffle = true;
                        let start_idx = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| (d.subsec_nanos() as usize) % col.tracks.len())
                            .unwrap_or(0);
                        self.play_track_from_source(
                            col.tracks[start_idx].clone(),
                            Some(col.tracks.clone()),
                            start_idx,
                            None,
                            Some(col_source.clone()),
                        );
                    }
                });
            }
        });

        ui.add_space(10.0);
        if !col.tracks.is_empty() {
            let hdr_w = ui.available_width().max(220.0);
            ui.allocate_ui_with_layout(vec2(hdr_w, 22.0), Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(10.0);
                ui.allocate_ui_with_layout(vec2(28.0, 20.0), Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    ui.label(RichText::new("#").size(11.5).strong().color(tokens.on_surface_variant));
                });
                ui.add_space(6.0);
                ui.label(RichText::new("TITLE").size(11.5).strong().color(tokens.on_surface_variant));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(184.0 + if self.local_playlist_id.is_some() { 34.0 } else { 0.0 });
                    ui.label(RichText::new("TIME").size(11.5).strong().color(tokens.on_surface_variant));
                });
            });
            m3_setting_divider(ui, &tokens);
            for (i, t) in col.tracks.iter().enumerate() {
                self.render_track_row_numbered(
                    ui,
                    t,
                    &col.tracks,
                    i,
                    self.local_playlist_id,
                    &col_source,
                );
            }
        }

        for sec in &col.sections {
            ui.add_space(14.0);
            ui.label(RichText::new(&sec.title).size(17.0).strong());
            ui.add_space(6.0);
            ScrollArea::horizontal().id_salt(("col", &sec.title)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for item in &sec.items {
                        let round = matches!(item, HomeItem::Card(c) if c.card_type == "artist");
                        self.render_media_card(ui, item, 158.0, 138.0, round);
                    }
                });
            });
        }
    }

    fn render_settings(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let tokens = self.tokens;
        ui.label(RichText::new("Settings").size(26.0).strong().color(tokens.on_surface));
        ui.add_space(14.0);

        let card = |ui: &mut Ui, title: &str, body: &mut dyn FnMut(&mut Ui)| {
            Frame::NONE
                .fill(tokens.surface_container)
                .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                .corner_radius(CornerRadius::same(18))
                .inner_margin(Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(840.0));
                    ui.label(RichText::new(title).size(17.0).strong().color(tokens.on_surface));
                    ui.add_space(12.0);
                    body(ui);
                });
            ui.add_space(14.0);
        };

        let setting_toggle = |ui: &mut Ui, title: &str, desc: &str, val: &mut bool| -> bool {
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(14.5).strong().color(tokens.on_surface));
                    ui.label(RichText::new(desc).size(12.5).color(tokens.on_surface_variant));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if m3_switch(ui, val, &tokens).changed() {
                        changed = true;
                    }
                });
            });
            changed
        };

        // 1. Appearance & Efficiency
        let mut pure_black = self.settings.get("theme_mode").is_some_and(|v| v == "pure_black");
        let mut dyn_col = self.bool_setting("dynamic_color", true);
        let mut low_ram = self.bool_setting("low_ram_mode", true);
        let mut show_ed = self.bool_setting("show_editorial_playlists", false);

        card(ui, "Appearance & Efficiency", &mut |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Live RAM Working Set: {:.1} MB  •  {}",
                        self.live_ram_mb,
                        if low_ram { "Low-RAM Engine Active" } else { "Studio Engine Ready" }
                    ))
                    .size(12.5)
                    .strong()
                    .color(if low_ram { tokens.ok } else { tokens.primary }),
                );
            });
            ui.add_space(6.0);
            if setting_toggle(
                ui,
                "Pure Black AMOLED Surface",
                "Use true black (#000000) backgrounds for OLED contrast",
                &mut pure_black,
            ) {
                self.save_setting("theme_mode", if pure_black { "pure_black" } else { "dark" });
                self.rebuild_theme(ctx);
            }
            m3_setting_divider(ui, &tokens);
            if setting_toggle(
                ui,
                "Dynamic Color from Album Cover",
                "Adapt accent colors automatically to the current playing artwork",
                &mut dyn_col,
            ) {
                self.save_setting("dynamic_color", if dyn_col { "true" } else { "false" });
                self.rebuild_theme(ctx);
            }
            m3_setting_divider(ui, &tokens);
            if setting_toggle(
                ui,
                "Low-RAM Mode (Native Default)",
                "Caps cover cache (48 vs 240), downscales art (96px/320px), static 1-FPS progress bar, trims RAM on minimize",
                &mut low_ram,
            ) {
                self.save_setting("low_ram_mode", if low_ram { "true" } else { "false" });
                self.tex_cache.set_limit(if low_ram { 48 } else { 240 });
                self.apply_customization(ctx, true);
                if low_ram {
                    crate::mem::trim_working_set();
                }
                self.live_ram_mb = crate::mem::current_working_set_mb();
            }
            m3_setting_divider(ui, &tokens);
            if setting_toggle(
                ui,
                "Show YouTube Editorial Playlists on Home",
                "Include default YouTube Music mood and chart shelves on Home",
                &mut show_ed,
            ) {
                self.save_setting("show_editorial_playlists", if show_ed { "true" } else { "false" });
                self.refresh_home();
            }
        });

        // 1b. Customization Studio (locked 0-byte when Low-RAM Mode is ON)
        card(ui, "Customization Studio", &mut |ui| {
            if low_ram {
                Frame::NONE
                    .fill(tokens.surface_container_high)
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Locked while Low-RAM Mode is ON (0 bytes allocated for custom fonts/wallpapers).")
                                .size(13.0)
                                .color(tokens.on_surface_variant),
                        );
                        ui.add_space(8.0);
                        if m3_button(ui, "Unlock Studio (Disable Low-RAM)", true, &tokens).clicked() {
                            self.save_setting("low_ram_mode", "false");
                            self.tex_cache.set_limit(240);
                            self.apply_customization(ctx, true);
                            self.notify("Customization Studio unlocked");
                        }
                    });
                return;
            }

            let cur_font = self
                .settings
                .get("font_family")
                .cloned()
                .unwrap_or_else(|| "Segoe UI".into());
            ui.label(RichText::new("Font Family").size(14.0).strong());
            ui.add_space(6.0);
            let default_font_label = if cfg!(target_os = "windows") {
                "Segoe UI"
            } else {
                "System"
            };
            ui.horizontal_wrapped(|ui| {
                for fam in [default_font_label, "Arial", "Calibri", "Consolas", "Georgia", "Custom"] {
                    let selected = if fam == default_font_label {
                        cur_font == "Segoe UI" || cur_font == "System"
                    } else {
                        cur_font == fam
                    };
                    if m3_chip(ui, fam, selected, &tokens).clicked() {
                        self.save_setting("font_family", fam);
                        self.apply_customization(ctx, true);
                    }
                }
            });
            if cur_font == "Custom" {
                let font_hint = if cfg!(target_os = "windows") {
                    "C:\\Windows\\Fonts\\yourfont.ttf"
                } else {
                    "/usr/share/fonts/yourfont.ttf"
                };
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    Frame::NONE
                        .fill(tokens.surface_container_high)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.custom_font_input)
                                    .frame(false)
                                    .hint_text(font_hint)
                                    .desired_width(320.0),
                            );
                        });
                    if m3_button(ui, "Apply Font", true, &tokens).clicked() {
                        let p = self.custom_font_input.trim().to_string();
                        self.save_setting("custom_font_path", &p);
                        self.apply_customization(ctx, true);
                    }
                });
            }
            m3_setting_divider(ui, &tokens);

            let cur_scale = self
                .settings
                .get("font_scale")
                .cloned()
                .unwrap_or_else(|| "1.0".into());
            ui.label(RichText::new("Font Size").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (val, lbl) in [
                    ("0.9", "Compact (90%)"),
                    ("1.0", "Default (100%)"),
                    ("1.1", "Large (110%)"),
                    ("1.2", "XL (120%)"),
                ] {
                    if m3_chip(ui, lbl, cur_scale == val, &tokens).clicked() {
                        self.save_setting("font_scale", val);
                        self.rebuild_theme(ctx);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            let cur_density = self
                .settings
                .get("ui_density")
                .cloned()
                .unwrap_or_else(|| "comfortable".into());
            ui.label(RichText::new("UI Density").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (val, lbl) in [
                    ("compact", "Compact"),
                    ("comfortable", "Comfortable"),
                    ("spacious", "Spacious"),
                ] {
                    if m3_chip(ui, lbl, cur_density == val, &tokens).clicked() {
                        self.save_setting("ui_density", val);
                        self.rebuild_theme(ctx);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            let cur_bg = self
                .settings
                .get("bg_style")
                .cloned()
                .unwrap_or_else(|| "solid".into());
            ui.label(RichText::new("Background Style").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (val, lbl) in [
                    ("solid", "Solid Dark"),
                    ("pure_black", "Pure Black OLED"),
                    ("dynamic", "Dynamic Ambient"),
                    ("wallpaper", "Custom Wallpaper"),
                ] {
                    if m3_chip(ui, lbl, cur_bg == val, &tokens).clicked() {
                        self.save_setting("bg_style", val);
                        self.apply_customization(ctx, false);
                    }
                }
            });
            if cur_bg == "wallpaper" {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    Frame::NONE
                        .fill(tokens.surface_container_high)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.wallpaper_path_input)
                                    .frame(false)
                                    .hint_text("Path to .jpg / .png wallpaper")
                                    .desired_width(320.0),
                            );
                        });
                    if m3_button(ui, "Load", true, &tokens).clicked() {
                        let p = self.wallpaper_path_input.trim().to_string();
                        self.save_setting("wallpaper_path", &p);
                        self.apply_customization(ctx, false);
                    }
                });
                let mut dim = self
                    .settings
                    .get("wallpaper_dim")
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or(0.75)
                    .clamp(0.50, 0.92);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Wallpaper Dimming: {:.0}%", dim * 100.0)).size(12.5));
                    if ui.add(egui::Slider::new(&mut dim, 0.50..=0.92).show_value(false)).changed() {
                        self.save_setting("wallpaper_dim", &format!("{:.2}", dim));
                    }
                });
            }
            m3_setting_divider(ui, &tokens);

            let cur_accent = self
                .settings
                .get("accent_preset")
                .cloned()
                .unwrap_or_else(|| "dynamic".into());
            ui.label(RichText::new("Accent Color Preset").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (id, lbl, _) in ACCENT_PRESETS {
                    if m3_chip(ui, lbl, cur_accent == *id, &tokens).clicked() {
                        self.save_setting("accent_preset", id);
                        self.rebuild_theme(ctx);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            let cur_bar = self
                .settings
                .get("bar_style")
                .cloned()
                .unwrap_or_else(|| "wavy".into());
            ui.label(RichText::new("Progress Bar Track Style").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (val, lbl) in [
                    ("wavy", "Wavy"),
                    ("flat", "Flat"),
                    ("pill", "Pill"),
                    ("segmented", "Segmented"),
                ] {
                    if m3_chip(ui, lbl, cur_bar == val, &tokens).clicked() {
                        self.save_setting("bar_style", val);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            let cur_thumb = self
                .settings
                .get("thumb_style")
                .cloned()
                .unwrap_or_else(|| "dot".into());
            ui.label(RichText::new("Seek Handle / Thumb Style").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (val, lbl) in [
                    ("dot", "Dot"),
                    ("bar", "Bar"),
                    ("pill", "Pill"),
                    ("hidden", "Hidden (Hover)"),
                ] {
                    if m3_chip(ui, lbl, cur_thumb == val, &tokens).clicked() {
                        self.save_setting("thumb_style", val);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            if m3_button(ui, "Reset Studio to Default", false, &tokens).clicked() {
                for (k, v) in [
                    ("font_family", "Segoe UI"),
                    ("custom_font_path", ""),
                    ("font_scale", "1.0"),
                    ("ui_density", "comfortable"),
                    ("bg_style", "solid"),
                    ("wallpaper_path", ""),
                    ("wallpaper_dim", "0.75"),
                    ("accent_preset", "dynamic"),
                    ("bar_style", "wavy"),
                    ("thumb_style", "dot"),
                ] {
                    self.save_setting(k, v);
                }
                self.custom_font_input.clear();
                self.wallpaper_path_input.clear();
                self.apply_customization(ctx, true);
                self.notify("Customization Studio reset to defaults");
            }
        });

        // 2. Playback, Video, Autoplay & 5-Band EQ
        let mut autoplay = self.bool_setting("autoplay_enabled", true);
        let quality = self.settings.get("audio_quality").cloned().unwrap_or_else(|| "high".into());
        let def_video = self.settings.get("default_video_mode").cloned().unwrap_or_else(|| "auto".into());
        card(ui, "Playback, Video & 5-Band Real-Time Equalizer", &mut |ui| {
            if setting_toggle(
                ui,
                "Autoplay / Auto Up Next (Lagu Luar)",
                "Automatically queue related songs based on your taste when queue ends",
                &mut autoplay,
            ) {
                self.save_setting("autoplay_enabled", if autoplay { "true" } else { "false" });
            }
            m3_setting_divider(ui, &tokens);

            ui.label(RichText::new("Audio Output Device (Headset / Speaker)").size(14.0).strong());
            let active_dev = self
                .audio
                .active_device_name()
                .unwrap_or_else(|| "System Default".into());
            let pref_dev = self.audio.preferred_device_name();
            ui.label(
                RichText::new(format!("Active: {} (auto-switches when headset connects)", active_dev))
                    .size(12.5)
                    .color(tokens.on_surface_variant),
            );
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if m3_chip(ui, "System Default (Auto-Switch)", pref_dev.is_none(), &tokens).clicked() {
                    self.save_setting("audio_output_device", "");
                    match self.audio.set_preferred_device(None) {
                        Ok(dev) => self.notify(format!(
                            "Audio output: {}",
                            dev.unwrap_or_else(|| "System Default".into())
                        )),
                        Err(e) => self.notify(format!("Audio switch error: {}", e)),
                    }
                }
                for dev_name in self.audio_devices.clone() {
                    let selected = pref_dev.as_deref() == Some(dev_name.as_str());
                    if m3_chip(ui, &dev_name, selected, &tokens).clicked() {
                        self.save_setting("audio_output_device", &dev_name);
                        match self.audio.set_preferred_device(Some(dev_name.clone())) {
                            Ok(dev) => self.notify(format!(
                                "Audio output: {}",
                                dev.unwrap_or(dev_name)
                            )),
                            Err(e) => self.notify(format!("Audio switch error: {}", e)),
                        }
                    }
                }
                if m3_button(ui, "Refresh Devices", false, &tokens).clicked() {
                    let tx_dev = self.tx.clone();
                    let pref = self.audio.preferred_device_name();
                    self.rt.spawn_blocking(move || {
                        let list = AudioEngine::list_output_devices();
                        let _ = tx_dev.send(BgEvent::AudioDevicesListed(list));
                        let target = audio::probe_target_device_name(pref.as_deref());
                        let _ = tx_dev.send(BgEvent::AudioDeviceProbed { target });
                    });
                    self.notify("Scanning audio devices...");
                }
            });
            m3_setting_divider(ui, &tokens);

            ui.label(RichText::new("Audio Streaming Quality").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (q, lbl) in [("high", "High (Opus / AAC)"), ("low", "Data Saver")] {
                    if m3_chip(ui, lbl, quality == q, &tokens).clicked() {
                        self.save_setting("audio_quality", q);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            ui.label(RichText::new("Video Playback Mode").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (m, lbl) in [("auto", "Prioritize Video (MP4)"), ("audio_only", "Audio Only")] {
                    if m3_chip(ui, lbl, def_video == m, &tokens).clicked() {
                        self.save_setting("default_video_mode", m);
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            let vq = self
                .settings
                .get("video_quality")
                .cloned()
                .unwrap_or_else(|| "auto".into());
            ui.label(RichText::new("Video Quality (CPU / Fan Control)").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (q, lbl) in [
                    ("auto", "Auto (Default)"),
                    ("144", "144p (Ultra Eco)"),
                    ("360", "360p (Eco)"),
                    ("480", "480p (Balanced)"),
                    ("720", "720p (HD)"),
                ] {
                    if m3_chip(ui, lbl, vq == q, &tokens).clicked() {
                        self.save_setting("video_quality", q);
                        if self.video_mode {
                            self.start_current_track_inner(true, Some(true));
                        }
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            ui.label(RichText::new("Sleep Timer").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (mins, lbl) in [(0, "Off"), (15, "15m"), (30, "30m"), (45, "45m"), (60, "60m")] {
                    if m3_chip(ui, lbl, self.sleep_mins_label == mins, &tokens).clicked() {
                        self.sleep_mins_label = mins;
                        self.sleep_until = if mins == 0 {
                            None
                        } else {
                            Some(Instant::now() + Duration::from_secs(mins * 60))
                        };
                    }
                }
            });
            m3_setting_divider(ui, &tokens);

            ui.label(RichText::new("Equalizer Presets").size(14.0).strong());
            ui.add_space(6.0);
            let presets: [(&str, [f32; 5]); 5] = [
                ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0]),
                ("Bass Boost", [6.0, 4.0, 0.0, -1.0, 0.0]),
                ("Vocal", [-2.0, 1.0, 4.0, 3.0, 1.0]),
                ("Electronic", [5.0, 2.0, -1.0, 3.0, 5.0]),
                ("Acoustic", [2.0, 1.0, 2.0, 2.0, 3.0]),
            ];
            ui.horizontal_wrapped(|ui| {
                for (name, vals) in presets {
                    let active = self
                        .eq_gains
                        .iter()
                        .zip(vals.iter())
                        .all(|(a, b)| (a - b).abs() < 0.05);
                    if m3_chip(ui, name, active, &tokens).clicked() {
                        self.eq_gains = vals;
                        self.audio.set_eq_gains(&vals);
                        if let Ok(json) = serde_json::to_string(&vals) {
                            self.save_setting("eq_gains", &json);
                        }
                    }
                }
            });
            ui.add_space(10.0);

            let mut changed = false;
            Frame::NONE
                .fill(tokens.surface_container_low)
                .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.columns(5, |cols| {
                        for (idx, lbl) in EQ_LABELS.iter().enumerate() {
                            cols[idx].vertical_centered(|ui| {
                                ui.label(RichText::new(*lbl).size(12.0).color(tokens.on_surface_variant));
                                ui.add_space(4.0);
                                if ui.add(egui::Slider::new(&mut self.eq_gains[idx], -10.0..=10.0).vertical().step_by(0.5)).changed() {
                                    changed = true;
                                }
                                ui.add_space(4.0);
                                ui.label(RichText::new(format!("{:+.0} dB", self.eq_gains[idx])).size(12.0).strong());
                            });
                        }
                    });
                });
            if changed {
                self.audio.set_eq_gains(&self.eq_gains);
                if let Ok(json) = serde_json::to_string(&self.eq_gains) {
                    self.save_setting("eq_gains", &json);
                }
            }
        });

        // 3. Downloads & Offline Storage
        card(ui, "Downloads & Offline Storage", &mut |ui| {
            ui.label(RichText::new("Download Folder").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                Frame::NONE
                    .fill(tokens.surface_container_high)
                    .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                    .corner_radius(CornerRadius::same(19))
                    .inner_margin(Margin::symmetric(14, 7))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.download_dir_input)
                                .frame(false)
                                .desired_width(380.0),
                        );
                    });
                if m3_button(ui, "Save Folder", true, &tokens).clicked() {
                    let clean = self.download_dir_input.trim().to_string();
                    if !clean.is_empty() {
                        self.save_setting("download_dir", &clean);
                        if let Ok(p) = self.db.get_download_dir() {
                            self.cached_download_dir = p.to_string_lossy().to_string();
                        }
                        self.notify("Download folder updated");
                    }
                }
                if m3_button(ui, "Open Folder", false, &tokens).clicked() {
                    if let Ok(p) = self.db.get_download_dir() {
                        open_folder_in_explorer(&p);
                    }
                }
            });
            ui.add_space(10.0);
            if m3_button(ui, "Verify Offline Files Now", false, &tokens).clicked() {
                self.verified_downloads = self.db.verify_downloads().ok();
                self.tab = NavTab::Downloads;
            }
        });

        // 4. Taste Profile & Account
        card(ui, "Taste Profile & Account", &mut |ui| {
            ui.label(
                RichText::new(format!(
                    "Likes: {}  •  Total Plays: {}",
                    self.cached_taste_counts.0, self.cached_taste_counts.1
                ))
                .size(14.0),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if m3_button(ui, "Reset Dislikes", false, &tokens).clicked() {
                    let _ = self.db.clear_dislikes();
                    self.notify("Dislikes cleared");
                }
                if m3_button(ui, "Clear History", false, &tokens).clicked() {
                    let _ = self.db.clear_history();
                    self.history_list.clear();
                    self.cached_taste_counts.1 = 0;
                    self.notify("History cleared");
                }
            });
            m3_setting_divider(ui, &tokens);

            let region = self
                .settings
                .get("music_region")
                .cloned()
                .unwrap_or_else(|| "GLOBAL".into());
            ui.label(RichText::new("Music Region (Discovery & Charts)").size(14.0).strong());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for (code, lbl) in [
                    ("GLOBAL", "Global"),
                    ("ID", "Indonesia"),
                    ("US", "US"),
                    ("JP", "Japan"),
                    ("KR", "Korea"),
                    ("GB", "UK"),
                ] {
                    if m3_chip(ui, lbl, region == code, &tokens).clicked() {
                        self.save_setting("music_region", code);
                        self.innertube.set_region(code);
                        self.refresh_home();
                        self.notify(format!("Region set to {}", lbl));
                    }
                }
            });
            m3_setting_divider(ui, &tokens);
            ui.label(RichText::new("Optional YouTube Music Cookie").size(14.0).strong());
            ui.label(
                RichText::new("Paste your browser cookie header if you want personalized YouTube Music library access")
                    .size(12.5)
                    .color(tokens.on_surface_variant),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                Frame::NONE
                    .fill(tokens.surface_container_high)
                    .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                    .corner_radius(CornerRadius::same(19))
                    .inner_margin(Margin::symmetric(14, 7))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cookie_input)
                                .frame(false)
                                .password(true)
                                .desired_width(380.0),
                        );
                    });
                if m3_button(ui, "Save Cookie", true, &tokens).clicked() {
                    let val = self.cookie_input.trim().to_string();
                    self.save_setting("yt_cookie", &val);
                    self.refresh_home();
                    self.notify("Cookie saved");
                }
            });
        });

        // 5. Updates & About
        let mut auto_update = self.bool_setting("auto_check_updates", true);
        card(ui, "Updates & About", &mut |ui| {
            ui.label(
                RichText::new(format!(
                    "Morible Desktop v{}  •  100% Pure Rust",
                    updater::display_version(CURRENT_VERSION)
                ))
                .size(14.0)
                .strong()
                .color(tokens.on_surface),
            );
            ui.add_space(6.0);
            if setting_toggle(
                ui,
                "Check for updates on startup",
                "Fetch the latest Desktop release info from GitHub Releases automatically",
                &mut auto_update,
            ) {
                self.save_setting("auto_check_updates", if auto_update { "true" } else { "false" });
            }
            m3_setting_divider(ui, &tokens);

            ui.horizontal_wrapped(|ui| {
                if self.update_checking {
                    ui.spinner();
                    ui.label(
                        RichText::new("Checking...")
                            .size(13.0)
                            .color(tokens.on_surface_variant),
                    );
                } else if m3_button(ui, "Check for Updates", true, &tokens).clicked() {
                    self.check_for_updates(true);
                }
                if m3_button(ui, "Open GitHub Releases", false, &tokens).clicked() {
                    updater::open_url_in_browser(RELEASES_PAGE_URL);
                }
                if m3_button(ui, "Report Bug on GitHub", false, &tokens).clicked() {
                    let url = build_github_bug_report_url(&self.current_diagnostics());
                    updater::open_url_in_browser(&url);
                }
                if m3_button(ui, "Copy Diagnostics", false, &tokens).clicked() {
                    ctx.copy_text(self.current_diagnostics());
                    self.notify("Diagnostic info copied (no personal data included)");
                }
            });

            if let Some(status) = &self.update_status {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(status)
                        .size(12.5)
                        .color(tokens.on_surface_variant),
                );
            }

            if let Some(info) = self.available_update.clone() {
                ui.add_space(10.0);
                Frame::NONE
                    .fill(tokens.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, tokens.primary))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("{} ({})", info.name, info.tag))
                                .size(14.5)
                                .strong()
                                .color(tokens.primary),
                        );
                        if let Some(asset_name) = &info.asset_name {
                            let mb = info.asset_size as f64 / (1024.0 * 1024.0);
                            let date = info.published_at.split('T').next().unwrap_or("").trim();
                            let meta = if date.is_empty() {
                                format!("Package: {} ({:.1} MB)", asset_name, mb)
                            } else {
                                format!("Package: {} ({:.1} MB)  •  {}", asset_name, mb, date)
                            };
                            ui.label(
                                RichText::new(meta)
                                    .size(12.0)
                                    .color(tokens.on_surface_variant),
                            );
                        }
                        if !info.body.trim().is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(truncate_str(info.body.trim(), 500))
                                    .size(12.5)
                                    .color(tokens.on_surface_variant),
                            );
                        }
                        ui.add_space(10.0);
                        if self.update_downloading {
                            let (done, total) = self
                                .update_progress
                                .lock()
                                .map(|g| *g)
                                .unwrap_or((0, 0));
                            let frac = if total > 0 {
                                (done as f32 / total as f32).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let text = if total > 0 {
                                format!(
                                    "{:.1} / {:.1} MB ({:.0}%)",
                                    done as f64 / (1024.0 * 1024.0),
                                    total as f64 / (1024.0 * 1024.0),
                                    frac * 100.0
                                )
                            } else {
                                format!("{:.1} MB downloaded...", done as f64 / (1024.0 * 1024.0))
                            };
                            ui.add(egui::ProgressBar::new(frac).text(text).desired_width(360.0));
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                if info.download_url.is_some()
                                    && m3_button(ui, "Download & Install Update", true, &tokens).clicked()
                                {
                                    self.start_update_download(info.clone());
                                }
                                if m3_button(ui, "Open Release Page", false, &tokens).clicked() {
                                    updater::open_url_in_browser(&info.html_url);
                                }
                            });
                        }
                    });
            }

            if let Some(saved) = self.downloaded_update_path.clone() {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Saved to: {}", saved.display()))
                            .size(12.0)
                            .color(tokens.on_surface_variant),
                    );
                    if m3_button(ui, "Open Folder", false, &tokens).clicked() {
                        if let Some(dir) = saved.parent() {
                            open_folder_in_explorer(dir);
                        }
                    }
                });
            }
        });
    }

    fn render_mini_player(&mut self, ctx: &egui::Context) {
        let tokens = self.tokens;
        egui::TopBottomPanel::bottom("mini_player")
            .exact_height(90.0)
            .frame(
                Frame::NONE
                    .fill(tokens.surface_container_low)
                    .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ctx, |ui| {
                let cur_track = self.current_track().cloned();
                let playing = self.audio.is_playing();
                let pos_secs = self.audio.position().as_secs_f32();
                let dur_secs = self
                    .audio
                    .duration()
                    .map(|d| d.as_secs_f32())
                    .filter(|&s| s > 0.0)
                    .unwrap_or_else(|| cur_track.as_ref().map(|t| t.duration_secs.max(0) as f32).unwrap_or(0.0));
                let load_pct = self.stream_load_pct.load(Ordering::Relaxed);

                let total_w = ui.available_width();
                let left_w = 248.0_f32;
                let right_w = 310.0_f32;
                let center_w = (total_w - left_w - right_w - 20.0).max(200.0);

                ui.horizontal_centered(|ui| {
                    // Left: Artwork or Live Video Preview + Title
                    ui.allocate_ui_with_layout(vec2(left_w, 64.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(left_w);
                        ui.set_max_width(left_w);
                        let (art_sz, art_r) = if self.video_mode && self.video_tex.is_some() {
                            (vec2(82.0, 48.0), 8.0)
                        } else {
                            (vec2(52.0, 52.0), 10.0)
                        };
                        let r = if self.video_mode {
                            if let Some(ref vtex) = self.video_tex {
                                let (rect, _) = ui.allocate_exact_size(art_sz, Sense::hover());
                                ui.painter().rect_filled(rect, art_r, Color32::BLACK);
                                egui::Image::from_texture(vtex)
                                    .fit_to_exact_size(rect.size())
                                    .corner_radius(CornerRadius::same(art_r as u8))
                                    .paint_at(ui, rect);
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(art_r as u8),
                                    Stroke::new(1.0_f32, tokens.outline_variant),
                                    egui::StrokeKind::Inside,
                                );
                                rect
                            } else {
                                let tex = cur_track
                                    .as_ref()
                                    .and_then(|t| self.request_thumb(&t.thumbnail, false))
                                    .cloned();
                                artwork_box(ui, art_sz, art_r, tex.as_ref(), &tokens)
                            }
                        } else {
                            let tex = cur_track
                                .as_ref()
                                .and_then(|t| self.request_track_thumb(&t.video_id, &t.thumbnail, false))
                                .cloned();
                            artwork_box(ui, art_sz, art_r, tex.as_ref(), &tokens)
                        };
                        let meta_resp = ui.interact(r, ui.id().with("mini_art"), Sense::click());
                        let meta_w = (left_w - art_sz.x - 12.0).max(110.0);
                        let mut open_np = meta_resp.clicked() && cur_track.is_some();
                        let mut open_art: Option<(String, Option<String>)> = None;
                        ui.allocate_ui_with_layout(vec2(meta_w, 46.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_max_width(meta_w);
                            let title = cur_track.as_ref().map(|t| t.title.as_str()).unwrap_or("Nothing playing");
                            let title_resp = ui.add(
                                egui::Label::new(RichText::new(title).strong().size(13.5))
                                    .truncate()
                                    .selectable(false)
                                    .sense(Sense::click()),
                            );
                            if title_resp.clicked() && cur_track.is_some() {
                                open_np = true;
                            }
                            let (sub_buf, sub_col, can_artist) = if self.media_loading {
                                (format!("Buffering {}%...", load_pct), tokens.primary, false)
                            } else if self.media_error.is_some() {
                                ("Playback failed (hover for details)".to_string(), tokens.error, false)
                            } else if let Some(t) = cur_track.as_ref() {
                                let valid = !crate::innertube::clean_primary_artist_name(&t.artist).is_empty();
                                (t.artist.clone(), tokens.on_surface_variant, valid)
                            } else {
                                ("Pick a song or video".to_string(), tokens.on_surface_variant, false)
                            };
                            let sub_hover = can_artist
                                && ui.rect_contains_pointer(Rect::from_min_size(
                                    ui.cursor().min,
                                    vec2(meta_w, 18.0),
                                ));
                            let sub_rich = if sub_hover {
                                RichText::new(sub_buf).size(12.0).color(tokens.primary).underline()
                            } else {
                                RichText::new(sub_buf).size(12.0).color(sub_col)
                            };
                            let mut sub_lbl = ui.add(
                                egui::Label::new(sub_rich)
                                    .truncate()
                                    .selectable(false)
                                    .sense(Sense::click()),
                            );
                            if can_artist {
                                sub_lbl = sub_lbl.on_hover_cursor(egui::CursorIcon::PointingHand);
                                if sub_lbl.clicked() {
                                    if let Some(t) = cur_track.as_ref() {
                                        open_art = Some((t.artist.clone(), t.artist_id.clone()));
                                    }
                                }
                            } else if sub_lbl.clicked() && cur_track.is_some() {
                                open_np = true;
                            }
                            if !self.media_loading {
                                if let Some(ref err) = self.media_error {
                                    sub_lbl.on_hover_text(err);
                                }
                            }
                        });
                        if let Some((aname, aid)) = open_art {
                            self.open_artist(aname, aid);
                        } else if open_np {
                            self.np_open = !self.np_open;
                        }
                    });

                    // Center: Controls + Wavy Slider (strictly bounded within center_w)
                    ui.allocate_ui_with_layout(vec2(center_w, 68.0), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_width(center_w);
                        ui.set_max_width(center_w);
                        ui.allocate_ui_with_layout(vec2(center_w, 38.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_height(38.0);
                            let gap = ui.spacing().item_spacing.x;
                            let group_w = 30.0 * 4.0 + 38.0 + gap * 4.0;
                            ui.add_space(((center_w - group_w) * 0.5).max(0.0));
                            let sh_col = if self.shuffle { tokens.primary } else { tokens.on_surface_variant };
                            let sh_tip = if self.shuffle { "Shuffle: On" } else { "Shuffle: Off" };
                            if icon_button(ui, 30.0, IconKind::Shuffle, sh_col, tokens.surface_container_high, sh_tip).clicked() {
                                self.toggle_shuffle();
                            }
                            if icon_button(ui, 30.0, IconKind::Prev, tokens.on_surface, tokens.surface_container_high, "Previous Track").clicked() {
                                self.play_prev();
                            }
                            if fab_play_button(ui, 38.0, playing, &tokens).clicked() {
                                self.audio.toggle_pause();
                            }
                            if icon_button(ui, 30.0, IconKind::Next, tokens.on_surface, tokens.surface_container_high, "Next Track").clicked() {
                                self.play_next();
                            }
                            let rp_col = if self.repeat != RepeatMode::Off { tokens.primary } else { tokens.on_surface_variant };
                            let rp_icon = if self.repeat == RepeatMode::One { IconKind::RepeatOne } else { IconKind::Repeat };
                            let rp_tip = match self.repeat {
                                RepeatMode::Off => "Repeat: Off",
                                RepeatMode::All => "Repeat: All (Playlist)",
                                RepeatMode::One => "Repeat: 1 Song",
                            };
                            if icon_button(ui, 30.0, rp_icon, rp_col, tokens.surface_container_high, rp_tip).clicked() {
                                self.repeat = match self.repeat {
                                    RepeatMode::Off => RepeatMode::All,
                                    RepeatMode::All => RepeatMode::One,
                                    RepeatMode::One => RepeatMode::Off,
                                };
                                self.sync_autoplay_queue_policy();
                            }
                        });
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            let display_pos = self
                                .mini_scrub_preview
                                .map(|r| r * dur_secs)
                                .unwrap_or(pos_secs);
                            ui.allocate_ui_with_layout(vec2(36.0, 18.0), Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(fmt_secs(display_pos as i64)).size(11.0).color(tokens.on_surface_variant));
                            });
                            let ratio = if dur_secs > 0.0 { pos_secs / dur_secs } else { 0.0 };
                            let sw = (center_w - 92.0).max(80.0);
                            let low_ram = self.bool_setting("low_ram_mode", true);
                            let bar_st = parse_bar_style(
                                self.settings.get("bar_style").map(String::as_str).unwrap_or("wavy"),
                                low_ram,
                            );
                            let thumb_st = parse_thumb_style(
                                self.settings.get("thumb_style").map(String::as_str).unwrap_or("dot"),
                                low_ram,
                            );
                            if let Some(new_r) = wavy_slider(
                                ui,
                                sw,
                                18.0,
                                ratio,
                                dur_secs,
                                playing,
                                self.wave_phase,
                                &mut self.mini_scrub_preview,
                                bar_st,
                                thumb_st,
                                &tokens,
                            ) {
                                if dur_secs > 0.0 {
                                    let target = Duration::from_secs_f32(new_r * dur_secs);
                                    let _ = self.audio.seek(target);
                                    self.video.seek(target);
                                }
                            }
                            ui.allocate_ui_with_layout(vec2(36.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                                ui.label(RichText::new(fmt_secs(dur_secs as i64)).size(11.0).color(tokens.on_surface_variant));
                            });
                        });
                    });

                    // Right: Quick actions
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, 30.0, IconKind::Expand, tokens.on_surface_variant, tokens.surface_container_high, "Open Now Playing").clicked() {
                            self.np_open = !self.np_open;
                        }
                        if m3_volume_slider(ui, &mut self.volume, 88.0, &tokens) {
                            self.audio.set_volume(self.volume);
                            self.volume_dirty = true;
                        }
                        let vol_r = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover()).0;
                        paint_icon(ui.painter(), vol_r, IconKind::Volume, tokens.on_surface_variant);
                        ui.interact(vol_r, ui.id().with("mini_vol_icon"), Sense::hover())
                            .on_hover_text(format!("Volume: {:.0}%", self.volume * 100.0));
                        if let Some(t) = cur_track.as_ref() {
                            if icon_button(ui, 28.0, IconKind::Queue, tokens.on_surface_variant, tokens.surface_container_high, "Up Next Queue (Q)").clicked() {
                                self.np_open = true;
                                self.np_right_tab = NpRightTab::Queue;
                            }
                            if icon_button(ui, 28.0, IconKind::Lyrics, tokens.on_surface_variant, tokens.surface_container_high, "Synced Lyrics").clicked() {
                                self.np_open = true;
                                self.np_right_tab = NpRightTab::Lyrics;
                            }
                            if icon_button(ui, 28.0, IconKind::MoreVert, tokens.on_surface_variant, tokens.surface_container_high, "Track Options").clicked() {
                                self.action_track = Some(t.clone());
                            }
                            let liked = self.liked_ids.contains(&t.video_id);
                            let heart_tip = if liked {
                                "Liked — click to remove"
                            } else {
                                "Add to Liked Songs"
                            };
                            if icon_button(ui, 28.0, if liked { IconKind::Heart } else { IconKind::HeartOutline }, if liked { tokens.primary } else { tokens.on_surface_variant }, tokens.surface_container_high, heart_tip).clicked() {
                                self.toggle_like(t);
                            }
                        }
                    });
                });
            });
    }

    fn render_now_playing(&mut self, ctx: &egui::Context) {
        let tokens = self.tokens;
        let Some(track) = self.current_track().cloned() else {
            self.np_open = false;
            return;
        };
        let playing = self.audio.is_playing();
        let pos_secs = self.audio.position().as_secs_f32();
        let dur_secs = self
            .audio
            .duration()
            .map(|d| d.as_secs_f32())
            .filter(|&s| s > 0.0)
            .unwrap_or(track.duration_secs.max(0) as f32);

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(tokens.np_grad_bottom).inner_margin(Margin::same(22)))
            .show(ctx, |ui| {
                let pr = ui.clip_rect();
                let mut mesh = Mesh::default();
                mesh.colored_vertex(pr.left_top(), tokens.np_grad_top);
                mesh.colored_vertex(pr.right_top(), tokens.np_grad_top);
                mesh.colored_vertex(pr.right_bottom(), tokens.np_grad_bottom);
                mesh.colored_vertex(pr.left_bottom(), tokens.np_grad_bottom);
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                ui.painter().add(mesh);
                // Top Bar (fixed height row so Back, chips, download pills, and MoreVert stay dead-center and never clip)
                let top_w = ui.available_width().max(320.0);
                ui.allocate_ui_with_layout(vec2(top_w, 38.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_height(38.0);
                    if icon_button(ui, 32.0, IconKind::Back, tokens.on_surface, tokens.surface_container_high, "Close Now Playing (Esc)").clicked() {
                        self.np_open = false;
                        self.video_fullscreen = false;
                    }
                    ui.label(RichText::new("Now Playing").size(15.0).strong().color(tokens.on_surface));
                    ui.add_space(10.0);

                    // Song | Video Segmented Mode Switcher (only shown if track has native MP4 video)
                    if self.current_track_has_video || self.video_mode {
                        for (vm, lbl) in [(false, "Song"), (true, "Video (MP4)")] {
                            let active = self.video_mode == vm;
                            if m3_chip(ui, lbl, active, &tokens).clicked() && self.video_mode != vm {
                                if !vm {
                                    self.video_mode = false;
                                    self.video.stop();
                                    self.video_tex = None;
                                } else {
                                    self.video_mode = true;
                                    self.start_current_track_inner(true, Some(true));
                                }
                            }
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if icon_button(ui, 34.0, IconKind::MoreVert, tokens.on_surface, tokens.surface_container_high, "Options").clicked() {
                            self.action_track = Some(track.clone());
                        }
                        if icon_button(ui, 34.0, IconKind::Playlist, tokens.on_surface, tokens.surface_container_high, "Add to Playlist").clicked() {
                            self.playlist_modal_track = Some(track.clone());
                        }
                        if (self.current_track_has_video || self.video_mode)
                            && m3_button(ui, "Save MP4", false, &tokens)
                                .on_hover_text("Download Video (.mp4)")
                                .clicked()
                        {
                            self.start_download(track.clone(), "video");
                        }
                        if m3_button(ui, "Save Audio", false, &tokens)
                            .on_hover_text("Download Audio (.m4a)")
                            .clicked()
                        {
                            self.start_download(track.clone(), "audio");
                        }
                        if self.video_mode && icon_button(ui, 34.0, IconKind::Fullscreen, tokens.on_surface, tokens.surface_container_high, "Toggle Fullscreen Video").clicked() {
                            self.video_fullscreen = !self.video_fullscreen;
                        }
                    });
                });

                if let Some(err) = self.media_error.clone() {
                    let diag = self.current_diagnostics();
                    ui.add_space(8.0);
                    Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(120, 28, 36, 170))
                        .stroke(Stroke::new(1.0_f32, tokens.error))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Playback error: {}", err)).size(12.5).color(tokens.on_surface));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if m3_button(ui, "Report Bug", false, &tokens).clicked() {
                                        updater::open_url_in_browser(&build_github_bug_report_url(&diag));
                                    }
                                });
                            });
                        });
                }

                ui.add_space(14.0);

                if self.video_fullscreen && self.video_mode {
                    self.render_video_viewport(ctx, ui, ui.available_size());
                    return;
                }

                let avail = ui.available_size();
                let gap = 24.0_f32;
                let left_pane_w = ((avail.x - gap) * 0.48).clamp(300.0, 480.0);
                let right_pane_w = (avail.x - gap - left_pane_w).max(280.0);
                let pane_h = avail.y.max(260.0);
                let orig_spacing_x = ui.spacing().item_spacing.x;

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;

                    // Left pane: Artwork or Video Viewport + Controls (aligned cleanly to artwork width)
                    ui.allocate_ui_with_layout(
                        vec2(left_pane_w, pane_h),
                        Layout::top_down(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = orig_spacing_x;
                            let (content_w, art_h) = if self.video_mode {
                                let w = (left_pane_w - 40.0).clamp(300.0, 460.0);
                                let h = (w * 9.0 / 16.0).min(pane_h - 210.0).max(170.0);
                                (w, h)
                            } else {
                                let sz = (left_pane_w - 48.0).min(pane_h - 210.0).clamp(240.0, 380.0);
                                (sz, sz)
                            };
                            let top_pad = ((pane_h - (art_h + 185.0)) * 0.35).max(8.0);
                            ui.add_space(top_pad);

                            ui.allocate_ui_with_layout(
                                vec2(content_w, (pane_h - top_pad).max(180.0)),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.set_width(content_w);
                                    if self.video_mode {
                                        self.render_video_viewport(ctx, ui, vec2(content_w, art_h));
                                    } else {
                                        let tex = self.request_thumb(&track.thumbnail, true).cloned();
                                        artwork_box(ui, vec2(art_h, art_h), 18.0, tex.as_ref(), &tokens);
                                    }

                                    ui.add_space(16.0);
                                    ui.allocate_ui_with_layout(vec2(content_w, 48.0), Layout::left_to_right(Align::Center), |ui| {
                                        ui.set_height(48.0);
                                        let meta_w = (content_w - 48.0).max(120.0);
                                        let mut np_open_artist = false;
                                        ui.allocate_ui_with_layout(
                                            vec2(meta_w, 48.0),
                                            Layout::top_down(Align::LEFT),
                                            |ui| {
                                                ui.set_width(meta_w);
                                                ui.set_max_width(meta_w);
                                                ui.add(
                                                    egui::Label::new(RichText::new(&track.title).size(19.0).strong())
                                                        .truncate()
                                                        .selectable(false),
                                                );
                                                let can_artist = !crate::innertube::clean_primary_artist_name(&track.artist).is_empty();
                                                let hovered_art = can_artist
                                                    && ui.rect_contains_pointer(Rect::from_min_size(
                                                        ui.cursor().min,
                                                        vec2(meta_w, 20.0),
                                                    ));
                                                let art_rich = if hovered_art {
                                                    RichText::new(&track.artist)
                                                        .size(13.5)
                                                        .color(tokens.primary)
                                                        .underline()
                                                } else {
                                                    RichText::new(&track.artist)
                                                        .size(13.5)
                                                        .color(tokens.on_surface_variant)
                                                };
                                                let mut a_resp = ui.add(
                                                    egui::Label::new(art_rich)
                                                        .truncate()
                                                        .selectable(false)
                                                        .sense(Sense::click()),
                                                );
                                                if can_artist {
                                                    a_resp = a_resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                                    if a_resp.clicked() {
                                                        np_open_artist = true;
                                                    }
                                                }
                                            },
                                        );
                                        if np_open_artist {
                                            self.open_artist(track.artist.clone(), track.artist_id.clone());
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let liked = self.liked_ids.contains(&track.video_id);
                                            let np_heart_tip = if liked {
                                                "Liked — click to remove (L)"
                                            } else {
                                                "Add to Liked Songs (L)"
                                            };
                                            if icon_button(
                                                ui,
                                                36.0,
                                                if liked { IconKind::Heart } else { IconKind::HeartOutline },
                                                if liked { tokens.primary } else { tokens.on_surface_variant },
                                                tokens.surface_container_high,
                                                np_heart_tip,
                                            )
                                            .clicked()
                                            {
                                                self.toggle_like(&track);
                                            }
                                        });
                                    });

                                    ui.add_space(10.0);
                                    let ratio = if dur_secs > 0.0 { pos_secs / dur_secs } else { 0.0 };
                                    let low_ram = self.bool_setting("low_ram_mode", true);
                                    let bar_st = parse_bar_style(
                                        self.settings.get("bar_style").map(String::as_str).unwrap_or("wavy"),
                                        low_ram,
                                    );
                                    let thumb_st = parse_thumb_style(
                                        self.settings.get("thumb_style").map(String::as_str).unwrap_or("dot"),
                                        low_ram,
                                    );
                                    let committed_ratio = wavy_slider(
                                        ui,
                                        content_w,
                                        24.0,
                                        ratio,
                                        dur_secs,
                                        playing,
                                        self.wave_phase,
                                        &mut self.np_scrub_preview,
                                        bar_st,
                                        thumb_st,
                                        &tokens,
                                    );
                                    if let Some(new_r) = committed_ratio {
                                        if dur_secs > 0.0 {
                                            let target = Duration::from_secs_f32(new_r * dur_secs);
                                            let _ = self.audio.seek(target);
                                            self.video.seek(target);
                                        }
                                    }
                                    let display_pos = committed_ratio
                                        .or(self.np_scrub_preview)
                                        .map(|r| r * dur_secs)
                                        .unwrap_or(pos_secs);
                                    ui.add_space(2.0);
                                    ui.allocate_ui(vec2(content_w, 18.0), |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(fmt_secs(display_pos as i64))
                                                    .size(12.0)
                                                    .color(tokens.on_surface_variant),
                                            );
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                ui.label(
                                                    RichText::new(fmt_secs(dur_secs as i64))
                                                        .size(12.0)
                                                        .color(tokens.on_surface_variant),
                                                );
                                            });
                                        });
                                    });

                                    ui.add_space(10.0);
                                    ui.allocate_ui_with_layout(vec2(content_w, 56.0), Layout::left_to_right(Align::Center), |ui| {
                                        ui.set_height(56.0);
                                        ui.add_space(((content_w - 238.0) * 0.5).max(0.0));
                                        let sh_col = if self.shuffle { tokens.primary } else { tokens.on_surface_variant };
                                        let sh_tip = if self.shuffle { "Shuffle: On" } else { "Shuffle: Off" };
                                        if icon_button(ui, 34.0, IconKind::Shuffle, sh_col, tokens.surface_container_high, sh_tip).clicked() {
                                            self.toggle_shuffle();
                                        }
                                        if icon_button(ui, 38.0, IconKind::Prev, tokens.on_surface, tokens.surface_container_high, "Previous Track").clicked() {
                                            self.play_prev();
                                        }
                                        if fab_play_button(ui, 54.0, playing, &tokens).clicked() {
                                            self.audio.toggle_pause();
                                        }
                                        if icon_button(ui, 38.0, IconKind::Next, tokens.on_surface, tokens.surface_container_high, "Next Track").clicked() {
                                            self.play_next();
                                        }
                                        let rp_col = if self.repeat != RepeatMode::Off { tokens.primary } else { tokens.on_surface_variant };
                                        let rp_icon = if self.repeat == RepeatMode::One {
                                            IconKind::RepeatOne
                                        } else {
                                            IconKind::Repeat
                                        };
                                        let rp_tip = match self.repeat {
                                            RepeatMode::Off => "Repeat: Off",
                                            RepeatMode::All => "Repeat: All (Playlist)",
                                            RepeatMode::One => "Repeat: 1 Song",
                                        };
                                        if icon_button(ui, 34.0, rp_icon, rp_col, tokens.surface_container_high, rp_tip).clicked() {
                                            self.repeat = match self.repeat {
                                                RepeatMode::Off => RepeatMode::All,
                                                RepeatMode::All => RepeatMode::One,
                                                RepeatMode::One => RepeatMode::Off,
                                            };
                                            self.sync_autoplay_queue_policy();
                                        }
                                    });
                                },
                            );
                        },
                    );

                    ui.add_space(gap);

                    // Right pane: Up Next + Autoplay | Synced Lyrics
                    ui.allocate_ui_with_layout(
                        vec2(right_pane_w, pane_h),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = orig_spacing_x;
                            Frame::NONE
                                .fill(Color32::from_rgba_unmultiplied(16, 15, 20, 210))
                                .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                                .corner_radius(CornerRadius::same(20))
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        let inner_w = (right_pane_w - 32.0).max(240.0);
                                        let inner_h = (pane_h - 32.0).max(180.0);
                                        ui.set_min_size(vec2(inner_w, inner_h));
                                        ui.set_max_size(vec2(inner_w, inner_h));

                                        ui.allocate_ui_with_layout(vec2(inner_w, 36.0), Layout::left_to_right(Align::Center), |ui| {
                                            ui.set_height(36.0);
                                            for (t, lbl) in [(NpRightTab::Queue, "Up Next"), (NpRightTab::Lyrics, "Lyrics")] {
                                                let active = self.np_right_tab == t;
                                                if m3_chip(ui, lbl, active, &tokens).clicked() {
                                                    self.np_right_tab = t;
                                                }
                                            }
                                            if self.np_right_tab == NpRightTab::Queue {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    let mut ap = self.bool_setting("autoplay_enabled", true);
                                                    let ap_tip = if ap {
                                                        "Autoplay: On — continue with recommended songs after list ends"
                                                    } else {
                                                        "Autoplay: Off — only play this list"
                                                    };
                                                    if m3_switch(ui, &mut ap, &tokens).on_hover_text(ap_tip).changed() {
                                                        self.save_setting("autoplay_enabled", if ap { "true" } else { "false" });
                                                        self.sync_autoplay_queue_policy();
                                                    }
                                                    ui.label(RichText::new("Autoplay").size(12.5).color(tokens.on_surface_variant));
                                                });
                                            }
                                        });
                                        m3_setting_divider(ui, &tokens);

                                        let mut trigger_tail_fetch = false;
                                        let scroll_out = ScrollArea::vertical()
                                            .id_salt("np_right_scroll")
                                            .auto_shrink([false, false])
                                            .max_height((inner_h - 62.0).max(120.0))
                                            .show(ui, |ui| {
                                                if self.np_right_tab == NpRightTab::Queue {
                                                    let q = self.queue.clone();
                                                    let main_count = q.iter().filter(|t| !t.is_autoplay).count();
                                                    let rec_count = q.len().saturating_sub(main_count);
                                                    if main_count > 0 {
                                                        ui.add_space(2.0);
                                                        ui.horizontal(|ui| {
                                                            ui.label(
                                                                RichText::new(&self.queue_source_label)
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(tokens.on_surface_variant),
                                                            );
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                let meta_txt = if rec_count > 0 {
                                                                    format!("{} lagu • +{} rekomendasi", main_count, rec_count)
                                                                } else {
                                                                    format!("{} lagu", main_count)
                                                                };
                                                                ui.label(RichText::new(meta_txt).size(11.0).color(tokens.on_surface_variant));
                                                            });
                                                        });
                                                        ui.add_space(4.0);
                                                    }

                                                    let mut autoplay_header_shown = false;
                                                    for (i, item) in q.iter().enumerate() {
                                                        if item.is_autoplay && !autoplay_header_shown {
                                                            autoplay_header_shown = true;
                                                            ui.add_space(8.0);
                                                            m3_setting_divider(ui, &tokens);
                                                            ui.label(
                                                                RichText::new("AUTOPLAY • REKOMENDASI LAGU LUAR")
                                                                    .size(11.0)
                                                                    .strong()
                                                                    .color(tokens.primary),
                                                            );
                                                            ui.add_space(4.0);
                                                        }
                                                        self.render_track_row_ex(ui, item, &q, i, None, true, None, None);
                                                    }

                                                    if !self.bool_setting("autoplay_enabled", true) || self.repeat == RepeatMode::All {
                                                        ui.add_space(8.0);
                                                        ui.label(
                                                            RichText::new(if self.repeat == RepeatMode::All {
                                                                "Repeat All aktif — hanya memutar daftar ini."
                                                            } else {
                                                                "Autoplay OFF — rekomendasi tidak ditambahkan ke queue."
                                                            })
                                                            .size(11.5)
                                                            .color(tokens.on_surface_variant),
                                                        );
                                                    } else if self.autoplay_inflight {
                                                        ui.add_space(8.0);
                                                        ui.horizontal(|ui| {
                                                            ui.spinner();
                                                            ui.label(RichText::new("Memuat rekomendasi berikutnya...").size(12.0).color(tokens.on_surface_variant));
                                                        });
                                                    }
                                                } else if self.lyrics_loading {
                                                    ui.spinner();
                                                    ui.label("Fetching synced lyrics...");
                                                } else if let Some(ref lyr) = self.lyrics {
                                                    if lyr.synced && !lyr.lines.is_empty() {
                                                        let pos_ms = self.audio.position().as_millis() as u64;
                                                        let active_idx = lyr
                                                            .lines
                                                            .iter()
                                                            .rposition(|l| l.time_ms <= pos_ms + 120);
                                                        let lyric_changed = active_idx != self.last_lyric_idx;
                                                        if lyric_changed {
                                                            self.last_lyric_idx = active_idx;
                                                        }
                                                        for (i, line) in lyr.lines.iter().enumerate() {
                                                            let is_cur = active_idx == Some(i);
                                                            let col = if is_cur { Color32::WHITE } else { tokens.on_surface_variant };
                                                            let txt = if line.text.is_empty() { "♪" } else { &line.text };
                                                            let resp = ui.add(
                                                                egui::Button::new(RichText::new(txt).size(if is_cur { 18.0 } else { 15.0 }).strong().color(col))
                                                                    .fill(if is_cur { tokens.secondary_container } else { Color32::TRANSPARENT })
                                                                    .corner_radius(CornerRadius::same(10)),
                                                            );
                                                            if is_cur && lyric_changed {
                                                                resp.scroll_to_me(Some(Align::Center));
                                                            }
                                                            if resp.clicked() {
                                                                let target = Duration::from_millis(line.time_ms);
                                                                let _ = self.audio.seek(target);
                                                                self.video.seek(target);
                                                            }
                                                        }
                                                    } else if let Some(ref plain) = lyr.plain {
                                                        ui.label(RichText::new(plain).size(14.5).color(tokens.on_surface_variant));
                                                    } else {
                                                        ui.label(RichText::new("No lyrics found for this track.").color(tokens.on_surface_variant));
                                                    }
                                                }
                                            });
                                        if self.np_right_tab == NpRightTab::Queue
                                            && self.bool_setting("autoplay_enabled", true)
                                            && self.repeat != RepeatMode::All
                                            && scroll_out.content_size.y > 40.0
                                            && (scroll_out.state.offset.y + scroll_out.inner_rect.height())
                                                >= (scroll_out.content_size.y - 160.0)
                                        {
                                            trigger_tail_fetch = true;
                                        }
                                        if trigger_tail_fetch {
                                            self.maybe_fetch_autoplay_ex(true);
                                        }
                                    });
                                });
                        },
                    );
                });
            });
    }

    fn render_video_viewport(&mut self, _ctx: &egui::Context, ui: &mut Ui, size: Vec2) {

        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, 14.0, Color32::BLACK);
        if let Some(ref tex) = self.video_tex {
            let t_sz = tex.size_vec2();
            let aspect = if t_sz.y > 0.0 { t_sz.x / t_sz.y } else { 16.0 / 9.0 };
            let box_aspect = if rect.height() > 0.0 { rect.width() / rect.height() } else { aspect };
            let fit_size = if box_aspect > aspect {
                vec2(rect.height() * aspect, rect.height())
            } else {
                vec2(rect.width(), rect.width() / aspect)
            };
            let fit_rect = Rect::from_center_size(rect.center(), fit_size);
            egui::Image::from_texture(tex)
                .fit_to_exact_size(fit_size)
                .corner_radius(CornerRadius::same(12))
                .paint_at(ui, fit_rect);
        } else {
            let pct = self.stream_load_pct.load(Ordering::Relaxed);
            let (msg, col) = if let Some(err) = self.video.last_error() {
                (format!("Video decode error: {}", err), self.tokens.error)
            } else if self.media_loading {
                (
                    format!("Loading MP4 video {}%...", pct),
                    self.tokens.on_surface_variant,
                )
            } else {
                (
                    "Decoding video stream...".to_string(),
                    self.tokens.on_surface_variant,
                )
            };
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(14.0),
                col,
            );
        }
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        let tokens = self.tokens;
        let any_modal = self.action_track.is_some() || self.playlist_modal_track.is_some();
        if !any_modal {
            self.modal_was_open = false;
            return;
        }
        let allow_outside_close = self.modal_was_open;
        self.modal_was_open = true;

        let screen = ctx.screen_rect();
        let backdrop_resp = egui::Area::new(egui::Id::new("modal_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(Pos2::ZERO)
            .interactable(true)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 130));
                resp
            })
            .inner;

        let mut close_all = false;
        if let Some(track) = self.action_track.clone() {
            let mut open = true;
            egui::Window::new("Track Options")
                .open(&mut open)
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .frame(
                    Frame::NONE
                        .fill(tokens.surface_container_high)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .corner_radius(CornerRadius::same(22))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(320.0);
                    ui.horizontal(|ui| {
                        let tex = self.request_thumb(&track.thumbnail, false).cloned();
                        artwork_box(ui, vec2(44.0, 44.0), 8.0, tex.as_ref(), &tokens);
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(250.0);
                            ui.add(
                                egui::Label::new(RichText::new(&track.title).size(15.0).strong().color(tokens.on_surface))
                                    .truncate()
                                    .selectable(false),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(&track.artist).size(12.5).color(tokens.on_surface_variant))
                                    .truncate()
                                    .selectable(false),
                            );
                        });
                    });
                    m3_setting_divider(ui, &tokens);

                    if m3_menu_item(ui, IconKind::Play, "Play Now", false, &tokens).clicked() {
                        self.play_track(track.clone(), None, 0, None);
                        self.action_track = None;
                    }
                    let track_can_video = track.is_video
                        || (self.current_track().is_some_and(|c| c.video_id == track.video_id)
                            && (self.current_track_has_video || self.video_mode))
                        || self
                            .downloads
                            .iter()
                            .any(|d| d.video_id == track.video_id && d.media_type == "video");
                    if track_can_video
                        && m3_menu_item(ui, IconKind::Video, "Watch Video (MP4)", false, &tokens).clicked()
                    {
                        self.play_track(track.clone(), None, 0, Some(true));
                        self.action_track = None;
                    }
                    if m3_menu_item(ui, IconKind::Next, "Play Next", false, &tokens).clicked() {
                        let insert_at = self.queue_idx.map(|i| i + 1).unwrap_or(0).min(self.queue.len());
                        self.queue.insert(insert_at, track.clone());
                        self.action_track = None;
                        self.notify("Added to Play Next");
                    }
                    if m3_menu_item(ui, IconKind::Queue, "Add to Queue", false, &tokens).clicked() {
                        self.queue.push(track.clone());
                        self.action_track = None;
                        self.notify("Added to Up Next");
                    }

                    m3_setting_divider(ui, &tokens);
                    let liked = self.liked_ids.contains(&track.video_id);
                    if m3_menu_item(
                        ui,
                        if liked { IconKind::Heart } else { IconKind::HeartOutline },
                        if liked { "Remove Like" } else { "Like Track" },
                        false,
                        &tokens,
                    ).clicked() {
                        self.toggle_like(&track);
                        self.action_track = None;
                    }
                    if m3_menu_item(ui, IconKind::ThumbDown, "Not Interested (Dislike)", false, &tokens).clicked() {
                        self.dislike_track(&track);
                        self.action_track = None;
                    }
                    if m3_menu_item(ui, IconKind::Plus, "Add to Playlist", false, &tokens).clicked() {
                        self.playlist_modal_track = Some(track.clone());
                        self.action_track = None;
                        self.modal_was_open = false;
                    }

                    m3_setting_divider(ui, &tokens);
                    if m3_menu_item(ui, IconKind::Download, "Download Audio (.m4a)", false, &tokens).clicked() {
                        self.start_download(track.clone(), "audio");
                        self.action_track = None;
                    }
                    if track_can_video
                        && m3_menu_item(ui, IconKind::Video, "Download Video (.mp4)", false, &tokens).clicked()
                    {
                        self.start_download(track.clone(), "video");
                        self.action_track = None;
                    }

                    let has_artist = !crate::innertube::clean_primary_artist_name(&track.artist).is_empty();
                    if has_artist || track.album_id.is_some() {
                        m3_setting_divider(ui, &tokens);
                        if has_artist {
                            if m3_menu_item(ui, IconKind::MusicNote, "Go to Artist", false, &tokens).clicked() {
                                self.open_artist(track.artist.clone(), track.artist_id.clone());
                                self.action_track = None;
                            }
                        }
                        if let Some(ref alid) = track.album_id {
                            if m3_menu_item(ui, IconKind::Library, "Go to Album", false, &tokens).clicked() {
                                self.open_collection(alid.clone());
                                self.action_track = None;
                            }
                        }
                    }

                    if self.downloads.iter().any(|d| d.video_id == track.video_id) {
                        m3_setting_divider(ui, &tokens);
                        if m3_menu_item(ui, IconKind::Folder, "Open Download Folder", false, &tokens).clicked() {
                            if let Ok(p) = self.db.get_download_dir() {
                                open_folder_in_explorer(&p);
                            }
                            self.action_track = None;
                        }
                        if m3_menu_item(ui, IconKind::Close, "Delete Offline File", true, &tokens).clicked() {
                            self.remove_offline_download(&track.video_id);
                            self.action_track = None;
                        }
                    }
                });
            if !open {
                close_all = true;
            }
        }

        if let Some(track) = self.playlist_modal_track.clone() {
            let mut open = true;
            egui::Window::new("Add to Playlist")
                .open(&mut open)
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .frame(
                    Frame::NONE
                        .fill(tokens.surface_container_high)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .corner_radius(CornerRadius::same(22))
                        .inner_margin(Margin::same(18)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(340.0);
                    ui.horizontal(|ui| {
                        let tex = self.request_thumb(&track.thumbnail, false).cloned();
                        artwork_box(ui, vec2(40.0, 40.0), 8.0, tex.as_ref(), &tokens);
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(260.0);
                            ui.add(
                                egui::Label::new(RichText::new(&track.title).size(14.0).strong().color(tokens.on_surface))
                                    .truncate()
                                    .selectable(false),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(&track.artist).size(12.0).color(tokens.on_surface_variant))
                                    .truncate()
                                    .selectable(false),
                            );
                        });
                    });
                    m3_setting_divider(ui, &tokens);

                    let pls = self.playlists.clone();
                    if pls.is_empty() {
                        ui.label(RichText::new("No playlists yet. Create one below:").size(13.0).color(tokens.on_surface_variant));
                    } else {
                        for pl in &pls {
                            let covers = self.request_playlist_covers(&pl.cover_thumbnails);
                            if m3_playlist_row(ui, &pl.name, pl.track_count, &covers, &tokens).clicked() {
                                let _ = self.db.add_to_playlist(pl.id, &track_to_stored(&track));
                                self.playlists = self.db.list_playlists().unwrap_or_default();
                                self.playlist_modal_track = None;
                                self.notify(format!("Added to {}", pl.name));
                            }
                        }
                    }
                    m3_setting_divider(ui, &tokens);
                    ui.horizontal(|ui| {
                        Frame::NONE
                            .fill(tokens.surface_container)
                            .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                            .corner_radius(CornerRadius::same(19))
                            .inner_margin(Margin::symmetric(12, 7))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.new_playlist_name)
                                        .frame(false)
                                        .hint_text("New playlist...")
                                        .desired_width(180.0),
                                );
                            });
                        if m3_button(ui, "Create & Add", true, &tokens).clicked()
                            && !self.new_playlist_name.trim().is_empty()
                        {
                            let name = self.new_playlist_name.trim().to_string();
                            self.new_playlist_name.clear();
                            if let Ok(pl) = self.db.create_playlist(&name) {
                                let _ = self.db.add_to_playlist(pl.id, &track_to_stored(&track));
                                self.playlists = self.db.list_playlists().unwrap_or_default();
                                self.playlist_modal_track = None;
                            }
                        }
                    });
                });
            if !open {
                close_all = true;
            }
        }

        if close_all || (allow_outside_close && backdrop_resp.clicked()) {
            self.action_track = None;
            self.playlist_modal_track = None;
        }
    }
}

impl eframe::App for MoribleApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.audio_probe_inflight && self.last_audio_poll.elapsed() >= Duration::from_secs(3) {
            self.last_audio_poll = Instant::now();
            self.audio_probe_inflight = true;
            self.live_ram_mb = crate::mem::current_working_set_mb();
            let pref = self.audio.preferred_device_name();
            let tx = self.tx.clone();
            self.rt.spawn_blocking(move || {
                let target = audio::probe_target_device_name(pref.as_deref());
                let _ = tx.send(BgEvent::AudioDeviceProbed { target });
            });
        }
        if self.volume_dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.volume_dirty = false;
            self.save_setting("volume", &format!("{:.2}", self.volume));
        }
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized && !self.was_minimized {
            self.tex_cache.clear_all();
            self.video_tex = None;
            crate::mem::trim_working_set();
            self.live_ram_mb = crate::mem::current_working_set_mb();
        }
        self.was_minimized = minimized;
        let low_ram = self.bool_setting("low_ram_mode", true);
        let min_video_iv = if self.np_open { 40 } else { 100 };
        self.video.set_max_height(if low_ram { 360 } else { 480 });
        self.video.sync_playback(
            self.audio.position().as_millis() as i64,
            self.audio.is_playing() && self.video_mode && !minimized,
            min_video_iv,
        );
        if self.video_mode && !minimized {
            if let Some(frame) = self.video.take_frame() {
                if frame.seq != self.video_last_seq {
                    self.video_last_seq = frame.seq;
                    let img = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
                    if let Some(ref mut tex) = self.video_tex {
                        tex.set(img, TextureOptions::LINEAR);
                    } else {
                        self.video_tex = Some(ctx.load_texture("active_video_frame", img, TextureOptions::LINEAR));
                    }
                }
            }
        }
        self.poll_events(ctx);
        self.handle_shortcuts(ctx);

        if self.audio.is_finished() && !self.media_loading {
            self.flush_listen_outcome(true);
            self.play_next_inner(true);
        } else if !self.active_listen_recorded && !self.media_loading {
            let pos_s = self.audio.position().as_secs_f32();
            let dur_s = self
                .audio
                .duration()
                .map(|d| d.as_secs_f32())
                .filter(|&s| s > 0.0)
                .unwrap_or_else(|| {
                    self.active_listen_track
                        .as_ref()
                        .map(|t| t.duration_secs.max(0) as f32)
                        .unwrap_or(0.0)
                });
            if classify_listen_outcome(pos_s, dur_s) == ListenOutcome::Completed {
                self.flush_listen_outcome(false);
            }
        }
        if let Some(until) = self.sleep_until {
            if Instant::now() >= until {
                self.sleep_until = None;
                self.sleep_mins_label = 0;
                self.audio.pause();
                self.notify("Sleep timer paused playback");
            }
        }

        let playing = self.audio.is_playing();
        if playing && !low_ram {
            self.wave_phase -= 0.14;
        }
        let any_dl_active = self
            .dl_progress
            .lock()
            .map(|g| g.values().any(|p| p.active))
            .unwrap_or(false);
        let any_async = self.home_loading
            || self.search_loading
            || self.collection_loading
            || self.lyrics_loading
            || self.autoplay_inflight
            || self.update_checking
            || !self.tex_cache.pending.is_empty()
            || self.toast.is_some();
        if minimized {
            ctx.request_repaint_after(Duration::from_secs(2));
        } else if self.video_mode && playing && self.np_open {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.video_mode && playing {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if (playing && self.np_open && !low_ram)
            || self.media_loading
            || any_dl_active
            || self.update_downloading
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if playing && low_ram {
            ctx.request_repaint_after(Duration::from_secs(1));
        } else if playing || any_async {
            ctx.request_repaint_after(Duration::from_millis(250));
        } else {
            ctx.request_repaint_after(Duration::from_secs(2));
        }

        let tokens = self.tokens;

        if !self.np_open {
            // Top Search & Context Bar
            egui::TopBottomPanel::top("top_bar")
                .exact_height(60.0)
                .frame(
                    Frame::NONE
                        .fill(tokens.surface)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .inner_margin(Margin::symmetric(20, 10)),
                )
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        if self.tab == NavTab::Collection
                            && icon_button(ui, 34.0, IconKind::Back, tokens.on_surface, tokens.surface_container_high, "Back").clicked()
                        {
                            self.tab = self.prev_tab;
                        }
                        ui.label(RichText::new("Morible").size(17.5).strong().color(tokens.primary));
                        ui.add_space(12.0);

                        let offline_reserve = if self.is_offline { 96.0 } else { 0.0 };
                        let pill_w = (ui.available_width() - 36.0 - offline_reserve).clamp(240.0, 520.0);
                        let search_active = self.focus_search_next || self.show_suggestions;
                        let pill_stroke = if search_active {
                            Stroke::new(1.5_f32, tokens.primary)
                        } else {
                            Stroke::new(1.0_f32, tokens.outline_variant)
                        };
                        let showing_history = self.search_query.trim().is_empty();
                        let dropdown_items: Vec<String> = if showing_history {
                            self.search_history.clone()
                        } else {
                            self.suggestions.clone()
                        };
                        let (nav_down, nav_up, sug_enter) =
                            if self.show_suggestions && !dropdown_items.is_empty() {
                                ctx.input_mut(|i| {
                                    let d = i.consume_key(egui::Modifiers::NONE, Key::ArrowDown)
                                        || i.consume_key(egui::Modifiers::NONE, Key::PageDown);
                                    let u = i.consume_key(egui::Modifiers::NONE, Key::ArrowUp)
                                        || i.consume_key(egui::Modifiers::NONE, Key::PageUp);
                                    let e = i.consume_key(egui::Modifiers::NONE, Key::Enter);
                                    (d, u, e)
                                })
                            } else {
                                (false, false, false)
                            };
                        if nav_down && !dropdown_items.is_empty() {
                            let len = dropdown_items.len();
                            self.selected_suggestion = Some(match self.selected_suggestion {
                                Some(idx) => (idx + 1) % len,
                                None => 0,
                            });
                        } else if nav_up && !dropdown_items.is_empty() {
                            let len = dropdown_items.len();
                            self.selected_suggestion = Some(match self.selected_suggestion {
                                Some(0) | None => len - 1,
                                Some(idx) => idx - 1,
                            });
                        }

                        let pill_resp = Frame::NONE
                            .fill(tokens.surface_container_high)
                            .stroke(pill_stroke)
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(14, 7))
                            .show(ui, |ui| {
                                ui.set_width(pill_w - 28.0);
                                ui.horizontal(|ui| {
                                    let icon_r = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover()).0;
                                    paint_icon(ui.painter(), icon_r, IconKind::Search, tokens.on_surface_variant);
                                    ui.add_space(4.0);
                                    let input_w = (ui.available_width() - if self.search_query.is_empty() { 4.0 } else { 28.0 }).max(120.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.search_query)
                                            .frame(false)
                                            .font(FontId::proportional(14.0))
                                            .hint_text("Search songs, videos, artists... (Enter / Ctrl+K)")
                                            .desired_width(input_w),
                                    );
                                    if self.focus_search_next {
                                        resp.request_focus();
                                        self.focus_search_next = false;
                                    }
                                    if resp.gained_focus()
                                        && self.search_query.trim().is_empty()
                                        && !self.search_history.is_empty()
                                    {
                                        self.show_suggestions = true;
                                        self.selected_suggestion = None;
                                    }
                                    if !self.search_query.is_empty()
                                        && icon_button(ui, 22.0, IconKind::Close, tokens.on_surface_variant, tokens.surface_container_highest, "Clear").clicked()
                                    {
                                        self.search_query.clear();
                                        self.suggestions.clear();
                                        self.selected_suggestion = None;
                                        self.show_suggestions = !self.search_history.is_empty();
                                    }
                                    resp
                                })
                                .inner
                            });
                        let resp = pill_resp.inner;

                        if resp.changed() && self.search_query != self.last_sug_query {
                            self.last_sug_query = self.search_query.clone();
                            self.selected_suggestion = None;
                            let q = self.search_query.trim().to_string();
                            if q.is_empty() {
                                self.suggestions.clear();
                                self.show_suggestions = !self.search_history.is_empty();
                            } else {
                                self.show_suggestions = true;
                                let yt = self.innertube.clone();
                                let cookie = self.cookie();
                                let tx = self.tx.clone();
                                self.rt.spawn(async move {
                                    if let Ok(list) = yt.search_suggestions(&q, cookie.as_deref()).await {
                                        let _ = tx.send(BgEvent::SuggestionsLoaded(list));
                                    }
                                });
                            }
                        }
                        if sug_enter {
                            if let Some(idx) = self.selected_suggestion {
                                if let Some(pick) = dropdown_items.get(idx).cloned() {
                                    self.search_query = pick;
                                }
                            }
                            self.run_search();
                        } else if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            self.run_search();
                        }
                        if ui.input(|i| i.key_pressed(Key::Escape)) {
                            self.show_suggestions = false;
                            self.selected_suggestion = None;
                        }

                        let mut sug_hovered = false;
                        if self.show_suggestions && !dropdown_items.is_empty() {
                            let area_resp = egui::Area::new(egui::Id::new("search_sug_popup"))
                                .order(egui::Order::Foreground)
                                .fixed_pos(pill_resp.response.rect.left_bottom() + vec2(0.0, 6.0))
                                .show(ctx, |ui| {
                                    Frame::NONE
                                        .fill(tokens.surface_container_high)
                                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                                        .corner_radius(CornerRadius::same(16))
                                        .inner_margin(Margin::same(8))
                                        .show(ui, |ui| {
                                            let popup_w = pill_w.max(320.0);
                                            ui.set_width(popup_w);
                                            ui.set_max_width(popup_w);
                                            if showing_history {
                                                ui.allocate_ui_with_layout(
                                                    vec2(popup_w, 26.0),
                                                    Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.set_width(popup_w);
                                                        ui.set_height(26.0);
                                                        ui.add_space(8.0);
                                                        ui.label(
                                                            RichText::new("Recent searches")
                                                                .size(11.5)
                                                                .strong()
                                                                .color(tokens.on_surface_variant),
                                                        );
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if ui.add(egui::Button::new(RichText::new("Clear").size(11.5).color(tokens.primary)).fill(Color32::TRANSPARENT)).clicked() {
                                                                let _ = self.db.clear_search_history();
                                                                self.search_history.clear();
                                                                self.show_suggestions = false;
                                                            }
                                                        });
                                                    },
                                                );
                                                ui.add_space(2.0);
                                            }
                                            let needs_scroll = dropdown_items.len() > 5;
                                            let scroll_reserve = if needs_scroll { 18.0 } else { 0.0 };
                                            let row_w = (popup_w - scroll_reserve).max(220.0);
                                            let del_slot = if showing_history { 34.0 } else { 0.0 };
                                            let nav_moved = nav_down || nav_up;
                                            ScrollArea::vertical()
                                                .id_salt("search_sug_scroll")
                                                .max_height(196.0)
                                                .auto_shrink([false, true])
                                                .show(ui, |ui| {
                                                    ui.spacing_mut().item_spacing.y = 4.0;
                                                    for (idx, s) in dropdown_items.clone().into_iter().enumerate() {
                                                        let is_sel = self.selected_suggestion == Some(idx);
                                                        let mut run_this = false;
                                                        let mut del_this = false;
                                                        ui.allocate_ui_with_layout(
                                                            vec2(row_w, 36.0),
                                                            Layout::left_to_right(Align::Center),
                                                            |ui| {
                                                                ui.set_width(row_w);
                                                                ui.set_height(36.0);
                                                                let (s_rect, s_resp) = ui.allocate_exact_size(
                                                                    vec2((row_w - del_slot).max(140.0), 36.0),
                                                                    Sense::click(),
                                                                );
                                                                if is_sel && nav_moved {
                                                                    s_resp.scroll_to_me(None);
                                                                }
                                                                if is_sel || s_resp.hovered() {
                                                                    let fill = if is_sel {
                                                                        tokens.secondary_container
                                                                    } else {
                                                                        tokens.surface_container_highest
                                                                    };
                                                                    ui.painter().rect(
                                                                        s_rect,
                                                                        CornerRadius::same(10),
                                                                        fill,
                                                                        if is_sel {
                                                                            Stroke::new(1.0_f32, tokens.primary)
                                                                        } else {
                                                                            Stroke::NONE
                                                                        },
                                                                        egui::StrokeKind::Inside,
                                                                    );
                                                                }
                                                                let ir = Rect::from_center_size(
                                                                    pos_left_center(s_rect, 20.0),
                                                                    vec2(16.0, 16.0),
                                                                );
                                                                paint_icon(
                                                                    ui.painter(),
                                                                    ir,
                                                                    if showing_history { IconKind::Refresh } else { IconKind::Search },
                                                                    if is_sel { tokens.primary } else { tokens.on_surface_variant },
                                                                );
                                                                let clip = Rect::from_min_max(
                                                                    Pos2::new(s_rect.left() + 38.0, s_rect.top()),
                                                                    s_rect.right_bottom() - vec2(8.0, 0.0),
                                                                );
                                                                ui.painter().with_clip_rect(clip).text(
                                                                    pos_left_center(s_rect, 40.0),
                                                                    Align2::LEFT_CENTER,
                                                                    &s,
                                                                    FontId::proportional(13.5),
                                                                    if is_sel { tokens.on_secondary_container } else { tokens.on_surface },
                                                                );
                                                                if s_resp.clicked() {
                                                                    run_this = true;
                                                                }
                                                                if showing_history {
                                                                    if icon_button(ui, 24.0, IconKind::Close, tokens.on_surface_variant, tokens.surface_container_highest, "Remove").clicked() {
                                                                        del_this = true;
                                                                    }
                                                                }
                                                            },
                                                        );
                                                        if del_this {
                                                            let _ = self.db.delete_search_history(&s);
                                                            self.search_history = self.db.list_search_history(10).unwrap_or_default();
                                                            self.selected_suggestion = None;
                                                            if self.search_history.is_empty() {
                                                                self.show_suggestions = false;
                                                            }
                                                        } else if run_this {
                                                            self.search_query = s;
                                                            self.run_search();
                                                        }
                                                    }
                                                });
                                        });
                                });
                            sug_hovered = area_resp.response.hovered();
                        }
                        if self.show_suggestions
                            && !resp.has_focus()
                            && !pill_resp.response.hovered()
                            && !sug_hovered
                            && ctx.input(|i| i.pointer.any_click())
                        {
                            self.show_suggestions = false;
                            self.selected_suggestion = None;
                        }
                        if self.is_offline {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                Frame::NONE
                                    .fill(tokens.surface_container_high)
                                    .stroke(Stroke::new(1.0_f32, tokens.warning))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("● Offline")
                                                .size(12.0)
                                                .strong()
                                                .color(tokens.warning),
                                        );
                                    });
                            });
                        }
                    });
                });

            self.render_mini_player(ctx);
        }

        if self.np_open {
            self.render_now_playing(ctx);
        } else {
            egui::SidePanel::left("nav_rail")
                .exact_width(214.0)
                .resizable(false)
                .frame(
                    Frame::NONE
                        .fill(tokens.surface_container_low)
                        .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                        .inner_margin(Margin::symmetric(10, 14)),
                )
                .show(ctx, |ui| {
                    let dl_label = format!("Downloads ({})", self.downloads.len());
                    let items = [
                        (NavTab::Home, IconKind::Home, "Home"),
                        (NavTab::Search, IconKind::Search, "Search"),
                        (NavTab::Library, IconKind::Library, "Library"),
                        (NavTab::Downloads, IconKind::Download, dl_label.as_str()),
                        (NavTab::Settings, IconKind::Settings, "Settings"),
                    ];
                    for (tab, icon, label) in items {
                        let active = self.tab == tab;
                        let bg = if active { tokens.secondary_container } else { Color32::TRANSPARENT };
                        let fg = if active { tokens.on_secondary_container } else { tokens.on_surface_variant };
                        let icon_col = if active { tokens.primary } else { tokens.on_surface_variant };
                        let (rect, resp) = ui.allocate_exact_size(vec2(194.0, 38.0), Sense::click());
                        if active || resp.hovered() {
                            let fill = if active { bg } else { tokens.surface_container_high };
                            ui.painter().rect_filled(rect, 19.0, fill);
                        }
                        let icon_r = Rect::from_center_size(pos_left_center(rect, 20.0), vec2(18.0, 18.0));
                        paint_icon(ui.painter(), icon_r, icon, icon_col);
                        ui.painter().text(
                            pos_left_center(rect, 38.0),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(13.5),
                            fg,
                        );
                        if resp.clicked() {
                            self.tab = tab;
                            self.show_suggestions = false;
                            if tab == NavTab::Search {
                                self.focus_search_next = true;
                            }
                            if matches!(tab, NavTab::Library | NavTab::Downloads) {
                                self.refresh_local_lists();
                            }
                        }
                        ui.add_space(4.0);
                    }

                    m3_setting_divider(ui, &tokens);

                    let btn_label = if self.sidebar_creating_playlist {
                        "Cancel"
                    } else {
                        "+ New Playlist"
                    };
                    if m3_button(ui, btn_label, !self.sidebar_creating_playlist, &tokens).clicked() {
                        self.sidebar_creating_playlist = !self.sidebar_creating_playlist;
                        self.sidebar_new_playlist_name.clear();
                    }

                    if self.sidebar_creating_playlist {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            Frame::NONE
                                .fill(tokens.surface_container_high)
                                .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                                .corner_radius(CornerRadius::same(16))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.sidebar_new_playlist_name)
                                            .frame(false)
                                            .hint_text("Playlist name...")
                                            .desired_width(118.0),
                                    );
                                });
                            if m3_button(ui, "Add", true, &tokens).clicked()
                                && !self.sidebar_new_playlist_name.trim().is_empty()
                            {
                                let name = self.sidebar_new_playlist_name.trim().to_string();
                                self.sidebar_new_playlist_name.clear();
                                self.sidebar_creating_playlist = false;
                                if let Ok(pl) = self.db.create_playlist(&name) {
                                    self.playlists = self.db.list_playlists().unwrap_or_default();
                                    self.notify(format!("Created \"{}\"", pl.name));
                                }
                            }
                        });
                    }

                    ui.add_space(8.0);
                    ScrollArea::vertical()
                        .id_salt("sidebar_playlists")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            // Pinned Liked Songs quick link
                            let liked_active =
                                self.tab == NavTab::Library && self.lib_tab == LibrarySubTab::Liked;
                            let (l_rect, l_resp) = ui.allocate_exact_size(vec2(194.0, 44.0), Sense::click());
                            if liked_active || l_resp.hovered() {
                                let fill = if liked_active {
                                    tokens.secondary_container
                                } else {
                                    tokens.surface_container_high
                                };
                                ui.painter().rect_filled(l_rect, 12.0, fill);
                            }
                            let icon_box = Rect::from_min_size(
                                eframe::egui::pos2(l_rect.left() + 6.0, l_rect.center().y - 15.0),
                                vec2(30.0, 30.0),
                            );
                            ui.painter().rect_filled(icon_box, 8.0, tokens.primary_container);
                            paint_icon(
                                ui.painter(),
                                Rect::from_center_size(icon_box.center(), vec2(15.0, 15.0)),
                                IconKind::Heart,
                                tokens.primary,
                            );
                            let l_clip = Rect::from_min_max(
                                eframe::egui::pos2(l_rect.left() + 42.0, l_rect.top()),
                                eframe::egui::pos2(l_rect.right() - 6.0, l_rect.bottom()),
                            );
                            let lp = ui.painter().with_clip_rect(l_clip);
                            lp.text(
                                eframe::egui::pos2(l_rect.left() + 42.0, l_rect.center().y - 7.5),
                                Align2::LEFT_CENTER,
                                "Liked Songs",
                                FontId::proportional(13.0),
                                if liked_active { tokens.on_secondary_container } else { tokens.on_surface },
                            );
                            lp.text(
                                eframe::egui::pos2(l_rect.left() + 42.0, l_rect.center().y + 8.0),
                                Align2::LEFT_CENTER,
                                format!("{} songs", self.liked_list.len()),
                                FontId::proportional(11.0),
                                tokens.on_surface_variant,
                            );
                            if l_resp.clicked() {
                                self.tab = NavTab::Library;
                                self.lib_tab = LibrarySubTab::Liked;
                                self.refresh_local_lists();
                            }

                            for pl in self.playlists.clone() {
                                let pl_active = self.tab == NavTab::Collection
                                    && self.local_playlist_id == Some(pl.id);
                                let (p_rect, p_resp) =
                                    ui.allocate_exact_size(vec2(194.0, 44.0), Sense::click());
                                if pl_active || p_resp.hovered() {
                                    let fill = if pl_active {
                                        tokens.secondary_container
                                    } else {
                                        tokens.surface_container_high
                                    };
                                    ui.painter().rect_filled(p_rect, 12.0, fill);
                                }
                                let cov_r = Rect::from_min_size(
                                    eframe::egui::pos2(p_rect.left() + 6.0, p_rect.center().y - 15.0),
                                    vec2(30.0, 30.0),
                                );
                                if ui.is_rect_visible(p_rect.expand(80.0)) {
                                    let covers = self.request_playlist_covers(&pl.cover_thumbnails);
                                    paint_playlist_cover(ui, cov_r, 7.0, &covers, &tokens);
                                } else {
                                    ui.painter().rect_filled(cov_r, 7.0, tokens.surface_container_high);
                                }
                                let p_clip = Rect::from_min_max(
                                    eframe::egui::pos2(p_rect.left() + 42.0, p_rect.top()),
                                    eframe::egui::pos2(p_rect.right() - 6.0, p_rect.bottom()),
                                );
                                let pp = ui.painter().with_clip_rect(p_clip);
                                pp.text(
                                    eframe::egui::pos2(p_rect.left() + 42.0, p_rect.center().y - 7.5),
                                    Align2::LEFT_CENTER,
                                    truncate_str(&pl.name, 18),
                                    FontId::proportional(13.0),
                                    if pl_active { tokens.on_secondary_container } else { tokens.on_surface },
                                );
                                pp.text(
                                    eframe::egui::pos2(p_rect.left() + 42.0, p_rect.center().y + 8.0),
                                    Align2::LEFT_CENTER,
                                    format!("{} tracks", pl.track_count),
                                    FontId::proportional(11.0),
                                    tokens.on_surface_variant,
                                );
                                if p_resp.clicked() {
                                    self.open_local_playlist(&pl);
                                }
                            }
                        });
                });

            let custom_bg = !low_ram
                && matches!(
                    self.settings.get("bg_style").map(String::as_str),
                    Some("wallpaper" | "dynamic")
                );
            egui::CentralPanel::default()
                .frame(
                    Frame::NONE
                        .fill(if custom_bg { Color32::TRANSPARENT } else { tokens.surface })
                        .inner_margin(Margin::symmetric(22, 16)),
                )
                .show(ctx, |ui| {
                    if !low_ram {
                        match self.settings.get("bg_style").map(String::as_str) {
                            Some("wallpaper") => {
                                let rect = ui.max_rect();
                                ui.painter().rect_filled(rect, 0.0, tokens.surface);
                                if let Some(ref wtex) = self.wallpaper_tex {
                                    egui::Image::from_texture(wtex)
                                        .fit_to_exact_size(rect.size())
                                        .paint_at(ui, rect);
                                    let dim = self
                                        .settings
                                        .get("wallpaper_dim")
                                        .and_then(|s| s.parse::<f32>().ok())
                                        .unwrap_or(0.75)
                                        .clamp(0.50, 0.92);
                                    let alpha = (dim * 255.0).round() as u8;
                                    ui.painter().rect_filled(
                                        rect,
                                        0.0,
                                        Color32::from_rgba_unmultiplied(
                                            tokens.surface.r(),
                                            tokens.surface.g(),
                                            tokens.surface.b(),
                                            alpha,
                                        ),
                                    );
                                }
                            }
                            Some("dynamic") => {
                                let rect = ui.max_rect();
                                let mut mesh = Mesh::default();
                                let top = Color32::from_rgb(
                                    ((tokens.surface.r() as u16 * 2 + tokens.primary_container.r() as u16) / 3) as u8,
                                    ((tokens.surface.g() as u16 * 2 + tokens.primary_container.g() as u16) / 3) as u8,
                                    ((tokens.surface.b() as u16 * 2 + tokens.primary_container.b() as u16) / 3) as u8,
                                );
                                mesh.colored_vertex(rect.left_top(), top);
                                mesh.colored_vertex(rect.right_top(), top);
                                mesh.colored_vertex(rect.right_bottom(), tokens.surface);
                                mesh.colored_vertex(rect.left_bottom(), tokens.surface);
                                mesh.add_triangle(0, 1, 2);
                                mesh.add_triangle(0, 2, 3);
                                ui.painter().add(egui::Shape::mesh(mesh));
                            }
                            _ => {}
                        }
                    }
                    if !self.update_banner_dismissed {
                        if let Some(info) = self.available_update.clone() {
                            Frame::NONE
                                .fill(tokens.primary_container)
                                .corner_radius(CornerRadius::same(14))
                                .inner_margin(Margin::symmetric(14, 9))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "Morible Desktop v{} is available",
                                                info.version
                                            ))
                                            .size(13.5)
                                            .strong()
                                            .color(tokens.on_primary_container),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if icon_button(
                                                ui,
                                                24.0,
                                                IconKind::Close,
                                                tokens.on_primary_container,
                                                Color32::TRANSPARENT,
                                                "Dismiss",
                                            )
                                            .clicked()
                                            {
                                                self.update_banner_dismissed = true;
                                            }
                                            if m3_button(ui, "View & Update", true, &tokens).clicked() {
                                                self.tab = NavTab::Settings;
                                            }
                                        });
                                    });
                                });
                            ui.add_space(10.0);
                        }
                    }
                    ScrollArea::vertical().id_salt("main_scroll").show(ui, |ui| match self.tab {
                        NavTab::Home => self.render_home(ui),
                        NavTab::Search => self.render_search(ui),
                        NavTab::Library => self.render_library(ui),
                        NavTab::Downloads => self.render_downloads(ui),
                        NavTab::Settings => self.render_settings(ui, ctx),
                        NavTab::Collection => self.render_collection(ui),
                    });
                });
        }

        self.render_modals(ctx);

        if let Some((msg, until)) = self.toast.clone() {
            if Instant::now() < until {
                let y_off = if self.np_open { -24.0 } else { -98.0 };
                egui::Area::new(egui::Id::new("toast_area"))
                    .order(egui::Order::Tooltip)
                    .anchor(Align2::CENTER_BOTTOM, vec2(0.0, y_off))
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(tokens.surface_container_highest)
                            .stroke(Stroke::new(1.0_f32, tokens.outline_variant))
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(16, 8))
                            .show(ui, |ui| {
                                ui.label(RichText::new(msg).size(13.0).color(tokens.on_surface));
                            });
                    });
            } else {
                self.toast = None;
            }
        }
    }
}

fn pos_left_center(rect: Rect, x_off: f32) -> Pos2 {
    Pos2::new(rect.left() + x_off, rect.center().y)
}

fn stored_to_track(s: StoredTrack) -> TrackItem {
    TrackItem {
        video_id: s.video_id,
        title: s.title,
        artist: s.artist,
        artist_id: None,
        album: s.album,
        album_id: None,
        thumbnail: s.thumbnail,
        duration_secs: s.duration_secs,
        duration_text: if s.duration_secs > 0 {
            fmt_secs(s.duration_secs)
        } else {
            String::new()
        },
        is_video: false,
        is_autoplay: false,
    }
}

fn track_to_stored(t: &TrackItem) -> StoredTrack {
    StoredTrack {
        video_id: t.video_id.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        thumbnail: t.thumbnail.clone(),
        duration_secs: t.duration_secs,
        timestamp: 0,
    }
}

fn fmt_secs(secs: i64) -> String {
    if secs <= 0 {
        return "0:00".into();
    }
    let m = secs / 60;
    let s = secs % 60;
    format!("{}:{:02}", m, s)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn size_thumb_url(raw: &str, large: bool) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let target = if large { "w544-h544" } else { "w226-h226" };
    if s.contains("googleusercontent.com") && s.contains("=w") {
        if let Some(eq) = s.rfind('=') {
            return format!("{}={}-l90-rj", &s[..eq], target);
        }
    }
    s.to_string()
}

async fn fetch_image_rgba(
    http: &reqwest::Client,
    url: &str,
    local_cover: Option<PathBuf>,
    extract_seed: bool,
    low_ram: bool,
) -> Result<([usize; 2], Vec<u8>, Option<[u8; 3]>), String> {
    let bytes = if let Some(path) = local_cover.filter(|p| p.is_file()) {
        tokio::fs::read(&path).await.map_err(|e| e.to_string())?
    } else {
        if url.trim().is_empty() {
            return Err("empty cover URL".to_string());
        }
        let resp = http
            .get(url)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        resp.bytes().await.map_err(|e| e.to_string())?.to_vec()
    };
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let (lg, sm) = if low_ram { (320, 96) } else { (480, 160) };
    let img = if extract_seed {
        img.thumbnail(lg, lg)
    } else {
        img.thumbnail(sm, sm)
    };
    let seed = if extract_seed {
        Some(extract_seed_from_image(&img))
    } else {
        None
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok((size, rgba.into_raw(), seed))
}

fn parse_bar_style(s: &str, low_ram: bool) -> ProgressBarStyle {
    if low_ram {
        return ProgressBarStyle::Flat;
    }
    match s.trim().to_ascii_lowercase().as_str() {
        "flat" => ProgressBarStyle::Flat,
        "pill" => ProgressBarStyle::Pill,
        "segmented" => ProgressBarStyle::Segmented,
        _ => ProgressBarStyle::Wavy,
    }
}

fn parse_thumb_style(s: &str, low_ram: bool) -> ThumbStyle {
    if low_ram {
        return ThumbStyle::Dot;
    }
    match s.trim().to_ascii_lowercase().as_str() {
        "bar" => ThumbStyle::Bar,
        "pill" => ThumbStyle::Pill,
        "hidden" => ThumbStyle::Hidden,
        _ => ThumbStyle::Dot,
    }
}

#[cfg(not(target_os = "windows"))]
fn resolve_linux_font_via_fc_match(pattern: &str) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() || !std::path::Path::new(&path).is_file() {
        None
    } else {
        Some(path)
    }
}

fn font_path_for_choice(choice: &str, custom_path: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        match choice {
            "Arial" => Some("C:\\Windows\\Fonts\\arial.ttf".to_string()),
            "Calibri" => Some("C:\\Windows\\Fonts\\calibri.ttf".to_string()),
            "Consolas" => Some("C:\\Windows\\Fonts\\consola.ttf".to_string()),
            "Georgia" => Some("C:\\Windows\\Fonts\\georgia.ttf".to_string()),
            "Custom" => {
                let trimmed = custom_path.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            _ => None,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        match choice {
            "Arial" => resolve_linux_font_via_fc_match("Arial:sans-serif"),
            "Calibri" => resolve_linux_font_via_fc_match("Carlito:sans-serif"),
            "Consolas" => resolve_linux_font_via_fc_match("monospace"),
            "Georgia" => resolve_linux_font_via_fc_match("serif"),
            "Custom" => {
                let trimmed = custom_path.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            _ => resolve_linux_font_via_fc_match("sans-serif"),
        }
    }
}

fn load_windows_fonts(ctx: &egui::Context) {
    load_windows_fonts_custom(ctx, None);
}

fn load_windows_fonts_custom(ctx: &egui::Context, custom_font_path: Option<&str>) {
    let mut fonts = FontDefinitions::default();
    if let Some(p) = custom_font_path.filter(|s| !s.trim().is_empty()) {
        if let Ok(custom_bytes) = std::fs::read(p) {
            fonts
                .font_data
                .insert("studio_custom".into(), Arc::new(FontData::from_owned(custom_bytes)));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                fam.insert(0, "studio_custom".into());
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(reg) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
            fonts.font_data.insert("segoe_ui".into(), Arc::new(FontData::from_owned(reg)));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                let insert_idx = usize::from(fonts.font_data.contains_key("studio_custom"));
                fam.insert(insert_idx.min(fam.len()), "segoe_ui".into());
            }
        }
        if let Ok(icons) = std::fs::read("C:\\Windows\\Fonts\\SegoeIcons.ttf") {
            fonts.font_data.insert("fluent_icons".into(), Arc::new(FontData::from_owned(icons)));
            fonts
                .families
                .insert(FontFamily::Name("icons".into()), vec!["fluent_icons".into()]);
            HAS_FLUENT_ICONS.store(true, Ordering::Relaxed);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if !fonts.font_data.contains_key("studio_custom") {
            if let Some(sys_path) = resolve_linux_font_via_fc_match("sans-serif") {
                if let Ok(reg) = std::fs::read(sys_path) {
                    fonts.font_data.insert("system_sans".into(), Arc::new(FontData::from_owned(reg)));
                    if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                        fam.insert(0, "system_sans".into());
                    }
                }
            }
        }
    }
    ctx.set_fonts(fonts);
}

fn apply_egui_visuals(
    ctx: &egui::Context,
    tokens: &ThemeTokens,
    font_scale: f32,
    density: &str,
) {
    let (item_sp, btn_pad) = match density {
        "compact" => (vec2(8.0, 5.0), vec2(12.0, 6.0)),
        "spacious" => (vec2(14.0, 12.0), vec2(20.0, 11.0)),
        _ => (vec2(10.0, 8.0), vec2(16.0, 9.0)),
    };
    ctx.style_mut(|s| {
        s.spacing.item_spacing = item_sp;
        s.spacing.button_padding = btn_pad;
        s.spacing.interact_size = vec2(40.0, 22.0);
        s.spacing.window_margin = Margin::same(20);
        s.spacing.scroll = egui::style::ScrollStyle {
            floating: false,
            bar_width: 6.0,
            handle_min_length: 24.0,
            bar_inner_margin: 8.0,
            bar_outer_margin: 2.0,
            ..egui::style::ScrollStyle::solid()
        };

        s.text_styles.insert(TextStyle::Heading, FontId::proportional(24.0 * font_scale));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.0 * font_scale));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(13.5 * font_scale));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.0 * font_scale));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.0 * font_scale));

        let mut v = egui::Visuals::dark();
        v.window_fill = tokens.surface_container_high;
        v.panel_fill = tokens.surface;
        v.extreme_bg_color = tokens.surface_container_low;
        v.widgets.noninteractive.corner_radius = CornerRadius::same(10);
        v.widgets.inactive.corner_radius = CornerRadius::same(10);
        v.widgets.hovered.corner_radius = CornerRadius::same(10);
        v.widgets.active.corner_radius = CornerRadius::same(10);
        v.widgets.open.corner_radius = CornerRadius::same(10);
        v.widgets.inactive.bg_fill = tokens.surface_container_high;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, tokens.on_surface);
        v.widgets.hovered.bg_fill = tokens.surface_container_highest;
        v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, tokens.on_surface);
        v.widgets.active.bg_fill = tokens.primary_container;
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, tokens.on_primary_container);
        v.selection.bg_fill = tokens.primary_container;
        v.selection.stroke = Stroke::new(1.0_f32, tokens.primary);
        s.visuals = v;
    });
}

fn promote_queue_selection(
    queue: &mut Vec<TrackItem>,
    cur_idx: Option<usize>,
    picked_idx: usize,
) -> Option<usize> {
    if picked_idx >= queue.len() {
        return cur_idx;
    }
    if let Some(cur) = cur_idx {
        if picked_idx > cur + 1 {
            let mut picked = queue.remove(picked_idx);
            picked.is_autoplay = false;
            let target = (cur + 1).min(queue.len());
            queue.insert(target, picked);
            return Some(target);
        }
    }
    Some(picked_idx)
}

fn shuffle_main_queue(
    queue: &mut Vec<TrackItem>,
    cur_idx: Option<usize>,
    seed: u64,
) -> (Vec<String>, Option<usize>) {
    let cur_vid = cur_idx
        .and_then(|i| queue.get(i))
        .map(|t| t.video_id.clone());
    let mut main: Vec<TrackItem> = Vec::new();
    let mut recs: Vec<TrackItem> = Vec::new();
    for item in queue.drain(..) {
        if item.is_autoplay {
            recs.push(item);
        } else {
            main.push(item);
        }
    }
    let orig_order: Vec<String> = main.iter().map(|t| t.video_id.clone()).collect();
    if main.len() > 1 {
        let cur_in_main = cur_vid
            .as_deref()
            .and_then(|v| main.iter().position(|t| t.video_id == v));
        if let Some(pos) = cur_in_main {
            main.swap(0, pos);
            if main.len() > 2 {
                let tail = &mut main[1..];
                let before: Vec<String> = tail.iter().map(|t| t.video_id.clone()).collect();
                let mut rng = seed | 1;
                for i in (1..tail.len()).rev() {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    let j = rng as usize % (i + 1);
                    tail.swap(i, j);
                }
                if tail
                    .iter()
                    .map(|t| t.video_id.as_str())
                    .eq(before.iter().map(String::as_str))
                {
                    tail.rotate_left(1);
                }
            }
        } else {
            let before: Vec<String> = main.iter().map(|t| t.video_id.clone()).collect();
            let mut rng = seed | 1;
            for i in (1..main.len()).rev() {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                let j = rng as usize % (i + 1);
                main.swap(i, j);
            }
            if main
                .iter()
                .map(|t| t.video_id.as_str())
                .eq(before.iter().map(String::as_str))
            {
                main.rotate_left(1);
            }
        }
    }
    queue.extend(main);
    queue.extend(recs);
    let new_cur = cur_vid
        .as_deref()
        .and_then(|v| queue.iter().position(|t| t.video_id == v))
        .or_else(|| cur_idx.map(|i| i.min(queue.len().saturating_sub(1))));
    (orig_order, new_cur)
}

fn unshuffle_main_queue(
    queue: &mut Vec<TrackItem>,
    cur_idx: Option<usize>,
    orig_order: &[String],
) -> Option<usize> {
    let cur_vid = cur_idx
        .and_then(|i| queue.get(i))
        .map(|t| t.video_id.clone());
    let mut main: Vec<TrackItem> = Vec::new();
    let mut recs: Vec<TrackItem> = Vec::new();
    for item in queue.drain(..) {
        if item.is_autoplay {
            recs.push(item);
        } else {
            main.push(item);
        }
    }
    let mut restored: Vec<TrackItem> = Vec::with_capacity(main.len());
    for vid in orig_order {
        if let Some(pos) = main.iter().position(|t| &t.video_id == vid) {
            restored.push(main.remove(pos));
        }
    }
    restored.extend(main);
    queue.extend(restored);
    queue.extend(recs);
    cur_vid
        .as_deref()
        .and_then(|v| queue.iter().position(|t| t.video_id == v))
        .or_else(|| cur_idx.map(|i| i.min(queue.len().saturating_sub(1))))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListenOutcome {
    Completed,
    Skipped,
    Neutral,
}

fn classify_listen_outcome(listened_secs: f32, duration_secs: f32) -> ListenOutcome {
    if duration_secs >= 30.0 && listened_secs >= 30.0 && listened_secs >= duration_secs * 0.80 {
        ListenOutcome::Completed
    } else if duration_secs >= 30.0
        && listened_secs >= 1.0
        && listened_secs < 25.0
        && listened_secs < duration_secs * 0.20
    {
        ListenOutcome::Skipped
    } else {
        ListenOutcome::Neutral
    }
}

fn maybe_heal_track_artist(current_artist: &mut String, resolved_author: Option<&str>) -> bool {
    if !crate::innertube::is_placeholder_artist(current_artist) {
        return false;
    }
    let Some(candidate) = resolved_author.map(str::trim) else {
        return false;
    };
    if candidate.is_empty() || crate::innertube::is_placeholder_artist(candidate) {
        return false;
    }
    *current_artist = candidate.to_string();
    true
}

fn build_bug_report_diagnostics(
    version: &str,
    video_mode: &str,
    video_quality: &str,
    audio_quality: &str,
    low_ram: bool,
    ram_mb: f64,
    region: &str,
    output_device: &str,
    audio_format: &str,
    seek_calls: u64,
    last_error: Option<&str>,
) -> String {
    let err_line = last_error
        .map(|e| truncate_str(e.trim(), 220))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "none".to_string());
    format!(
        "App: Morible Desktop v{}\nOS: {} ({})\nRegion: {}\nVideo Mode: {} | Video Quality: {} | Audio Quality: {} | Low RAM: {} ({:.1} MB)\nAudio Output: {}\nAudio Format: {}\nSeek Calls: {}\nLast Error: {}",
        version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        region,
        video_mode,
        video_quality,
        audio_quality,
        low_ram,
        ram_mb,
        truncate_str(output_device.trim(), 80),
        truncate_str(audio_format.trim(), 120),
        seek_calls,
        err_line
    )
}

fn build_github_bug_report_url(diagnostics: &str) -> String {
    let body = format!(
        "## Deskripsi Masalah / Bug Description\nJelaskan apa yang terjadi:\n\n## Langkah Reproduksi\n1. \n2. \n\n## Info Diagnostik (Auto-filled)\n```text\n{}\n```",
        diagnostics
    );
    let base = format!(
        "https://github.com/{}/{}/issues/new",
        updater::REPO_OWNER,
        updater::REPO_NAME
    );
    url::Url::parse_with_params(
        &base,
        &[("labels", "bug"), ("title", "[Bug] "), ("body", body.as_str())],
    )
    .map(|u| u.into())
    .unwrap_or_else(|_| format!("https://github.com/{}/{}/issues", updater::REPO_OWNER, updater::REPO_NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_track(id: &str, auto: bool) -> TrackItem {
        TrackItem {
            video_id: id.into(),
            title: id.into(),
            artist: "Artist".into(),
            artist_id: None,
            album: String::new(),
            album_id: None,
            thumbnail: String::new(),
            duration_secs: 180,
            duration_text: "3:00".into(),
            is_video: false,
            is_autoplay: auto,
        }
    }

    #[test]
    fn smart_queue_promote_moves_bottom_track_below_current_without_splitting_autoplay() {
        let mut q = vec![
            mk_track("A", false),
            mk_track("B", false),
            mk_track("C", true),
            mk_track("D", true),
            mk_track("E", true),
        ];
        let next = promote_queue_selection(&mut q, Some(0), 4);
        assert_eq!(next, Some(1));
        let ids: Vec<&str> = q.iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids, vec!["A", "E", "B", "C", "D"]);
        assert!(!q[1].is_autoplay);
        assert!(!q[2].is_autoplay);
        assert!(q[3].is_autoplay);
    }

    #[test]
    fn bug_report_url_encodes_diagnostics_without_leaking_secrets() {
        let diag = build_bug_report_diagnostics(
            "1.3",
            "auto",
            "480",
            "high",
            true,
            42.5,
            "ID",
            "Headphones",
            "Opus itag=251 158kbps (ANDROID_VR_1_65_10) | Decoded: Opus 48.0kHz 2ch",
            3,
            Some("Playback failed: 403"),
        );
        assert!(diag.contains("Morible Desktop v1.3"));
        assert!(diag.contains("Region: ID"));
        assert!(diag.contains("Audio Format:"));
        assert!(diag.contains("Seek Calls: 3"));
        assert!(!diag.to_ascii_lowercase().contains("cookie"));
        let url = build_github_bug_report_url(&diag);
        assert!(url.starts_with("https://github.com/Moonligh-arch/Morible/issues/new?"));
        assert!(url.contains("labels=bug"));
        assert!(url.contains("Morible+Desktop+v1.3"));
    }

    #[test]
    fn bounded_auto_heal_only_replaces_placeholder_artists() {
        for placeholder in ["", "-", "Song", "VIDEO", "41M views", "1,2 rb penayangan"] {
            let mut artist = placeholder.to_string();
            assert!(maybe_heal_track_artist(&mut artist, Some("  Rony Parulian ")));
            assert_eq!(artist, "Rony Parulian");
        }

        let mut real_artist = "Dendi Nata".to_string();
        assert!(!maybe_heal_track_artist(&mut real_artist, Some("Other Name")));
        assert_eq!(real_artist, "Dendi Nata");

        let mut song_artist = "Song".to_string();
        assert!(!maybe_heal_track_artist(&mut song_artist, Some("Video")));
        assert_eq!(song_artist, "Song");
    }

    #[test]
    fn listen_outcome_classifies_completion_skip_and_neutral() {
        assert_eq!(classify_listen_outcome(165.0, 200.0), ListenOutcome::Completed);
        assert_eq!(classify_listen_outcome(10.0, 200.0), ListenOutcome::Skipped);
        assert_eq!(classify_listen_outcome(60.0, 200.0), ListenOutcome::Neutral);
        assert_eq!(classify_listen_outcome(10.0, 20.0), ListenOutcome::Neutral);
    }

    #[test]
    fn low_ram_locks_slider_and_thumb_styles_to_static_defaults() {
        assert_eq!(parse_bar_style("wavy", true), ProgressBarStyle::Flat);
        assert_eq!(parse_bar_style("segmented", true), ProgressBarStyle::Flat);
        assert_eq!(parse_thumb_style("pill", true), ThumbStyle::Dot);
        assert_eq!(parse_thumb_style("hidden", true), ThumbStyle::Dot);

        assert_eq!(parse_bar_style("segmented", false), ProgressBarStyle::Segmented);
        assert_eq!(parse_bar_style("pill", false), ProgressBarStyle::Pill);
        assert_eq!(parse_thumb_style("bar", false), ThumbStyle::Bar);
        assert_eq!(parse_thumb_style("hidden", false), ThumbStyle::Hidden);
    }

    #[test]
    fn accent_preset_resolves_fixed_and_dynamic_seeds() {
        let dyn_seed = [10, 20, 30];
        assert_eq!(resolve_accent_seed("dynamic", dyn_seed, true), dyn_seed);
        assert_eq!(resolve_accent_seed("dynamic", dyn_seed, false), DEFAULT_SEED_RGB);
        assert_eq!(resolve_accent_seed("emerald", dyn_seed, true), [52, 211, 153]);
        assert_eq!(resolve_accent_seed("sky", dyn_seed, false), [56, 189, 248]);
    }

    #[test]
    fn visual_shuffle_and_unshuffle_preserves_current_and_keeps_autoplay_at_bottom() {
        let mut q = vec![
            mk_track("1", false),
            mk_track("2", false),
            mk_track("3", false),
            mk_track("4", false),
            mk_track("R1", true),
            mk_track("R2", true),
        ];
        // Playing track "2" (idx 1) when Shuffle turns ON
        let (orig, cur_after_shuf) = shuffle_main_queue(&mut q, Some(1), 42);
        assert_eq!(cur_after_shuf, Some(0));
        assert_eq!(q[0].video_id, "2");
        assert_eq!(q[4].video_id, "R1");
        assert_eq!(q[5].video_id, "R2");
        assert_ne!(
            q[..4].iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(),
            vec!["1", "2", "3", "4"]
        );

        // Turn Shuffle OFF -> original 1,2,3,4 restored and playing "2" tracked at idx 1
        let cur_restored = unshuffle_main_queue(&mut q, cur_after_shuf, &orig);
        assert_eq!(cur_restored, Some(1));
        let ids: Vec<&str> = q.iter().map(|t| t.video_id.as_str()).collect();
        assert_eq!(ids, vec!["1", "2", "3", "4", "R1", "R2"]);
    }
}
