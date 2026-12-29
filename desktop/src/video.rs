use std::path::PathBuf;
#[cfg(any(not(target_os = "windows"), test))]
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(target_os = "windows")]
use windows::core::{HSTRING, PCWSTR, PROPVARIANT};
#[cfg(target_os = "windows")]
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
    MFSTARTUP_NOSOCKET, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
#[cfg(target_os = "windows")]
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Clone)]
pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

/// Computes an even-dimension target `(width, height)` capped at `max_h` (clamped 144..=1080)
/// while preserving aspect ratio. Returns `(0, 0)` on invalid source dimensions.
#[cfg(any(not(target_os = "windows"), test))]
pub fn compute_scaled_video_dims(src_w: usize, src_h: usize, max_h: usize) -> (usize, usize) {
    if src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    let cap_h = max_h.clamp(144, 1080);
    let target_h = ((src_h.min(cap_h) / 2).max(1)) * 2;
    let raw_w = (src_w as f64) * (target_h as f64) / (src_h as f64);
    let target_w = ((raw_w / 2.0).round() as usize).max(1) * 2;
    (target_w, target_h)
}

/// Builds `ffmpeg` CLI arguments for bounded raw RGBA pipe decoding on Linux/Unix.
#[cfg(any(not(target_os = "windows"), test))]
pub fn build_ffmpeg_pipe_args(
    path: &Path,
    start_ms: u64,
    w: usize,
    h: usize,
    fps: u32,
    use_hwaccel: bool,
) -> Vec<String> {
    let mut args = vec!["-v".to_string(), "error".to_string()];
    if use_hwaccel {
        args.push("-hwaccel".to_string());
        args.push("auto".to_string());
    }
    if start_ms > 0 {
        args.push("-ss".to_string());
        args.push(format!("{:.3}", start_ms as f64 / 1000.0));
    }
    args.push("-i".to_string());
    args.push(path.to_string_lossy().to_string());
    args.push("-an".to_string());
    args.push("-sn".to_string());
    args.push("-dn".to_string());
    args.push("-vf".to_string());
    args.push(format!(
        "scale={}:{}:flags=fast_bilinear,fps={}",
        w.max(2),
        h.max(2),
        fps.max(1)
    ));
    args.push("-f".to_string());
    args.push("rawvideo".to_string());
    args.push("-pix_fmt".to_string());
    args.push("rgba".to_string());
    args.push("pipe:1".to_string());
    args
}

enum VideoCmd {
    Load(PathBuf),
    SeekMs(u64),
    Stop,
}

pub struct VideoDecoder {
    tx: Sender<VideoCmd>,
    latest: Arc<Mutex<Option<VideoFrame>>>,
    last_error: Arc<Mutex<Option<String>>>,
    audio_pos_ms: Arc<AtomicI64>,
    is_playing: Arc<AtomicBool>,
    min_interval_ms: Arc<AtomicI64>,
    max_height: Arc<AtomicUsize>,
}

impl VideoDecoder {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<VideoCmd>();
        let latest = Arc::new(Mutex::new(None));
        let latest_bg = latest.clone();
        let last_error = Arc::new(Mutex::new(None));
        let err_bg = last_error.clone();
        let audio_pos_ms = Arc::new(AtomicI64::new(0));
        let pos_bg = audio_pos_ms.clone();
        let is_playing = Arc::new(AtomicBool::new(false));
        let playing_bg = is_playing.clone();
        let min_interval_ms = Arc::new(AtomicI64::new(40));
        let interval_bg = min_interval_ms.clone();
        let max_height = Arc::new(AtomicUsize::new(480));
        let max_h_bg = max_height.clone();

        #[cfg(target_os = "windows")]
        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);
            }

            let mut reader: Option<IMFSourceReader> = None;
            let mut width: usize = 0;
            let mut height: usize = 0;
            let mut stride: i32 = 0;
            let mut seq: u64 = 0;
            let mut next_frame: Option<(i64, Vec<u8>)> = None;
            let mut skipped_frames: u32 = 0;
            let mut last_published_ts_ms: i64 = i64::MIN;

            loop {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        VideoCmd::Load(path) => {
                            let _ = max_h_bg.load(Ordering::Relaxed);
                            reader = None;
                            next_frame = None;
                            skipped_frames = 0;
                            last_published_ts_ms = i64::MIN;
                            if let Ok(mut g) = latest_bg.lock() {
                                *g = None;
                            }
                            if let Ok(mut g) = err_bg.lock() {
                                *g = None;
                            }
                            match open_source_reader(&path) {
                                Ok((r, w, h, st)) => {
                                    width = w;
                                    height = h;
                                    stride = st;
                                    reader = Some(r);
                                }
                                Err(e) => {
                                    if let Ok(mut g) = err_bg.lock() {
                                        *g = Some(e);
                                    }
                                }
                            }
                        }
                        VideoCmd::SeekMs(ms) => {
                            next_frame = None;
                            last_published_ts_ms = i64::MIN;
                            if let Some(ref r) = reader {
                                let pos_100ns = (ms as i64) * 10_000;
                                let prop = PROPVARIANT::from(pos_100ns);
                                unsafe {
                                    let _ = r.SetCurrentPosition(&windows::core::GUID::zeroed(), &prop);
                                }
                            }
                        }
                        VideoCmd::Stop => {
                            reader = None;
                            next_frame = None;
                            last_published_ts_ms = i64::MIN;
                            if let Ok(mut g) = latest_bg.lock() {
                                *g = None;
                            }
                        }
                    }
                }

                let Some(ref r) = reader else {
                    match rx.recv() {
                        Ok(cmd) => {
                            if let VideoCmd::Load(path) = cmd {
                                last_published_ts_ms = i64::MIN;
                                if let Ok(mut g) = err_bg.lock() {
                                    *g = None;
                                }
                                match open_source_reader(&path) {
                                    Ok((nr, w, h, st)) => {
                                        width = w;
                                        height = h;
                                        stride = st;
                                        reader = Some(nr);
                                    }
                                    Err(e) => {
                                        if let Ok(mut g) = err_bg.lock() {
                                            *g = Some(e);
                                        }
                                    }
                                }
                            }
                        }
                        Err(_) => break,
                    }
                    continue;
                };

                if !playing_bg.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(40));
                    continue;
                }

                if next_frame.is_none() {
                    let min_iv = interval_bg.load(Ordering::Relaxed);
                    match read_next_rgba_frame(r, width, height, stride, min_iv, last_published_ts_ms) {
                        Ok(SampleOutcome::Frame(f)) => next_frame = Some(f),
                        Ok(SampleOutcome::Skipped) => {
                            std::thread::sleep(Duration::from_millis(8));
                            continue;
                        }
                        Ok(SampleOutcome::Empty) => {
                            std::thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                        Err(_) => {
                            reader = None;
                            continue;
                        }
                    }
                }

                if let Some((ts_ms, _)) = next_frame {
                    let audio_ms = pos_bg.load(Ordering::Relaxed);
                    let diff = ts_ms - audio_ms;
                    if diff > 14 {
                        std::thread::sleep(Duration::from_millis((diff.min(30)) as u64));
                        continue;
                    }
                    if diff < -2000 {
                        next_frame = None;
                        skipped_frames = 0;
                        last_published_ts_ms = i64::MIN;
                        let pos_100ns = (audio_ms.max(0)) * 10_000;
                        let prop = PROPVARIANT::from(pos_100ns);
                        unsafe {
                            let _ = r.SetCurrentPosition(&windows::core::GUID::zeroed(), &prop);
                        }
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    if diff < -350 {
                        next_frame = None;
                        skipped_frames += 1;
                        if skipped_frames % 4 == 0 {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        continue;
                    }
                    skipped_frames = 0;
                    if let Some((f_ts, rgba)) = next_frame.take() {
                        last_published_ts_ms = f_ts;
                        seq += 1;
                        if let Ok(mut g) = latest_bg.lock() {
                            *g = Some(VideoFrame {
                                width,
                                height,
                                rgba,
                                seq,
                            });
                        }
                    }
                }
            }

            drop(reader);
            unsafe {
                let _ = MFShutdown();
                CoUninitialize();
            }
        });

        #[cfg(not(target_os = "windows"))]
        std::thread::spawn(move || {
            linux_video_worker(
                rx,
                latest_bg,
                err_bg,
                pos_bg,
                playing_bg,
                interval_bg,
                max_h_bg,
            );
        });

        Self {
            tx,
            latest,
            last_error,
            audio_pos_ms,
            is_playing,
            min_interval_ms,
            max_height,
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_max_height(&self, max_height: usize) {
        self.max_height
            .store(max_height.clamp(144, 1080), Ordering::Relaxed);
    }

    pub fn sync_playback(&self, ms: i64, playing: bool, min_interval_ms: i64) {
        self.audio_pos_ms.store(ms, Ordering::Relaxed);
        self.is_playing.store(playing, Ordering::Relaxed);
        self.min_interval_ms.store(min_interval_ms.max(0), Ordering::Relaxed);
    }

    pub fn load(&self, path: PathBuf) {
        let _ = self.tx.send(VideoCmd::Load(path));
    }

    pub fn seek(&self, pos: Duration) {
        let _ = self.tx.send(VideoCmd::SeekMs(pos.as_millis() as u64));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(VideoCmd::Stop);
    }

    pub fn take_frame(&self) -> Option<VideoFrame> {
        self.latest.lock().ok().and_then(|mut g| g.take())
    }
}

#[cfg(target_os = "windows")]
const MF_HW_TRANSFORMS_GUID: windows::core::GUID =
    windows::core::GUID::from_u128(0xa634a91c_822b_41b9_a494_4de4643612b0);

#[cfg(target_os = "windows")]
fn open_source_reader_with_hw(
    flat_path: &PathBuf,
    enable_hw: bool,
) -> Result<(IMFSourceReader, usize, usize, i32), String> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, if enable_hw { 2 } else { 1 })
            .map_err(|e| format!("MFCreateAttributes: {e}"))?;
        let attrs = attrs.ok_or_else(|| "MFCreateAttributes null".to_string())?;
        attrs
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .map_err(|e| format!("SetUINT32: {e}"))?;
        if enable_hw {
            let _ = attrs.SetUINT32(&MF_HW_TRANSFORMS_GUID, 1);
        }

        let wide = HSTRING::from(flat_path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs)
            .map_err(|e| format!("MFCreateSourceReaderFromURL: {e}"))?;

        let out_type: IMFMediaType =
            MFCreateMediaType().map_err(|e| format!("MFCreateMediaType: {e}"))?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| format!("SetGUID major: {e}"))?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| format!("SetGUID RGB32: {e}"))?;
        reader
            .SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &out_type,
            )
            .map_err(|e| format!("SetCurrentMediaType RGB32: {e}"))?;

        let cur_type = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|e| format!("GetCurrentMediaType: {e}"))?;
        let packed = cur_type
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .map_err(|e| format!("GetUINT64 frame size: {e}"))?;
        let width = (packed >> 32) as usize;
        let height = (packed & 0xFFFF_FFFF) as usize;
        if width == 0 || height == 0 {
            return Err("Video track has zero frame size".into());
        }
        let stride = cur_type
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or((width * 4) as i32);
        Ok((reader, width, height, stride))
    }
}

#[cfg(target_os = "windows")]
fn open_source_reader(path: &PathBuf) -> Result<(IMFSourceReader, usize, usize, i32), String> {
    let flat_path = crate::mp4_defrag::ensure_flat_mp4(path)?;
    open_source_reader_with_hw(&flat_path, true)
        .or_else(|_| open_source_reader_with_hw(&flat_path, false))
}

#[cfg(target_os = "windows")]
enum SampleOutcome {
    Frame((i64, Vec<u8>)),
    Skipped,
    Empty,
}

#[cfg(target_os = "windows")]
fn read_next_rgba_frame(
    reader: &IMFSourceReader,
    width: usize,
    height: usize,
    stride: i32,
    min_interval_ms: i64,
    last_published_ts_ms: i64,
) -> Result<SampleOutcome, ()> {
    unsafe {
        let mut stream_idx = 0u32;
        let mut flags = 0u32;
        let mut timestamp_100ns = 0i64;
        let mut sample = None;

        reader
            .ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                Some(&mut stream_idx),
                Some(&mut flags),
                Some(&mut timestamp_100ns),
                Some(&mut sample),
            )
            .map_err(|_| ())?;

        let Some(sample) = sample else {
            return Ok(SampleOutcome::Empty);
        };

        let ts_ms = timestamp_100ns / 10_000;
        if last_published_ts_ms != i64::MIN
            && min_interval_ms > 0
            && ts_ms >= last_published_ts_ms
            && (ts_ms - last_published_ts_ms) < min_interval_ms
        {
            return Ok(SampleOutcome::Skipped);
        }

        let buf = sample.ConvertToContiguousBuffer().map_err(|_| ())?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut cur_len = 0u32;
        buf.Lock(&mut ptr, None, Some(&mut cur_len))
            .map_err(|_| ())?;

        let row_bytes = width * 4;
        let stride_abs = (stride.unsigned_abs() as usize).max(row_bytes);
        let result = if !ptr.is_null() && (cur_len as usize) >= row_bytes {
            let src = std::slice::from_raw_parts(ptr, cur_len as usize);
            let mut rgba = vec![0u8; row_bytes * height];
            let avail_rows = (src.len() / stride_abs).min(height);
            for y in 0..avail_rows {
                let src_y = if stride < 0 { avail_rows - 1 - y } else { y };
                let src_off = src_y * stride_abs;
                if src_off + row_bytes > src.len() {
                    continue;
                }
                let src_row = &src[src_off..src_off + row_bytes];
                let dst_row = &mut rgba[y * row_bytes..(y + 1) * row_bytes];
                for (d, s) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
            SampleOutcome::Frame((ts_ms, rgba))
        } else {
            SampleOutcome::Empty
        };

        let _ = buf.Unlock();
        Ok(result)
    }
}

#[cfg(not(target_os = "windows"))]
struct FfmpegPipeSession {
    child: std::process::Child,
    stdout: std::process::ChildStdout,
    width: usize,
    height: usize,
    fps: u32,
    start_ms: u64,
    frame_idx: u64,
    used_hwaccel: bool,
}

#[cfg(not(target_os = "windows"))]
impl FfmpegPipeSession {
    fn shutdown(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(not(target_os = "windows"))]
fn probe_video_dims_ffprobe(path: &Path) -> Result<(usize, usize), String> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=s=x:p=0",
        ])
        .arg(path)
        .output();

    let out = match out {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "Install ffmpeg to enable video playback on Linux (audio works without it)".into(),
            );
        }
        Err(e) => return Err(format!("Failed running ffprobe: {}", e)),
    };

    if !out.status.success() {
        return Err("ffprobe could not read video dimensions".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first_line = text.lines().next().unwrap_or("").trim();
    let mut parts = first_line.split('x');
    let w = parts
        .next()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let h = parts
        .next()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if w == 0 || h == 0 {
        Err("Video track has zero frame size".into())
    } else {
        Ok((w, h))
    }
}

#[cfg(not(target_os = "windows"))]
fn spawn_ffmpeg_pipe(
    path: &Path,
    start_ms: u64,
    w: usize,
    h: usize,
    fps: u32,
    use_hwaccel: bool,
) -> Result<FfmpegPipeSession, String> {
    let args = build_ffmpeg_pipe_args(path, start_ms, w, h, fps, use_hwaccel);
    let mut child = std::process::Command::new("ffmpeg")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "Install ffmpeg to enable video playback on Linux (audio works without it)"
                    .to_string()
            } else {
                format!("Failed starting ffmpeg: {}", e)
            }
        })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ffmpeg stdout pipe unavailable".to_string())?;
    Ok(FfmpegPipeSession {
        child,
        stdout,
        width: w,
        height: h,
        fps: fps.max(1),
        start_ms,
        frame_idx: 0,
        used_hwaccel,
    })
}

#[cfg(not(target_os = "windows"))]
fn linux_video_worker(
    rx: mpsc::Receiver<VideoCmd>,
    latest_bg: Arc<Mutex<Option<VideoFrame>>>,
    err_bg: Arc<Mutex<Option<String>>>,
    pos_bg: Arc<AtomicI64>,
    playing_bg: Arc<AtomicBool>,
    interval_bg: Arc<AtomicI64>,
    max_h_bg: Arc<AtomicUsize>,
) {
    use std::io::Read;

    const TARGET_FPS: u32 = 24;
    let mut cur_path: Option<PathBuf> = None;
    let mut target_dims: (usize, usize) = (0, 0);
    let mut session: Option<FfmpegPipeSession> = None;
    let mut seq: u64 = 0;
    let mut next_frame: Option<(i64, Vec<u8>)> = None;
    let mut last_published_ts_ms: i64 = i64::MIN;

    let stop_session = |sess: &mut Option<FfmpegPipeSession>| {
        if let Some(s) = sess.take() {
            s.shutdown();
        }
    };

    let open_from = |path: &Path, start_ms: u64| -> Result<((usize, usize), FfmpegPipeSession), String> {
        let (src_w, src_h) = probe_video_dims_ffprobe(path)?;
        let cap_h = max_h_bg.load(Ordering::Relaxed);
        let (w, h) = compute_scaled_video_dims(src_w, src_h, cap_h);
        if w == 0 || h == 0 {
            return Err("Invalid scaled video dimensions".into());
        }
        let s = spawn_ffmpeg_pipe(path, start_ms, w, h, TARGET_FPS, true)?;
        Ok(((w, h), s))
    };

    loop {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                VideoCmd::Load(path) => {
                    stop_session(&mut session);
                    next_frame = None;
                    last_published_ts_ms = i64::MIN;
                    if let Ok(mut g) = latest_bg.lock() {
                        *g = None;
                    }
                    if let Ok(mut g) = err_bg.lock() {
                        *g = None;
                    }
                    match open_from(&path, 0) {
                        Ok((dims, s)) => {
                            target_dims = dims;
                            cur_path = Some(path);
                            session = Some(s);
                        }
                        Err(e) => {
                            cur_path = None;
                            if let Ok(mut g) = err_bg.lock() {
                                *g = Some(e);
                            }
                        }
                    }
                }
                VideoCmd::SeekMs(ms) => {
                    next_frame = None;
                    last_published_ts_ms = i64::MIN;
                    stop_session(&mut session);
                    if let Some(ref path) = cur_path {
                        let (w, h) = target_dims;
                        if w > 0 && h > 0 {
                            if let Ok(s) = spawn_ffmpeg_pipe(path, ms, w, h, TARGET_FPS, true) {
                                session = Some(s);
                            }
                        }
                    }
                }
                VideoCmd::Stop => {
                    stop_session(&mut session);
                    cur_path = None;
                    next_frame = None;
                    last_published_ts_ms = i64::MIN;
                    if let Ok(mut g) = latest_bg.lock() {
                        *g = None;
                    }
                }
            }
        }

        let Some(ref mut sess) = session else {
            match rx.recv() {
                Ok(VideoCmd::Load(path)) => {
                    next_frame = None;
                    last_published_ts_ms = i64::MIN;
                    if let Ok(mut g) = latest_bg.lock() {
                        *g = None;
                    }
                    if let Ok(mut g) = err_bg.lock() {
                        *g = None;
                    }
                    match open_from(&path, 0) {
                        Ok((dims, s)) => {
                            target_dims = dims;
                            cur_path = Some(path);
                            session = Some(s);
                        }
                        Err(e) => {
                            cur_path = None;
                            if let Ok(mut g) = err_bg.lock() {
                                *g = Some(e);
                            }
                        }
                    }
                }
                Ok(VideoCmd::Stop) => {
                    cur_path = None;
                    next_frame = None;
                }
                Ok(VideoCmd::SeekMs(_)) => {}
                Err(_) => break,
            }
            continue;
        };

        if !playing_bg.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }

        if next_frame.is_none() {
            let byte_len = sess.width * sess.height * 4;
            let mut rgba = vec![0u8; byte_len];
            match sess.stdout.read_exact(&mut rgba) {
                Ok(()) => {
                    let ts_ms = (sess.start_ms
                        + (sess.frame_idx * 1000) / sess.fps as u64) as i64;
                    sess.frame_idx += 1;
                    let min_iv = interval_bg.load(Ordering::Relaxed);
                    if last_published_ts_ms != i64::MIN
                        && min_iv > 0
                        && ts_ms >= last_published_ts_ms
                        && (ts_ms - last_published_ts_ms) < min_iv
                    {
                        continue;
                    }
                    next_frame = Some((ts_ms, rgba));
                }
                Err(_) => {
                    // If hardware decode failed on the very first frame, fall back once to software decode.
                    if sess.frame_idx == 0 && sess.used_hwaccel {
                        let start_ms = sess.start_ms;
                        let (w, h) = (sess.width, sess.height);
                        stop_session(&mut session);
                        if let Some(ref path) = cur_path {
                            if let Ok(sw) = spawn_ffmpeg_pipe(path, start_ms, w, h, TARGET_FPS, false) {
                                session = Some(sw);
                                continue;
                            }
                        }
                    }
                    stop_session(&mut session);
                    continue;
                }
            }
        }

        if let Some((ts_ms, _)) = next_frame {
            let audio_ms = pos_bg.load(Ordering::Relaxed);
            let diff = ts_ms - audio_ms;
            if diff > 14 {
                std::thread::sleep(Duration::from_millis((diff.min(30)) as u64));
                continue;
            }
            if diff < -2000 {
                next_frame = None;
                last_published_ts_ms = i64::MIN;
                stop_session(&mut session);
                if let Some(ref path) = cur_path {
                    let (w, h) = target_dims;
                    if w > 0 && h > 0 {
                        if let Ok(s) = spawn_ffmpeg_pipe(
                            path,
                            audio_ms.max(0) as u64,
                            w,
                            h,
                            TARGET_FPS,
                            true,
                        ) {
                            session = Some(s);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            if diff < -350 {
                next_frame = None;
                continue;
            }
            if let Some((f_ts, rgba)) = next_frame.take() {
                last_published_ts_ms = f_ts;
                seq += 1;
                if let Ok(mut g) = latest_bg.lock() {
                    *g = Some(VideoFrame {
                        width: target_dims.0,
                        height: target_dims.1,
                        rgba,
                        seq,
                    });
                }
            }
        }
    }

    stop_session(&mut session);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_scaled_video_dims_caps_and_keeps_even() {
        assert_eq!(compute_scaled_video_dims(1920, 1080, 480), (854, 480));
        assert_eq!(compute_scaled_video_dims(1920, 1080, 360), (640, 360));
        assert_eq!(compute_scaled_video_dims(640, 360, 480), (640, 360));
        assert_eq!(compute_scaled_video_dims(0, 1080, 480), (0, 0));
    }

    #[test]
    fn build_ffmpeg_pipe_args_includes_scale_fps_and_rgba() {
        let p = Path::new("/tmp/sample.mp4");
        let args = build_ffmpeg_pipe_args(p, 12_500, 640, 360, 24, true);
        assert!(args.windows(2).any(|w| w == ["-hwaccel", "auto"]));
        assert!(args.windows(2).any(|w| w == ["-ss", "12.500"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-vf", "scale=640:360:flags=fast_bilinear,fps=24"]));
        assert!(args.windows(2).any(|w| w == ["-pix_fmt", "rgba"]));
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));

        let sw_args = build_ffmpeg_pipe_args(p, 0, 854, 480, 24, false);
        assert!(!sw_args.iter().any(|a| a == "-hwaccel"));
        assert!(!sw_args.iter().any(|a| a == "-ss"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn defrag_and_mf_decode_cached_mp4_if_present() {
        let dir = std::env::temp_dir().join("morible-stream-cache");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut tested = 0;
        for entry in entries.flatten() {
            let p = entry.path();
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name.ends_with(".mp4") || name.ends_with(".flat.mp4") {
                continue;
            }
            // Only test files containing video (`_vv.mp4` or non-`_va`)
            if name.contains("_va.") {
                continue;
            }
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET);
            }
            let (reader, w, h, stride) =
                open_source_reader(&p).expect("open_source_reader should open cached MP4");
            let mut decoded_frame = None;
            for _ in 0..20 {
                match read_next_rgba_frame(&reader, w, h, stride, 0, i64::MIN) {
                    Ok(SampleOutcome::Frame(f)) => {
                        decoded_frame = Some(f);
                        break;
                    }
                    Ok(SampleOutcome::Skipped | SampleOutcome::Empty) => continue,
                    Err(_) => break,
                }
            }
            let (ts, rgba) = decoded_frame.expect("MediaFoundation should yield at least 1 RGBA frame");
            assert!(w > 0 && h > 0 && !rgba.is_empty());
            println!("Decoded cached {} -> {}x{} frame @ {}ms ({} bytes)", name, w, h, ts, rgba.len());
            tested += 1;
            break;
        }
        if tested == 0 {
            println!("No cached video MP4 present in {:?}, skipped live decode check", dir);
        }
    }
}
