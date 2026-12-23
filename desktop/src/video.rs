use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{HSTRING, PCWSTR, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
    MFSTARTUP_NOSOCKET, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
    MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

#[derive(Clone)]
pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub seq: u64,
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

        Self {
            tx,
            latest,
            last_error,
            audio_pos_ms,
            is_playing,
            min_interval_ms,
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|g| g.clone())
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

const MF_HW_TRANSFORMS_GUID: windows::core::GUID =
    windows::core::GUID::from_u128(0xa634a91c_822b_41b9_a494_4de4643612b0);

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

fn open_source_reader(path: &PathBuf) -> Result<(IMFSourceReader, usize, usize, i32), String> {
    let flat_path = crate::mp4_defrag::ensure_flat_mp4(path)?;
    open_source_reader_with_hw(&flat_path, true)
        .or_else(|_| open_source_reader_with_hw(&flat_path, false))
}

enum SampleOutcome {
    Frame((i64, Vec<u8>)),
    Skipped,
    Empty,
}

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

#[cfg(test)]
mod tests {
    use super::*;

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
