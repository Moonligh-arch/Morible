use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};
use std::f32::consts::PI;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::{
    audio::{SampleBuffer, SignalSpec},
    codecs::{
        Decoder as SymDecoder, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3,
        CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CODEC_TYPE_VORBIS,
    },
    errors::Error as SymError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::{Hint, ProbeResult},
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

    fn reset_state(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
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

/// Computes auto pre-amp headroom attenuation (`10^(-max_boost_db/20)`) to avoid digital clipping
/// when EQ bands are boosted. Returns `1.0` when no band is boosted.
pub fn compute_preamp_gain(gains_db: &[f32; 5]) -> f32 {
    let max_boost = gains_db.iter().copied().fold(0.0_f32, f32::max);
    if max_boost > 0.0 {
        10.0_f32.powf(-max_boost / 20.0)
    } else {
        1.0
    }
}

/// Soft knee limiter: identity for `|x| <= 0.90`, smooth `tanh` compression above knee,
/// strictly bounded within `(-1.0, 1.0)`.
#[inline]
pub fn soft_limit_sample(x: f32) -> f32 {
    const KNEE: f32 = 0.90;
    let ax = x.abs();
    if ax <= KNEE {
        x
    } else {
        let excess = (ax - KNEE) / (1.0 - KNEE);
        x.signum() * (KNEE + (1.0 - KNEE) * excess.tanh())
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
    is_bypassed: bool,
    preamp_gain: f32,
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
            is_bypassed: true,
            preamp_gain: 1.0,
        };
        s.sync_coeffs();
        s
    }

    fn sync_coeffs(&mut self) {
        let mut changed = false;
        let mut gains_db = [0.0_f32; 5];
        for band in 0..5 {
            let g = self.gains[band].load(Ordering::Relaxed);
            gains_db[band] = g as f32 / 10.0;
            if g != self.last_gains[band] {
                self.last_gains[band] = g;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let now_bypassed = gains_db.iter().all(|g| g.abs() < 0.05);
        if self.is_bypassed && !now_bypassed {
            for ch in &mut self.filters {
                for b in ch.iter_mut() {
                    b.reset_state();
                }
            }
        }
        self.is_bypassed = now_bypassed;
        self.preamp_gain = if now_bypassed {
            1.0
        } else {
            compute_preamp_gain(&gains_db)
        };
        let sr = self.sample_rate as f32;
        for band in 0..5 {
            let coeffs = Biquad::compute(band, gains_db[band], sr);
            for ch in &mut self.filters {
                ch[band].set_coeffs(coeffs);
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
        self.cur_ch = (self.cur_ch + 1) % (self.channels as usize);
        if self.is_bypassed {
            return Some(sample);
        }
        let mut out = sample * self.preamp_gain;
        for band in 0..5 {
            out = self.filters[ch_idx][band].process(out);
        }
        Some(soft_limit_sample(out))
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

enum AudioDecoderKind {
    Symphonia {
        decoder: Box<dyn SymDecoder>,
        spec: SignalSpec,
        sym_buf: SampleBuffer<f32>,
    },
    PureOpus {
        decoder: rusty_opus::OpusDecoder,
        channels: usize,
        pcm_scratch: Vec<f32>,
    },
}

fn decode_opus_packet_safe(
    decoder: &mut rusty_opus::OpusDecoder,
    raw: &[u8],
    pcm_scratch: &mut [f32],
    channels: usize,
) -> Result<usize, String> {
    let max_frame_size = (pcm_scratch.len() / channels.max(1)).max(960);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        decoder.decode(raw, max_frame_size, pcm_scratch)
    }));
    match res {
        Ok(Ok(frames)) => Ok(frames),
        Ok(Err(e)) => Err(format!("Opus decode error: {:?}", e)),
        Err(_) => {
            if let Ok(fresh) = rusty_opus::OpusDecoder::new(48_000, channels) {
                *decoder = fresh;
            }
            Err("Opus decoder panicked on packet".to_string())
        }
    }
}

fn probe_audio_file(path: &Path, use_ext: bool) -> Result<ProbeResult, String> {
    let file = File::open(path).map_err(|e| format!("Open audio failed: {}", e))?;
    let mss = MediaSourceStream::new(Box::new(file) as Box<dyn MediaSource>, Default::default());

    let mut hint = Hint::new();
    if use_ext {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
    }

    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let metadata_opts = MetadataOptions::default();
    symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &metadata_opts)
        .map_err(|e| format!("Probe audio failed: {}", e))
}

pub struct SymphoniaFileSource {
    format: Box<dyn FormatReader>,
    decoder: AudioDecoderKind,
    track_id: u32,
    channels: u16,
    sample_rate: u32,
    total_duration: Option<Duration>,
    samples: Vec<f32>,
    pos: usize,
    pre_skip_samples: usize,
    codec_label: String,
}

impl SymphoniaFileSource {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut probed =
            probe_audio_file(path, true).or_else(|_| probe_audio_file(path, false))?;

        let (track_id, codec, channels_hint, delay_frames, total_duration) = {
            let track = probed
                .format
                .tracks()
                .iter()
                .find(|t| {
                    t.codec_params.codec != CODEC_TYPE_NULL && t.codec_params.channels.is_some()
                })
                .or_else(|| {
                    probed
                        .format
                        .tracks()
                        .iter()
                        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                })
                .ok_or_else(|| "No supported audio track".to_string())?;

            let total_duration = track
                .codec_params
                .time_base
                .zip(track.codec_params.n_frames)
                .filter(|&(_, frames)| frames > 0)
                .map(|(tb, frames)| {
                    let t = tb.calc_time(frames);
                    Duration::from_secs_f64((t.seconds as f64 + t.frac).max(0.0))
                });
            (
                track.id,
                track.codec_params.codec,
                track.codec_params.channels.map(|c| c.count()),
                track.codec_params.delay.unwrap_or(0) as usize,
                total_duration,
            )
        };

        let codec_name = match codec {
            c if c == CODEC_TYPE_OPUS => "Opus",
            c if c == CODEC_TYPE_AAC => "AAC",
            c if c == CODEC_TYPE_FLAC => "FLAC",
            c if c == CODEC_TYPE_MP3 => "MP3",
            c if c == CODEC_TYPE_VORBIS => "Vorbis",
            _ => "PCM",
        };

        let (decoder_kind, channels, sample_rate, samples, pre_skip_samples) =
            if codec == CODEC_TYPE_OPUS {
                let ch = channels_hint.unwrap_or(2).clamp(1, 2);
                let sr = 48_000u32;
                let mut decoder = rusty_opus::OpusDecoder::new(sr as i32, ch)
                    .map_err(|e| format!("Opus decoder init failed: {:?}", e))?;
                // Max Opus frame size is 120 ms at 48 kHz (5760 samples per channel).
                let mut pcm_scratch = vec![0.0_f32; 5760 * ch];
                let mut pre_skip = delay_frames * ch;
                let mut samples = Vec::with_capacity(960 * ch);
                let mut err_count = 0usize;

                loop {
                    let packet = match probed.format.next_packet() {
                        Ok(p) => p,
                        Err(e) => return Err(format!("No initial Opus frame: {}", e)),
                    };
                    if packet.track_id() != track_id {
                        continue;
                    }
                    let raw = packet.buf();
                    if raw.is_empty() {
                        continue;
                    }
                    match decode_opus_packet_safe(&mut decoder, raw, &mut pcm_scratch, ch) {
                        Ok(frames) => {
                            let n = frames * ch;
                            if n == 0 {
                                continue;
                            }
                            if pre_skip >= n {
                                pre_skip -= n;
                                continue;
                            }
                            let start = pre_skip;
                            pre_skip = 0;
                            samples.extend_from_slice(&pcm_scratch[start..n]);
                            if !samples.is_empty() {
                                break;
                            }
                        }
                        Err(e) => {
                            err_count += 1;
                            if err_count > 8 {
                                return Err(format!("Initial Opus decode failed: {}", e));
                            }
                        }
                    }
                }

                (
                    AudioDecoderKind::PureOpus {
                        decoder,
                        channels: ch,
                        pcm_scratch,
                    },
                    ch as u16,
                    sr,
                    samples,
                    pre_skip,
                )
            } else {
                let codec_params = probed
                    .format
                    .tracks()
                    .iter()
                    .find(|t| t.id == track_id)
                    .map(|t| t.codec_params.clone())
                    .ok_or_else(|| "Audio track disappeared".to_string())?;
                let mut decoder = symphonia::default::get_codecs()
                    .make(&codec_params, &DecoderOptions::default())
                    .map_err(|e| format!("Create decoder failed: {}", e))?;

                let mut err_count = 0usize;
                let (spec, sym_buf) = loop {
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
                            let mut sym_buf =
                                SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                            sym_buf.copy_interleaved_ref(decoded);
                            if !sym_buf.samples().is_empty() {
                                break (spec, sym_buf);
                            }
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
                let samples = sym_buf.samples().to_vec();
                (
                    AudioDecoderKind::Symphonia {
                        decoder,
                        spec,
                        sym_buf,
                    },
                    channels,
                    sample_rate,
                    samples,
                    0,
                )
            };

        let codec_label = format!(
            "{} {:.1}kHz {}ch",
            codec_name,
            sample_rate as f32 / 1000.0,
            channels
        );
        #[cfg(debug_assertions)]
        eprintln!("[Morible][audio] opened {} ({})", codec_label, path.display());

        Ok(Self {
            format: probed.format,
            decoder: decoder_kind,
            track_id,
            channels,
            sample_rate,
            total_duration,
            samples,
            pos: 0,
            pre_skip_samples,
            codec_label,
        })
    }

    pub fn codec_label(&self) -> &str {
        &self.codec_label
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
            match &mut self.decoder {
                AudioDecoderKind::PureOpus {
                    decoder,
                    channels,
                    pcm_scratch,
                } => {
                    let raw = packet.buf();
                    if raw.is_empty() {
                        continue;
                    }
                    match decode_opus_packet_safe(decoder, raw, pcm_scratch, *channels) {
                        Ok(frames) => {
                            let n = frames * *channels;
                            if n == 0 {
                                continue;
                            }
                            if self.pre_skip_samples >= n {
                                self.pre_skip_samples -= n;
                                continue;
                            }
                            let start = self.pre_skip_samples;
                            self.pre_skip_samples = 0;
                            self.samples.clear();
                            self.samples.extend_from_slice(&pcm_scratch[start..n]);
                            self.pos = 0;
                            if !self.samples.is_empty() {
                                return true;
                            }
                        }
                        Err(_) => {
                            retries += 1;
                            if retries > 8 {
                                return false;
                            }
                        }
                    }
                }
                AudioDecoderKind::Symphonia {
                    decoder,
                    spec,
                    sym_buf,
                } => match decoder.decode(&packet) {
                    Ok(decoded) => {
                        let needed = decoded.frames() * decoded.spec().channels.count();
                        if needed > sym_buf.capacity() || *spec != *decoded.spec() {
                            *spec = *decoded.spec();
                            *sym_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *spec);
                        }
                        sym_buf.copy_interleaved_ref(decoded);
                        self.samples.clear();
                        self.samples.extend_from_slice(sym_buf.samples());
                        self.pos = 0;
                        if !self.samples.is_empty() {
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
                        decoder.reset();
                    }
                    Err(_) => return false,
                },
            }
        }
    }
}

impl Iterator for SymphoniaFileSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if self.pos < self.samples.len() {
                let s = self.samples[self.pos];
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
                match &mut self.decoder {
                    AudioDecoderKind::Symphonia { decoder, .. } => decoder.reset(),
                    AudioDecoderKind::PureOpus { decoder, channels, .. } => {
                        if let Ok(fresh) = rusty_opus::OpusDecoder::new(48_000, *channels) {
                            *decoder = fresh;
                        }
                    }
                }
                self.pre_skip_samples = 0;
                self.pos = self.samples.len();
                Ok(())
            }
            Err(_) => Err(rodio::source::SeekError::NotSupported {
                underlying_source: "SymphoniaFileSource",
            }),
        }
    }
}

pub fn default_output_device_name() -> Option<String> {
    rodio::cpal::default_host()
        .default_output_device()
        .and_then(|d| d.name().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolves the target output device name cleanly for background polling.
/// Avoids enumerating all Windows audio endpoints unless a specific preferred device is configured.
pub fn probe_target_device_name(preferred: Option<&str>) -> Option<String> {
    if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        let available = AudioEngine::list_output_devices();
        if available.iter().any(|d| d == pref) {
            return Some(pref.to_string());
        }
    }
    default_output_device_name()
}

fn open_output_for(
    preferred: Option<&str>,
) -> Result<(OutputStream, OutputStreamHandle, Option<String>), String> {
    let host = rodio::cpal::default_host();

    if let Some(target) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(devs) = host.output_devices() {
            for dev in devs {
                if dev.name().ok().as_deref() == Some(target) {
                    if let Ok((stream, handle)) = OutputStream::try_from_device(&dev) {
                        return Ok((stream, handle, Some(target.to_string())));
                    }
                }
            }
        }
    }

    if let Some(dev) = host.default_output_device() {
        let name = dev
            .name()
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Ok((stream, handle)) = OutputStream::try_from_device(&dev) {
            return Ok((stream, handle, name));
        }
    }

    let (stream, handle) =
        OutputStream::try_default().map_err(|e| format!("Audio output init failed: {}", e))?;
    Ok((stream, handle, default_output_device_name()))
}

pub struct AudioEngine {
    output: Mutex<Option<(OutputStream, OutputStreamHandle)>>,
    active_device: Mutex<Option<String>>,
    preferred_device: Mutex<Option<String>>,
    sink: Mutex<Option<Sink>>,
    current_file: Mutex<Option<PathBuf>>,
    gains: Arc<[AtomicI32; 5]>,
    volume: Mutex<f32>,
    duration: Mutex<Option<Duration>>,
    has_track: Mutex<bool>,
    seek_count: AtomicU64,
    active_format: Mutex<String>,
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let (output_pair, active_name) = match open_output_for(None) {
            Ok((stream, handle, name)) => (Some((stream, handle)), name),
            Err(_) => (None, None),
        };
        Ok(Self {
            output: Mutex::new(output_pair),
            active_device: Mutex::new(active_name),
            preferred_device: Mutex::new(None),
            sink: Mutex::new(None),
            current_file: Mutex::new(None),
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
            seek_count: AtomicU64::new(0),
            active_format: Mutex::new("Idle".into()),
        })
    }

    pub fn list_output_devices() -> Vec<String> {
        let host = rodio::cpal::default_host();
        let Ok(devs) = host.output_devices() else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for dev in devs {
            if let Ok(name) = dev.name() {
                let clean = name.trim().to_string();
                if !clean.is_empty() && !names.contains(&clean) {
                    names.push(clean);
                }
            }
        }
        names
    }

    pub fn active_device_name(&self) -> Option<String> {
        self.active_device.lock().ok().and_then(|d| d.clone())
    }

    pub fn preferred_device_name(&self) -> Option<String> {
        self.preferred_device.lock().ok().and_then(|d| d.clone())
    }

    pub fn set_preferred_device(&self, name: Option<String>) -> Result<Option<String>, String> {
        let clean = name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Ok(mut p) = self.preferred_device.lock() {
            *p = clean.clone();
        }
        self.rebind_output(clean.as_deref())
    }

    pub fn check_and_sync_device(&self) -> Option<String> {
        let preferred = self.preferred_device_name();
        let target = probe_target_device_name(preferred.as_deref());
        self.sync_to_target_device(target.as_deref())
    }

    pub fn sync_to_target_device(&self, target: Option<&str>) -> Option<String> {
        let preferred = self.preferred_device_name();
        let active = self.active_device_name();
        let has_output = self
            .output
            .lock()
            .map(|g| g.is_some())
            .unwrap_or(false);

        if has_output && target == active.as_deref() {
            return None;
        }

        if target.is_none() && !has_output {
            return None;
        }

        match self.rebind_output(preferred.as_deref()) {
            Ok(new_name) => {
                if has_output && new_name == active {
                    None
                } else {
                    Some(new_name.unwrap_or_else(|| "System Default".into()))
                }
            }
            Err(_) => None,
        }
    }

    fn rebind_output(&self, preferred: Option<&str>) -> Result<Option<String>, String> {
        let was_playing = self.is_playing();
        let had_track = self.has_track.lock().map(|h| *h).unwrap_or(false);
        let pos = self.position();
        let cur_file = self.current_file.lock().ok().and_then(|f| f.clone());
        let vol = self.volume.lock().map(|v| *v).unwrap_or(0.85);

        // Drop the old Sink and OutputStream first so Windows WASAPI releases device handles cleanly.
        if let Ok(mut s_guard) = self.sink.lock() {
            if let Some(old) = s_guard.take() {
                old.stop();
            }
        }
        if let Ok(mut out_guard) = self.output.lock() {
            *out_guard = None;
        }

        let (stream, handle, resolved_name) = match open_output_for(preferred) {
            Ok(res) => res,
            Err(e) => {
                if let Ok(mut a) = self.active_device.lock() {
                    *a = None;
                }
                if let Ok(mut h) = self.has_track.lock() {
                    *h = false;
                }
                return Err(e);
            }
        };

        if let Ok(mut out_guard) = self.output.lock() {
            *out_guard = Some((stream, handle));
        }
        if let Ok(mut a) = self.active_device.lock() {
            *a = resolved_name.clone();
        }

        if had_track {
            if let Some(path) = cur_file {
                if path.exists() {
                    if let Ok(src) = SymphoniaFileSource::open(&path) {
                        let total = src.total_duration();
                        let eq = EqSource::new(src, self.gains.clone());
                        if let Ok(out_guard) = self.output.lock() {
                            if let Some((_, ref hnd)) = *out_guard {
                                if let Ok(new_sink) = Sink::try_new(hnd) {
                                    new_sink.set_volume(vol);
                                    if !was_playing {
                                        new_sink.pause();
                                    }
                                    new_sink.append(eq);
                                    if pos > Duration::from_millis(200) {
                                        let _ = new_sink.try_seek(pos);
                                    }
                                    if let Ok(mut s_guard) = self.sink.lock() {
                                        *s_guard = Some(new_sink);
                                    }
                                    if let Ok(mut d) = self.duration.lock() {
                                        *d = total;
                                    }
                                    if let Ok(mut h) = self.has_track.lock() {
                                        *h = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(resolved_name)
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
        let out_guard = self.output.lock().map_err(|_| "Output lock".to_string())?;
        let Some((_, ref stream_handle)) = *out_guard else {
            return Err("No audio output device available".into());
        };
        let new_sink =
            Sink::try_new(stream_handle).map_err(|e| format!("Audio sink failed: {}", e))?;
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

    pub fn active_format_label(&self) -> String {
        self.active_format
            .lock()
            .map(|f| f.clone())
            .unwrap_or_else(|_| "Unknown".into())
    }

    pub fn play_file(&self, path: &Path) -> Result<Option<Duration>, String> {
        if let Ok(mut f) = self.current_file.lock() {
            *f = None;
        }
        let _ = self.check_and_sync_device();
        let src = SymphoniaFileSource::open(path)?;
        let codec_lbl = src.codec_label().to_string();
        let total = src.total_duration();
        let eq = EqSource::new(src, self.gains.clone());
        let res = self.start_eq_sink(eq, total)?;
        if let Ok(mut f) = self.current_file.lock() {
            *f = Some(path.to_path_buf());
        }
        if let Ok(mut fmt) = self.active_format.lock() {
            *fmt = codec_lbl;
        }
        Ok(res)
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.sink.lock() {
            if let Some(old) = guard.take() {
                old.stop();
            }
        }
        if let Ok(mut f) = self.current_file.lock() {
            *f = None;
        }
        if let Ok(mut h) = self.has_track.lock() {
            *h = false;
        }
        if let Ok(mut fmt) = self.active_format.lock() {
            *fmt = "Idle".into();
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

    pub fn seek_count(&self) -> u64 {
        self.seek_count.load(Ordering::Relaxed)
    }

    pub fn seek(&self, pos: Duration) -> Result<(), String> {
        let n = self.seek_count.fetch_add(1, Ordering::Relaxed) + 1;
        #[cfg(debug_assertions)]
        {
            let secs = pos.as_secs();
            eprintln!("[Morible][seek] #{} -> {}:{:02}", n, secs / 60, secs % 60);
        }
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
        let has_output = self.output.lock().map(|g| g.is_some()).unwrap_or(false);
        let has = self.has_track.lock().map(|h| *h).unwrap_or(false);
        if !has || !has_output {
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

#[cfg(test)]
mod tests {
    use super::*;

    struct VecSource {
        data: Vec<f32>,
        idx: usize,
        channels: u16,
        sample_rate: u32,
    }

    impl Iterator for VecSource {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            let v = self.data.get(self.idx).copied()?;
            self.idx += 1;
            Some(v)
        }
    }

    impl Source for VecSource {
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
            None
        }
    }

    #[test]
    fn list_output_devices_does_not_panic_and_eq_clamps() {
        let _devices = AudioEngine::list_output_devices();
        let _default_target = probe_target_device_name(None);
        if let Ok(engine) = AudioEngine::new() {
            engine.set_eq_gains(&[20.0, -25.0, 3.5, 0.0, 10.0]);
            assert_eq!(engine.gains[0].load(Ordering::Relaxed), 120);
            assert_eq!(engine.gains[1].load(Ordering::Relaxed), -120);
            assert_eq!(engine.gains[2].load(Ordering::Relaxed), 35);
        }
    }

    #[test]
    fn seek_count_increments_once_per_seek_call() {
        if let Ok(engine) = AudioEngine::new() {
            assert_eq!(engine.seek_count(), 0);
            let _ = engine.seek(Duration::from_secs(12));
            assert_eq!(engine.seek_count(), 1);
            let _ = engine.seek(Duration::from_secs(45));
            assert_eq!(engine.seek_count(), 2);
        }
    }

    #[test]
    fn eq_true_bypass_when_flat_is_bit_transparent() {
        let input = vec![0.125_f32, -0.5, 0.995, -0.999, 0.42, -0.33];
        let gains = Arc::new([
            AtomicI32::new(0),
            AtomicI32::new(0),
            AtomicI32::new(0),
            AtomicI32::new(0),
            AtomicI32::new(0),
        ]);
        let src = VecSource {
            data: input.clone(),
            idx: 0,
            channels: 2,
            sample_rate: 48_000,
        };
        let out: Vec<f32> = EqSource::new(src, gains).collect();
        for (a, b) in out.iter().zip(input.iter()) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn eq_auto_preamp_and_soft_limiter_prevent_digital_clipping() {
        let preamp = compute_preamp_gain(&[10.0, 6.0, 0.0, 0.0, 6.0]);
        assert!((preamp - 10.0_f32.powf(-10.0 / 20.0)).abs() < 1e-6);
        assert_eq!(compute_preamp_gain(&[0.0, -3.0, -6.0, 0.0, -1.0]), 1.0);

        let gains = Arc::new([
            AtomicI32::new(100), // +10 dB
            AtomicI32::new(60),  // +6 dB
            AtomicI32::new(0),
            AtomicI32::new(0),
            AtomicI32::new(60),
        ]);
        let input = vec![0.98_f32, -0.98, 0.95, -0.95, 0.90, -0.90, 0.85, -0.85];
        let src = VecSource {
            data: input,
            idx: 0,
            channels: 2,
            sample_rate: 48_000,
        };
        let out: Vec<f32> = EqSource::new(src, gains).collect();
        assert_eq!(out.len(), 8);
        for &s in &out {
            assert!(s > -1.0 && s < 1.0, "sample {} must stay strictly inside (-1, 1)", s);
        }
    }

    #[test]
    fn soft_limiter_transparent_below_knee_and_smooth_above() {
        assert_eq!(soft_limit_sample(0.5), 0.5);
        assert_eq!(soft_limit_sample(-0.90), -0.90);
        let pos = soft_limit_sample(1.5);
        let neg = soft_limit_sample(-1.5);
        assert!(pos > 0.90 && pos < 1.0);
        assert!((pos + neg).abs() < 1e-6);
        let extreme = soft_limit_sample(10.0);
        assert!(extreme >= 0.999 && extreme <= 1.0);
    }

    #[test]
    fn pure_opus_decoder_initializes_and_decodes_frame() {
        let mut decoder = rusty_opus::OpusDecoder::new(48_000, 2).expect("init opus");
        let mut pcm = vec![0.0_f32; 960 * 2];
        // Minimal RFC 6716 Opus CELT-only 20ms stereo silent packet [0xF8, 0xFF, 0xFE]
        let frames = decoder
            .decode(&[0xF8, 0xFF, 0xFE], 960, &mut pcm)
            .expect("decode minimal opus packet");
        assert_eq!(frames, 960);
        // Trigger PLC with empty packet
        let plc_frames = decoder
            .decode(&[], 960, &mut pcm)
            .expect("decode PLC frame");
        assert_eq!(plc_frames, 960);
    }

    #[test]
    fn decode_cached_webm_opus_full_and_seek_if_present() {
        let cache_dir = crate::download::stream_cache_dir();
        let webm_files: Vec<PathBuf> = std::fs::read_dir(&cache_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("webm"))
            })
            .collect();
        if webm_files.is_empty() {
            eprintln!("No cached .webm in {:?}, skipped full Opus E2E check", cache_dir);
            return;
        }
        for path in webm_files {
            let mut src = SymphoniaFileSource::open(&path).expect("open cached webm");
            assert!(
                src.codec_label().starts_with("Opus"),
                "expected Opus label, got {}",
                src.codec_label()
            );
            let mut total_samples = 0usize;
            for s in &mut src {
                assert!(s.is_finite(), "non-finite sample in {:?}", path);
                total_samples += 1;
            }
            assert!(
                total_samples > 48_000 * 2 * 10,
                "too few decoded samples ({}) in {:?}",
                total_samples,
                path
            );

            let mut seek_src = SymphoniaFileSource::open(&path).expect("reopen cached webm");
            for secs in [15_u64, 36_u64] {
                seek_src
                    .try_seek(Duration::from_secs(secs))
                    .expect("seek webm opus");
                let after: Vec<f32> = (&mut seek_src).take(1920).collect();
                assert_eq!(after.len(), 1920, "failed decoding after seek to {}s", secs);
            }
            eprintln!(
                "Verified full Opus decode ({} samples) + seek on {:?}",
                total_samples,
                path.file_name().unwrap_or_default()
            );
        }
    }
}
