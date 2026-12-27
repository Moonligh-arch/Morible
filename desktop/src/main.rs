#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod clients;
mod db;
mod download;
mod innertube;
mod lyrics;
mod mem;
mod mp4_defrag;
mod stream;
mod theme;
mod ui;
mod updater;
mod video;
mod widgets;

use audio::AudioEngine;
use db::Db;
use innertube::InnerTubeClient;
use stream::StreamResolver;
use std::sync::Arc;
use std::time::Duration;
use ui::MoribleApp;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    updater::cleanup_old_binary();

    let db = Arc::new(Db::open_default().expect("open SQLite database"));
    let low_ram = db
        .get_setting("low_ram_mode")
        .ok()
        .flatten()
        .map(|v| v == "true")
        .unwrap_or(true);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(if low_ram { 2 } else { 4 })
        .enable_all()
        .build()
        .expect("create tokio runtime");

    let http = reqwest::Client::builder()
        .gzip(true)
        .deflate(true)
        .connect_timeout(Duration::from_secs(12))
        .tcp_keepalive(Duration::from_secs(30))
        .pool_max_idle_per_host(6)
        .build()
        .expect("build reqwest client");

    let innertube = Arc::new(InnerTubeClient::new(http.clone()));
    let resolver = Arc::new(StreamResolver::new(http.clone()));
    let audio = Arc::new(AudioEngine::new().expect("initialize audio output"));

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1240.0, 780.0])
        .with_min_inner_size([900.0, 620.0])
        .with_title("Morible Desktop");
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let rt_handle = rt.handle().clone();
    eframe::run_native(
        "Morible Desktop",
        options,
                Box::new(move |cc| {
            Ok(Box::new(MoribleApp::new(
                cc,
                rt_handle,
                http,
                db,
                innertube,
                resolver,
                audio,
            )))
        }),
    )
}
