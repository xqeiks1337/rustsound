use rustfft::{Fft, FftPlanner, num_complex::Complex};
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::sync::Arc;

pub const EQ_BANDS_HZ: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

pub const EQ_LABELS: [&str; 10] = [
    "31", "62", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
];

pub const SPECTRUM_BARS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DspPreset {
    #[default]
    Flat,
    BassBoost,
    UltraBass,
    PhonkHard,
    Electronic,
    VocalClarity,
    SlowedReverb,
    Nightcore,
    LoFiWarm,
    ClubHall,
    NightDrive,
    Custom,
}

impl DspPreset {
    pub fn title(self) -> &'static str {
        match self {
            Self::Flat => "Чистый звук",
            Self::BassBoost => "Bass Boost",
            Self::UltraBass => "Ultra Sub",
            Self::PhonkHard => "Phonk / Hard",
            Self::Electronic => "Electronic",
            Self::VocalClarity => "Вокал",
            Self::SlowedReverb => "Slowed + Reverb",
            Self::Nightcore => "Nightcore",
            Self::LoFiWarm => "Lo-Fi Тепло",
            Self::ClubHall => "Клуб / Зал",
            Self::NightDrive => "Ночной драйв",
            Self::Custom => "Свой пресет",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DspConfig {
    #[serde(default)]
    pub preset: DspPreset,
    #[serde(default)]
    pub eq_enabled: bool,
    #[serde(default)]
    pub eq_gains_db: [f32; 10],
    #[serde(default = "eq_centers")]
    pub eq_centers: [f32;10],
    #[serde(default = "eq_widths")]
    pub eq_q: [f32;10],
    #[serde(default)]
    pub extra_eq: [[f32; 3]; 21],
    #[serde(default)]
    pub extra_count: usize,
    #[serde(default)]
    pub preamp_db: f32,
    #[serde(default = "default_headroom")]
    pub auto_headroom: bool,
    #[serde(default)]
    pub bass_boost_db: f32,
    #[serde(default)]
    pub treble_boost_db: f32,
    #[serde(default = "default_speed")]
    pub speed: f32,
    #[serde(default = "default_width")]
    pub stereo_width: f32,
    #[serde(default)]
    pub balance: f32,
    #[serde(default)]
    pub mono_mode: bool,
    #[serde(default)]
    pub lofi_warmth: f32,
    #[serde(default)]
    pub compressor_enabled: bool,
    #[serde(default)]
    pub reverb_enabled: bool,
    #[serde(default = "default_room")]
    pub reverb_room: f32,
    #[serde(default = "default_wet")]
    pub reverb_wet: f32,
    #[serde(default = "default_damp")]
    pub reverb_damp: f32,
    /// Adaptive / EBU R128 loudness normalization (ReplayGain-style smooth leveler).
    #[serde(default)]
    pub normalize_loudness: bool,
    /// Target integrated loudness level in LUFS (e.g. -14.0 LUFS for streaming, -16..-11 LUFS).
    #[serde(default = "default_target_lufs")]
    pub target_lufs: f32,
    /// Smooth crossfade duration between tracks in seconds (`0.0..=12.0`).
    #[serde(default)]
    pub crossfade_secs: f32,
    /// Skip leading and trailing near-silence (`< -48 dBFS`) automatically.
    #[serde(default)]
    pub skip_silence: bool,
    /// Prefer low-latency WASAPI Exclusive stream config when supported (falls back to Shared).
    #[serde(default)]
    pub wasapi_exclusive: bool,
}

fn eq_centers() -> [f32;10] { EQ_BANDS_HZ }
fn eq_widths() -> [f32;10] { [1.41;10] }
fn default_headroom() -> bool { true }

fn default_speed() -> f32 {
    1.0
}
fn default_width() -> f32 {
    1.0
}
fn default_room() -> f32 {
    0.72
}
fn default_wet() -> f32 {
    0.30
}
fn default_damp() -> f32 {
    0.40
}
fn default_target_lufs() -> f32 {
    -14.0
}

impl Default for DspConfig {
    fn default() -> Self {
        Self::from_preset(DspPreset::Flat)
    }
}

impl DspConfig {
    // Estimate peak gain independently for bass, mid and treble bands.
    pub fn headroom_db(&self) -> f32 {
        if !self.auto_headroom { return 0.0; }
        let bass = self.bass_boost_db.clamp(0.0,12.0);
        let treble = self.treble_boost_db.clamp(0.0,10.0);
        let mut peak = bass.max(treble);
        if self.eq_enabled {
            for &[freq, gain, _] in self.extra_eq.iter().take(self.extra_count) {
                let shelf = if freq <= 125.0 { bass } else if freq >= 8000.0 { treble } else { 0.0 };
                peak = peak.max(gain.clamp(-12.0,12.0) + shelf);
            }
            for (&freq, &gain) in self.eq_centers.iter().zip(&self.eq_gains_db) {
                let shelf = if freq <= 125.0 { bass } else if freq >= 8000.0 { treble } else { 0.0 };
                peak = peak.max(gain.clamp(-12.0,12.0) + shelf);
            }
        }
        peak
    }

    pub fn set_band_count(&mut self, count: usize) {
        if !matches!(count, 10 | 15 | 31) { return; }
        self.extra_count = count - 10;
        let q = if count == 31 { 4.32 } else if count == 15 { 2.14 } else { 1.41 };
        for i in 0..count {
            let hz = 20.0 * 1000_f32.powf(i as f32 / (count-1) as f32);
            if i < 10 {
                self.eq_centers[i] = if count == 10 { EQ_BANDS_HZ[i] } else { hz };
                self.eq_q[i] = q;
                self.eq_gains_db[i] = 0.0;
            } else {
                self.extra_eq[i-10] = [hz,0.0,q];
            }
        }
        self.eq_enabled = true;
        self.preset = DspPreset::Custom;
    }

    pub fn import_apo(&mut self, text: &str) -> Result<(), &'static str> {
        let mut next = self.clone();
        next.set_band_count(10);
        let mut n = 0;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() { continue; }
            let (_, body) = line.split_once(':').ok_or("Ожидается формат Equalizer APO")?;
            let fields: Vec<_> = body.split_whitespace().collect();
            let number = |s: &str, min: f32, max: f32| s.parse::<f32>().ok()
                .filter(|v| (min..=max).contains(v)).ok_or("Значение вне диапазона");
            if line.starts_with("Preamp:") {
                next.preamp_db = number(fields.first().ok_or("Нет усиления")?, -12.0, 12.0)?;
                continue;
            }
            if !line.starts_with("Filter ") { return Err("Поддерживаются только Preamp и Filter PK"); }
            if fields.first() == Some(&"OFF") { continue; }
            let ["ON","PK","Fc",hz,"Hz","Gain",gain,"dB","Q",q] = fields.as_slice()
                else { return Err("Поддерживаются только фильтры PK"); };
            if n == 31 { return Err("Максимум 31 фильтр"); }
            let row = [number(hz,20.0,20000.0)?,number(gain,-12.0,12.0)?,number(q,0.3,8.0)?];
            if n < 10 { next.eq_centers[n]=row[0]; next.eq_gains_db[n]=row[1]; next.eq_q[n]=row[2]; }
            else { next.extra_eq[n-10]=row; next.extra_count=n-9; }
            n+=1;
        }
        if n == 0 { return Err("Нет активных фильтров"); }
        *self = next;
        Ok(())
    }

    fn base(preset: DspPreset) -> Self {
        Self {
            preset,
            eq_enabled: false,
            eq_gains_db: [0.0; 10],
            eq_centers: eq_centers(),
            eq_q: eq_widths(),
            extra_eq: [[0.0; 3]; 21],
            extra_count: 0,
            preamp_db: 0.0,
            auto_headroom: true,
            bass_boost_db: 0.0,
            treble_boost_db: 0.0,
            speed: 1.0,
            stereo_width: 1.0,
            balance: 0.0,
            mono_mode: false,
            lofi_warmth: 0.0,
            compressor_enabled: false,
            reverb_enabled: false,
            reverb_room: 0.72,
            reverb_wet: 0.30,
            reverb_damp: 0.40,
            normalize_loudness: false,
            target_lufs: default_target_lufs(),
            crossfade_secs: 0.0,
            skip_silence: false,
            wasapi_exclusive: false,
        }
    }

    pub fn from_preset(preset: DspPreset) -> Self {
        let mut s = Self::base(preset);
        match preset {
            DspPreset::Flat | DspPreset::Custom => s,
            DspPreset::BassBoost => {
                s.eq_enabled = true;
                s.eq_gains_db = [6.0, 5.0, 3.5, 1.5, 0.0, 0.0, 0.5, 1.0, 1.5, 2.0];
                s.bass_boost_db = 5.5;
                s
            }
            DspPreset::UltraBass => {
                s.eq_enabled = true;
                s.eq_gains_db = [9.5, 8.5, 5.5, 2.0, -1.0, 0.0, 1.0, 1.5, 2.0, 1.5];
                s.bass_boost_db = 9.0;
                s.compressor_enabled = true;
                s
            }
            DspPreset::PhonkHard => {
                s.eq_enabled = true;
                s.eq_gains_db = [7.5, 6.5, 4.0, 0.5, -1.5, 1.0, 3.0, 4.0, 3.5, 2.5];
                s.bass_boost_db = 6.5;
                s.treble_boost_db = 2.0;
                s.stereo_width = 1.18;
                s.compressor_enabled = true;
                s
            }
            DspPreset::Electronic => {
                s.eq_enabled = true;
                s.eq_gains_db = [4.5, 3.5, 1.5, 0.0, -1.0, 1.0, 2.0, 3.0, 4.0, 4.5];
                s.bass_boost_db = 2.5;
                s.treble_boost_db = 2.5;
                s.stereo_width = 1.22;
                s
            }
            DspPreset::VocalClarity => {
                s.eq_enabled = true;
                s.eq_gains_db = [-2.0, -1.0, 0.0, 1.5, 3.0, 4.0, 3.5, 2.0, 1.0, 0.5];
                s.treble_boost_db = 1.5;
                s
            }
            DspPreset::SlowedReverb => {
                s.eq_enabled = true;
                s.eq_gains_db = [3.0, 2.5, 1.5, 0.5, 0.0, -0.5, -1.0, -0.5, 0.5, 1.0];
                s.bass_boost_db = 3.0;
                s.speed = 0.84;
                s.stereo_width = 1.28;
                s.reverb_enabled = true;
                s.reverb_room = 0.84;
                s.reverb_wet = 0.36;
                s.reverb_damp = 0.48;
                s
            }
            DspPreset::Nightcore => {
                s.eq_enabled = true;
                s.eq_gains_db = [2.0, 1.5, 0.5, 0.0, 0.5, 1.5, 2.5, 3.0, 3.0, 2.5];
                s.bass_boost_db = 1.5;
                s.treble_boost_db = 2.0;
                s.speed = 1.22;
                s
            }
            DspPreset::LoFiWarm => {
                s.eq_enabled = true;
                s.eq_gains_db = [2.5, 3.0, 2.0, 1.0, 0.5, -0.5, -2.5, -4.5, -6.5, -8.0];
                s.lofi_warmth = 0.55;
                s.reverb_enabled = true;
                s.reverb_room = 0.58;
                s.reverb_wet = 0.18;
                s
            }
            DspPreset::ClubHall => {
                s.eq_enabled = true;
                s.eq_gains_db = [5.5, 4.5, 2.0, 0.0, -1.0, 0.5, 1.5, 2.5, 2.0, 1.5];
                s.bass_boost_db = 4.5;
                s.stereo_width = 1.38;
                s.reverb_enabled = true;
                s.reverb_room = 0.88;
                s.reverb_wet = 0.28;
                s
            }
            DspPreset::NightDrive => {
                s.eq_enabled = true;
                s.eq_gains_db = [4.0, 3.5, 2.0, 0.5, -0.5, 0.5, 1.5, 2.0, 2.5, 3.0];
                s.bass_boost_db = 3.5;
                s.stereo_width = 1.26;
                s.reverb_enabled = true;
                s.reverb_room = 0.76;
                s.reverb_wet = 0.22;
                s.normalize_loudness = true;
                s
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }
}

impl Biquad {
    fn set_peaking(&mut self, sample_rate: f32, freq: f32, q: f32, gain_db: f32) {
        let clamped_f = freq.clamp(20.0, sample_rate * 0.45);
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * clamped_f / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_low_shelf(&mut self, sample_rate: f32, freq: f32, gain_db: f32) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq.clamp(25.0, sample_rate * 0.4) / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / 2.0 * 2.0_f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_high_shelf(&mut self, sample_rate: f32, freq: f32, gain_db: f32) {
        if gain_db.abs() < 0.05 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            return;
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq.clamp(1000.0, sample_rate * 0.44) / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / 2.0 * 2.0_f32.sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_low_pass(&mut self, sample_rate: f32, cutoff_hz: f32) {
        let w0 = 2.0 * PI * cutoff_hz.clamp(600.0, sample_rate * 0.44) / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * 0.707);
        let b0 = (1.0 - cos_w0) * 0.5;
        let b1 = 1.0 - cos_w0;
        let b2 = (1.0 - cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_high_pass(&mut self, sample_rate: f32, cutoff_hz: f32, q: f32) {
        let w0 = 2.0 * PI * cutoff_hz.clamp(15.0, sample_rate * 0.44) / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let b0 = (1.0 + cos_w0) * 0.5;
        let b1 = -(1.0 + cos_w0);
        let b2 = (1.0 + cos_w0) * 0.5;
        let a0 = 1.0 + alpha;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline(always)]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

struct CombFilter {
    buf: Vec<f32>,
    idx: usize,
    filter_store: f32,
}

impl CombFilter {
    fn new(delay_samples: usize) -> Self {
        Self {
            buf: vec![0.0; delay_samples.max(32)],
            idx: 0,
            filter_store: 0.0,
        }
    }

    #[inline(always)]
    fn process(&mut self, input: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.idx];
        self.filter_store = out * (1.0 - damp) + self.filter_store * damp;
        self.buf[self.idx] = input + self.filter_store * feedback;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.filter_store = 0.0;
    }
}

struct AllpassFilter {
    buf: Vec<f32>,
    idx: usize,
}

impl AllpassFilter {
    fn new(delay_samples: usize) -> Self {
        Self {
            buf: vec![0.0; delay_samples.max(16)],
            idx: 0,
        }
    }

    #[inline(always)]
    fn process(&mut self, input: f32) -> f32 {
        let buf_out = self.buf[self.idx];
        let out = -input + buf_out;
        self.buf[self.idx] = input + buf_out * 0.5;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
        out
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

/// Лёгкий стерео Freeverb для живого эффекта `Slowed + Reverb`.
struct StereoReverb {
    combs_l: [CombFilter; 4],
    combs_r: [CombFilter; 4],
    allpass_l: [AllpassFilter; 2],
    allpass_r: [AllpassFilter; 2],
}

impl StereoReverb {
    fn new(sample_rate: f32) -> Self {
        let scale = sample_rate / 44100.0;
        let s = |n: usize| ((n as f32) * scale).round() as usize;
        Self {
            combs_l: [
                CombFilter::new(s(1116)),
                CombFilter::new(s(1188)),
                CombFilter::new(s(1356)),
                CombFilter::new(s(1557)),
            ],
            combs_r: [
                CombFilter::new(s(1116 + 23)),
                CombFilter::new(s(1188 + 23)),
                CombFilter::new(s(1356 + 23)),
                CombFilter::new(s(1557 + 23)),
            ],
            allpass_l: [AllpassFilter::new(s(556)), AllpassFilter::new(s(441))],
            allpass_r: [
                AllpassFilter::new(s(556 + 23)),
                AllpassFilter::new(s(441 + 23)),
            ],
        }
    }

    #[inline(always)]
    fn process(&mut self, l: f32, r: f32, room: f32, damp: f32, wet: f32) -> (f32, f32) {
        let input = (l + r) * 0.14;
        let fb = room.clamp(0.2, 0.94);
        let d = damp.clamp(0.05, 0.85);

        let mut out_l = 0.0_f32;
        let mut out_r = 0.0_f32;
        for c in &mut self.combs_l {
            out_l += c.process(input, fb, d);
        }
        for c in &mut self.combs_r {
            out_r += c.process(input, fb, d);
        }
        for ap in &mut self.allpass_l {
            out_l = ap.process(out_l);
        }
        for ap in &mut self.allpass_r {
            out_r = ap.process(out_r);
        }

        let w = wet.clamp(0.0, 0.85);
        let dry = 1.0 - w * 0.45;
        (l * dry + out_l * w, r * dry + out_r * w)
    }

    fn clear(&mut self) {
        for c in &mut self.combs_l {
            c.clear();
        }
        for c in &mut self.combs_r {
            c.clear();
        }
        for a in &mut self.allpass_l {
            a.clear();
        }
        for a in &mut self.allpass_r {
            a.clear();
        }
    }
}

/// ITU-R BS.1770-4 / EBU R128 integrated loudness (LUFS) & sample peak analyzer.
/// Uses K-weighting (Stage 1 pre-filter shelf +4 dB @ 1681 Hz, Stage 2 RLB high-pass @ 38 Hz),
/// 400 ms gating blocks with 75% overlap (100 ms hop), absolute gate (-70 LUFS), and relative gate (-10 LU).
pub struct LoudnessAnalyzer {
    stage1_l: Biquad,
    stage1_r: Biquad,
    stage2_l: Biquad,
    stage2_r: Biquad,
    hop_frames: usize,
    hop_energy_sum: f64,
    hop_frames_seen: usize,
    recent_hops: [f64; 4],
    recent_hops_count: usize,
    block_powers: Vec<f64>,
    peak_abs: f32,
}

impl LoudnessAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        let mut stage1_l = Biquad::default();
        let mut stage1_r = Biquad::default();
        stage1_l.set_high_shelf(sr, 1681.97, 4.0);
        stage1_r.set_high_shelf(sr, 1681.97, 4.0);

        let mut stage2_l = Biquad::default();
        let mut stage2_r = Biquad::default();
        stage2_l.set_high_pass(sr, 38.135, 0.5003);
        stage2_r.set_high_pass(sr, 38.135, 0.5003);

        let hop_frames = ((sr as f64) * 0.1).round().max(1.0) as usize;
        Self {
            stage1_l,
            stage1_r,
            stage2_l,
            stage2_r,
            hop_frames,
            hop_energy_sum: 0.0,
            hop_frames_seen: 0,
            recent_hops: [0.0; 4],
            recent_hops_count: 0,
            block_powers: Vec::new(),
            peak_abs: 0.0,
        }
    }

    pub fn feed_stereo_interleaved(&mut self, pcm: &[f32]) {
        for &[l, r] in pcm.as_chunks::<2>().0 {
            if l.is_finite() {
                self.peak_abs = self.peak_abs.max(l.abs());
            }
            if r.is_finite() {
                self.peak_abs = self.peak_abs.max(r.abs());
            }
            let fl = self.stage2_l.process(self.stage1_l.process(if l.is_finite() { l } else { 0.0 })) as f64;
            let fr = self.stage2_r.process(self.stage1_r.process(if r.is_finite() { r } else { 0.0 })) as f64;
            self.hop_energy_sum += fl * fl + fr * fr;
            self.hop_frames_seen += 1;
            if self.hop_frames_seen >= self.hop_frames {
                let hop_mean = self.hop_energy_sum / self.hop_frames_seen as f64;
                self.hop_energy_sum = 0.0;
                self.hop_frames_seen = 0;

                self.recent_hops[self.recent_hops_count % 4] = hop_mean;
                self.recent_hops_count += 1;
                if self.recent_hops_count >= 4 {
                    let block_power = (self.recent_hops[0]
                        + self.recent_hops[1]
                        + self.recent_hops[2]
                        + self.recent_hops[3])
                        * 0.25;
                    // Absolute gate threshold: -70 LUFS -> power > 10^((-70 + 0.691)/10)
                    const ABS_GATE_POWER: f64 = 1.172_46e-7;
                    if block_power > ABS_GATE_POWER {
                        self.block_powers.push(block_power);
                    }
                }
            }
        }
    }

    /// Computes ITU-R BS.1770-4 gated integrated loudness in LUFS, or `None` if track is silent / too short.
    pub fn integrated_lufs(&self) -> Option<f32> {
        if self.block_powers.is_empty() {
            return None;
        }
        let ungated_mean = self.block_powers.iter().sum::<f64>() / self.block_powers.len() as f64;
        if ungated_mean <= 0.0 {
            return None;
        }
        // Relative gate: -10 LU below ungated mean (power factor 0.1)
        let rel_threshold = ungated_mean * 0.1;
        let mut sum = 0.0_f64;
        let mut count = 0usize;
        for &p in &self.block_powers {
            if p >= rel_threshold {
                sum += p;
                count += 1;
            }
        }
        if count == 0 {
            return None;
        }
        let gated_mean = sum / count as f64;
        let lufs = -0.691 + 10.0 * gated_mean.log10();
        if lufs.is_finite() {
            Some((lufs as f32).clamp(-70.0, 0.0))
        } else {
            None
        }
    }

    pub fn true_peak_db(&self) -> f32 {
        if self.peak_abs <= 1e-6 {
            -120.0
        } else {
            20.0 * self.peak_abs.log10()
        }
    }
}

/// Полный живой DSP-процессор стерео-потока + FFT-анализатор спектра.
pub struct DspProcessor {
    sample_rate: f32,
    pub config: DspConfig,
    eq_l: [Biquad; 31],
    eq_r: [Biquad; 31],
    bass_l: Biquad,
    bass_r: Biquad,
    treble_l: Biquad,
    treble_r: Biquad,
    lofi_l: Biquad,
    lofi_r: Biquad,
    preamp_lin: f32,
    reverb: StereoReverb,
    fft: Arc<dyn Fft<f32>>,
    fft_ring: [f32; 1024],
    fft_cursor: usize,
    fft_samples_since_compute: usize,
    fft_scratch: Vec<Complex<f32>>,
    hann: [f32; 1024],
    rms_env: f32,
    norm_gain: f32,
    track_lufs: Option<f32>,
    comp_env: f32,
    pub fft_enabled: bool,
    pub spectrum: [f32; SPECTRUM_BARS],
}

impl DspProcessor {
    pub fn new(sample_rate: u32, config: DspConfig) -> Self {
        let sr = (sample_rate.max(22050)) as f32;
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(1024);
        let mut hann = [0.0_f32; 1024];
        for (i, h) in hann.iter_mut().enumerate() {
            *h = 0.5 * (1.0 - (2.0 * PI * i as f32 / 1023.0).cos());
        }

        let mut proc = Self {
            sample_rate: sr,
            config: config.clone(),
            eq_l: [Biquad::default(); 31],
            eq_r: [Biquad::default(); 31],
            bass_l: Biquad::default(),
            bass_r: Biquad::default(),
            treble_l: Biquad::default(),
            treble_r: Biquad::default(),
            lofi_l: Biquad::default(),
            lofi_r: Biquad::default(),
            preamp_lin: 1.0,
            reverb: StereoReverb::new(sr),
            fft,
            fft_ring: [0.0; 1024],
            fft_cursor: 0,
            fft_samples_since_compute: 0,
            fft_scratch: vec![Complex::new(0.0, 0.0); 1024],
            hann,
            rms_env: 0.18,
            norm_gain: 1.0,
            track_lufs: None,
            comp_env: 0.0,
            fft_enabled: true,
            spectrum: [0.0; SPECTRUM_BARS],
        };
        proc.apply_config(config);
        proc
    }

    pub fn apply_config(&mut self, cfg: DspConfig) {
        self.config = cfg;
        self.preamp_lin = 10.0_f32.powf((self.config.preamp_db.clamp(-12.0, 12.0) - self.config.headroom_db()) / 20.0);
        for (i, &center) in self.config.eq_centers.iter().enumerate() {
            let freq = center.clamp(20.0,(self.sample_rate*0.45).min(20000.0));
            let q = self.config.eq_q[i].clamp(0.3,8.0);
            let g = if self.config.eq_enabled {
                self.config.eq_gains_db[i].clamp(-12.0, 12.0)
            } else {
                0.0
            };
            self.eq_l[i].set_peaking(self.sample_rate, freq, q, g);
            self.eq_r[i].set_peaking(self.sample_rate, freq, q, g);
        }
        self.config.extra_count = self.config.extra_count.min(21);
        for (i,&[hz,gain,q]) in self.config.extra_eq.iter().take(self.config.extra_count).enumerate() {
            let hz = hz.clamp(20.0, (self.sample_rate*0.45).min(20000.0));
            for filter in [&mut self.eq_l[10+i], &mut self.eq_r[10+i]] {
                filter.set_peaking(self.sample_rate,hz,q.clamp(0.3,8.0),gain.clamp(-12.0,12.0));
            }
        }
        let bass = self.config.bass_boost_db.clamp(0.0, 12.0);
        self.bass_l.set_low_shelf(self.sample_rate, 78.0, bass);
        self.bass_r.set_low_shelf(self.sample_rate, 78.0, bass);

        let treble = self.config.treble_boost_db.clamp(-6.0, 10.0);
        self.treble_l
            .set_high_shelf(self.sample_rate, 8500.0, treble);
        self.treble_r
            .set_high_shelf(self.sample_rate, 8500.0, treble);

        let lofi = self.config.lofi_warmth.clamp(0.0, 1.0);
        if lofi > 0.02 {
            // Smooth analog roll-off from 14 kHz down to 2.2 kHz
            let cutoff = 14_000.0 * (2200.0_f32 / 14_000.0).powf(lofi);
            self.lofi_l.set_low_pass(self.sample_rate, cutoff);
            self.lofi_r.set_low_pass(self.sample_rate, cutoff);
        }
        if !self.config.reverb_enabled {
            self.reverb.clear();
        }
    }

    pub fn set_track_loudness(&mut self, lufs: Option<f32>) {
        self.track_lufs = lufs.filter(|v| v.is_finite() && *v > -65.0 && *v <= 3.0);
    }

    pub fn reset_state(&mut self) {
        for b in &mut self.eq_l {
            b.reset();
        }
        for b in &mut self.eq_r {
            b.reset();
        }
        self.bass_l.reset();
        self.bass_r.reset();
        self.treble_l.reset();
        self.treble_r.reset();
        self.lofi_l.reset();
        self.lofi_r.reset();
        self.reverb.clear();
        self.comp_env = 0.0;
        self.spectrum.fill(0.0);
    }

    /// Обрабатывает один стерео-фрейм, возвращает `(L, R)` в `[-1.0, 1.0]`.
    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.process_with_gain(l, r, 1.0)
    }

    pub(crate) fn process_with_gain(&mut self, mut l: f32, mut r: f32, gain: f32) -> (f32, f32) {
        if (self.preamp_lin - 1.0).abs() > 0.005 {
            l *= self.preamp_lin;
            r *= self.preamp_lin;
        }
        if self.config.eq_enabled {
            for i in 0..10+self.config.extra_count {
                l = self.eq_l[i].process(l);
                r = self.eq_r[i].process(r);
            }
        }
        if self.config.bass_boost_db > 0.05 {
            l = self.bass_l.process(l);
            r = self.bass_r.process(r);
        }
        if self.config.treble_boost_db.abs() > 0.05 {
            l = self.treble_l.process(l);
            r = self.treble_r.process(r);
        }
        if self.config.lofi_warmth > 0.02 {
            l = self.lofi_l.process(l);
            r = self.lofi_r.process(r);
            let drive = 1.0 + self.config.lofi_warmth * 0.55;
            l = (l * drive).tanh() / drive.tanh();
            r = (r * drive).tanh() / drive.tanh();
        }
        if self.config.mono_mode {
            let m = 0.5 * (l + r);
            l = m;
            r = m;
        } else if (self.config.stereo_width - 1.0).abs() > 0.01 {
            let w = self.config.stereo_width.clamp(0.0, 2.0);
            let mid = 0.5 * (l + r);
            let side = 0.5 * (l - r) * w;
            l = mid + side;
            r = mid - side;
        }
        if self.config.balance.abs() > 0.01 {
            let b = self.config.balance.clamp(-1.0, 1.0);
            if b > 0.0 {
                l *= 1.0 - b;
            } else {
                r *= 1.0 + b;
            }
        }
        if self.config.reverb_enabled && self.config.reverb_wet > 0.01 {
            let (rl, rr) = self.reverb.process(
                l,
                r,
                self.config.reverb_room,
                self.config.reverb_damp,
                self.config.reverb_wet,
            );
            l = rl;
            r = rr;
        }
        if self.config.compressor_enabled {
            let peak = l.abs().max(r.abs());
            let coeff = if peak > self.comp_env { 0.015 } else { 0.0005 };
            self.comp_env += (peak - self.comp_env) * coeff;
            let thresh = 0.45_f32;
            if self.comp_env > thresh {
                let over = self.comp_env / thresh;
                let gain = over.powf(-0.55) * 1.15;
                l *= gain;
                r *= gain;
            } else {
                l *= 1.15;
                r *= 1.15;
            }
        }

        // EBU R128 / ReplayGain Loudness Normalization (exact integrated LUFS gain when known,
        // seamlessly falling back to target-calibrated smooth RMS leveling while streaming initial frames).
        if self.config.normalize_loudness {
            let target_lufs = self.config.target_lufs.clamp(-23.0, -9.0);
            let desired = if let Some(track_lufs) = self.track_lufs {
                let delta_db = (target_lufs - track_lufs).clamp(-12.0, 12.0);
                10.0_f32.powf(delta_db / 20.0)
            } else {
                let energy = 0.5 * (l * l + r * r);
                self.rms_env = self.rms_env * 0.9994 + energy * 0.0006;
                let rms = self.rms_env.sqrt().max(0.015);
                let target_rms = 10.0_f32.powf((target_lufs + 0.691) / 20.0).clamp(0.06, 0.35);
                (target_rms / rms).clamp(0.45, 2.25)
            };
            // Smooth attack/release to prevent pops or pumping on track switches
            self.norm_gain = self.norm_gain * 0.9992 + desired * 0.0008;
            l *= self.norm_gain;
            r *= self.norm_gain;
        } else {
            self.norm_gain = self.norm_gain * 0.998 + 0.002;
        }

        // Мягкий сатуратор/лимитер, исключающий цифровой клиппинг при высоком Bass Boost
        l = soft_limit(l * gain);
        r = soft_limit(r * gain);

        if self.fft_enabled {
            let mono = 0.5 * (l + r);
            self.fft_ring[self.fft_cursor] = mono;
            self.fft_cursor = (self.fft_cursor + 1) & 1023;
            self.fft_samples_since_compute += 1;
            if self.fft_samples_since_compute >= 512 {
                self.fft_samples_since_compute = 0;
                self.compute_fft_bars();
            }
        }

        (l, r)
    }

    fn compute_fft_bars(&mut self) {
        for i in 0..1024 {
            let sample = self.fft_ring[(self.fft_cursor + i) & 1023] * self.hann[i];
            self.fft_scratch[i] = Complex::new(sample, 0.0);
        }
        self.fft.process(&mut self.fft_scratch);

        // Логарифмическое разбиение бинов 1..512 на SPECTRUM_BARS полос (25 Гц .. ~16 кГц)
        let max_bin = 460.0_f32;
        for bar in 0..SPECTRUM_BARS {
            let t0 = bar as f32 / SPECTRUM_BARS as f32;
            let t1 = (bar + 1) as f32 / SPECTRUM_BARS as f32;
            let b0 = (1.0 * max_bin.powf(t0)).floor() as usize;
            let b1 = (1.0 * max_bin.powf(t1)).ceil().max((b0 + 1) as f32) as usize;
            let b0 = b0.clamp(1, 510);
            let b1 = b1.clamp(b0 + 1, 511);

            let mut mag = 0.0_f32;
            for &c in &self.fft_scratch[b0..b1] {
                let m = (c.re * c.re + c.im * c.im).sqrt() / 128.0;
                if m > mag {
                    mag = m;
                }
            }
            // Логарифмическое отображение с приятной динамикой
            let norm = (mag.mul_add(6.5, 1.0).ln() / 2.6).clamp(0.0, 1.0);
            let prev = self.spectrum[bar];
            // Быстрая атака, плавный спад
            self.spectrum[bar] = if norm > prev {
                prev * 0.35 + norm * 0.65
            } else {
                prev * 0.78 + norm * 0.22
            };
        }
    }
}

#[inline(always)]
fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x.abs() <= 0.85 {
        x
    } else {
        let s = x.signum();
        let excess = (x.abs() - 0.85) / 0.15;
        s * (0.85 + 0.145 * excess.tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apo_and_extended_eq() {
        let mut cfg = DspConfig::default();
        cfg.set_band_count(31);
        cfg.extra_eq[20][1]=12.0;
        let mut dsp = DspProcessor::new(48000,cfg.clone());
        for i in 0..4096 {
            let v = (i as f32 * 0.01).sin()*3.0;
            assert!(dsp.process_with_gain(v,v,0.8).0.abs() <= 1.0);
        }
        assert!(cfg.import_apo("Filter 1: ON PK Fc NaN Hz Gain 2 dB Q 1").is_err());
        assert_eq!(cfg.extra_count,21);
        cfg.import_apo("Preamp: -4 dB\nFilter 1: ON PK Fc 80 Hz Gain 3 dB Q 1").unwrap();
        assert_eq!(cfg.extra_count,0);
        assert_eq!(cfg.eq_gains_db[0],3.0);
    }

    #[test]
    fn volume_precedes_final_limiter() {
        let mut dsp = DspProcessor::new(48000, DspConfig::default());
        let (l,r) = dsp.process_with_gain(2.0,-2.0,0.25);
        assert!((l-0.5).abs()<0.001 && (r+0.5).abs()<0.001);
        assert_eq!(dsp.process_with_gain(5.0, 5.0, 0.0), (0.0,0.0));
    }

    #[test]
    fn dsp_slowed_reverb_and_bass_boost_stay_bounded_and_populate_fft() {
        let mut cfg = DspConfig::from_preset(DspPreset::SlowedReverb);
        cfg.bass_boost_db = 10.0;
        let mut proc = DspProcessor::new(44100, cfg);

        let mut max_abs = 0.0_f32;
        for n in 0..4096 {
            let s = (2.0 * PI * 440.0 * n as f32 / 44100.0).sin() * 0.9;
            let (l, r) = proc.process_frame(s, s);
            assert!(l.is_finite() && r.is_finite());
            max_abs = max_abs.max(l.abs()).max(r.abs());
        }
        assert!(max_abs <= 1.0, "soft limiter must prevent clipping");
        assert!(
            proc.spectrum.iter().any(|&v| v > 0.05),
            "FFT spectrum should detect 440Hz tone"
        );
    }

    #[test]
    fn ebu_r128_loudness_analyzer_measures_tones_and_orders_levels() {
        let sr = 48_000u32;
        let frames = sr as usize * 2; // 2 seconds

        let mut quiet_pcm = Vec::with_capacity(frames * 2);
        let mut loud_pcm = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let s = (2.0 * PI * 1000.0 * n as f32 / sr as f32).sin();
            quiet_pcm.push(s * 0.1);
            quiet_pcm.push(s * 0.1);
            loud_pcm.push(s * 0.5);
            loud_pcm.push(s * 0.5);
        }

        let mut a_quiet = LoudnessAnalyzer::new(sr);
        a_quiet.feed_stereo_interleaved(&quiet_pcm);
        let lufs_quiet = a_quiet.integrated_lufs().expect("quiet tone LUFS");

        let mut a_loud = LoudnessAnalyzer::new(sr);
        a_loud.feed_stereo_interleaved(&loud_pcm);
        let lufs_loud = a_loud.integrated_lufs().expect("loud tone LUFS");

        // 5x amplitude = +13.98 dB difference
        let diff = lufs_loud - lufs_quiet;
        assert!(
            (diff - 13.98).abs() < 0.8,
            "expected ~14 LU difference, got {diff:.2} ({lufs_quiet:.2} vs {lufs_loud:.2})"
        );
        assert!(a_loud.true_peak_db() > a_quiet.true_peak_db());

        // Silence yields None
        let mut a_silent = LoudnessAnalyzer::new(sr);
        a_silent.feed_stereo_interleaved(&vec![0.0f32; frames * 2]);
        assert!(a_silent.integrated_lufs().is_none());
    }

    #[test]
    fn dsp_loudness_normalization_converges_to_target_lufs() {
        let cfg = DspConfig {
            normalize_loudness: true,
            target_lufs: -14.0,
            ..Default::default()
        };
        let mut proc = DspProcessor::new(48_000, cfg);
        // Track measured at -8 LUFS -> needs -6 dB (~0.501x gain)
        proc.set_track_loudness(Some(-8.0));
        for _ in 0..12_000 {
            let _ = proc.process_frame(0.5, 0.5);
        }
        assert!(
            (proc.norm_gain - 0.501).abs() < 0.05,
            "expected ~0.50 gain for -6dB attenuation, got {}",
            proc.norm_gain
        );
    }
}


#[test]
fn headroom_compensates_stacked_bass_and_eq() {
    let mut cfg = DspConfig::default();
    assert_eq!(cfg.headroom_db(), 0.0);
    cfg.eq_enabled = true;
    cfg.eq_gains_db[0] = 6.0;
    cfg.bass_boost_db = 8.0;
    assert_eq!(cfg.headroom_db(), 14.0);
    cfg.auto_headroom = false;
    assert_eq!(cfg.headroom_db(), 0.0);
}
