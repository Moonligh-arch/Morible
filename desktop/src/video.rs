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
    audio_pos_ms: Arc<AtomicI64>,
    is_playing: Arc<AtomicBool>,
}

impl VideoDecoder {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<VideoCmd>();
        let latest = Arc::new(Mutex::new(None));
        let latest_bg = latest.clone();
        let audio_pos_ms = Arc::new(AtomicI64::new(0));
        let pos_bg = audio_pos_ms.clone();
        let is_playing = Arc::new(AtomicBool::new(false));
        let playing_bg = is_playing.clone();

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

            loop {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        VideoCmd::Load(path) => {
                            reader = None;
                            next_frame = None;
                            skipped_frames = 0;
                            if let Ok(mut g) = latest_bg.lock() {
                                *g = None;
                            }
                            if let Ok((r, w, h, st)) = open_source_reader(&path) {
                                width = w;
                                height = h;
                                stride = st;
                                reader = Some(r);
                            }
                        }
                        VideoCmd::SeekMs(ms) => {
                            next_frame = None;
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
                                if let Ok((nr, w, h, st)) = open_source_reader(&path) {
                                    width = w;
                                    height = h;
                                    stride = st;
                                    reader = Some(nr);
                                }
                            }
                        }
                        Err(_) => break,
                    }
                    continue;
                };

                if !playing_bg.load(Ordering::Relaxed) && next_frame.is_some() {
                    std::thread::sleep(Duration::from_millis(30));
                    continue;
                }

                if next_frame.is_none() {
                    match read_next_rgba_frame(r, width, height, stride) {
                        Ok(Some(f)) => next_frame = Some(f),
                        Ok(None) => {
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
                    if let Some((_, rgba)) = next_frame.take() {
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
            audio_pos_ms,
            is_playing,
        }
    }

    pub fn sync_playback(&self, ms: i64, playing: bool) {
        self.audio_pos_ms.store(ms, Ordering::Relaxed);
        self.is_playing.store(playing, Ordering::Relaxed);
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

    pub fn current_frame(&self) -> Option<VideoFrame> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }
}

fn open_source_reader(path: &PathBuf) -> Result<(IMFSourceReader, usize, usize, i32), ()> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1).map_err(|_| ())?;
        let attrs = attrs.ok_or(())?;
        attrs
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .map_err(|_| ())?;

        let wide = HSTRING::from(path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), &attrs).map_err(|_| ())?;

        let out_type: IMFMediaType = MFCreateMediaType().map_err(|_| ())?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|_| ())?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|_| ())?;
        reader
            .SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &out_type,
            )
            .map_err(|_| ())?;

        let cur_type = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .map_err(|_| ())?;
        let packed = cur_type.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|_| ())?;
        let width = (packed >> 32) as usize;
        let height = (packed & 0xFFFF_FFFF) as usize;
        if width == 0 || height == 0 {
            return Err(());
        }
        let stride = cur_type
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or((width * 4) as i32);
        Ok((reader, width, height, stride))
    }
}

fn read_next_rgba_frame(
    reader: &IMFSourceReader,
    width: usize,
    height: usize,
    stride: i32,
) -> Result<Option<(i64, Vec<u8>)>, ()> {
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
            return Ok(None);
        };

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
            Some((timestamp_100ns / 10_000, rgba))
        } else {
            None
        };

        let _ = buf.Unlock();
        Ok(result)
    }
}
