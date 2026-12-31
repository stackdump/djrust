//! The master bus: the last stages of the mix, after the master's tricks, its insert chain and
//! the post chain, before the master level (docs/MASTER-BUS.md):
//!
//! ```text
//! auto (off by default)  ->  colour (tape -> tone -> noise)  ->  trim (dB, ramped)  ->  glue compressor  ->  loudness (short-term LUFS leveler)
//!   ->  EQ (low, mid, high)  ->  true-peak limiter
//! ```
//!
//! - **Auto** ([`super::master_auto`]): the finished sound of a program that sets no master of its own: a fixed EQ by genre,
//!   the low end in mono, a light glue and a slow, bounded level rider. The other stages follow it as they are set; a `comp`
//!   or a `loudness` of the program's own takes the place of the auto's.
//!
//! - **Colour** ([`super::bus_color`]): `tape` (soft saturation, rounded transients, 0..1), `tone`
//!   (a tilt, -1 dark .. 1 bright) and `noise` (a hiss bed, 0..1), all off by default. A mix's
//!   standing character: the smear a cover or a tape machine puts on it.
//!
//! - **Trim**: a clean gain, -12 dB to +12 dB. Every new value is reached by a straight line
//!   over [`TRIM_RAMP_SECONDS`] from wherever the gain is, so a stepped value or a ramp sent a
//!   value at a time (the control lines' 16 ms passes) moves without zipper noise, and lands
//!   exactly on the value it was given.
//! - **Glue compressor** (`comp`, 0..1, 0 off): stereo-linked, an RMS detector (20 ms), a soft
//!   knee (6 dB), a gentle ratio (1.5:1 at the lightest, 2:1 at 0.5, 2.5:1 at 1), a slow attack
//!   (30 ms) and an automatic release (two envelopes: a fast one, 30 ms in and 150 ms out, for
//!   a transient, and a slow one, 300 ms in and 1.5 s out, that builds under sustained
//!   compression and holds the release back), never more than [`GlueComp::max_reduction_db`]
//!   (2.5 dB at 0.5, 4 dB at 1). A little make-up gain (1.5 dB at 1) puts back part of it.
//! - **Loudness** (a target in LUFS, off by default): BS.1770 short-term loudness drives a slow
//!   gain toward the target, rising over 3 s and falling over 1 s, within ±18 dB, held through
//!   breakdowns more than 20 LU under the target (the post chain's live leveler, without its
//!   own limiter: the bus's limiter is after it).
//! - **EQ** ([`super::master_eq`]; `low`, `mid`, `high`, dB, ±9, off by default): the listener's three bands
//!   ([`super::listener_eq`]), after every stage that reacts to level, so none of them turns it back.
//! - **Limiter** (a ceiling in dBTP, **on at -1 dBTP by default**): the decks' lookahead
//!   true-peak limiter ([`PeakLimiter`]: BS.1770 4x oversampled detection, stereo-linked) at
//!   the ceiling. It delays the bus by its lookahead (1.75 ms at 48 kHz) while it is on.
//!
//! **Bypass is bit-transparent.** A stage at its resting value (trim 0 dB, comp 0, loudness
//! off, limiter off) changes no sample once it has settled, and with every stage at rest the
//! bus returns without touching the buffer. Switching a stage on or off never jumps: the trim
//! and the make-up ramp, the compressor and the leveler glide back to unity before they stop,
//! and the limiter crossfades with the dry signal over [`LIMIT_FADE_SECONDS`].
//!
//! Deterministic (pure `libm`, the same samples on every target) and real-time safe:
//! everything is allocated in [`MasterBus::new`]; `process` and `set` allocate nothing.

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use libm::{exp, log10, pow};

pub use super::limiter::GainTap;
use super::bus_color::BusColor;
use super::limiter::PeakLimiter;
use super::master_auto::{AutoMaster, AutoProfile};
use super::master_eq::{MasterEq, MAX_DB as EQ_MAX_DB};
use crate::json::{JsonObject, JsonValue};
use crate::musicality::loudness::KWeighting;

/// The limiter's default ceiling, dBTP.
pub const DEFAULT_LIMIT_DBTP: f64 = -1.0;
/// The trim's range, dB either way.
pub const TRIM_MAX_DB: f64 = 12.0;
/// The ceiling's range, dBTP.
pub const LIMIT_RANGE_DBTP: (f64, f64) = (-12.0, 0.0);
/// The loudness target's range, LUFS.
pub const LOUDNESS_RANGE_LUFS: (f64, f64) = (-30.0, -6.0);
/// `comp on`: the amount a bare switch gives.
pub const COMP_ON: f64 = 0.5;
/// How long the trim (and the compressor's make-up) take to reach a new value.
pub const TRIM_RAMP_SECONDS: f64 = 0.02;
/// How long the limiter crossfades with the dry signal when it is switched.
pub const LIMIT_FADE_SECONDS: f64 = 0.01;
/// Frames the bus works on at a time (its scratch buffers).
const CHUNK: usize = 512;

fn db_to_lin(db: f64) -> f64 {
    pow(10.0, db / 20.0)
}

/// What the bus is set to. `Copy`: it crosses to the render thread by value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterBusSettings {
    /// dB, -12..12 (0: unity).
    pub trim_db: f64,
    /// The glue compressor's amount, 0..1 (0: off).
    pub comp: f64,
    /// The loudness stage's target, LUFS (None: off).
    pub loudness: Option<f64>,
    /// The limiter's ceiling, dBTP (None: off).
    pub limit: Option<f64>,
    /// Colour: tape saturation 0..1 (0: off).
    pub tape: f64,
    /// Colour: tilt -1 (dark) .. 1 (bright) (0: flat).
    pub tone: f64,
    /// Colour: a hiss bed 0..1 (0: none).
    pub noise: f64,
    /// The EQ: low, mid, high, dB, -9..9 (0: flat).
    pub eq_db: [f64; 3],
    /// The auto master's profile (None: off).
    pub auto: Option<AutoProfile>,
    /// The listener's switch: the auto master steps aside whatever the program asks. Not the program's: `reset` leaves it.
    pub auto_bypass: bool,
}

impl Default for MasterBusSettings {
    /// The engine's default: trim 0, no compressor, no loudness stage, the limiter at -1 dBTP.
    fn default() -> MasterBusSettings {
        MasterBusSettings {
            trim_db: 0.0,
            comp: 0.0,
            loudness: None,
            limit: Some(DEFAULT_LIMIT_DBTP),
            tape: 0.0,
            tone: 0.0,
            noise: 0.0,
            eq_db: [0.0; 3],
            auto: None,
            auto_bypass: false,
        }
    }
}

/// The EQ's keys, in the order of [`MasterBusSettings::eq_db`].
const EQ_KEYS: [&str; 3] = ["low", "mid", "high"];

/// A value of a `limit` or `loudness` key: a number, or off (`"off"`, `false`, `null`).
fn optional_db(v: &JsonValue, key: &str, range: (f64, f64)) -> Result<Option<f64>, String> {
    match v {
        JsonValue::Null | JsonValue::Bool(false) => Ok(None),
        JsonValue::String(s) if s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none") => Ok(None),
        _ => {
            let x = number(v).ok_or_else(|| alloc::format!("master_bus: `{key}` is a number or \"off\""))?;
            if !(range.0..=range.1).contains(&x) {
                return Err(alloc::format!("master_bus: `{key}` is {} to {}", range.0, range.1));
            }
            Ok(Some(x))
        }
    }
}

/// A colour stage's amount, 0..1: a number, or off (`"off"`, `false`, `null`: 0).
fn amount(v: &JsonValue, key: &str) -> Result<f64, String> {
    match v {
        JsonValue::Null | JsonValue::Bool(false) => Ok(0.0),
        JsonValue::String(s) if s.eq_ignore_ascii_case("off") => Ok(0.0),
        _ => {
            let x = number(v).ok_or_else(|| alloc::format!("master_bus: `{key}` is 0 to 1 or \"off\""))?;
            if !(0.0..=1.0).contains(&x) {
                return Err(alloc::format!("master_bus: `{key}` is 0 to 1"));
            }
            Ok(x)
        }
    }
}

fn number(v: &JsonValue) -> Option<f64> {
    match v {
        JsonValue::Number(x) if x.is_finite() => Some(*x),
        JsonValue::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

impl MasterBusSettings {
    /// Every stage at rest: the bus changes nothing.
    pub fn bypass() -> MasterBusSettings {
        MasterBusSettings {
            trim_db: 0.0,
            comp: 0.0,
            loudness: None,
            limit: None,
            tape: 0.0,
            tone: 0.0,
            noise: 0.0,
            eq_db: [0.0; 3],
            auto: None,
            auto_bypass: false,
        }
    }

    pub fn is_bypass(&self) -> bool {
        *self == Self::bypass()
    }

    /// These settings with the keys of `p` changed (the `master_bus` live op's params): `trim`
    /// (dB), `comp` (0..1, or `true` / `"on"` = [`COMP_ON`], `false` / `"off"` = 0), `loudness`
    /// (LUFS or off), `limit` (dBTP or off), `low`, `mid`, `high` (dB), and `reset` (true: back to the default first).
    /// Values out of range are refused, not clamped.
    pub fn with_json(&self, p: &JsonValue) -> Result<MasterBusSettings, String> {
        let mut s = if p.get("reset").and_then(JsonValue::as_bool) == Some(true) {
            MasterBusSettings { auto_bypass: self.auto_bypass, ..MasterBusSettings::default() }
        } else {
            *self
        };
        let mut any = false;
        if let Some(v) = p.get("trim").or_else(|| p.get("trim_db")) {
            let x = number(v).ok_or("master_bus: `trim` is a number of dB")?;
            if !(-TRIM_MAX_DB..=TRIM_MAX_DB).contains(&x) {
                return Err(alloc::format!("master_bus: `trim` is -{TRIM_MAX_DB} to {TRIM_MAX_DB} dB"));
            }
            s.trim_db = x;
            any = true;
        }
        if let Some(v) = p.get("comp") {
            s.comp = match v {
                JsonValue::Bool(true) => COMP_ON,
                JsonValue::Bool(false) | JsonValue::Null => 0.0,
                JsonValue::String(t) if t.eq_ignore_ascii_case("on") => COMP_ON,
                JsonValue::String(t) if t.eq_ignore_ascii_case("off") => 0.0,
                _ => {
                    let x = number(v).ok_or("master_bus: `comp` is 0 to 1, \"on\" or \"off\"")?;
                    if !(0.0..=1.0).contains(&x) {
                        return Err("master_bus: `comp` is 0 to 1".into());
                    }
                    x
                }
            };
            any = true;
        }
        if let Some(v) = p.get("loudness") {
            s.loudness = optional_db(v, "loudness", LOUDNESS_RANGE_LUFS)?;
            any = true;
        }
        if let Some(v) = p.get("limit") {
            s.limit = optional_db(v, "limit", LIMIT_RANGE_DBTP)?;
            any = true;
        }
        if let Some(v) = p.get("tape") {
            s.tape = amount(v, "tape")?;
            any = true;
        }
        if let Some(v) = p.get("noise") {
            s.noise = amount(v, "noise")?;
            any = true;
        }
        if let Some(v) = p.get("tone") {
            s.tone = match v {
                JsonValue::Null | JsonValue::Bool(false) => 0.0,
                JsonValue::String(t) if t.eq_ignore_ascii_case("dark") => super::bus_color::TONE_DARK,
                JsonValue::String(t) if t.eq_ignore_ascii_case("bright") => super::bus_color::TONE_BRIGHT,
                JsonValue::String(t) if t.eq_ignore_ascii_case("flat") || t.eq_ignore_ascii_case("off") => 0.0,
                _ => {
                    let x = number(v).ok_or("master_bus: `tone` is -1 to 1, \"dark\", \"bright\" or \"flat\"")?;
                    if !(-1.0..=1.0).contains(&x) {
                        return Err("master_bus: `tone` is -1 to 1".into());
                    }
                    x
                }
            };
            any = true;
        }
        for (band, key) in EQ_KEYS.into_iter().enumerate() {
            if let Some(v) = p.get(key) {
                let x = number(v).filter(|x| (-EQ_MAX_DB..=EQ_MAX_DB).contains(x));
                s.eq_db[band] = x.ok_or_else(|| alloc::format!("master_bus: `{key}` is -{EQ_MAX_DB} to {EQ_MAX_DB} dB"))?;
                any = true;
            }
        }
        if let Some(v) = p.get("auto") {
            s.auto = match v {
                JsonValue::Null | JsonValue::Bool(false) => None,
                JsonValue::Bool(true) => Some(AutoProfile::BROAD),
                JsonValue::String(t) if t.eq_ignore_ascii_case("off") => None,
                _ => Some(v.as_str().and_then(AutoProfile::named).ok_or("master_bus: `auto` is \"on\", \"off\" or a genre")?),
            };
            any = true;
        }
        if let Some(v) = p.get("auto_bypass") {
            s.auto_bypass = v.as_bool().ok_or("master_bus: `auto_bypass` is true or false")?;
            any = true;
        }
        any |= p.get("auto_restart").is_some();
        if !any && p.get("reset").is_none() {
            return Err("master_bus: one of auto, trim, comp, loudness, limit, tape, tone, noise, low, mid, high or reset".into());
        }
        Ok(s)
    }

    /// The settings as the live op's params (every key).
    pub fn json(&self) -> JsonValue {
        let opt = |x: Option<f64>| x.map_or(JsonValue::str("off"), JsonValue::Number);
        JsonValue::Object(JsonObject::from_pairs([
            ("trim", JsonValue::Number(self.trim_db)),
            ("comp", JsonValue::Number(self.comp)),
            ("loudness", opt(self.loudness)),
            ("limit", opt(self.limit)),
            ("tape", JsonValue::Number(self.tape)),
            ("tone", JsonValue::Number(self.tone)),
            ("noise", JsonValue::Number(self.noise)),
            ("low", JsonValue::Number(self.eq_db[0])),
            ("mid", JsonValue::Number(self.eq_db[1])),
            ("high", JsonValue::Number(self.eq_db[2])),
            ("auto", JsonValue::str(self.auto.map_or("off", AutoProfile::word))),
            ("auto_bypass", JsonValue::Bool(self.auto_bypass)),
        ]))
    }

    /// The params that make these settings from the default: only the keys that differ
    /// (None: they are the default).
    pub fn delta_json(&self) -> Option<JsonValue> {
        let d = MasterBusSettings::default();
        let opt = |x: Option<f64>| x.map_or(JsonValue::str("off"), JsonValue::Number);
        let mut o = JsonObject::new();
        if self.trim_db != d.trim_db {
            o.set("trim", JsonValue::Number(self.trim_db));
        }
        if self.comp != d.comp {
            o.set("comp", JsonValue::Number(self.comp));
        }
        if self.loudness != d.loudness {
            o.set("loudness", opt(self.loudness));
        }
        if self.limit != d.limit {
            o.set("limit", opt(self.limit));
        }
        if self.tape != d.tape {
            o.set("tape", JsonValue::Number(self.tape));
        }
        if self.tone != d.tone {
            o.set("tone", JsonValue::Number(self.tone));
        }
        if self.noise != d.noise {
            o.set("noise", JsonValue::Number(self.noise));
        }
        for (key, db) in EQ_KEYS.into_iter().zip(self.eq_db) {
            if db != 0.0 {
                o.set(key, JsonValue::Number(db));
            }
        }
        if self.auto != d.auto {
            o.set("auto", JsonValue::str(self.auto.map_or("off", AutoProfile::word)));
        }
        (!o.is_empty()).then_some(JsonValue::Object(o))
    }

    /// In words, as the action log says it: `master trim +2 dB, comp 0.5, loudness -14 LUFS,
    /// limit -1 dBTP` (the stages at rest left out; `master bus off` when all are).
    pub fn words(&self) -> alloc::string::String {
        let mut parts: Vec<alloc::string::String> = Vec::new();
        if let Some(a) = self.auto {
            parts.push(match (self.auto_bypass, a.genre()) {
                (true, _) => String::from("auto (switched off by the listener)"),
                (_, Some(g)) => alloc::format!("auto {}", g.name),
                _ => String::from("auto"),
            });
        }
        if self.tape > 0.0 {
            parts.push(alloc::format!("tape {}", crate::json::js_number_string(self.tape)));
        }
        if self.tone != 0.0 {
            parts.push(alloc::format!("tone {}", crate::json::js_number_string(self.tone)));
        }
        if self.noise > 0.0 {
            parts.push(alloc::format!("noise {}", crate::json::js_number_string(self.noise)));
        }
        if self.trim_db != 0.0 {
            parts.push(alloc::format!("trim {}{} dB", if self.trim_db > 0.0 { "+" } else { "" }, crate::json::js_number_string(self.trim_db)));
        }
        if self.comp > 0.0 {
            parts.push(alloc::format!("comp {}", crate::json::js_number_string(self.comp)));
        }
        if let Some(l) = self.loudness {
            parts.push(alloc::format!("loudness {} LUFS", crate::json::js_number_string(l)));
        }
        for (key, db) in EQ_KEYS.into_iter().zip(self.eq_db) {
            if db != 0.0 {
                parts.push(alloc::format!("{key} {}{} dB", if db > 0.0 { "+" } else { "" }, crate::json::js_number_string(db)));
            }
        }
        match self.limit {
            Some(c) => parts.push(alloc::format!("limit {} dBTP", crate::json::js_number_string(c))),
            None => parts.push(String::from("limit off")),
        }
        alloc::format!("master {}", parts.join(", "))
    }
}

// ---- Trim ---------------------------------------------------------------------------------------

/// A gain that reaches each new value in a straight line over a fixed time.
#[derive(Clone, Debug)]
struct Ramp {
    gain: f64,
    target: f64,
    step: f64,
    left: usize,
    frames: usize,
}

impl Ramp {
    fn new(sr: f64, seconds: f64) -> Ramp {
        Ramp {
            gain: 1.0,
            target: 1.0,
            step: 0.0,
            left: 0,
            frames: ((seconds * sr) as usize).max(1),
        }
    }

    fn set(&mut self, target: f64) {
        if target == self.target && (self.left > 0 || self.gain == target) {
            return;
        }
        self.target = target;
        self.left = self.frames;
        self.step = (target - self.gain) / self.frames as f64;
    }

    /// At rest on unity.
    fn unity(&self) -> bool {
        self.left == 0 && self.gain == 1.0
    }

    #[inline]
    fn next(&mut self) -> f64 {
        if self.left > 0 {
            self.left -= 1;
            self.gain = if self.left == 0 { self.target } else { self.gain + self.step };
        }
        self.gain
    }
}

// ---- Glue compressor ----------------------------------------------------------------------------

/// The glue compressor ([module docs](self)).
#[derive(Clone, Debug)]
pub struct GlueComp {
    amount: f64,
    ms: f64,
    det: f64,
    fast: f64,
    slow: f64,
    fast_attack: f64,
    fast_release: f64,
    slow_attack: f64,
    slow_release: f64,
    makeup: Ramp,
    /// The reduction applied at the last sample, dB (≥ 0).
    pub gr_db: f64,
}

impl GlueComp {
    pub const KNEE_DB: f64 = 6.0;
    pub const DETECTOR_SECONDS: f64 = 0.02;
    pub const FAST_ATTACK_SECONDS: f64 = 0.03;
    pub const FAST_RELEASE_SECONDS: f64 = 0.15;
    pub const SLOW_ATTACK_SECONDS: f64 = 0.3;
    pub const SLOW_RELEASE_SECONDS: f64 = 1.5;
    /// Switched off, a reduction under this (dB) is none: the stage stops.
    pub const REST_DB: f64 = 0.005;

    pub fn new(sr: f64) -> GlueComp {
        let c = |s: f64| 1.0 - exp(-1.0 / (s * sr));
        GlueComp {
            amount: 0.0,
            ms: 0.0,
            det: c(Self::DETECTOR_SECONDS),
            fast: 0.0,
            slow: 0.0,
            fast_attack: c(Self::FAST_ATTACK_SECONDS),
            fast_release: c(Self::FAST_RELEASE_SECONDS),
            slow_attack: c(Self::SLOW_ATTACK_SECONDS),
            slow_release: c(Self::SLOW_RELEASE_SECONDS),
            makeup: Ramp::new(sr, TRIM_RAMP_SECONDS),
            gr_db: 0.0,
        }
    }

    /// The threshold at `amount`, dBFS RMS.
    pub fn threshold_db(amount: f64) -> f64 {
        -8.0 - 12.0 * amount
    }

    pub fn ratio(amount: f64) -> f64 {
        1.5 + amount
    }

    /// The most it ever turns the bus down at `amount`, dB.
    pub fn max_reduction_db(amount: f64) -> f64 {
        1.0 + 3.0 * amount
    }

    pub fn makeup_db(amount: f64) -> f64 {
        1.5 * amount
    }

    /// The reduction the static curve asks for at `level_db` (RMS), dB.
    pub fn curve_db(amount: f64, level_db: f64) -> f64 {
        if amount <= 0.0 {
            return 0.0;
        }
        let over = level_db - Self::threshold_db(amount);
        let k = Self::KNEE_DB;
        let slope = 1.0 - 1.0 / Self::ratio(amount);
        let gr = if over <= -k / 2.0 {
            0.0
        } else if over >= k / 2.0 {
            over * slope
        } else {
            let t = over + k / 2.0;
            slope * t * t / (2.0 * k)
        };
        gr.min(Self::max_reduction_db(amount))
    }

    pub(crate) fn set(&mut self, amount: f64) {
        self.amount = amount;
        self.makeup.set(db_to_lin(Self::makeup_db(amount)));
    }

    /// The make-up gain where it is going.
    pub(crate) fn settle(&mut self) {
        self.makeup.gain = self.makeup.target;
        self.makeup.left = 0;
    }

    /// Off and settled: it would change no sample.
    pub(crate) fn idle(&self) -> bool {
        self.amount <= 0.0 && self.fast == 0.0 && self.slow == 0.0 && self.makeup.unity()
    }

    #[inline]
    /// Compress `l`/`r` in place; each sample's gain is multiplied into `gains` too.
    pub(crate) fn process(&mut self, l: &mut [f32], r: &mut [f32], gains: &mut [f64]) {
        for i in 0..l.len() {
            let (a, b) = (l[i] as f64, r[i] as f64);
            self.ms += self.det * (0.5 * (a * a + b * b) - self.ms);
            let want = if self.amount > 0.0 {
                Self::curve_db(self.amount, 10.0 * log10(self.ms + 1e-20))
            } else {
                0.0
            };
            self.fast += (want - self.fast) * if want > self.fast { self.fast_attack } else { self.fast_release };
            self.slow += (want - self.slow) * if want > self.slow { self.slow_attack } else { self.slow_release };
            if self.amount <= 0.0 {
                // off: let the envelopes reach zero exactly, so the stage can stop
                if self.fast < Self::REST_DB {
                    self.fast = 0.0;
                }
                if self.slow < Self::REST_DB {
                    self.slow = 0.0;
                }
            }
            let gr = self.fast.max(self.slow);
            self.gr_db = gr;
            let mk = self.makeup.next();
            let g = if gr == 0.0 { mk } else { mk * db_to_lin(-gr) };
            if g != 1.0 {
                l[i] = (a * g) as f32;
                r[i] = (b * g) as f32;
                gains[i] *= g;
            }
        }
    }
}

// ---- Loudness -------------------------------------------------------------------------------------

/// The live loudness stage: [`crate::fx::post::dsp::Leveler`]'s gain, without its limiter.
#[derive(Clone, Debug)]
pub struct LoudnessStage {
    target: Option<f64>,
    kw: [KWeighting; 2],
    block: usize,
    acc: f64,
    count: usize,
    ring: [f64; 30],
    ring_at: usize,
    filled: usize,
    desired_db: f64,
    /// The gain now, dB.
    pub gain_db: f64,
    /// What it hears (its input), short-term LUFS.
    pub short_term_lufs: f64,
    up: f64,
    down: f64,
    off: f64,
}

impl LoudnessStage {
    pub const UP_SECONDS: f64 = 3.0;
    pub const DOWN_SECONDS: f64 = 1.0;
    pub const MAX_DB: f64 = 18.0;
    pub const GATE_LU: f64 = 20.0;
    /// Switched off, the gain glides back to unity over this.
    pub const OFF_SECONDS: f64 = 0.5;
    /// Switched off, a gain under this (dB) is unity: the stage stops.
    pub const REST_DB: f64 = 0.005;

    pub fn new(sr: f64) -> LoudnessStage {
        let c = |s: f64| 1.0 - exp(-1.0 / (s * sr));
        LoudnessStage {
            target: None,
            kw: [KWeighting::new(sr), KWeighting::new(sr)],
            block: ((sr / 10.0) as usize).max(1),
            acc: 0.0,
            count: 0,
            ring: [0.0; 30],
            ring_at: 0,
            filled: 0,
            desired_db: 0.0,
            gain_db: 0.0,
            short_term_lufs: -200.0,
            up: c(Self::UP_SECONDS),
            down: c(Self::DOWN_SECONDS),
            off: c(Self::OFF_SECONDS),
        }
    }

    fn set(&mut self, target: Option<f64>) {
        if target.is_some() && self.target.is_none() && self.gain_db == 0.0 {
            // a fresh start: measure from now
            self.ring = [0.0; 30];
            self.filled = 0;
            self.acc = 0.0;
            self.count = 0;
        }
        self.target = target;
        if target.is_none() {
            self.desired_db = 0.0;
        }
    }

    fn idle(&self) -> bool {
        self.target.is_none() && self.gain_db == 0.0
    }

    #[inline]
    /// Level `l`/`r` in place; each sample's gain is multiplied into `gains` too.
    fn process(&mut self, l: &mut [f32], r: &mut [f32], gains: &mut [f64]) {
        for i in 0..l.len() {
            let a = self.kw[0].process(l[i] as f64);
            let b = self.kw[1].process(r[i] as f64);
            self.acc += a * a + b * b;
            self.count += 1;
            if self.count == self.block {
                self.ring[self.ring_at] = self.acc / self.block as f64;
                self.ring_at = (self.ring_at + 1) % self.ring.len();
                self.filled = (self.filled + 1).min(self.ring.len());
                self.acc = 0.0;
                self.count = 0;
                let ms: f64 = self.ring.iter().take(self.filled).sum::<f64>() / self.filled as f64;
                let st = -0.691 + 10.0 * log10(ms.max(1e-30));
                self.short_term_lufs = st;
                if let Some(t) = self.target {
                    if st > -70.0 && st > t - Self::GATE_LU {
                        self.desired_db = (t - st).clamp(-Self::MAX_DB, Self::MAX_DB);
                    }
                }
            }
            let k = if self.target.is_none() {
                self.off
            } else if self.desired_db > self.gain_db {
                self.up
            } else {
                self.down
            };
            self.gain_db += k * (self.desired_db - self.gain_db);
            if self.target.is_none() && self.gain_db.abs() < Self::REST_DB {
                self.gain_db = 0.0;
            }
            if self.gain_db != 0.0 {
                let g = db_to_lin(self.gain_db);
                l[i] = (l[i] as f64 * g) as f32;
                r[i] = (r[i] as f64 * g) as f32;
                gains[i] *= g;
            }
        }
    }
}

// ---- The bus --------------------------------------------------------------------------------------

/// What the bus reports (the render thread's figures; the engine mirrors them in atomics).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MasterBusMeter {
    /// The trim's gain now, dB.
    pub trim_db: f64,
    /// The compressor's reduction now, dB (≥ 0).
    pub comp_db: f64,
    /// The loudness stage's gain now, dB, and what it hears (LUFS, -200: nothing).
    pub loudness_gain_db: f64,
    pub short_term_lufs: f64,
    /// The limiter's deepest reduction in the last block, dB (≥ 0).
    pub limiter_db: f64,
    /// Since [`MasterBus::reset_statistics`]: the deepest the limiter went (dB), how many frames
    /// it turned down and how many it saw; the deepest and the mean compressor reduction (dB,
    /// the mean over the frames it was on).
    pub limiter_max_db: f64,
    pub limited_frames: u64,
    pub frames: u64,
    pub comp_max_db: f64,
    pub comp_mean_db: f64,
    /// The auto master's rider and glue now: a gain, dB, and a reduction, dB (≥ 0).
    pub auto_gain_db: f64,
    pub auto_glue_db: f64,
}

/// The master bus ([module docs](self)).
pub struct MasterBus {
    pub sample_rate: f64,
    /// For stems, as the decks' limiters ([`GainTap`]): `Record` keeps the gain the trim, the
    /// compressor and the loudness stage gave each sample in `tap_gains` (and the limiter its own,
    /// in [`MasterBus::limiter_tap_gains`]); `Replay` applies both queues instead of measuring.
    /// A part rendered replaying the mix's gains comes out as it sat in the mixed master, and the
    /// parts add up to it. Set with [`MasterBus::set_tap`]; the host drains or feeds the queues
    /// between blocks. Off by default.
    tap: GainTap,
    pub tap_gains: VecDeque<f32>,
    /// What came into the bus, left and right, while [`MasterBus::set_input_tap`] is on; the host takes it between blocks.
    pub input: (Vec<f32>, Vec<f32>),
    input_tap: bool,
    /// One chunk's gains before the limiter.
    pre: Vec<f64>,
    settings: MasterBusSettings,
    auto: AutoMaster,
    color: BusColor,
    trim: Ramp,
    comp: GlueComp,
    loudness: LoudnessStage,
    eq: MasterEq,
    limiter: PeakLimiter,
    /// The limiter's share of the output, 0 (dry) .. 1 (limited), and where it is going.
    lim_mix: f32,
    lim_on: bool,
    lim_step: f32,
    /// The limiter is cold (fully off since it last ran): reset it before it runs again.
    lim_cold: bool,
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
    limiter_db: f64,
    limiter_max_db: f64,
    limited_frames: u64,
    frames: u64,
    comp_max_db: f64,
    comp_sum: f64,
    comp_frames: u64,
    limited_seen: u64,
    /// It has run a frame: settings ramp from here on.
    started: bool,
}

impl MasterBus {
    /// The bus at `settings`, already settled there (no ramp from unity at the start).
    pub fn new(sample_rate: f64, settings: MasterBusSettings) -> MasterBus {
        let mut b = MasterBus {
            sample_rate,
            tap: GainTap::Off,
            tap_gains: VecDeque::new(),
            input: (Vec::new(), Vec::new()),
            input_tap: false,
            pre: vec![1.0; CHUNK],
            settings: MasterBusSettings::bypass(),
            auto: AutoMaster::new(sample_rate),
            color: BusColor::new(sample_rate),
            trim: Ramp::new(sample_rate, TRIM_RAMP_SECONDS),
            comp: GlueComp::new(sample_rate),
            loudness: LoudnessStage::new(sample_rate),
            eq: MasterEq::new(sample_rate),
            limiter: PeakLimiter::with_ceiling(sample_rate, DEFAULT_LIMIT_DBTP),
            lim_mix: 0.0,
            lim_on: false,
            lim_step: (1.0 / (LIMIT_FADE_SECONDS * sample_rate)).min(1.0) as f32,
            lim_cold: true,
            dry_l: vec![0.0; CHUNK],
            dry_r: vec![0.0; CHUNK],
            limiter_db: 0.0,
            limiter_max_db: 0.0,
            limited_frames: 0,
            frames: 0,
            comp_max_db: 0.0,
            comp_sum: 0.0,
            comp_frames: 0,
            limited_seen: 0,
            started: false,
        };
        // settled: no ramps from where `bypass` left them (`set` settles before the first frame)
        b.set(settings);
        b
    }

    pub fn settings(&self) -> MasterBusSettings {
        self.settings
    }

    /// New settings. Real-time safe.
    pub fn set(&mut self, s: MasterBusSettings) {
        self.settings = s;
        self.auto.set(s.auto, s.comp <= 0.0, s.loudness.is_none(), s.auto_bypass);
        self.color.set(s.tape, s.tone, s.noise);
        self.trim.set(db_to_lin(s.trim_db.clamp(-TRIM_MAX_DB, TRIM_MAX_DB)));
        self.comp.set(s.comp.clamp(0.0, 1.0));
        self.loudness.set(s.loudness);
        self.eq.set(s.eq_db);
        match s.limit {
            Some(c) => {
                self.limiter.set_ceiling_db(c);
                self.lim_on = true;
            }
            None => self.lim_on = false,
        }
        if !self.started {
            // before the first frame there is nothing to ramp from: a host's setup (a render that wants the
            // bus bypassed, a program's first master lines) starts settled, as `new` does
            self.settle();
        }
    }

    /// A new track begins: the auto master's rider starts over, whatever played before.
    pub fn restart_auto(&mut self) {
        self.auto.restart();
        if !self.started {
            self.auto.settle();
        }
    }

    /// Every ramp at its target, the limiter fully in or out.
    fn settle(&mut self) {
        self.color.settle();
        self.trim.gain = self.trim.target;
        self.trim.left = 0;
        self.comp.settle();
        self.auto.settle();
        self.eq.settle();
        self.lim_mix = if self.lim_on { 1.0 } else { 0.0 };
    }

    /// Samples the bus delays the audio by now (the limiter's lookahead while it is on).
    pub fn latency(&self) -> usize {
        if self.lim_on || self.lim_mix > 0.0 {
            self.limiter.lookahead
        } else {
            0
        }
    }

    /// Nothing to do: every stage at rest and settled.
    pub fn idle(&self) -> bool {
        self.auto.idle() && self.color.idle() && self.trim.unity() && self.comp.idle() && self.loudness.idle() && self.eq.idle() && !self.lim_on && self.lim_mix == 0.0
    }

    /// Record or replay the bus's gains for stems ([`MasterBus::tap_gains`]).
    pub fn set_tap(&mut self, tap: GainTap) {
        self.tap = tap;
        self.limiter.tap = tap;
    }

    /// Keep what comes into the bus ([`MasterBus::input`]): for measuring a mix before its master, offline. Off by default;
    /// on, it allocates.
    pub fn set_input_tap(&mut self, on: bool) {
        self.input_tap = on;
    }

    /// The limiter's gain queue (with [`MasterBus::set_tap`]).
    pub fn limiter_tap_gains(&mut self) -> &mut VecDeque<f32> {
        &mut self.limiter.tap_gains
    }

    /// Run the bus over a block in place. Real-time safe.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        self.frames += n as u64;
        self.started |= n > 0;
        if self.input_tap {
            self.input.0.extend_from_slice(&l[..n]);
            self.input.1.extend_from_slice(&r[..n]);
        }
        let replay = self.tap == GainTap::Replay;
        if !replay && self.idle() {
            self.limiter_db = 0.0;
            self.comp.gr_db = 0.0;
            // (as a replaying pass, which runs `limit` here, leaves it: the limiter is cold)
            self.lim_cold = true;
            if self.tap == GainTap::Record {
                self.tap_gains.extend(core::iter::repeat(1.0f32).take(n));
            }
            return;
        }
        let mut at = 0;
        let mut deepest = 0.0f64;
        while at < n {
            let m = (n - at).min(CHUNK);
            let (bl, br) = (&mut l[at..at + m], &mut r[at..at + m]);
            if replay {
                // the auto master's EQ and mono low end, the tone, and the EQ after the gains (linear: the parts' add up to the mix's); not the tape or the hiss
                self.auto.linear(bl, br);
                if !self.color.tone_idle() {
                    self.color.process(bl, br, true);
                }
                // the mix's gains, as the mix's pass recorded them; the limiter replays its own
                for i in 0..m {
                    let g = self.tap_gains.pop_front().unwrap_or(1.0) as f64;
                    if g != 1.0 {
                        bl[i] = (bl[i] as f64 * g) as f32;
                        br[i] = (br[i] as f64 * g) as f32;
                    }
                }
                if !self.eq.idle() {
                    self.eq.process(bl, br);
                }
                deepest = deepest.max(self.limit(bl, br));
                at += m;
                continue;
            }
            let pre = &mut self.pre[..m];
            pre.fill(1.0);
            self.auto.linear(bl, br);
            self.auto.dynamics(bl, br, pre);
            if !self.color.idle() {
                self.color.process(bl, br, false);
            }
            if !self.trim.unity() {
                for i in 0..m {
                    let g = self.trim.next();
                    if g != 1.0 {
                        bl[i] = (bl[i] as f64 * g) as f32;
                        br[i] = (br[i] as f64 * g) as f32;
                        pre[i] *= g;
                    }
                }
            }
            if !self.comp.idle() {
                self.comp.process(bl, br, pre);
                if self.comp.gr_db > self.comp_max_db {
                    self.comp_max_db = self.comp.gr_db;
                }
                if self.comp.amount > 0.0 {
                    self.comp_sum += self.comp.gr_db * m as f64;
                    self.comp_frames += m as u64;
                }
            }
            if !self.loudness.idle() {
                self.loudness.process(bl, br, pre);
            }
            if self.tap == GainTap::Record {
                self.tap_gains.extend(pre.iter().map(|g| *g as f32));
            }
            if !self.eq.idle() {
                self.eq.process(bl, br);
            }
            deepest = deepest.max(self.limit(bl, br));
            at += m;
        }
        self.limiter_db = deepest;
    }

    /// The limiter over one chunk, crossfading with the dry signal while it is switched.
    /// Returns its deepest reduction, dB.
    fn limit(&mut self, l: &mut [f32], r: &mut [f32]) -> f64 {
        let m = l.len();
        let target = if self.lim_on { 1.0f32 } else { 0.0 };
        if self.lim_mix == 0.0 && target == 0.0 {
            self.lim_cold = true;
            return 0.0;
        }
        if self.lim_cold {
            self.limiter.reset();
            self.lim_cold = false;
        }
        let fading = self.lim_mix != target;
        if fading {
            self.dry_l[..m].copy_from_slice(l);
            self.dry_r[..m].copy_from_slice(r);
        }
        self.limiter.process(l, Some(r), m);
        let gr = self.limiter.gain_reduction_db();
        if gr > 0.0 {
            self.limited_frames += self.limiter_count();
        }
        if gr > self.limiter_max_db {
            self.limiter_max_db = gr;
        }
        if fading {
            for i in 0..m {
                self.lim_mix = if self.lim_mix < target {
                    (self.lim_mix + self.lim_step).min(target)
                } else {
                    (self.lim_mix - self.lim_step).max(target)
                };
                let w = self.lim_mix;
                l[i] = self.dry_l[i] * (1.0 - w) + l[i] * w;
                r[i] = self.dry_r[i] * (1.0 - w) + r[i] * w;
            }
        }
        gr
    }

    /// Frames the limiter turned down since the last call (its own count).
    fn limiter_count(&mut self) -> u64 {
        let s = self.limiter.limited_frames();
        let d = s.saturating_sub(self.limited_seen);
        self.limited_seen = s;
        d
    }

    pub fn meter(&self) -> MasterBusMeter {
        MasterBusMeter {
            trim_db: 20.0 * log10(self.trim.gain.max(1e-12)),
            comp_db: self.comp.gr_db,
            loudness_gain_db: self.loudness.gain_db,
            short_term_lufs: self.loudness.short_term_lufs,
            limiter_db: self.limiter_db,
            limiter_max_db: self.limiter_max_db,
            limited_frames: self.limited_frames,
            frames: self.frames,
            comp_max_db: self.comp_max_db,
            comp_mean_db: if self.comp_frames > 0 { self.comp_sum / self.comp_frames as f64 } else { 0.0 },
            auto_gain_db: self.auto.ride_db,
            auto_glue_db: self.auto.glue_db(),
        }
    }

    /// Start the since-figures of [`MasterBusMeter`] again.
    pub fn reset_statistics(&mut self) {
        self.limiter_max_db = 0.0;
        self.limited_frames = 0;
        self.frames = 0;
        self.comp_max_db = 0.0;
        self.comp_sum = 0.0;
        self.comp_frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::true_peak;
    use crate::musicality::loudness::IntegratedLoudness;

    const SR: f64 = 48000.0;

    /// A deterministic noise (xorshift), uniform in -1..1.
    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed | 1;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32
            })
            .collect()
    }

    fn run(bus: &mut MasterBus, l: &mut [f32], r: &mut [f32], block: usize) {
        let mut at = 0;
        while at < l.len() {
            let m = (l.len() - at).min(block);
            bus.process(&mut l[at..at + m], &mut r[at..at + m]);
            at += m;
        }
    }

    fn only_limit(c: f64) -> MasterBusSettings {
        MasterBusSettings { limit: Some(c), ..MasterBusSettings::bypass() }
    }

    /// Hot signals: a sine at +6 dBFS, a quarter-rate sine placed for intersample peaks, white
    /// noise at +10 dB, a square wave, clicks.
    fn hot() -> Vec<(&'static str, Vec<f32>, Vec<f32>)> {
        let n = (SR * 2.0) as usize;
        let tau = core::f64::consts::TAU;
        let sine: Vec<f32> = (0..n).map(|i| (2.0 * libm::sin(tau * 997.0 * i as f64 / SR)) as f32).collect();
        let isp: Vec<f32> = (0..n).map(|i| (3.0 * libm::sin(tau * 0.25 * i as f64 + core::f64::consts::FRAC_PI_4)) as f32).collect();
        let wn: Vec<f32> = noise(n, 7).iter().map(|x| x * 3.2).collect();
        let wn2: Vec<f32> = noise(n, 11).iter().map(|x| x * 3.2).collect();
        let square: Vec<f32> = (0..n).map(|i| if (i / 40) % 2 == 0 { 1.8 } else { -1.8 }).collect();
        let clicks: Vec<f32> = (0..n).map(|i| if i % 4800 < 3 { 4.0 } else { 0.05 * libm::sin(tau * 60.0 * i as f64 / SR) as f32 }).collect();
        vec![
            ("sine +6", sine.clone(), sine),
            ("intersample", isp.clone(), isp.iter().map(|x| -x).collect()),
            ("noise +10", wn, wn2),
            ("square", square.clone(), square),
            ("clicks", clicks.clone(), clicks),
        ]
    }

    #[test]
    fn the_limiter_never_passes_its_ceiling() {
        for ceiling in [-1.0, -0.3, -3.0, -6.0] {
            for (name, l0, r0) in hot() {
                // and a tail of silence, so the signal's end goes through the limiter too (a meter's
                // FIR rings on a waveform cut off mid-swing)
                let (mut l, mut r) = (l0.clone(), r0.clone());
                l.extend(core::iter::repeat(0.0).take(4800));
                r.extend(core::iter::repeat(0.0).take(4800));
                let mut bus = MasterBus::new(SR, only_limit(ceiling));
                run(&mut bus, &mut l, &mut r, 128);
                let tp = true_peak::dbtp(&l, Some(&r));
                assert!(tp <= ceiling, "{name} at {ceiling} dBTP: true peak {tp:.3} dBTP");
                // and 16x, a finer look between the samples than BS.1770's 4x, on the signals with
                // little near Nyquist (white noise and a naive square have as much at 23 kHz as anywhere, where the 4x
                // FIR, BS.1770's own, rolls off: there the standard's reading is the one that counts)
                if !name.starts_with("noise") && name != "square" {
                    let fine = fine_peak_db(&l).max(fine_peak_db(&r));
                    assert!(fine <= ceiling + 0.05, "{name} at {ceiling} dBTP: 16x peak {fine:.3}");
                }
                assert!(bus.meter().limiter_max_db > 0.0, "{name}: the limiter never acted");
            }
        }
    }

    /// The peak between samples by 16x windowed-sinc interpolation (64 taps a side).
    fn fine_peak_db(x: &[f32]) -> f64 {
        let mut peak = 0f64;
        let k = 64i64;
        for i in 0..x.len() as i64 {
            for p in 0..16 {
                let t = i as f64 + p as f64 / 16.0;
                let mut s = 0.0;
                for j in (i - k + 1)..=(i + k) {
                    if j < 0 || j >= x.len() as i64 {
                        continue;
                    }
                    let d = t - j as f64;
                    let sinc = if d == 0.0 { 1.0 } else { libm::sin(core::f64::consts::PI * d) / (core::f64::consts::PI * d) };
                    let w = 0.5 + 0.5 * libm::cos(core::f64::consts::PI * d / k as f64);
                    s += x[j as usize] as f64 * sinc * w;
                }
                peak = peak.max(s.abs());
            }
            if i > 20000 {
                break;
            }
        }
        20.0 * log10(peak.max(1e-12))
    }

    #[test]
    fn the_loudness_stage_converges_within_one_lu() {
        let n = (SR * 30.0) as usize;
        for (target, gain) in [(-14.0, 0.15f32), (-14.0, 0.6), (-18.0, 0.2), (-10.0, 0.5)] {
            // pink-ish noise: white through a gentle lowpass, at a crest the limiter leaves alone
            let shape = |x: Vec<f32>| {
                let mut y = 0f32;
                x.into_iter().map(|v| { y += 0.3 * (v - y); y * gain }).collect::<Vec<f32>>()
            };
            let (mut l, mut r) = (shape(noise(n, 3)), shape(noise(n, 5)));
            let s = MasterBusSettings { loudness: Some(target), limit: None, ..MasterBusSettings::bypass() };
            let mut bus = MasterBus::new(SR, s);
            run(&mut bus, &mut l, &mut r, 128);
            let tail = (SR * 10.0) as usize;
            let lufs = IntegratedLoudness::lufs(&l[n - tail..], &r[n - tail..], SR);
            assert!((lufs - target).abs() <= 1.0, "target {target}, input gain {gain}: {lufs:.2} LUFS");
        }
    }

    #[test]
    fn the_trim_ramps_without_zipper_noise() {
        // DC through the trim: each sample-to-sample step is one ramp step, never a jump
        let n = 48000;
        let mut bus = MasterBus::new(SR, MasterBusSettings::bypass());
        let (mut l, mut r) = (vec![0.5f32; n], vec![0.5f32; n]);
        let ramp = (TRIM_RAMP_SECONDS * SR) as usize;
        let mut at = 0;
        // a jump of +6 dB, then a control line's ramp sent a value every 16 ms, then -12 dB at once
        let moves: Vec<(usize, f64)> = (0..30).map(|k| (2400 + k * 768, 0.2 * k as f64)).chain([(40000, -12.0)]).collect();
        let mut mi = 0;
        while at < n {
            if mi < moves.len() && moves[mi].0 <= at {
                bus.set(MasterBusSettings { trim_db: moves[mi].1, ..MasterBusSettings::bypass() });
                mi += 1;
            }
            let m = 64.min(n - at);
            bus.process(&mut l[at..at + m], &mut r[at..at + m]);
            at += m;
        }
        let worst = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        // the biggest move is the last, from +5.8 dB to -12 dB in one ramp
        let biggest = 0.5 * (db_to_lin(5.8) - db_to_lin(-12.0)) as f32 / ramp as f32;
        assert!(worst <= biggest * 1.001, "a step of {worst} (one ramp step is at most {biggest})");
        // and it lands exactly
        assert_eq!(l[n - 1], (0.5f64 * db_to_lin(-12.0)) as f32);
    }

    #[test]
    fn the_input_tap_keeps_what_came_in_and_changes_nothing() {
        let set = MasterBusSettings { auto: AutoProfile::named("acid"), loudness: Some(-9.0), ..Default::default() };
        let (mut a, mut b) = (MasterBus::new(48000.0, set), MasterBus::new(48000.0, set));
        b.set_input_tap(true);
        let x: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.7).collect();
        let (mut al, mut ar, mut bl, mut br) = (x.clone(), x.clone(), x.clone(), x.clone());
        a.process(&mut al, &mut ar);
        b.process(&mut bl, &mut br);
        assert_eq!((al, ar), (bl, br));
        assert_eq!(b.input, (x.clone(), x));
        assert!(a.input.0.is_empty());
    }

    #[test]
    fn bypass_is_bit_transparent() {
        let n = 20000;
        let (l0, r0) = (noise(n, 21), noise(n, 23));
        // all at rest
        let mut bus = MasterBus::new(SR, MasterBusSettings::bypass());
        let (mut l, mut r) = (l0.clone(), r0.clone());
        run(&mut bus, &mut l, &mut r, 128);
        assert_eq!((l.clone(), r.clone()), (l0.clone(), r0.clone()));
        assert_eq!(bus.latency(), 0);
        // every stage on, then all switched off: once settled, the bus is the input again
        let on = MasterBusSettings { trim_db: 3.0, comp: 0.8, loudness: Some(-14.0), limit: Some(-1.0), ..MasterBusSettings::bypass() };
        let mut bus = MasterBus::new(SR, on);
        let (mut l, mut r) = (noise(SR as usize * 4, 1), noise(SR as usize * 4, 2));
        run(&mut bus, &mut l, &mut r, 128);
        bus.set(MasterBusSettings::bypass());
        let (mut l, mut r) = (noise(SR as usize * 20, 3), noise(SR as usize * 20, 4));
        run(&mut bus, &mut l, &mut r, 128);
        assert!(bus.idle(), "settled back to rest");
        let (mut l, mut r) = (l0.clone(), r0.clone());
        run(&mut bus, &mut l, &mut r, 128);
        assert_eq!((l, r), (l0.clone(), r0.clone()));
        // a limiter that never reaches its ceiling is the input, its lookahead late
        let quiet: Vec<f32> = l0.iter().map(|x| x * 0.25).collect();
        let mut bus = MasterBus::new(SR, only_limit(-1.0));
        let (mut l, mut r) = (quiet.clone(), quiet.clone());
        run(&mut bus, &mut l, &mut r, 128);
        let d = bus.latency();
        assert!(d > 0);
        assert_eq!(&l[d..], &quiet[..n - d]);
    }

    #[test]
    fn the_glue_compressor_stays_gentle() {
        let n = (SR * 6.0) as usize;
        let (mut l, mut r) = (noise(n, 31), noise(n, 37));
        let s = MasterBusSettings { comp: 1.0, ..MasterBusSettings::bypass() };
        let mut bus = MasterBus::new(SR, s);
        run(&mut bus, &mut l, &mut r, 128);
        let m = bus.meter();
        assert!(m.comp_max_db > 1.0 && m.comp_max_db <= GlueComp::max_reduction_db(1.0) + 1e-9, "{m:?}");
        assert_eq!(GlueComp::ratio(COMP_ON), 2.0);
        assert!(GlueComp::max_reduction_db(COMP_ON) <= 3.0);
    }

    #[test]
    fn the_bus_is_deterministic_whatever_the_block() {
        let n = (SR * 3.0) as usize;
        let (l0, r0) = (noise(n, 41).iter().map(|x| x * 1.5).collect::<Vec<f32>>(), noise(n, 43));
        let s = MasterBusSettings { trim_db: 2.0, comp: 0.5, loudness: Some(-14.0), limit: Some(-1.0), ..MasterBusSettings::bypass() };
        let mut outs = Vec::new();
        for block in [128, 37, 512, 1000] {
            let mut bus = MasterBus::new(SR, s);
            let (mut l, mut r) = (l0.clone(), r0.clone());
            run(&mut bus, &mut l, &mut r, block);
            outs.push((l, r));
        }
        for o in &outs[1..] {
            assert!(o == &outs[0]);
        }
    }

    #[test]
    fn stems_replaying_the_bus_add_up_to_the_master() {
        // two "parts": a loud low sine and noise, mixed hot so every stage works
        let n = 4 * 48_000;
        let a: Vec<f32> = (0..n).map(|i| (1.4 * libm::sin(i as f64 * 2.0 * core::f64::consts::PI * 70.0 / SR)) as f32).collect();
        let b: Vec<f32> = noise(n, 9).iter().map(|x| x * 0.6).collect();
        let s = MasterBusSettings { trim_db: 3.0, comp: 0.7, loudness: Some(-10.0), limit: Some(-1.0), ..MasterBusSettings::bypass() };
        let mut mix_bus = MasterBus::new(SR, s);
        mix_bus.set_tap(GainTap::Record);
        let (mut ml, mut mr): (Vec<f32>, Vec<f32>) = ((0..n).map(|i| a[i] + b[i]).collect(), (0..n).map(|i| a[i] + b[i]).collect());
        run(&mut mix_bus, &mut ml, &mut mr, 300);
        let pre: Vec<f32> = mix_bus.tap_gains.drain(..).collect();
        let lim: Vec<f32> = mix_bus.limiter_tap_gains().drain(..).collect();
        assert_eq!(pre.len(), n);
        assert!(lim.iter().any(|g| *g < 0.9), "the limiter worked");
        let mut sum = vec![0.0f64; n];
        for part in [&a, &b] {
            let mut bus = MasterBus::new(SR, s);
            bus.set_tap(GainTap::Replay);
            bus.tap_gains.extend(pre.iter().copied());
            bus.limiter_tap_gains().extend(lim.iter().copied());
            let (mut l, mut r) = (part.clone(), part.clone());
            // a different block size: the replay does not depend on it
            run(&mut bus, &mut l, &mut r, 512);
            for i in 0..n {
                sum[i] += l[i] as f64;
            }
        }
        let worst = (0..n).map(|i| (sum[i] - ml[i] as f64).abs()).fold(0.0, f64::max);
        assert!(worst < 1e-4, "the parts add up to the master: worst {worst}");
    }

    #[test]
    fn switching_the_limiter_crossfades() {
        let n = 9600;
        let tone: Vec<f32> = (0..n).map(|i| (0.95 * libm::sin(core::f64::consts::TAU * 220.0 * i as f64 / SR)) as f32).collect();
        let mut bus = MasterBus::new(SR, MasterBusSettings::bypass());
        let (mut l, mut r) = (tone.clone(), tone.clone());
        bus.process(&mut l[..4800], &mut r[..4800]);
        bus.set(only_limit(-1.0));
        bus.process(&mut l[4800..], &mut r[4800..]);
        let worst = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        // a 220 Hz sine at 0.95 moves at most 0.95 * 2π * 220 / 48000 a sample; the fade adds little
        assert!(worst < 0.05, "a jump of {worst}");
    }

    #[test]
    fn the_colour_stages_from_json_and_back() {
        let d = MasterBusSettings::default();
        assert_eq!((d.tape, d.tone, d.noise), (0.0, 0.0, 0.0));
        let p = JsonValue::parse(r#"{"tape":0.3,"tone":"dark","noise":0.25}"#).unwrap();
        let s = d.with_json(&p).unwrap();
        assert_eq!((s.tape, s.tone, s.noise), (0.3, -0.5, 0.25));
        assert_eq!(s.limit, Some(-1.0));
        let back = MasterBusSettings::default().with_json(&s.delta_json().unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(s.words(), "master tape 0.3, tone -0.5, noise 0.25, limit -1 dBTP");
        assert!(d.with_json(&JsonValue::parse(r#"{"tape":1.5}"#).unwrap()).is_err());
        assert!(d.with_json(&JsonValue::parse(r#"{"tone":-2}"#).unwrap()).is_err());
        assert_eq!(s.with_json(&JsonValue::parse(r#"{"tape":"off","tone":"flat","noise":0}"#).unwrap()).unwrap(), d);
    }

    #[test]
    fn colour_on_the_bus_is_deterministic_whatever_the_block() {
        let n = 48000;
        let s = MasterBusSettings { tape: 0.4, tone: -0.3, noise: 0.4, comp: 0.5, ..MasterBusSettings::default() };
        let src = noise(n, 7);
        let mut outs = Vec::new();
        for block in [64usize, 333, 4096] {
            let mut bus = MasterBus::new(SR, s);
            let (mut l, mut r) = (src.clone(), src.clone());
            run(&mut bus, &mut l, &mut r, block);
            outs.push((l, r));
        }
        assert_eq!(outs[0], outs[1]);
        assert_eq!(outs[0], outs[2]);
    }

    #[test]
    fn settings_from_json() {
        let d = MasterBusSettings::default();
        assert_eq!(d.limit, Some(-1.0));
        assert_eq!(d.delta_json(), None);
        let p = |t: &str| JsonValue::parse(t).unwrap();
        let s = d.with_json(&p(r#"{"trim":2,"comp":"on","loudness":-14}"#)).unwrap();
        assert_eq!(s, MasterBusSettings { trim_db: 2.0, comp: COMP_ON, loudness: Some(-14.0), limit: Some(-1.0), ..MasterBusSettings::bypass() });
        let s = s.with_json(&p(r#"{"limit":"off","loudness":"off"}"#)).unwrap();
        assert_eq!((s.limit, s.loudness), (None, None));
        assert!(d.with_json(&p(r#"{"trim":20}"#)).is_err());
        assert!(d.with_json(&p(r#"{"limit":1}"#)).is_err());
        assert!(d.with_json(&p(r#"{}"#)).is_err());
        assert_eq!(s.with_json(&p(r#"{"reset":true}"#)).unwrap(), d);
        let back = MasterBusSettings::default().with_json(&s.delta_json().unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(MasterBusSettings::default().words(), "master limit -1 dBTP");
    }

    // ---- the auto master

    fn auto(word: &str) -> MasterBusSettings {
        MasterBusSettings { auto: AutoProfile::named(word), ..MasterBusSettings::default() }
    }

    /// `seconds` of a beat: a thump every half second over a stereo wash, at `gain`.
    fn beat(seconds: f64, gain: f32) -> (Vec<f32>, Vec<f32>) {
        let n = (SR * seconds) as usize;
        let tau = core::f64::consts::TAU;
        let wash = |seed| {
            let mut y = 0f32;
            noise(n, seed).into_iter().map(move |v| { y += 0.2 * (v - y); y }).collect::<Vec<f32>>()
        };
        let (a, b) = (wash(3), wash(5));
        let thump = |i: usize| {
            let t = (i % 24000) as f64 / SR;
            (0.8 * libm::sin(tau * 55.0 * t) * libm::exp(-t * 12.0)) as f32
        };
        ((0..n).map(|i| gain * (thump(i) + a[i])).collect(), (0..n).map(|i| gain * (thump(i) + b[i])).collect())
    }

    #[test]
    fn auto_is_off_by_default_and_says_what_it_is() {
        let d = MasterBusSettings::default();
        assert_eq!(d.auto, None);
        let s = d.with_json(&JsonValue::parse(r#"{"auto":"acid","auto_bypass":true}"#).unwrap()).unwrap();
        assert_eq!(s.auto.unwrap().word(), "acid");
        assert_eq!(d.with_json(&s.json()).unwrap(), s);
        assert_eq!(s.words(), "master auto (switched off by the listener), limit -1 dBTP");
        // a program's reset leaves the listener's switch where it is
        let r = s.with_json(&JsonValue::parse(r#"{"reset":true}"#).unwrap()).unwrap();
        assert_eq!((r.auto, r.auto_bypass), (None, true));
        assert_eq!(auto("on").delta_json().unwrap().canonical_js(), r#"{"auto":"on"}"#);
        assert!(d.with_json(&JsonValue::parse(r#"{"auto":"polka"}"#).unwrap()).is_err());
    }

    #[test]
    fn auto_is_deterministic_whatever_the_block() {
        let (l0, r0) = beat(12.0, 0.4);
        let go = |block| {
            let (mut l, mut r) = (l0.clone(), r0.clone());
            run(&mut MasterBus::new(SR, auto("acid")), &mut l, &mut r, block);
            (l, r)
        };
        let a = go(128);
        assert_eq!(a, go(441));
        assert_eq!(a, go(4096));
        assert_ne!(a.0, l0);
    }

    #[test]
    fn auto_brings_a_track_to_its_loudness_within_its_bound_and_under_the_ceiling() {
        for (gain, bounded) in [(0.3f32, false), (0.45, false), (0.9, false), (0.12, true)] {
            let (mut l, mut r) = beat(60.0, gain);
            let tail = l.len() - (SR * 15.0) as usize;
            let was = IntegratedLoudness::lufs(&l[tail..], &r[tail..], SR);
            run(&mut MasterBus::new(SR, auto("techno")), &mut l, &mut r, 128);
            let lufs = IntegratedLoudness::lufs(&l[tail..], &r[tail..], SR);
            if bounded {
                // so quiet it is meant: past the gate it is left at its own level
                assert!((lufs - was).abs() < 1.0, "gain {gain}: {was:.1} -> {lufs:.1}");
            } else {
                assert!((lufs + 14.0).abs() < 1.5, "gain {gain}: {was:.1} -> {lufs:.1}");
            }
            assert!(true_peak::dbtp(&l, Some(&r)) <= -1.0);
        }
    }

    #[test]
    fn auto_keeps_a_breakdown_down() {
        let (mut l, mut r) = beat(60.0, 0.25);
        let (a, b) = ((SR * 30.0) as usize, (SR * 45.0) as usize);
        for i in a..b {
            l[i] *= 0.3;
            r[i] *= 0.3;
        }
        let step = |l: &[f32], r: &[f32]| {
            let s = SR as usize;
            IntegratedLoudness::lufs(&l[a - 8 * s..a], &r[a - 8 * s..a], SR) - IntegratedLoudness::lufs(&l[b - 8 * s..b], &r[b - 8 * s..b], SR)
        };
        let was = step(&l, &r);
        run(&mut MasterBus::new(SR, auto("on")), &mut l, &mut r, 128);
        assert!(was - step(&l, &r) < 1.5, "{was:.1} LU before, {:.1} after", step(&l, &r));
    }

    #[test]
    fn auto_puts_the_low_end_in_mono_and_leaves_a_mono_mix_its_own() {
        let n = SR as usize * 2;
        let tone = |hz: f64| (0..n).map(|i| (0.2 * libm::sin(core::f64::consts::TAU * hz * i as f64 / SR)) as f32).collect::<Vec<f32>>();
        let side = |hz: f64| {
            let (mut l, mut r) = (tone(hz), tone(hz).iter().map(|x| -x).collect::<Vec<f32>>());
            let s = MasterBusSettings { comp: 0.0, limit: None, loudness: None, ..auto("on") };
            let mut bus = MasterBus::new(SR, s);
            bus.auto.linear(&mut l, &mut r);
            20.0 * log10(l[n / 2..].iter().fold(0f32, |m, x| m.max(x.abs())) as f64 / 0.2)
        };
        assert!(side(40.0) < -18.0, "{}", side(40.0));
        assert!(side(1000.0).abs() < 0.1);
        let (mut l, mut r) = (tone(50.0), tone(50.0));
        MasterBus::new(SR, auto("on")).auto.linear(&mut l, &mut r);
        assert_eq!(l, tone(50.0));
        assert_eq!(l, r);
    }

    #[test]
    fn stems_replaying_an_auto_mastered_mix_add_up_to_it() {
        let (l, r) = beat(6.0, 0.2);
        let (l2, r2) = (noise(l.len(), 21), noise(l.len(), 23));
        let part = |x: &[f32], g: f32| x.iter().map(|v| v * g).collect::<Vec<f32>>();
        let (b, c) = (part(&l2, 0.05), part(&r2, 0.05));
        let sum = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(a, b)| a + b).collect::<Vec<f32>>();
        let (mut ml, mut mr) = (sum(&l, &b), sum(&r, &c));
        // a genre's profile (its EQ, where it has one, is linear as the mono low end is)
        let mut bus = MasterBus::new(SR, auto("acid"));
        bus.set_tap(GainTap::Record);
        run(&mut bus, &mut ml, &mut mr, 128);
        let (g, lim) = (bus.tap_gains.clone(), bus.limiter_tap_gains().clone());
        let stem = |mut x: Vec<f32>, mut y: Vec<f32>| {
            let mut bus = MasterBus::new(SR, auto("acid"));
            bus.set_tap(GainTap::Replay);
            bus.tap_gains = g.clone();
            *bus.limiter_tap_gains() = lim.clone();
            run(&mut bus, &mut x, &mut y, 128);
            (x, y)
        };
        let (s1, s2) = (stem(l, r), stem(b, c));
        let worst = sum(&s1.0, &s2.0).iter().zip(&ml).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst < 1e-5, "{worst}");
    }

    #[test]
    fn the_listeners_switch_takes_auto_out_and_brings_it_back_without_a_click() {
        let n = (SR * 12.0) as usize;
        let tone = (0..n).map(|i| (0.1 * libm::sin(core::f64::consts::TAU * 200.0 * i as f64 / SR)) as f32).collect::<Vec<f32>>();
        let (mut l, mut r) = (tone.clone(), tone.clone());
        let on = MasterBusSettings { limit: None, ..auto("on") };
        let off = MasterBusSettings { auto_bypass: true, ..on };
        let mut bus = MasterBus::new(SR, on);
        let third = n / 3;
        run(&mut bus, &mut l[..third], &mut r[..third], 128);
        let ridden = bus.meter().auto_gain_db;
        assert!(ridden > 0.5, "{ridden}");
        bus.set(off);
        run(&mut bus, &mut l[third..2 * third], &mut r[third..2 * third], 128);
        assert_eq!(bus.meter().auto_gain_db, 0.0);
        assert_eq!(l[2 * third - 1000..2 * third], tone[2 * third - 1000..2 * third], "off is the mix as it was");
        bus.set(on);
        run(&mut bus, &mut l[2 * third..], &mut r[2 * third..], 128);
        assert!(bus.meter().auto_gain_db >= ridden, "it comes back where it belongs");
        let steepest = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(steepest < 0.2 * 0.0262 * 2.2, "{steepest}");
    }

    #[test]
    fn a_track_sounds_the_same_whatever_auto_mastered_before_it() {
        let (l0, r0) = beat(10.0, 0.15);
        let (mut a, mut b) = (l0.clone(), r0.clone());
        run(&mut MasterBus::new(SR, auto("on")), &mut a, &mut b, 128);
        let mut bus = MasterBus::new(SR, auto("on"));
        let (mut x, mut y) = beat(20.0, 0.6);
        run(&mut bus, &mut x, &mut y, 128);
        assert!(bus.meter().auto_gain_db < -0.5);
        // a while of nothing between them (the filters and envelopes run out), then the next track
        let (mut z, mut w) = (vec![0f32; SR as usize * 20], vec![0f32; SR as usize * 20]);
        run(&mut bus, &mut z, &mut w, 128);
        bus.restart_auto();
        let (mut c, mut d) = (l0, r0);
        run(&mut bus, &mut c, &mut d, 128);
        let from = SR as usize / 5;
        let worst = a[from..].iter().zip(&c[from..]).map(|(p, q)| (p - q).abs()).fold(0f32, f32::max);
        assert!(worst < 1e-3, "{worst}");
    }

    #[test]
    fn a_comp_or_a_loudness_of_the_programs_own_takes_the_place_of_autos() {
        let (mut l, mut r) = beat(10.0, 0.6);
        let mut bus = MasterBus::new(SR, MasterBusSettings { comp: 0.5, loudness: Some(-16.0), ..auto("on") });
        run(&mut bus, &mut l, &mut r, 128);
        let m = bus.meter();
        assert_eq!((m.auto_gain_db, m.auto_glue_db), (0.0, 0.0));
        assert!(m.comp_max_db > 0.0 && m.loudness_gain_db != 0.0);
    }

    #[test]
    fn the_eq_from_json_and_back() {
        let d = MasterBusSettings::default();
        let set = |s: &MasterBusSettings, j: &str| s.with_json(&JsonValue::parse(j).unwrap());
        let s = set(&d, r#"{"low":3,"mid":-1.5,"high":9}"#).unwrap();
        assert_eq!(s.eq_db, [3.0, -1.5, 9.0]);
        assert_eq!(d.with_json(&s.delta_json().unwrap()).unwrap(), s);
        assert_eq!(MasterBusSettings::bypass().with_json(&s.json()).unwrap(), s);
        assert_eq!(s.words(), "master low +3 dB, mid -1.5 dB, high +9 dB, limit -1 dBTP");
        assert_eq!(set(&s, r#"{"mid":0}"#).unwrap().eq_db, [3.0, 0.0, 9.0], "only what it names");
        assert_eq!(set(&s, r#"{"reset":true}"#).unwrap(), d);
        for bad in [r#"{"low":9.5}"#, r#"{"mid":-10}"#, r#"{"high":"loud"}"#] {
            assert!(set(&d, bad).is_err(), "{bad}");
        }
    }

    /// Every band at +9 on hot signals, with the auto master and without: the ceiling holds.
    #[test]
    fn the_eq_at_its_most_stays_under_the_ceiling() {
        for (name, l0, r0) in hot() {
            for (a, ceiling) in [(AutoProfile::named("on"), -1.0), (None, -1.0), (None, -6.0)] {
                let (mut l, mut r) = (l0.clone(), r0.clone());
                l.extend(core::iter::repeat(0.0).take(4800));
                r.extend(core::iter::repeat(0.0).take(4800));
                let s = MasterBusSettings { eq_db: [9.0; 3], auto: a, limit: Some(ceiling), ..MasterBusSettings::bypass() };
                run(&mut MasterBus::new(SR, s), &mut l, &mut r, 128);
                let tp = true_peak::dbtp(&l, Some(&r));
                assert!(tp <= ceiling, "{name} at {ceiling} dBTP: true peak {tp:.3} dBTP");
            }
        }
    }

    /// What the auto master (and a compressor and a loudness stage) does is the same with the EQ or the tone anywhere: they do
    /// not hear it, so they cannot turn it back.
    #[test]
    fn nothing_on_the_bus_turns_the_written_tone_back() {
        let (l0, r0) = beat(12.0, 0.15);
        let gains = |s: MasterBusSettings| {
            let mut bus = MasterBus::new(SR, s);
            bus.set_tap(GainTap::Record);
            let (mut l, mut r) = (l0.clone(), r0.clone());
            run(&mut bus, &mut l, &mut r, 128);
            (bus.tap_gains.clone(), l, r)
        };
        let base = MasterBusSettings { limit: None, ..auto("techno") };
        let (g, l, r) = gains(base);
        for s in [MasterBusSettings { eq_db: [9.0, -9.0, 6.0], ..base }, MasterBusSettings { tone: -1.0, ..base }, MasterBusSettings { tone: 1.0, ..base }] {
            assert_eq!(gains(s).0, g, "{}", s.words());
        }
        // the EQ is the last thing: the mix as it was, then its three filters
        let (_, a, b) = gains(MasterBusSettings { eq_db: [6.0, -3.0, 4.0], ..base });
        let (mut c, mut d) = (l, r);
        let mut eq = MasterEq::new(SR);
        eq.set([6.0, -3.0, 4.0]);
        eq.settle();
        eq.process(&mut c, &mut d);
        assert_eq!((a, b), (c, d));
        let own = MasterBusSettings { comp: 0.8, loudness: Some(-14.0), limit: None, ..MasterBusSettings::bypass() };
        assert_eq!(gains(MasterBusSettings { eq_db: [9.0; 3], ..own }).0, gains(own).0);
    }

    #[test]
    fn stems_of_a_mix_with_an_eq_add_up_to_it() {
        let (l, r) = beat(6.0, 0.2);
        let (b, c) = (noise(l.len(), 21), noise(l.len(), 23));
        let quiet = |x: &[f32]| x.iter().map(|v| v * 0.05).collect::<Vec<f32>>();
        let (b, c) = (quiet(&b), quiet(&c));
        let sum = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(a, b)| a + b).collect::<Vec<f32>>();
        let flat = MasterBusSettings { trim_db: 2.0, ..auto("on") };
        let turned = MasterBusSettings { eq_db: [6.0, -4.0, 9.0], tone: 0.4, ..flat };
        // the EQ is turned while it plays, and back
        let play = |bus: &mut MasterBus, l: &mut [f32], r: &mut [f32]| {
            let third = l.len() / 3 / 128 * 128;
            for (i, s) in [flat, turned, flat].into_iter().enumerate() {
                bus.set(s);
                let end = if i == 2 { l.len() } else { (i + 1) * third };
                run(bus, &mut l[i * third..end], &mut r[i * third..end], 128);
            }
        };
        let (mut ml, mut mr) = (sum(&l, &b), sum(&r, &c));
        let mut bus = MasterBus::new(SR, flat);
        bus.set_tap(GainTap::Record);
        play(&mut bus, &mut ml, &mut mr);
        let (g, lim) = (bus.tap_gains.clone(), bus.limiter_tap_gains().clone());
        let stem = |mut x: Vec<f32>, mut y: Vec<f32>| {
            let mut bus = MasterBus::new(SR, flat);
            bus.set_tap(GainTap::Replay);
            bus.tap_gains = g.clone();
            *bus.limiter_tap_gains() = lim.clone();
            play(&mut bus, &mut x, &mut y);
            x
        };
        let worst = sum(&stem(l, r), &stem(b, c)).iter().zip(&ml).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst < 1e-5, "{worst}");
    }

    /// With the EQ at 0 the bus's samples are the ones it made without one.
    #[test]
    fn a_flat_eq_changes_no_sample() {
        let (l0, r0) = beat(4.0, 0.4);
        let s = MasterBusSettings { trim_db: 3.0, comp: 0.4, tone: 0.3, tape: 0.2, ..auto("on") };
        let mut bus = MasterBus::new(SR, s);
        let (mut a, mut b) = (l0.clone(), r0.clone());
        run(&mut bus, &mut a, &mut b, 128);
        assert!(bus.eq.idle());
        // turned to 0 again on every block, as a ramp's end or an lfo's middle does
        let mut bus = MasterBus::new(SR, s);
        let (mut c, mut d) = (l0, r0);
        for (l, r) in c.chunks_mut(128).zip(d.chunks_mut(128)) {
            bus.set(MasterBusSettings { eq_db: [0.0; 3], ..s });
            bus.process(l, r);
        }
        assert_eq!((a, b), (c, d));
    }
}
