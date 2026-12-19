//! The master bus's colour stages: tape, tone and noise, the "smear" a mix picks up on its way
//! to a master (docs/MASTER-BUS.md, "Colour"). They run first on the bus, before the trim:
//!
//! ```text
//! tape (soft saturation, rounded transients)  ->  tone (tilt, darker or brighter)  ->  noise (a hiss bed)
//! ```
//!
//! - **Tape** (`tape`, 0..1, 0 off): an asymmetric soft clipper with unity small-signal gain,
//!   `y = (tanh(d (x + b)) - tanh(d b)) / (d (1 - tanh²(d b)))` with drive `d = 4 tape` and
//!   bias `b = 0.15 tape` (the bias gives the even harmonics, a DC blocker at 10 Hz takes away
//!   the DC it leaves), then a one-pole lowpass from 20 kHz (tape 0) down to 8 kHz (tape 1) that
//!   rounds the transients' tops. A quiet signal passes at its own level; a loud one is bent
//!   over (a peak at 0.5 comes out 1 dB down at tape 0.3, 6 dB down at tape 1), so tape adds
//!   harmonics and takes the edge off transients, and adds no loudness of its own.
//! - **Tone** (`tone`, -1..1, 0 flat): a tilt around 800 Hz, the highs up and the lows down by
//!   `4 tone` dB (an 8 dB tilt at either end), and below 0 also a gentle one-pole lowpass from
//!   20 kHz (tone 0) to 6 kHz (tone -1). `dark` is -0.5, `bright` 0.5.
//! - **Noise** (`noise`, 0..1, 0 off): a hiss bed at `-84 + 48 noise` dBFS RMS on each channel
//!   (-60 at 0.5, -36 at 1), white above a 500 Hz highpass, the two channels uncorrelated. The
//!   noise is a hash of the frame count since the stage last switched on (and the channel), not
//!   a random source: the same lines give the same hiss on every player.
//!
//! Every knob glides to a new value (a one-pole of [`GLIDE_SECONDS`]), so a stepped value or a
//! ramp sent a value at a time has no zipper noise, and each stage crossfades its own effect in
//! from nothing, so it starts and stops without a click. **At 0 a stage is bit-transparent**:
//! once its knob has settled at 0 it is skipped and its filters forget what they held, so the
//! next time it switches on it starts from the same state on every player.
//!
//! All three are linear in nothing but tone: a stem replaying the bus's gains (`GainTap`) gets
//! the tone, not the tape or the hiss (`MasterBus::process`).
//!
//! Deterministic (pure `libm`, f64 state, sample by sample: the block size changes nothing) and
//! allocation-free.

use libm::{exp, pow, tanh};

/// How long a knob takes to glide most of the way (its one-pole's time constant).
pub const GLIDE_SECONDS: f64 = 0.02;
/// The tilt's pivot, Hz.
pub const TILT_HZ: f64 = 800.0;
/// The tilt at either end, dB on each side of the pivot (an 8 dB tilt in all).
pub const TILT_DB: f64 = 4.0;
/// `tone dark` and `tone bright`.
pub const TONE_DARK: f64 = -0.5;
pub const TONE_BRIGHT: f64 = 0.5;
/// The hiss at `noise` n: `NOISE_FLOOR_DB + NOISE_SPAN_DB n` dBFS RMS.
pub const NOISE_FLOOR_DB: f64 = -84.0;
pub const NOISE_SPAN_DB: f64 = 48.0;
/// The dark lowpass's share grows from nothing as `tone` goes from 0 to `-DARK_IN`, so the
/// knob's effect is continuous through 0.
const DARK_IN: f64 = 0.05;
/// A knob this close to its target is on it.
const SNAP: f64 = 1e-7;
/// Under this the hiss's amplitude is nothing.
const NOISE_OFF: f64 = 1e-9;

/// The hiss's level in dBFS RMS at a `noise` amount (0 < n <= 1).
pub fn noise_db(n: f64) -> f64 {
    NOISE_FLOOR_DB + NOISE_SPAN_DB * n.clamp(0.0, 1.0)
}

/// The `noise` amount that gives a hiss at `db` dBFS RMS (0 at or under the floor).
pub fn noise_for_db(db: f64) -> f64 {
    ((db - NOISE_FLOOR_DB) / NOISE_SPAN_DB).clamp(0.0, 1.0)
}

/// A one-pole lowpass's coefficient for a corner at `hz`.
fn lp_coef(hz: f64, sr: f64) -> f64 {
    1.0 - exp(-2.0 * core::f64::consts::PI * hz / sr)
}

/// A knob gliding to its target.
#[derive(Clone, Copy, Debug)]
struct Glide {
    v: f64,
    target: f64,
    k: f64,
}

impl Glide {
    fn new(sr: f64) -> Glide {
        Glide { v: 0.0, target: 0.0, k: 1.0 - exp(-1.0 / (GLIDE_SECONDS * sr)) }
    }
    #[inline]
    fn next(&mut self) -> f64 {
        if self.v != self.target {
            self.v += (self.target - self.v) * self.k;
            if (self.v - self.target).abs() < SNAP {
                self.v = self.target;
            }
        }
        self.v
    }
    fn at_rest(&self) -> bool {
        self.v == 0.0 && self.target == 0.0
    }
    fn settle(&mut self) {
        self.v = self.target;
    }
}

/// splitmix64: the hiss's hash.
#[inline]
fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform in -√3..√3 (unit RMS) from a hash.
#[inline]
fn unit(h: u64) -> f64 {
    let u = (h >> 11) as f64 / (1u64 << 53) as f64; // 0..1
    (2.0 * u - 1.0) * 1.732_050_807_568_877_2
}

/// Per channel: the filters' memories.
#[derive(Clone, Copy, Debug, Default)]
struct Chan {
    // tape: the DC blocker's last input and output, the lowpass
    dc_x: f64,
    dc_y: f64,
    tape_lp: f64,
    // tone: the tilt's split, the dark lowpass
    tilt_lp: f64,
    dark_lp: f64,
    // noise: the highpass's lowpass
    hiss_lp: f64,
}

/// The colour stages ([module docs](self)).
#[derive(Clone, Debug)]
pub struct BusColor {
    sr: f64,
    tape: Glide,
    /// The tape's share of the output, gliding to 1 while it is on and to 0 when it is turned off
    /// (so switching it in or out never jumps).
    tape_wet: Glide,
    tone: Glide,
    /// The hiss's amplitude (linear), gliding.
    noise: Glide,
    ch: [Chan; 2],
    dc_r: f64,
    tilt_k: f64,
    hiss_k: f64,
    /// Frames since the hiss last switched on.
    noise_frame: u64,
}

impl BusColor {
    pub fn new(sr: f64) -> BusColor {
        BusColor {
            sr,
            tape: Glide::new(sr),
            tape_wet: Glide::new(sr),
            tone: Glide::new(sr),
            noise: Glide::new(sr),
            ch: [Chan::default(); 2],
            dc_r: 1.0 - 2.0 * core::f64::consts::PI * 10.0 / sr,
            tilt_k: lp_coef(TILT_HZ, sr),
            hiss_k: lp_coef(500.0, sr),
            noise_frame: 0,
        }
    }

    /// New targets: tape 0..1, tone -1..1, noise 0..1 (each clamped).
    pub fn set(&mut self, tape: f64, tone: f64, noise: f64) {
        self.tape.target = tape.clamp(0.0, 1.0);
        self.tape_wet.target = if self.tape.target > 0.0 { 1.0 } else { 0.0 };
        self.tone.target = tone.clamp(-1.0, 1.0);
        let n = noise.clamp(0.0, 1.0);
        self.noise.target = if n > 0.0 { pow(10.0, noise_db(n) / 20.0) } else { 0.0 };
    }

    /// Every knob on its target (before the first frame: nothing to glide from).
    pub fn settle(&mut self) {
        self.tape.settle();
        self.tape_wet.settle();
        self.tone.settle();
        self.noise.settle();
    }

    /// Every stage at rest: the bus skips it.
    pub fn idle(&self) -> bool {
        self.tape_at_rest() && self.tone.at_rest() && self.noise.at_rest()
    }

    fn tape_at_rest(&self) -> bool {
        self.tape_wet.at_rest()
    }

    /// The tone stage alone is at rest (a replaying stem gets only the tone).
    pub fn tone_idle(&self) -> bool {
        self.tone.at_rest()
    }

    /// Run the stages over a block in place. `tone_only`: the tone and nothing else (a stem
    /// replaying the mix's gains: the tone is linear, the tape and the hiss are not parts').
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], tone_only: bool) {
        let n = l.len().min(r.len());
        let sr = self.sr;
        for i in 0..n {
            let mut x = [l[i] as f64, r[i] as f64];
            // ---- tape
            let (t, w) = if tone_only { (0.0, 0.0) } else { (self.tape.next(), self.tape_wet.next()) };
            if w > 0.0 {
                // (turning off, the knob may reach 0 before the share does: the curve at the least drive)
                let t = t.max(1e-6);
                let d = 4.0 * t;
                let b = 0.15 * t;
                let tb = tanh(d * b);
                let norm = d * (1.0 - tb * tb);
                let k = lp_coef(20_000.0 * pow(0.4, t), sr);
                for (c, s) in self.ch.iter_mut().zip(x.iter_mut()) {
                    let y = (tanh(d * (*s + b)) - tb) / norm;
                    // the DC the bias leaves
                    let hp = y - c.dc_x + self.dc_r * c.dc_y;
                    c.dc_x = y;
                    c.dc_y = hp;
                    c.tape_lp += (hp - c.tape_lp) * k;
                    *s += (c.tape_lp - *s) * w;
                }
            } else if !tone_only && self.tape_at_rest() {
                for c in self.ch.iter_mut() {
                    c.dc_x = 0.0;
                    c.dc_y = 0.0;
                    c.tape_lp = 0.0;
                }
            }
            // ---- tone
            let v = self.tone.next();
            if v != 0.0 {
                let g_hi = pow(10.0, v * TILT_DB / 20.0);
                let g_lo = 1.0 / g_hi;
                let dark = if v < 0.0 { (-v / DARK_IN).min(1.0) } else { 0.0 };
                let k = if v < 0.0 { lp_coef(20_000.0 * pow(0.3, -v), sr) } else { 0.0 };
                for (c, s) in self.ch.iter_mut().zip(x.iter_mut()) {
                    c.tilt_lp += (*s - c.tilt_lp) * self.tilt_k;
                    let lo = c.tilt_lp;
                    let y = lo * g_lo + (*s - lo) * g_hi;
                    if dark > 0.0 {
                        c.dark_lp += (y - c.dark_lp) * k;
                        *s = y + (c.dark_lp - y) * dark;
                    } else {
                        c.dark_lp = y;
                        *s = y;
                    }
                }
            } else {
                for c in self.ch.iter_mut() {
                    c.tilt_lp = 0.0;
                    c.dark_lp = 0.0;
                }
            }
            // ---- noise
            let a = if tone_only { 0.0 } else { self.noise.next() };
            if a > NOISE_OFF {
                let f = self.noise_frame;
                self.noise_frame += 1;
                for (j, (c, s)) in self.ch.iter_mut().zip(x.iter_mut()).enumerate() {
                    let w = unit(mix64(f.wrapping_mul(2).wrapping_add(j as u64) ^ 0x5EED_0F_4155));
                    c.hiss_lp += (w - c.hiss_lp) * self.hiss_k;
                    *s += (w - c.hiss_lp) * a;
                }
            } else if !tone_only && self.noise.target == 0.0 {
                self.noise.v = 0.0;
                self.noise_frame = 0;
                for c in self.ch.iter_mut() {
                    c.hiss_lp = 0.0;
                }
            }
            l[i] = x[0] as f32;
            r[i] = x[1] as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    const SR: f64 = 48000.0;

    fn sine(n: usize, hz: f64, amp: f64) -> Vec<f32> {
        (0..n).map(|i| (amp * libm::sin(2.0 * core::f64::consts::PI * hz * i as f64 / SR)) as f32).collect()
    }

    fn rms_db(x: &[f32]) -> f64 {
        let p: f64 = x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len() as f64;
        10.0 * libm::log10(p.max(1e-30))
    }

    /// The power of `x` at `hz` (a single-bin DFT), dB.
    fn bin_db(x: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let ph = 2.0 * core::f64::consts::PI * hz * i as f64 / SR;
            re += *v as f64 * libm::cos(ph);
            im += *v as f64 * libm::sin(ph);
        }
        let m = 2.0 * libm::sqrt(re * re + im * im) / x.len() as f64;
        20.0 * libm::log10(m.max(1e-30))
    }

    fn run(c: &mut BusColor, l: &mut [f32], r: &mut [f32], block: usize) {
        let mut at = 0;
        while at < l.len() {
            let m = block.min(l.len() - at);
            c.process(&mut l[at..at + m], &mut r[at..at + m], false);
            at += m;
        }
    }

    #[test]
    fn at_rest_it_changes_nothing() {
        let x = sine(4800, 440.0, 0.7);
        let mut c = BusColor::new(SR);
        c.set(0.0, 0.0, 0.0);
        c.settle();
        assert!(c.idle());
        let (mut l, mut r) = (x.clone(), x.clone());
        run(&mut c, &mut l, &mut r, 128);
        assert_eq!(l, x);
        assert_eq!(r, x);
    }

    #[test]
    fn back_at_zero_it_is_transparent_again() {
        let mut c = BusColor::new(SR);
        c.set(0.6, -0.4, 0.5);
        c.settle();
        let x = sine(9600, 220.0, 0.5);
        let (mut l, mut r) = (x.clone(), x.clone());
        run(&mut c, &mut l, &mut r, 256);
        c.set(0.0, 0.0, 0.0);
        // glide out (well past 20 time constants)
        let mut l2 = sine(48000, 220.0, 0.5);
        let mut r2 = l2.clone();
        run(&mut c, &mut l2, &mut r2, 256);
        assert!(c.idle());
        let x3 = sine(4800, 330.0, 0.5);
        let (mut l3, mut r3) = (x3.clone(), x3.clone());
        run(&mut c, &mut l3, &mut r3, 256);
        assert_eq!(l3, x3);
    }

    #[test]
    fn tape_adds_harmonics_and_rounds_peaks_but_not_quiet_signals() {
        let n = 48000;
        let loud = sine(n, 200.0, 0.5);
        let mut c = BusColor::new(SR);
        c.set(0.5, 0.0, 0.0);
        c.settle();
        let (mut l, mut r) = (loud.clone(), loud.clone());
        run(&mut c, &mut l, &mut r, 512);
        let tail = &l[9600..];
        // odd (600 Hz) and even (400 Hz) harmonics appear
        assert!(bin_db(tail, 600.0) > -40.0, "3rd: {}", bin_db(tail, 600.0));
        assert!(bin_db(tail, 400.0) > -60.0, "2nd: {}", bin_db(tail, 400.0));
        assert!(bin_db(&loud[9600..], 600.0) < -100.0);
        // the peak comes down
        let peak = tail.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.45, "peak {peak}");
        // a quiet signal keeps its level (within 0.2 dB: the lowpass at 20 k x 0.4^0.5 is far above 200 Hz)
        let quiet = sine(n, 200.0, 0.01);
        let mut c = BusColor::new(SR);
        c.set(0.5, 0.0, 0.0);
        c.settle();
        let (mut l, mut r) = (quiet.clone(), quiet.clone());
        run(&mut c, &mut l, &mut r, 512);
        assert!((rms_db(&l[9600..]) - rms_db(&quiet[9600..])).abs() < 0.2);
    }

    #[test]
    fn tone_tilts_around_the_pivot() {
        let n = 48000;
        for (v, sign) in [(-0.5, -1.0), (0.5, 1.0)] {
            let mut c = BusColor::new(SR);
            c.set(0.0, v, 0.0);
            c.settle();
            let lo = sine(n, 100.0, 0.1);
            let hi = sine(n, 6000.0, 0.1);
            let (mut l1, mut r1) = (lo.clone(), lo.clone());
            run(&mut c, &mut l1, &mut r1, 64);
            let mut c = BusColor::new(SR);
            c.set(0.0, v, 0.0);
            c.settle();
            let (mut l2, mut r2) = (hi.clone(), hi.clone());
            run(&mut c, &mut l2, &mut r2, 64);
            let d_lo = rms_db(&l1[4800..]) - rms_db(&lo[4800..]);
            let d_hi = rms_db(&l2[4800..]) - rms_db(&hi[4800..]);
            // the highs move with the sign, the lows against it, about 2 dB each at 0.5
            assert!(sign * d_hi > 1.0, "v {v}: hi {d_hi}");
            assert!(sign * d_lo < -1.0, "v {v}: lo {d_lo}");
        }
    }

    #[test]
    fn noise_is_at_its_level_and_the_same_every_time() {
        let n = 96000;
        let mut c = BusColor::new(SR);
        c.set(0.0, 0.0, 0.5);
        c.settle();
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        run(&mut c, &mut l, &mut r, 128);
        let db = rms_db(&l[4800..]);
        assert!((db - noise_db(0.5)).abs() < 1.0, "hiss {db}");
        // the channels differ
        assert!(l.iter().zip(&r).any(|(a, b)| a != b));
        // another bus, another block size: the same samples
        let mut c2 = BusColor::new(SR);
        c2.set(0.0, 0.0, 0.5);
        c2.settle();
        let (mut l2, mut r2) = (vec![0.0f32; n], vec![0.0f32; n]);
        run(&mut c2, &mut l2, &mut r2, 1000);
        assert_eq!(l, l2);
        assert_eq!(r, r2);
        assert!((noise_for_db(noise_db(0.3)) - 0.3).abs() < 1e-12);
    }

    #[test]
    fn a_knob_step_has_no_click() {
        // a step of tape 0 -> 1 on a sine moves the output no more per sample than the sine itself can
        let n = 24000;
        let x = sine(n, 110.0, 0.4);
        let mut c = BusColor::new(SR);
        c.set(0.0, 0.0, 0.0);
        c.settle();
        let (mut l, mut r) = (x.clone(), x.clone());
        c.process(&mut l[..100], &mut r[..100], false);
        c.set(1.0, -1.0, 0.0);
        c.process(&mut l[100..], &mut r[100..], false);
        // the steepest sample-to-sample move while the knobs glide, against the steepest once they have settled
        let step = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        let gliding = step(&l[100..100 + 4800]);
        let settled = step(&l[14400..]);
        assert!(gliding < settled * 1.2, "{gliding} vs {settled}");
    }
}
