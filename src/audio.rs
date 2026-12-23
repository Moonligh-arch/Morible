use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use std::f32::consts::PI;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::{
    audio::{SampleBuffer, SignalSpec},
    codecs::{Decoder as SymDecoder, DecoderOptions, CODEC_TYPE_NULL},
    errors::Error as SymError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::Hint,
    units::Time,
};

pub const EQ_FREQS: [f32; 5] = [60.0, 230.0, 910.0, 3600.0, 14000.0];
pub const EQ_LABELS: [&str; 5] = ["60Hz", "230Hz", "910Hz", "3.6kHz", "14kHz"];

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }
}

impl Biquad {
    fn compute(band: usize, gain_db: f32, sample_rate: f32) -> (f32, f32, f32, f32, f32) {
        if gain_db.abs() < 0.05 || sample_rate <= 0.0 {
            return (1.0, 0.0, 0.0, 0.0, 0.0);
        }
        let freq = EQ_FREQS[band].min(sample_rate * 0.45);
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();

        let (b0, b1, b2, a0, a1, a2) = if band == 0 {
            // Low shelf
            let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.707 - 1.0) + 2.0).sqrt();
            let sq = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + sq),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - sq),
                (a + 1.0) + (a - 1.0) * cos_w0 + sq,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - sq,
            )
        } else if band == 4 {
            // High shelf
            let alpha = sin_w0 / 2.0 * ((a + 1.0 / a) * (1.0 / 0.707 - 1.0) + 2.0).sqrt();
            let sq = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + sq),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - sq),
                (a + 1.0) - (a - 1.0) * cos_w0 + sq,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - sq,
            )
        } else {
            // Peaking EQ
            let q = 1.0_f32;
            let alpha = sin_w0 / (2.0 * q);
            (
                1.0 + alpha * a,
                -2.0 * cos_w0,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos_w0,
                1.0 - alpha / a,
            )
        };

        (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
    }

    fn set_coeffs(&mut self, c: (f32, f32, f32, f32, f32)) {
        self.b0 = c.0;
        self.b1 = c.1;
        self.b2 = c.2;
        self.a1 = c.3;
        self.a2 = c.4;
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

pub struct EqSource<S> {
    inner: S,
    sample_rate: u32,
    channels: u16,
    gains: Arc<[AtomicI32; 5]>,
    last_gains: [i32; 5],
    filters: Vec<[Biquad; 5]>,
    cur_ch: usize,
}

impl<S: Source<Item = f32>> EqSource<S> {
    pub fn new(inner: S, gains: Arc<[AtomicI32; 5]>) -> Self {
        let sample_rate = inner.sample_rate();
        let channels = inner.channels().max(1);
        let filters = vec![[Biquad::default(); 5]; channels as usize];
        let mut s = Self {
            inner,
            sample_rate,
            channels,
            gains,
            last_gains: [i32::MIN; 5],
            filters,
            cur_ch: 0,
        };
        s.sync_coeffs();
        s
    }

    fn sync_coeffs(&mut self) {
        let sr = self.sample_rate as f32;
        for band in 0..5 {
            let g = self.gains[band].load(Ordering::Relaxed);
            if g != self.last_gains[band] {
                self.last_gains[band] = g;
                let coeffs = Biquad::compute(band, g as f32 / 10.0, sr);
                for ch in &mut self.filters {
                    ch[band].set_coeffs(coeffs);
                }
            }
        }
    }
}

impl<S: Source<Item = f32>> Iterator for EqSource<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let sample = self.inner.next()?;
        if self.cur_ch == 0 {
            self.sync_coeffs();
        }
        let ch_idx = self.cur_ch % self.filters.len();
        let mut out = sample;
        for band in 0..5 {
            out = self.filters[ch_idx][band].process(out);
        }
        self.cur_ch = (self.cur_ch + 1) % (self.channels as usize);
        Some(out.clamp(-1.0, 1.0))
    }
}

impl<S: Source<Item = f32>> Source for EqSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(pos)
    }
}

pub struct SymphoniaFileSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn SymDecoder>,
    track_id: u32,
    channels: u16,
    sample_rate: u32,
    total_duration: Option<Duration>,
    spec: SignalSpec,
    buf: SampleBuffer<f32>,
    pos: usize,
}

impl SymphoniaFileSource {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Open audio failed: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file) as Box<dyn MediaSource>, Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let metadata_opts = MetadataOptions::default();
        let mut probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| format!("Probe audio failed: {}", e))?;

        let track = probed
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.channels.is_some())
            .or_else(|| {
                probed
                    .format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| "No supported audio track".to_string())?;

        let track_id = track.id;
        let total_duration = track
            .codec_params
            .time_base
            .zip(track.codec_params.n_frames)
            .filter(|&(_, frames)| frames > 0)
            .map(|(tb, frames)| {
                let t = tb.calc_time(frames);
                Duration::from_secs_f64((t.seconds as f64 + t.frac).max(0.0))
            });

        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Create decoder failed: {}", e))?;

        let mut err_count = 0usize;
        let (spec, buf) = loop {
            let packet = match probed.format.next_packet() {
                Ok(p) => p,
                Err(e) => return Err(format!("No initial audio frame: {}", e)),
            };
            if packet.track_id() != track_id {
                continue;
            }
            match decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    buf.copy_interleaved_ref(decoded);
                    break (spec, buf);
                }
                Err(SymError::DecodeError(e)) => {
                    err_count += 1;
                    if err_count > 4 {
                        return Err(format!("Initial decode failed: {}", e));
                    }
                }
                Err(SymError::ResetRequired) => {
                    decoder.reset();
                }
                Err(e) => return Err(format!("Initial decode failed: {}", e)),
            }
        };

        let channels = spec.channels.count().max(1) as u16;
        let sample_rate = spec.rate.max(8000);

        Ok(Self {
            format: probed.format,
            decoder,
            track_id,
            channels,
            sample_rate,
            total_duration,
            spec,
            buf,
            pos: 0,
        })
    }

    fn decode_next_chunk(&mut self) -> bool {
        let mut retries = 0usize;
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(_) => return false,
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    let needed = decoded.frames() * decoded.spec().channels.count();
                    if needed > self.buf.capacity() || self.spec != *decoded.spec() {
                        self.spec = *decoded.spec();
                        self.buf =
                            SampleBuffer::<f32>::new(decoded.capacity() as u64, self.spec);
                    }
                    self.buf.copy_interleaved_ref(decoded);
                    self.pos = 0;
                    if !self.buf.samples().is_empty() {
                        return true;
                    }
                }
                Err(SymError::DecodeError(_)) => {
                    retries += 1;
                    if retries > 8 {
                        return false;
                    }
                }
                Err(SymError::ResetRequired) => {
                    self.decoder.reset();
                }
                Err(_) => return false,
            }
        }
    }
}

impl Iterator for SymphoniaFileSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            let samples = self.buf.samples();
            if self.pos < samples.len() {
                let s = samples[self.pos];
                self.pos += 1;
                return Some(s);
            }
            if !self.decode_next_chunk() {
                return None;
            }
        }
    }
}

impl Source for SymphoniaFileSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        match self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::from(pos.as_secs_f64()),
                track_id: Some(self.track_id),
            },
        ) {
            Ok(_) => {
                self.decoder.reset();
                self.pos = self.buf.samples().len();
                Ok(())
            }
            Err(_) => Err(rodio::source::SeekError::NotSupported {
                underlying_source: "SymphoniaFileSource",
            }),
        }
    }
}

pub struct AudioEngine {
    _stream: OutputStream,
    stream_handle: OutputStreamHandle,
    sink: Mutex<Option<Sink>>,
    gains: Arc<[AtomicI32; 5]>,
    volume: Mutex<f32>,
    duration: Mutex<Option<Duration>>,
    has_track: Mutex<bool>,
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let (stream, stream_handle) =
            OutputStream::try_default().map_err(|e| format!("Audio output init failed: {}", e))?;
        Ok(Self {
            _stream: stream,
            stream_handle,
            sink: Mutex::new(None),
            gains: Arc::new([
                AtomicI32::new(0),
                AtomicI32::new(0),
                AtomicI32::new(0),
                AtomicI32::new(0),
                AtomicI32::new(0),
            ]),
            volume: Mutex::new(0.85),
            duration: Mutex::new(None),
            has_track: Mutex::new(false),
        })
    }

    pub fn set_eq_gains(&self, db_values: &[f32; 5]) {
        for (i, &val) in db_values.iter().enumerate() {
            let tenths = (val.clamp(-12.0, 12.0) * 10.0).round() as i32;
            self.gains[i].store(tenths, Ordering::Relaxed);
        }
    }

    fn start_eq_sink<S>(
        &self,
        eq: EqSource<S>,
        total: Option<Duration>,
    ) -> Result<Option<Duration>, String>
    where
        S: Source<Item = f32> + Send + 'static,
    {
        let new_sink = Sink::try_new(&self.stream_handle)
            .map_err(|e| format!("Audio sink failed: {}", e))?;
        let vol = *self.volume.lock().map_err(|_| "Volume lock".to_string())?;
        new_sink.set_volume(vol);
        new_sink.append(eq);

        let mut guard = self.sink.lock().map_err(|_| "Sink lock".to_string())?;
        if let Some(old) = guard.take() {
            old.stop();
        }
        *guard = Some(new_sink);
        *self.duration.lock().map_err(|_| "Dur lock".to_string())? = total;
        *self.has_track.lock().map_err(|_| "Flag lock".to_string())? = true;
        Ok(total)
    }

    pub fn play_file(&self, path: &Path) -> Result<Option<Duration>, String> {
        let src = SymphoniaFileSource::open(path)?;
        let total = src.total_duration();
        let eq = EqSource::new(src, self.gains.clone());
        self.start_eq_sink(eq, total)
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.sink.lock() {
            if let Some(old) = guard.take() {
                old.stop();
            }
        }
        if let Ok(mut h) = self.has_track.lock() {
            *h = false;
        }
    }

    pub fn pause(&self) {
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                s.pause();
            }
        }
    }

    pub fn toggle_pause(&self) -> bool {
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                if s.is_paused() {
                    s.play();
                    return true;
                } else {
                    s.pause();
                    return false;
                }
            }
        }
        false
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.0);
        if let Ok(mut v) = self.volume.lock() {
            *v = clamped;
        }
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                s.set_volume(clamped);
            }
        }
    }

    pub fn seek(&self, pos: Duration) -> Result<(), String> {
        let guard = self.sink.lock().map_err(|_| "Sink lock".to_string())?;
        if let Some(s) = guard.as_ref() {
            s.try_seek(pos).map_err(|e| format!("Seek failed: {:?}", e))?;
        }
        Ok(())
    }

    pub fn position(&self) -> Duration {
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                return s.get_pos();
            }
        }
        Duration::ZERO
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration.lock().ok().and_then(|d| *d)
    }

    pub fn is_playing(&self) -> bool {
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                return !s.is_paused() && !s.empty();
            }
        }
        false
    }

    pub fn is_finished(&self) -> bool {
        let has = self.has_track.lock().map(|h| *h).unwrap_or(false);
        if !has {
            return false;
        }
        if let Ok(guard) = self.sink.lock() {
            if let Some(s) = guard.as_ref() {
                return s.empty();
            }
        }
        false
    }
}
