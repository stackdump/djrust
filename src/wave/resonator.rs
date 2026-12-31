//! The resonator voice (`resonator`, `resonator-string`, `resonator-bell`, `resonator-bar`,
//! `resonator-membrane` in the instrument table): physical modelling, all synthesis, no samples.
//! A short excitation (a burst of noise, or an impulse) is fed into a resonating body that rings
//! at the note's pitch, and the body decides the sound.
//!
//! Two bodies, from the open literature:
//! - **String**: the Karplus-Strong plucked string (Karplus & Strong, "Digital Synthesis of
//!   Plucked-String and Drum Timbres", Computer Music Journal 7(2), 1983) with the Jaffe-Smith
//!   extensions (Jaffe & Smith, "Extensions of the Karplus-Strong Plucked-String Algorithm",
//!   CMJ 7(2), 1983): a delay line one period long, a one-zero loop lowpass (the brightness),
//!   a loop gain set from the decay time, a first-order allpass for the fractional part of the
//!   period (so the pitch is in tune), and the pluck position as a comb on the excitation.
//! - **Modal** (bell, bar, membrane): a bank of two-pole resonators, one per mode of vibration
//!   (modal synthesis, Adrien, "The Missing Link: Modal Synthesis", in *Representations of
//!   Musical Signals*, MIT Press 1991; Cook, *Real Sound Synthesis for Interactive
//!   Applications*, 2002). The mode frequencies are textbook physics, as ratios to the
//!   fundamental: the free-free Euler-Bernoulli bar (1, 2.756, 5.404, 8.933, ...); the ideal
//!   circular membrane (the zeros of the Bessel functions over the first: 1, 1.594, 2.136,
//!   2.296, ...); a church bell's named partials (hum 0.5, prime 1, tierce 1.183, quint 1.506,
//!   nominal 2, ...; Rossing, *The Science of Sound*).
//!
//! And two instruments made of them, for a small acoustic band:
//! - **Nylon** (`nylon-string`): the string, set going by a soft pulse and its echo from the bridge (the
//!   place of the finger) instead of noise, then the wood: three resonances of a guitar's box and the
//!   thud of the finger. `bright=` goes from the flesh of the thumb (0) to a nail (1), `structure=` moves
//!   the finger. Unlike the others it is held: a note lasts its length, then the finger lifts, and the next
//!   note of the lane stops the one before, as on a real string (a chord's notes are lanes of their own).
//! - **Upright** (`upright-bass`): a plucked double bass, harmonic modes that die the faster the higher
//!   they are, held the same way.
//!
//! The knobs ([`ResonatorParams`]), each a BeatScript part's `decay=`, `bright=`, `structure=`,
//! `exciter=` and `mix=` too ([`crate::pflow::ResKnobs`]):
//! - **decay**: seconds for the fundamental to fall 60 dB.
//! - **bright** (0..1): how bright the excitation is (a hard pick or mallet) and how long the
//!   high partials ring against the fundamental.
//! - **structure** (0..1): the string's pluck position (near the bridge at 0, the middle at 1);
//!   a modal body's partials: 0 pulls them onto the harmonic series, 0.5 is the body's own, 1
//!   stretches them twice as far from it.
//! - **exciter**: noise or impulse.
//! - **mix** (0..1): how much of the dry excitation is heard with the body.
//!
//! Deterministic (arithmetic and `libm`; the noise is a xorshift seeded by the note and its
//! velocity, so the same note strikes the same way wherever it falls), the same at every sample
//! rate (times in seconds), free of denormals (states flushed under 1e-18) and bounded (every
//! loop gain is under one). A note's length does not cut it off: it rings out by its decay, as a
//! plucked string or a struck bell does, and a longer note rings longer ([`PLAIN_STEPS`]). A live
//! key's release damps it.
//!
//! How a note is played ([`Play`]): its `gain` scales the strike; a `glide` goes on in the body
//! that sounded the note before and slides it to the new pitch, struck only as hard as it takes to
//! bring it back up to the note's level; a `pitchDrop` starts high and falls. A sliding string is
//! read between its samples, a sliding body's modes are retuned with their phase and level kept.

use alloc::vec;
use alloc::vec::Vec;

use crate::json::JsonValue;
use crate::pflow::{ResExciter, ResKnobs};

/// The body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub enum Model {
    #[default]
    String,
    Bell,
    Bar,
    Membrane,
    Nylon,
    Upright,
}

impl Model {
    pub const ALL: [Model; 6] = [Model::String, Model::Bell, Model::Bar, Model::Membrane, Model::Nylon, Model::Upright];

    pub fn id(self) -> &'static str {
        match self {
            Model::String => "string",
            Model::Bell => "bell",
            Model::Bar => "bar",
            Model::Membrane => "membrane",
            Model::Nylon => "nylon",
            Model::Upright => "upright",
        }
    }

    pub fn from_id(s: &str) -> Option<Model> {
        Self::ALL.iter().copied().find(|m| m.id() == s)
    }

    /// One string, not a pool: a new note stops the last, and a note ends with its length.
    pub fn held(self) -> bool {
        matches!(self, Model::Nylon | Model::Upright)
    }

    /// A modal body's modes: (ratio to the fundamental, amplitude). Empty for the string.
    pub fn modes(self) -> &'static [(f64, f64)] {
        match self {
            Model::String | Model::Nylon => &[],
            Model::Upright => &[(1.0, 1.0), (2.0, 0.62), (3.003, 0.4), (4.01, 0.22), (5.02, 0.12), (6.04, 0.06), (7.06, 0.03)],
            // the free-free bar: (beta_n L)^2 over the first's, beta L = 4.730, 7.853, 10.996, 14.137, 17.279, 20.420
            Model::Bar => &[(1.0, 1.0), (2.756, 0.62), (5.404, 0.42), (8.933, 0.27), (13.344, 0.17), (18.638, 0.11)],
            // the ideal circular membrane: j(m,n) / j(0,1) for (0,1) (1,1) (2,1) (0,2) (3,1) (1,2) (4,1) (2,2)
            Model::Membrane => &[(1.0, 1.0), (1.594, 0.82), (2.136, 0.66), (2.296, 0.55), (2.653, 0.46), (2.918, 0.4), (3.156, 0.33), (3.501, 0.28)],
            // a church bell's partials over its prime: hum, prime, tierce, quint, nominal, and four above
            Model::Bell => &[(0.5, 0.55), (1.0, 1.0), (1.183, 0.8), (1.506, 0.45), (2.0, 0.75), (2.514, 0.4), (2.662, 0.32), (3.011, 0.26), (4.166, 0.2)],
        }
    }
}

/// The finger's edge on a double bass, which is what is heard of it on a small speaker: 7 dB more round 700 Hz (a bell of Q 0.7).
fn edge(hz: f64) -> f64 {
    let (w, a, q) = (hz / 700.0, libm::pow(10.0, 7.0 / 40.0), 0.7);
    let flat = (1.0 - w * w) * (1.0 - w * w);
    libm::sqrt((flat + (w * a / q) * (w * a / q)) / (flat + (w / (a * q)) * (w / (a * q))))
}

/// The voice's knobs. [`Default`] is a plucked string.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct ResonatorParams {
    pub model: Model,
    /// Seconds for the fundamental to fall 60 dB.
    pub decay: f64,
    /// 0..1.
    pub bright: f64,
    /// 0..1.
    pub structure: f64,
    pub exciter: ResExciter,
    /// 0..1: the dry excitation's share.
    pub mix: f64,
}

impl Default for ResonatorParams {
    fn default() -> Self {
        ResonatorParams { model: Model::String, decay: 1.6, bright: 0.5, structure: 0.3, exciter: ResExciter::Noise, mix: 0.0 }
    }
}

/// The length, in sixteenth steps, at which a note rings for the voice's own decay: what a tonal
/// part's note is when nothing says otherwise (BeatScript's `len=2`). A note of twice the length
/// rings twice as long, as on every other voice. A note with a `decay` of its own ignores it.
pub const PLAIN_STEPS: f64 = 2.0;
/// Samples between two retunings of a sliding modal body.
const RETUNE: u32 = 16;

/// How a note is struck beyond its pitch and velocity. [`Default`] is the plain strike.
#[derive(Clone, Copy, Debug)]
pub struct Play {
    /// The note's own amplitude (its `gain=`), 1 as written.
    pub gain: f64,
    /// Its length in sixteenth steps ([`PLAIN_STEPS`]); 0 = unknown, the voice's own ring.
    pub steps: f64,
    /// Slide from the note before over this many ms (0: struck on its own).
    pub glide_ms: f64,
    /// Start this many semitones high and fall over `drop_ms`.
    pub drop: f64,
    pub drop_ms: f64,
    /// Its length in seconds, for a body that is held ([`Model::held`]); 0 = until the next note.
    pub hold: f64,
}

impl Default for Play {
    fn default() -> Self {
        Play { gain: 1.0, steps: 0.0, glide_ms: 0.0, drop: 0.0, drop_ms: 0.0, hold: 0.0 }
    }
}

/// The most modes a body has.
pub const MAX_MODES: usize = 9;
/// The shortest and longest decay, s.
pub const DECAY_S: (f64, f64) = (0.05, 20.0);
/// The longest period the string's line holds, s (a note down to about 16 Hz).
const MAX_PERIOD_S: f64 = 0.0625;
const SILENT: f64 = 1e-5;
const FLUSH: f64 = 1e-18;
/// ln(1000): a decay to -60 dB.
const LN_1000: f64 = 6.907_755_278_982_137;

impl ResonatorParams {
    /// The defaults of a body.
    pub fn for_model(model: Model) -> ResonatorParams {
        match model {
            Model::String => ResonatorParams::default(),
            Model::Bell => ResonatorParams { model, decay: 4.5, bright: 0.6, structure: 0.5, exciter: ResExciter::Impulse, mix: 0.0 },
            Model::Bar => ResonatorParams { model, decay: 1.8, bright: 0.45, structure: 0.5, exciter: ResExciter::Impulse, mix: 0.0 },
            // (both decays are at the low string's pitch: a higher note rings shorter)
            Model::Nylon => ResonatorParams { model, decay: 3.4, bright: 0.8, structure: 0.3, exciter: ResExciter::Impulse, mix: 0.0 },
            Model::Upright => ResonatorParams { model, decay: 4.3, bright: 0.4, structure: 0.5, exciter: ResExciter::Impulse, mix: 0.0 },
            Model::Membrane => ResonatorParams { model, decay: 0.7, bright: 0.4, structure: 0.5, exciter: ResExciter::Noise, mix: 0.05 },
        }
    }

    /// `base` with the knobs `v` names (`model`, `decay` s, `bright`, `structure`, `exciter`,
    /// `mix`), each clamped to what the voice takes. A `model` changes the other defaults to that
    /// body's before the rest are read.
    pub fn from_json(v: &JsonValue, base: ResonatorParams) -> ResonatorParams {
        let base = match v.get("model").and_then(JsonValue::as_str).and_then(Model::from_id) {
            Some(m) if m != base.model => ResonatorParams::for_model(m),
            _ => base,
        };
        let n = |k: &str, d: f64, lo: f64, hi: f64| v.get(k).and_then(JsonValue::as_f64).filter(|x| x.is_finite()).map_or(d, |x| x.clamp(lo, hi));
        ResonatorParams {
            model: base.model,
            decay: n("decay", base.decay, DECAY_S.0, DECAY_S.1),
            bright: n("bright", base.bright, 0.0, 1.0),
            structure: n("structure", base.structure, 0.0, 1.0),
            exciter: v.get("exciter").and_then(JsonValue::as_str).and_then(ResExciter::from_id).unwrap_or(base.exciter),
            mix: n("mix", base.mix, 0.0, 1.0),
        }
    }

    /// These knobs with a note's own settings over them: `decay_ms` (BeatScript's `decay=`, 0 the
    /// voice's) and the resonator knobs (`bright=`, `structure=`, `exciter=`, `mix=`).
    pub fn with(self, decay_ms: u16, k: &ResKnobs) -> ResonatorParams {
        let pct = |v: Option<u8>, d: f64| v.map_or(d, |v| f64::from(v) / 100.0);
        ResonatorParams {
            model: self.model,
            decay: if decay_ms > 0 { (f64::from(decay_ms) / 1000.0).clamp(DECAY_S.0, DECAY_S.1) } else { self.decay },
            bright: pct(k.bright, self.bright),
            structure: pct(k.structure, self.structure),
            exciter: k.exciter.unwrap_or(self.exciter),
            mix: pct(k.mix, self.mix),
        }
    }
}

/// The sample `delay` back from the write place `w` of a ring, read between the samples by a third-order
/// polynomial (Lagrange).
fn read_between(line: &[f64], w: usize, delay: f64) -> f64 {
    let len = line.len();
    let delay = delay.clamp(2.0, (len - 4) as f64);
    let j0 = libm::floor(delay) as usize - 1;
    let d = delay - j0 as f64;
    let at = |j: usize| line[(w + len - (j0 + j)) % len];
    -(d - 1.0) * (d - 2.0) * (d - 3.0) / 6.0 * at(0) + d * (d - 2.0) * (d - 3.0) / 2.0 * at(1) - d * (d - 1.0) * (d - 3.0) / 2.0 * at(2)
        + d * (d - 1.0) * (d - 2.0) / 6.0 * at(3)
}

#[inline]
fn flush(x: f64) -> f64 {
    if libm::fabs(x) < FLUSH {
        0.0
    } else {
        x
    }
}

/// A body's mode ratios at `structure`: the log of each ratio moved from its nearest half
/// harmonic (at 0) through its own (at 0.5) to twice as far (at 1).
pub fn mode_ratio(r: f64, structure: f64) -> f64 {
    let h = (libm::round(r * 2.0) / 2.0).max(0.5);
    libm::exp(libm::log(h) + (libm::log(r) - libm::log(h)) * 2.0 * structure.clamp(0.0, 1.0))
}

/// A mode's decay against the fundamental's: a higher partial rings shorter, the more so the
/// darker the body (`bright` 0).
fn mode_decay(decay: f64, ratio: f64, bright: f64) -> f64 {
    let alpha = 0.25 + 1.1 * (1.0 - bright.clamp(0.0, 1.0));
    (decay * libm::pow(ratio, -alpha)).clamp(DECAY_S.0 * 0.5, DECAY_S.1 * 2.0)
}

/// A seeded xorshift32: the excitation's noise.
#[derive(Clone, Copy, Debug)]
struct Noise(u32);

impl Noise {
    fn new(note: i64, vel: f64) -> Noise {
        let mut h: u32 = 0x9e37_79b9 ^ (note as u32).wrapping_mul(0x85eb_ca6b) ^ ((vel as u32) << 16).wrapping_mul(0xc2b2_ae35);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2c1b_3c6d);
        h ^= h >> 12;
        Noise(h.max(1))
    }
    #[inline]
    fn next(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        f64::from(x) / 2_147_483_648.0 - 1.0
    }
}

/// One mode: a two-pole resonator.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
struct Mode {
    a1: f64,
    a2: f64,
    b0: f64,
    y1: f64,
    y2: f64,
}

impl Mode {
    /// At `hz` with a 60 dB decay of `t60` s and amplitude `amp`; `driven`: unity gain at the
    /// peak for a steady input (an insert), else an impulse rings at `amp`.
    fn tune(&mut self, hz: f64, t60: f64, amp: f64, sr: f64, driven: bool) {
        let w = core::f64::consts::TAU * hz / sr;
        let r = libm::exp(-LN_1000 / (t60 * sr));
        self.a1 = 2.0 * r * libm::cos(w);
        self.a2 = r * r;
        let s = libm::sin(w).max(1e-6);
        self.b0 = if driven { amp * (1.0 - r) * 2.0 * s } else { amp * s };
    }
    #[inline]
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.a1 * self.y1 - self.a2 * self.y2;
        self.y2 = flush(self.y1);
        self.y1 = flush(y);
        y
    }
    /// Move a ringing mode from `w` to `w1` radians a sample: its phase, level and decay stay.
    fn retune(&mut self, w: f64, w1: f64) {
        let r = libm::sqrt(self.a2);
        let (s, c) = (libm::sin(w).max(1e-9), libm::cos(w));
        let quad = (self.y1 * c - r * self.y2) / s;
        let (s1, c1) = (libm::sin(w1), libm::cos(w1));
        self.y2 = flush((self.y1 * c1 - quad * s1) / r);
        self.a1 = 2.0 * r * c1;
        self.b0 *= s1.max(1e-6) / s.max(1e-6);
    }
    fn quiet(&self) -> bool {
        libm::fabs(self.y1) < SILENT && libm::fabs(self.y2) < SILENT
    }
}

/// A two-pole filter (the audio EQ cookbook's), direct form 1.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl Biquad {
    fn of(b: [f64; 3], a: [f64; 3]) -> Biquad {
        Biquad { b0: b[0] / a[0], b1: b[1] / a[0], b2: b[2] / a[0], a1: a[1] / a[0], a2: a[2] / a[0], ..Biquad::default() }
    }
    fn angle(hz: f64, q: f64, sr: f64) -> (f64, f64) {
        let w = core::f64::consts::TAU * hz.min(0.45 * sr) / sr;
        (libm::cos(w), libm::sin(w) / 2.0 / q)
    }
    fn high(hz: f64, q: f64, sr: f64) -> Biquad {
        let (c, a) = Biquad::angle(hz, q, sr);
        Biquad::of([(1.0 + c) / 2.0, -1.0 - c, (1.0 + c) / 2.0], [1.0 + a, -2.0 * c, 1.0 - a])
    }
    fn low(hz: f64, q: f64, sr: f64) -> Biquad {
        let (c, a) = Biquad::angle(hz, q, sr);
        Biquad::of([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + a, -2.0 * c, 1.0 - a])
    }
    fn band(hz: f64, q: f64, sr: f64) -> Biquad {
        let (c, a) = Biquad::angle(hz, q, sr);
        Biquad::of([a, 0.0, -a], [1.0 + a, -2.0 * c, 1.0 - a])
    }
    fn peak(hz: f64, q: f64, db: f64, sr: f64) -> Biquad {
        let (c, a) = Biquad::angle(hz, q, sr);
        let g = libm::pow(10.0, db / 40.0);
        Biquad::of([1.0 + a * g, -2.0 * c, 1.0 - a * g], [1.0 + a / g, -2.0 * c, 1.0 - a / g])
    }
    #[inline]
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = flush(y);
        y
    }
}

/// What makes the string a guitar: the pulse of the finger, the box, the thud and a soft start.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
struct Wood {
    /// Samples since the pluck.
    t: u32,
    /// Half the pulse's width, and where its echo comes, samples.
    half: u32,
    spot: u32,
    /// The finger's noise: its share, how long (a period), its lowpass and state.
    air: f64,
    air_len: u32,
    air_a: f64,
    air_z: f64,
    body: [Biquad; 5],
    /// The thud: its level, its fall a sample, its two filters.
    thud: f64,
    thud_mul: f64,
    thud_f: [Biquad; 2],
    /// Samples of the soft start.
    soft: u32,
    /// What brings every note to the same level.
    even: f64,
    /// What the finger that stops the string has left of it.
    lift: f64,
}

/// The nylon string's level at a note and a brightness: the gain that brings its first tenth of a second to
/// [`NYLON_RMS`]. Measured by [`nylon_rms`] every third note, at the flesh and at the nail.
const NYLON_RMS: f64 = 0.2;
const EVEN_FROM: i64 = 28;
const EVEN_STEP: i64 = 3;
const EVEN_NOTES: usize = 24;
type Even = [[f64; EVEN_NOTES]; 2];

fn even_at(t: &Even, note: i64, bright: f64) -> f64 {
    let x = ((note - EVEN_FROM) as f64 / EVEN_STEP as f64).clamp(0.0, (EVEN_NOTES - 1) as f64);
    let i = (x as usize).min(EVEN_NOTES - 2);
    let f = x - i as f64;
    let row = |r: &[f64; EVEN_NOTES]| r[i] + (r[i + 1] - r[i]) * f;
    row(&t[0]) + (row(&t[1]) - row(&t[0])) * bright
}

/// One sounding voice.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct ResonatorVoice {
    note: i64,
    /// The excitation still to come, samples.
    burst: u32,
    burst_len: u32,
    /// The excitation's lowpass (one pole) and its state.
    ex_a: f64,
    ex_z: f64,
    impulse: bool,
    /// The excitation's scale: a modal body is rung by its area, so a longer burst is scaled down.
    ex_norm: f64,
    noise_seed: u32,
    amp: f64,
    mix: f64,
    // the string
    line: Vec<f64>,
    w: usize,
    /// The period in samples, less the loop filter's and the allpass's delay: the line's tap.
    tap: usize,
    ap_c: f64,
    ap_x: f64,
    ap_y: f64,
    lp_b: f64,
    lp_x: f64,
    gain: f64,
    /// The pluck position, samples (the excitation's comb).
    pick: usize,
    pick_buf: Vec<f64>,
    pick_w: usize,
    // a modal body
    modes: [Mode; MAX_MODES],
    n_modes: usize,
    /// Running level, for stealing and the silent test.
    level: f64,
    /// A live key's damping: a multiplier on every sample once let go (1 while it rings).
    damp: f64,
    damping: bool,
    live: bool,
    /// The note's pitch, Hz, and the string's period at it, samples.
    #[cfg_attr(feature = "transfer", serde(default))]
    hz: f64,
    #[cfg_attr(feature = "transfer", serde(default))]
    period: f64,
    /// The pitch now over the note's (a slide, a drop), moving to 1 by `bend_mul` a sample.
    #[cfg_attr(feature = "transfer", serde(default = "one"))]
    bend: f64,
    #[cfg_attr(feature = "transfer", serde(default = "one"))]
    bend_mul: f64,
    /// Samples to the next retuning of a sliding body.
    #[cfg_attr(feature = "transfer", serde(default))]
    retune_in: u32,
    /// Each mode's frequency at the note's pitch, and where it is now (radians a sample).
    #[cfg_attr(feature = "transfer", serde(default))]
    mode_hz: [f64; MAX_MODES],
    #[cfg_attr(feature = "transfer", serde(default))]
    mode_w: [f64; MAX_MODES],
    /// How much of the strike still rings, by the decay alone, and its fall a sample.
    #[cfg_attr(feature = "transfer", serde(default))]
    ring: f64,
    #[cfg_attr(feature = "transfer", serde(default))]
    ring_mul: f64,
    /// Samples until a held body's finger lifts (0: it does not).
    #[cfg_attr(feature = "transfer", serde(default))]
    hold: u32,
    /// The nylon string's wood.
    #[cfg_attr(feature = "transfer", serde(default))]
    wood: Option<Wood>,
}

#[cfg(feature = "transfer")]
fn one() -> f64 {
    1.0
}

impl ResonatorVoice {
    pub fn silent(&self) -> bool {
        !self.live
    }
    pub fn level(&self) -> f64 {
        self.level
    }
    pub fn note(&self) -> i64 {
        self.note
    }
}

/// A lane of resonator voices: what the runner keeps for a `"resonator"` engine lane.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct ResonatorLane {
    pub params: ResonatorParams,
    pub voices: Vec<ResonatorVoice>,
    sr: f64,
    lvl_k: f64,
    max_line: usize,
    /// The nylon string's levels, empty on every other body.
    #[cfg_attr(feature = "transfer", serde(default))]
    even: Vec<[f64; EVEN_NOTES]>,
}

impl ResonatorLane {
    /// Is it an instrument held in the hands (`Model::held`)?
    pub fn held(&self) -> bool {
        self.params.model.held()
    }

    /// `poly` voices of `params` at `sr`. Allocates every string line up front.
    pub fn new(params: ResonatorParams, poly: usize, sr: f64) -> ResonatorLane {
        let max_line = (MAX_PERIOD_S * sr) as usize + 4;
        let voices = (0..poly.max(1))
            .map(|_| ResonatorVoice { line: vec![0.0; max_line], pick_buf: vec![0.0; max_line], damp: 1.0, bend: 1.0, bend_mul: 1.0, ..ResonatorVoice::default() })
            .collect();
        let mut lane = ResonatorLane { params, voices, sr, lvl_k: 1.0 - libm::exp(-1.0 / (0.01 * sr)), max_line, even: Vec::new() };
        if params.model == Model::Nylon {
            let mut even: Even = [[1.0; EVEN_NOTES]; 2];
            for (r, row) in even.iter_mut().enumerate() {
                for (i, x) in row.iter_mut().enumerate() {
                    *x = NYLON_RMS / lane.nylon_rms(EVEN_FROM + i as i64 * EVEN_STEP, r as f64).max(1e-6);
                }
            }
            lane.silence();
            lane.even = even.to_vec();
        }
        lane
    }

    /// How loud a full pluck's first tenth of a second is, as the string makes it.
    fn nylon_rms(&mut self, note: i64, bright: f64) -> f64 {
        let was = self.params.bright;
        self.params.bright = bright;
        let k = self.strike(note, 127.0, 0, &ResKnobs::default());
        self.params.bright = was;
        let n = (0.1 * self.sr) as usize;
        let e: f64 = (0..n).map(|_| self.sample(k)).map(|y| y * y).sum();
        self.voices[k].live = false;
        libm::sqrt(e / n as f64)
    }

    /// The voice a new note takes: a silent one, else the quietest (deterministic).
    fn steal(&self) -> usize {
        let mut v = 0;
        let mut best = f64::INFINITY;
        for (k, x) in self.voices.iter().enumerate() {
            let a = if x.live { x.level } else { -1.0 };
            if a < best {
                best = a;
                v = k;
            }
        }
        v
    }

    /// A note from a net: `vel` 1..127, `decay_ms` the note's `decay` (0: the voice's), `knobs` the
    /// note's own resonator knobs. Returns the voice it sounds on.
    pub fn strike(&mut self, note: i64, vel: f64, decay_ms: u16, knobs: &ResKnobs) -> usize {
        self.strike_play(note, vel, decay_ms, knobs, None, &Play::default())
    }

    /// [`strike`](Self::strike), played some way ([`Play`]). `last`: the voice that sounded the note
    /// before, which a glide goes on in while it still rings.
    pub fn strike_play(&mut self, note: i64, vel: f64, decay_ms: u16, knobs: &ResKnobs, last: Option<usize>, play: &Play) -> usize {
        let mut p = self.params.with(decay_ms, knobs);
        if decay_ms == 0 && play.steps > 0.0 && play.steps != PLAIN_STEPS {
            p.decay = (p.decay * play.steps / PLAIN_STEPS).clamp(DECAY_S.0, DECAY_S.1);
        }
        let held = p.model.held();
        if held {
            // a held note's length is its own (`hold`): it does not ring longer for it, and it rings shorter the higher it is
            let hz = 440.0 * libm::exp2((note as f64 - 69.0) / 12.0);
            let (low, bend) = if p.model == Model::Nylon { (82.0, 0.42) } else { (55.0, 0.15) };
            p.decay = if decay_ms > 0 { p.decay } else { (self.params.decay * libm::pow(low / hz, bend)).clamp(DECAY_S.0, DECAY_S.1) };
        }
        let slid = last.filter(|&k| play.glide_ms > 0.0 && self.voices.get(k).is_some_and(|v| v.live && v.hz > 0.0));
        let k = slid.unwrap_or_else(|| self.steal());
        let sr = self.sr;
        if held {
            // the string is stopped by the finger that plucks it again
            for (_, v) in self.voices.iter_mut().enumerate().filter(|(i, v)| *i != k && v.live) {
                v.damping = true;
                v.damp = v.damp.min(libm::exp(-1.0 / (0.006 * sr)));
            }
        }
        let even = self.even.clone();
        let max_line = self.max_line;
        let v = &mut self.voices[k];
        let hz = 440.0 * libm::exp2((note as f64 - 69.0) / 12.0);
        // what the note is played at: its velocity and its own gain
        let w = (vel / 127.0).clamp(0.0, 1.0) * play.gain;
        let (from, ms) = if slid.is_some() {
            (v.hz * v.bend / hz, play.glide_ms)
        } else if play.drop > 0.0 {
            (libm::exp2(play.drop / 12.0), play.drop_ms)
        } else {
            (1.0, 0.0)
        };
        let bends = from != 1.0 && ms > 0.0;
        v.bend = if bends { from } else { 1.0 };
        v.bend_mul = if bends { libm::pow(1.0 / from, 1.0 / (ms * 0.001 * sr)) } else { 1.0 };
        v.retune_in = 0;
        v.hz = hz;
        // a slid body still rings: strike it only as hard as brings it back to the note's level
        let left = if slid.is_some() { v.ring.min(w) } else { 0.0 };
        v.ring = if slid.is_some() { v.ring.max(w) } else { w };
        v.ring_mul = libm::exp(-LN_1000 / (p.decay * sr));
        v.note = note;
        v.amp = w - left;
        v.mix = p.mix;
        v.impulse = p.exciter == ResExciter::Impulse;
        v.noise_seed = Noise::new(note, vel).0;
        v.ex_z = 0.0;
        v.level = v.level.max(w * 0.5);
        v.damp = 1.0;
        v.damping = false;
        v.live = true;
        let bright = p.bright.clamp(0.0, 1.0);
        // the excitation's lowpass: 600 Hz dark to 16 kHz bright (a soft or a hard mallet, a finger or a pick)
        let fc = (600.0 * libm::pow(16_000.0 / 600.0, bright)).min(0.45 * sr);
        v.ex_a = 1.0 - libm::exp(-core::f64::consts::TAU * fc / sr);
        match p.model {
            Model::String | Model::Nylon => {
                let period = (sr / hz).clamp(4.0, (max_line - 2) as f64);
                // the loop lowpass, one zero: (1 - b) x[n] + b x[n-1], half a sample of delay at b = 0.5
                let b = if p.model == Model::Nylon { 0.4 - 0.13 * bright } else { 0.5 - 0.45 * bright };
                v.lp_b = b;
                v.period = period;
                if slid.is_none() {
                    v.lp_x = 0.0;
                }
                // what is left of the period after the filter's delay: whole samples in the line, the
                // fraction in the allpass (kept in 0.1..1.1, where it is flat)
                let rest = period - b;
                let mut whole = libm::floor(rest - 0.1);
                let frac = rest - whole;
                if whole < 2.0 {
                    whole = 2.0;
                }
                v.tap = whole as usize;
                v.ap_c = (1.0 - frac) / (1.0 + frac);
                if slid.is_none() {
                    v.ap_x = 0.0;
                    v.ap_y = 0.0;
                }
                // the loop gain for the decay, with the loop filter's loss at the fundamental given back
                let w0 = core::f64::consts::TAU * hz / sr;
                let hmag = libm::sqrt((1.0 - b) * (1.0 - b) + b * b + 2.0 * b * (1.0 - b) * libm::cos(w0));
                let per_period = libm::exp(-LN_1000 / (p.decay * hz));
                v.gain = (per_period / hmag.max(1e-6)).min(0.9995);
                if slid.is_none() {
                    for x in v.line.iter_mut() {
                        *x = 0.0;
                    }
                    v.w = 0;
                }
                v.burst_len = (period as u32).max(2);
                v.pick = ((0.04 + 0.46 * p.structure.clamp(0.0, 1.0)) * period) as usize;
                for x in v.pick_buf.iter_mut() {
                    *x = 0.0;
                }
                v.pick_w = 0;
                v.n_modes = 0;
            }
            m => {
                let mut n = 0;
                for &(r, a) in m.modes() {
                    let f = hz * mode_ratio(r, p.structure);
                    if f >= 0.45 * sr || n >= MAX_MODES {
                        continue;
                    }
                    let t = mode_decay(p.decay, r, bright);
                    let a = if m == Model::Upright { a * edge(f) } else { a };
                    let (y1, y2) = if slid.is_some() && n < v.n_modes { (v.modes[n].y1, v.modes[n].y2) } else { (0.0, 0.0) };
                    let was = v.mode_w[n];
                    v.modes[n] = Mode::default();
                    v.modes[n].tune(f, t, a * 0.35, sr, false);
                    let w1 = core::f64::consts::TAU * f / sr;
                    v.mode_hz[n] = f;
                    v.mode_w[n] = w1;
                    if bends {
                        // (a mode the bend would put past the top waits there: none folds back)
                        let at = core::f64::consts::TAU * (f * from).min(0.45 * sr) / sr;
                        v.modes[n].retune(w1, at);
                        v.mode_w[n] = at;
                    }
                    if (y1, y2) != (0.0, 0.0) {
                        // the ring it already has, moved to the mode's tuning
                        let m = &mut v.modes[n];
                        let (a1, b0, a2) = (m.a1, m.b0, m.a2);
                        (m.y1, m.y2) = (y1, y2);
                        m.retune(was, v.mode_w[n]);
                        (m.a1, m.b0, m.a2) = (a1, b0, a2);
                    }
                    n += 1;
                }
                for m in v.modes[n..].iter_mut() {
                    *m = Mode::default();
                }
                v.n_modes = n;
                // a mallet's contact: 1 ms (hard) to 7 ms (soft)
                v.burst_len = ((0.001 + 0.006 * (1.0 - bright)) * sr) as u32;
            }
        }
        if v.impulse {
            // an impulse: one raised-cosine pulse, wider the softer
            v.burst_len = ((0.0002 + 0.0018 * (1.0 - bright)) * sr).max(1.0) as u32;
        }
        v.burst = v.burst_len;
        v.hold = if held && play.hold > 0.0 { ((play.hold * sr) as u32).max(1) } else { 0 };
        v.wood = (p.model == Model::Nylon).then(|| {
            let period = sr / hz;
            let half = ((0.00055 - 0.00029 * bright) * sr).max(3.0) as u32;
            // the finger over the string: a quarter of the way for the thumb, nearer the bridge for a nail
            let spot = libm::round(period * (0.24 - 0.07 * bright) * (0.4 + 2.0 * p.structure.clamp(0.0, 1.0))) as u32;
            let lp = |hz: f64| 1.0 - libm::exp(-core::f64::consts::TAU * hz / sr);
            Wood {
                t: 0,
                half,
                spot,
                air: 0.1 + 0.06 * bright,
                air_len: period as u32,
                air_a: lp(1900.0),
                air_z: 0.0,
                body: [
                    Biquad::high((hz * 0.7).min(70.0), 0.7, sr),
                    Biquad::peak(104.0, 2.2, 3.5, sr),
                    Biquad::peak(212.0, 2.6, 4.0, sr),
                    Biquad::peak(430.0, 2.0, 2.0, sr),
                    Biquad::low(4200.0 + 3300.0 * bright, 0.6, sr),
                ],
                thud: 0.55 - 0.17 * bright,
                thud_mul: libm::exp(-1.0 / (0.007 * sr)),
                thud_f: [Biquad::band(240.0, 0.8, sr), Biquad::low(900.0, 0.7, sr)],
                soft: (0.0025 * sr) as u32,
                even: match even.as_slice() {
                    [a, b] => even_at(&[*a, *b], note, bright),
                    _ => 1.0,
                },
                lift: 1.0,
            }
        });
        if let Some(w) = &v.wood {
            v.burst_len = (w.half * 2 + w.spot).max(w.air_len);
            v.burst = v.burst_len;
        }
        let len = f64::from(v.burst_len.max(1));
        v.ex_norm = match (v.n_modes > 0, v.impulse) {
            (false, _) => 1.0,
            (true, true) => 2.0 / len,
            (true, false) => 1.0 / libm::sqrt(len),
        };
        k
    }

    /// A live key goes down.
    pub fn hold(&mut self, note: i64, vel: f64) -> usize {
        self.strike(note, vel, 0, &ResKnobs::default())
    }

    /// The live key `note` comes up: its voice is damped (60 dB in about 0.15 s).
    pub fn release(&mut self, note: i64) {
        let d = libm::exp(-LN_1000 / (0.15 * self.sr));
        for v in self.voices.iter_mut() {
            if v.live && v.note == note {
                v.damping = true;
                v.damp = d;
            }
        }
    }

    pub fn release_all(&mut self) {
        let d = libm::exp(-LN_1000 / (0.15 * self.sr));
        for v in self.voices.iter_mut().filter(|v| v.live) {
            v.damping = true;
            v.damp = d;
        }
    }

    /// One sample of voice `k`.
    pub fn sample(&mut self, k: usize) -> f64 {
        let lvl_k = self.lvl_k;
        let v = &mut self.voices[k];
        if !v.live {
            return 0.0;
        }
        // the finger lifts
        if v.hold > 0 {
            v.hold -= 1;
            if v.hold == 0 {
                v.damping = true;
                v.damp = libm::exp(-1.0 / (0.05 * self.sr));
            }
        }
        // the excitation
        let mut e = 0.0;
        if let (Some(w), true) = (v.wood.as_mut(), v.burst > 0) {
            let i = v.burst_len - v.burst;
            let pulse = |i: u32| if i < 2 * w.half { 0.5 - 0.5 * libm::cos(core::f64::consts::PI * f64::from(i) / f64::from(w.half)) } else { 0.0 };
            let mut x = pulse(i);
            if i >= w.spot {
                x -= 0.86 * pulse(i - w.spot);
            }
            if i < w.air_len {
                let mut n = Noise(v.noise_seed);
                let r = n.next();
                v.noise_seed = n.0;
                w.air_z += (r - w.air_z) * w.air_a;
                x += w.air_z * w.air;
            }
            e = x * v.amp;
            v.burst -= 1;
        } else if v.burst > 0 {
            let i = v.burst_len - v.burst;
            let raw = if v.impulse {
                let ph = (f64::from(i) + 0.5) / f64::from(v.burst_len);
                0.5 - 0.5 * libm::cos(core::f64::consts::TAU * ph)
            } else {
                let mut n = Noise(v.noise_seed);
                let x = n.next();
                v.noise_seed = n.0;
                x
            };
            v.ex_z += (raw - v.ex_z) * v.ex_a;
            e = v.ex_z * v.amp * v.ex_norm;
            v.burst -= 1;
        }
        v.ring *= v.ring_mul * v.damp;
        let bending = v.bend != 1.0;
        let body = if v.n_modes == 0 && v.tap > 0 {
            // the string: the excitation through the pick comb into the loop
            let len = v.pick_buf.len();
            let pr = (v.pick_w + len - v.pick.min(len - 1)) % len;
            // (the nylon string's pulse brings its own echo)
            let ein = e - if v.pick > 0 && v.wood.is_none() { v.pick_buf[pr] } else { 0.0 };
            v.pick_buf[v.pick_w] = e;
            v.pick_w = (v.pick_w + 1) % len;
            let ll = v.line.len();
            let r = (v.w + ll - v.tap) % ll;
            let d = v.line[r];
            // allpass for the period's fraction, then the loop lowpass
            let ap = if bending {
                // the string sliding: its period now, read between the samples (third order); the
                // allpass's state follows, so it takes over where the slide ends
                read_between(&v.line, v.w, v.period / v.bend - v.lp_b)
            } else {
                v.ap_c * d + v.ap_x - v.ap_c * v.ap_y
            };
            v.ap_x = d;
            v.ap_y = flush(ap);
            let lp = (1.0 - v.lp_b) * ap + v.lp_b * v.lp_x;
            v.lp_x = ap;
            let y = flush(ein + v.gain * lp * v.damp);
            v.line[v.w] = y;
            v.w = (v.w + 1) % ll;
            y
        } else {
            if bending {
                if v.retune_in == 0 {
                    v.retune_in = RETUNE;
                    for n in 0..v.n_modes {
                        let w1 = core::f64::consts::TAU * (v.mode_hz[n] * v.bend).min(0.45 * self.sr) / self.sr;
                        v.modes[n].retune(v.mode_w[n], w1);
                        v.mode_w[n] = w1;
                    }
                }
                v.retune_in -= 1;
            }
            let mut y = 0.0;
            for m in v.modes[..v.n_modes].iter_mut() {
                if v.damping {
                    m.y1 *= v.damp;
                    m.y2 *= v.damp;
                }
                y += m.tick(e);
            }
            y
        };
        if bending {
            // towards the note, exponentially; on it once it would pass it
            let next = v.bend * v.bend_mul;
            v.bend = if (v.bend > 1.0) == (next > 1.0) && next != 1.0 { next } else { 1.0 };
            if v.bend == 1.0 {
                for n in 0..v.n_modes {
                    let w1 = core::f64::consts::TAU * v.mode_hz[n] / self.sr;
                    v.modes[n].retune(v.mode_w[n], w1);
                    v.mode_w[n] = w1;
                }
            }
        }
        let mut out = body + v.mix * (e - body);
        if let Some(w) = v.wood.as_mut() {
            for f in w.body.iter_mut() {
                out = f.tick(out);
            }
            out *= w.even;
            if w.thud > 1e-5 {
                let mut n = Noise(v.noise_seed);
                let r = n.next();
                v.noise_seed = n.0;
                let x = w.thud_f[0].tick(r * w.thud * (f64::from(w.t) / 40.0).min(1.0));
                out += w.thud_f[1].tick(x) * v.amp;
                w.thud *= w.thud_mul;
            }
            if w.t < w.soft {
                out *= f64::from(w.t) / f64::from(w.soft);
            }
            w.t = w.t.saturating_add(1);
            if v.damping {
                w.lift *= v.damp;
                out *= w.lift;
                v.live = w.lift > 1e-4;
            }
        }
        v.level = flush(v.level + (libm::fabs(out) - v.level) * lvl_k);
        if v.burst == 0 && v.level < SILENT {
            let quiet = if v.n_modes > 0 { v.modes[..v.n_modes].iter().all(Mode::quiet) } else { v.line.iter().all(|x| libm::fabs(*x) < SILENT) };
            if quiet {
                v.live = false;
            }
        }
        out
    }

    pub fn silence(&mut self) {
        for v in self.voices.iter_mut() {
            v.live = false;
            v.bend = 1.0;
            v.ring = 0.0;
            v.burst = 0;
            v.level = 0.0;
            v.hold = 0;
            v.wood = None;
            for x in v.line.iter_mut() {
                *x = 0.0;
            }
            for m in v.modes.iter_mut() {
                *m = Mode::default();
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// the insert: a tuned body that another track's audio rings

/// A resonator driven by a strip's audio (`fx::insert`'s resonator): the same bodies, the input as
/// the exciter. Stereo, one body per channel. Allocates in [`DrivenResonator::new`] only.
pub struct DrivenResonator {
    sr: f64,
    model: Model,
    hz: f64,
    decay: f64,
    bright: f64,
    modes: [[Mode; MAX_MODES]; 2],
    n_modes: usize,
    line: [Vec<f32>; 2],
    w: usize,
    tap: f64,
    gain: f64,
    lp_b: f64,
    lp_x: [f64; 2],
    in_gain: f64,
}

impl DrivenResonator {
    pub fn new(sr: f64) -> DrivenResonator {
        let n = (MAX_PERIOD_S * 2.0 * sr) as usize + 4;
        let mut d = DrivenResonator {
            sr,
            model: Model::String,
            hz: 130.81,
            decay: 1.0,
            bright: 0.5,
            modes: [[Mode::default(); MAX_MODES]; 2],
            n_modes: 0,
            line: [vec![0.0; n], vec![0.0; n]],
            w: 0,
            tap: 0.0,
            gain: 0.0,
            lp_b: 0.25,
            lp_x: [0.0; 2],
            in_gain: 0.0,
        };
        d.tune(Model::String, 130.81, 1.0, 0.5);
        d
    }

    /// Re-tune (the coefficients only: the bodies keep ringing through a change, as a string
    /// retuned under the bow). Real-time safe.
    pub fn tune(&mut self, model: Model, hz: f64, decay: f64, bright: f64) {
        let sr = self.sr;
        let changed_model = model != self.model;
        self.model = model;
        self.hz = hz.clamp(16.0, 0.45 * sr);
        self.decay = decay.clamp(DECAY_S.0, DECAY_S.1);
        self.bright = bright.clamp(0.0, 1.0);
        if changed_model {
            self.reset();
        }
        if matches!(model, Model::String | Model::Nylon) {
            let max = (self.line[0].len() - 2) as f64;
            let period = (sr / self.hz).clamp(2.0, max);
            let b = 0.5 - 0.45 * self.bright;
            self.lp_b = b;
            self.tap = (period - b).max(1.0);
            let w0 = core::f64::consts::TAU * self.hz / sr;
            let hmag = libm::sqrt((1.0 - b) * (1.0 - b) + b * b + 2.0 * b * (1.0 - b) * libm::cos(w0));
            self.gain = (libm::exp(-LN_1000 / (self.decay * self.hz)) / hmag.max(1e-6)).min(0.999);
            // the comb's peak is 1 / (1 - g): the input is scaled to unity there
            self.in_gain = 1.0 - self.gain * hmag;
            self.n_modes = 0;
        } else {
            let mut n = 0;
            for &(r, a) in model.modes() {
                let f = self.hz * r;
                if f >= 0.45 * sr || n >= MAX_MODES {
                    continue;
                }
                let t = mode_decay(self.decay, r, self.bright);
                for ch in 0..2 {
                    let (y1, y2) = (self.modes[ch][n].y1, self.modes[ch][n].y2);
                    self.modes[ch][n].tune(f, t, a, sr, true);
                    self.modes[ch][n].y1 = y1;
                    self.modes[ch][n].y2 = y2;
                }
                n += 1;
            }
            self.n_modes = n;
            self.in_gain = 0.5;
        }
    }

    pub fn reset(&mut self) {
        for ch in 0..2 {
            for m in self.modes[ch].iter_mut() {
                m.y1 = 0.0;
                m.y2 = 0.0;
            }
            for x in self.line[ch].iter_mut() {
                *x = 0.0;
            }
        }
        self.lp_x = [0.0; 2];
    }

    /// One frame: the body's ring of `(l, r)` (wet only).
    #[inline]
    pub fn tick(&mut self, l: f64, r: f64) -> (f64, f64) {
        let x = [l, r];
        let mut y = [0.0; 2];
        if self.n_modes == 0 {
            let len = self.line[0].len();
            let t = self.tap;
            let ti = libm::floor(t) as usize;
            let fr = t - ti as f64;
            for ch in 0..2 {
                let a = self.line[ch][(self.w + len - ti) % len] as f64;
                let b = self.line[ch][(self.w + len - ti - 1) % len] as f64;
                let d = a + (b - a) * fr;
                let lp = (1.0 - self.lp_b) * d + self.lp_b * self.lp_x[ch];
                self.lp_x[ch] = d;
                let o = flush(x[ch] * self.in_gain + self.gain * lp);
                self.line[ch][self.w] = o as f32;
                y[ch] = o;
            }
            self.w = (self.w + 1) % len;
        } else {
            for ch in 0..2 {
                let mut s = 0.0;
                for m in self.modes[ch][..self.n_modes].iter_mut() {
                    s += m.tick(x[ch] * self.in_gain);
                }
                y[ch] = s;
            }
        }
        (y[0], y[1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    fn render(lane: &mut ResonatorLane, notes: &[(i64, f64)], seconds: f64) -> Vec<f64> {
        let n = (seconds * SR) as usize;
        let mut out = vec![0.0; n];
        for (t, o) in out.iter_mut().enumerate() {
            for &(note, at) in notes {
                if t == (at * SR) as usize {
                    lane.strike(note, 100.0, 0, &ResKnobs::default());
                }
            }
            for k in 0..lane.voices.len() {
                *o += lane.sample(k);
            }
        }
        out
    }

    fn rms(x: &[f64]) -> f64 {
        libm::sqrt(x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64)
    }

    /// The strongest frequency, by a plain DFT scan between `lo` and `hi` Hz.
    fn peak_hz(x: &[f64], lo: f64, hi: f64) -> f64 {
        let mut best = (0.0, lo);
        let mut f = lo;
        while f < hi {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let ph = core::f64::consts::TAU * f * i as f64 / SR;
                re += v * libm::cos(ph);
                im += v * libm::sin(ph);
            }
            let m = re * re + im * im;
            if m > best.0 {
                best = (m, f);
            }
            f += 0.5;
        }
        best.1
    }

    #[test]
    fn every_body_rings_at_the_notes_pitch() {
        for m in Model::ALL {
            let mut lane = ResonatorLane::new(ResonatorParams::for_model(m), 2, SR);
            let x = render(&mut lane, &[(57, 0.0)], 0.6);
            let hz = peak_hz(&x[(0.05 * SR) as usize..(0.45 * SR) as usize], 200.0, 240.0);
            assert!((hz - 220.0).abs() < 1.5, "{m:?} rings at {hz} Hz, not 220");
        }
    }

    #[test]
    fn the_string_is_in_tune_across_the_range() {
        for note in [36, 48, 60, 72, 84] {
            let mut lane = ResonatorLane::new(ResonatorParams::default(), 1, SR);
            let x = render(&mut lane, &[(note, 0.0)], 0.5);
            let want = 440.0 * libm::exp2((note as f64 - 69.0) / 12.0);
            let hz = peak_hz(&x[2000..20000], want * 0.97, want * 1.03);
            let cents = 1200.0 * libm::log2(hz / want);
            assert!(cents.abs() < 6.0, "note {note}: {hz} Hz is {cents} cents off {want}");
        }
    }

    #[test]
    fn decay_is_the_time_to_fall_60_db() {
        for (m, d) in [(Model::String, 1.0), (Model::Bar, 1.0), (Model::String, 2.5)] {
            let p = ResonatorParams { decay: d, ..ResonatorParams::for_model(m) };
            let mut lane = ResonatorLane::new(p, 1, SR);
            let x = render(&mut lane, &[(60, 0.0)], d + 0.2);
            let early = rms(&x[(0.05 * SR) as usize..(0.15 * SR) as usize]);
            let at = (d * SR) as usize;
            let late = rms(&x[at - 4800..at]);
            let db = 20.0 * libm::log10(late / early);
            // the fundamental falls 60 dB by `decay`; the partials faster: -45 to -75 dB is the decay
            assert!((-75.0..-40.0).contains(&db), "{m:?}: {db} dB after {d} s");
        }
    }

    #[test]
    fn deterministic_and_bounded() {
        for m in Model::ALL {
            let a = render(&mut ResonatorLane::new(ResonatorParams::for_model(m), 4, SR), &[(48, 0.0), (55, 0.1), (60, 0.1), (67, 0.3)], 1.0);
            let b = render(&mut ResonatorLane::new(ResonatorParams::for_model(m), 4, SR), &[(48, 0.0), (55, 0.1), (60, 0.1), (67, 0.3)], 1.0);
            assert_eq!(a, b);
            let peak = a.iter().fold(0.0f64, |p, v| p.max(v.abs()));
            assert!(peak < 4.0 && peak > 0.02, "{m:?} peak {peak}");
            assert!(a.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn the_knobs_change_the_sound_and_unset_knobs_do_not() {
        let base = ResonatorParams::for_model(Model::Bell);
        let plain = ResonatorParams::with(base, 0, &ResKnobs::default());
        assert_eq!(plain, base);
        let k = ResKnobs { bright: Some(90), structure: Some(80), exciter: Some(ResExciter::Noise), mix: Some(20) };
        let p = base.with(800, &k);
        assert_eq!((p.decay, p.bright, p.structure, p.exciter, p.mix), (0.8, 0.9, 0.8, ResExciter::Noise, 0.2));
    }

    #[test]
    fn structure_moves_the_partials_between_harmonic_and_stretched() {
        assert!((mode_ratio(2.756, 0.5) - 2.756).abs() < 1e-9);
        assert!((mode_ratio(2.756, 0.0) - 3.0).abs() < 1e-9);
        // twice as far from 3 as 2.756 is, in log: 3 * (2.756 / 3)^2
        assert!((mode_ratio(2.756, 1.0) - 3.0 * libm::pow(2.756 / 3.0, 2.0)).abs() < 1e-9);
    }

    #[test]
    fn a_released_key_is_damped() {
        let mut lane = ResonatorLane::new(ResonatorParams::for_model(Model::Bell), 1, SR);
        lane.hold(60, 100.0);
        for _ in 0..4800 {
            lane.sample(0);
        }
        lane.release(60);
        for _ in 0..(0.5 * SR) as usize {
            lane.sample(0);
        }
        assert!(lane.voices[0].silent() || lane.voices[0].level() < 1e-4);
    }

    #[test]
    fn the_driven_body_rings_at_its_pitch_from_noise() {
        for m in Model::ALL {
            let mut d = DrivenResonator::new(SR);
            d.tune(m, 220.0, 1.0, 0.5);
            let mut n = Noise::new(1, 1.0);
            let mut out = Vec::new();
            for _ in 0..(0.5 * SR) as usize {
                let x = 0.2 * n.next();
                out.push(d.tick(x, x).0);
            }
            assert!(out.iter().all(|v| v.is_finite()));
            let peak = out.iter().fold(0.0f64, |p, v| p.max(v.abs()));
            assert!(peak < 3.0, "{m:?} peak {peak}");
            let hz = peak_hz(&out[4800..], 200.0, 240.0);
            assert!((hz - 220.0).abs() < 3.0, "{m:?} driven rings at {hz}");
        }
    }
}
