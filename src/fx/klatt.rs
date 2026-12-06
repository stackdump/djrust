//! The Klatt voice's parts: an LF glottal source, Klatt's frication noise and its parallel
//! branch, a sung note's pitch transition and F1 tracking at high pitch. The voice that uses
//! them is the formant voice's `Source::Lf` / `Topology::Klatt` path (`fx::formant`,
//! `FormantVoice::sample`), presets `klatt` and `klatt-robot`.
//!
//! Pure DSP, `no_std`, deterministic, no allocation: every piece here is a few `f64`s that
//! the voice updates a sample (or a control period) at a time.
//!
//! # What this is and where it comes from
//!
//! - **The LF model** (Liljencrants-Fant) of the glottal flow's derivative: Fant, Liljencrants &
//!   Lin (1985), "A four-parameter model of glottal flow", STL-QPSR 26(4). Its shape is set by
//!   one number, Rd, through Fant's regressions in Fant (1995), "The LF-model revisited.
//!   Transformations and frequency domain analysis", STL-QPSR 36(2-3): Ra = (-1 + 4.8 Rd) / 100,
//!   Rk = (22.4 + 11.8 Rd) / 100, and Rg from Rd = (0.5 + 1.2 Rk)(Rk / 4Rg + Ra) / 0.11.
//!   Rd 0.3 is a pressed, buzzy voice; 1 is modal; 2.7 breathy.
//! - **Klatt's synthesizer**: Klatt (1980), "Software for a cascade/parallel formant
//!   synthesizer", JASA 67(3):971-995. The vowel goes through the cascade; frication goes
//!   through a **parallel** branch of resonators (F2-F6 and a bypass), each with its own
//!   amplitude per consonant (his Table III: /s/ is A6 alone, /ʃ/ A3-A6, /f/ the bypass, /θ/
//!   A6 and the bypass); the noise is low-passed -6 dB/oct and, while voicing, its second half
//!   period is halved (pitch-synchronous modulation). The amplitudes below are relative dB
//!   read from that table, retuned for 48 kHz (Klatt ran at 10 kHz, so his F6 sat under
//!   5 kHz; Jongman, Wayland & Wong 2000 put a sung /s/'s peak near 6.9 kHz).
//! - **A sung pitch's transition**: a second-order (spring-damper) system from the last
//!   note's pitch to this one's, as in Saitou et al. (2007), "Speech-to-singing synthesis:
//!   converting speaking voices to singing voices by controlling acoustic features unique to
//!   singing voices", IEEE WASPAA. Underdamped, it overshoots a little, as singers do.
//! - **F1 tracking**: a soprano opens her jaw on high notes so F1 stays above F0 (Sundberg,
//!   "The Science of the Singing Voice", 1987); the Cantor Digitalis singer (Feugère et al.
//!   2017) does the same in a synthesizer. Here F1 is a smooth maximum of the vowel's own and
//!   F0 + a margin.
//!
//! The architecture (LF source, cascade vowel with frication through the parallel branch,
//! consonant pre-utterance, a spring for the pitch, F1 tracking, the sign-alternating parallel
//! resonators fed with differenced noise) follows klatt-lf-synth, reviewed at commit `c959587`
//! (2026-12-06), which credits chdh/klatt-syn's structure. The code here is written fresh from
//! the papers above for a streaming, real-time voice (klatt-lf-synth renders whole buffers at
//! once): no source, table or language data was copied, and none of its lexicons or phoneme
//! sets are used (BeatScript's own CC0 phoneme set drives this voice). Both projects are MIT;
//! their notices, kept as their licences ask since this module follows their design:
//!
//! ```text
//! klatt-lf-synth — https://github.com/KasumiKitsune/klatt-lf-synth
//! MIT License. Copyright (c) 2026 klatt-lf-synth contributors
//!
//! klatt-syn — https://github.com/chdh/klatt-syn
//! MIT License. Copyright (c) 2019 Christian d'Heureuse, chdh@inventec.ch
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this
//! software and associated documentation files (the "Software"), to deal in the Software
//! without restriction, including without limitation the rights to use, copy, modify, merge,
//! publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
//! to whom the Software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or
//! substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
//! INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
//! PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
//! FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! DEALINGS IN THE SOFTWARE.
//! ```
//!
//! Nothing here is derived from espeak-ng, KLSYN88's code or any other GPL or unlicensed code.

use super::formant::Onset;
use core::f64::consts::PI;

// MARK: the LF source

/// One LF cycle's shape for a given Rd: the glottal flow's derivative over a period
/// normalized to 1, its negative peak (at the closing instant `te`) at -1, and its gain to an
/// even RMS across Rd.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct LfShape {
    /// The Rd and the shortest return phase (a fraction of the period) it was solved for.
    pub rd: f64,
    pub ta_min: f64,
    /// Open phase: `e0 e^{alpha t} sin(wg t)` for `t < te`.
    te: f64,
    wg: f64,
    alpha: f64,
    e0: f64,
    /// Return phase: `-k (e^{-eps (t - te)} - floor)` for `t >= te`.
    eps: f64,
    k: f64,
    floor: f64,
    /// Scales the cycle to an RMS of 1/√3 (a saw's), so the voice's loudness barely moves with Rd.
    pub gain: f64,
}

impl Default for LfShape {
    fn default() -> Self {
        LfShape::new(1.0, 0.0)
    }
}

impl LfShape {
    /// The cycle for `rd` (clamped to 0.3..2.7, where Fant's regressions hold), its return
    /// phase no shorter than `ta_min` (a fraction of the period: two samples, so a pressed
    /// voice's closure is not a step that aliases). Fixed iteration counts: deterministic, and
    /// cheap enough to solve at a note's start.
    pub fn new(rd: f64, ta_min: f64) -> LfShape {
        let rd = if rd.is_finite() { rd.clamp(0.3, 2.7) } else { 1.0 };
        let ra = (-1.0 + 4.8 * rd) / 100.0;
        let rk = (22.4 + 11.8 * rd) / 100.0;
        let rg = rk / (4.0 * ((0.11 * rd) / (0.5 + 1.2 * rk) - ra)).max(1e-3);
        let tp = (0.5 / rg).clamp(0.15, 0.7);
        let te = (tp * (1.0 + rk)).clamp(tp + 0.02, 0.95);
        let tr = 1.0 - te;
        let ta = ra.max(ta_min).clamp(0.002, 0.9 * tr);
        // eps: eps ta = 1 - e^{-eps tr} (the return phase ends at 0 when the period does)
        let r = ta / tr;
        let (mut lo, mut hi) = (1e-6, 1.0 / r + 1.0);
        for _ in 0..60 {
            let u = 0.5 * (lo + hi);
            if r * u - 1.0 + libm::exp(-u) < 0.0 {
                lo = u;
            } else {
                hi = u;
            }
        }
        let u = 0.5 * (lo + hi);
        let eps = u / tr;
        let floor = libm::exp(-u);
        let k = 1.0 / (eps * ta);
        // the return phase's area (it is negative)
        let ret = -k * ((1.0 - floor) / eps - tr * floor);
        let wg = PI / tp;
        let (s_te, c_te) = (libm::sin(wg * te), libm::cos(wg * te));
        // alpha: the open phase's area balances the return's (no net flow over a cycle)
        let open = |a: f64| -> f64 {
            let eat = libm::exp(a * te);
            let e0 = -1.0 / (eat * s_te);
            e0 * (eat * (a * s_te - wg * c_te) + wg) / (a * a + wg * wg)
        };
        let (mut lo, mut hi) = (-10.0, 1.0);
        while open(hi) + ret > 0.0 && hi < 600.0 {
            hi *= 2.0;
        }
        for _ in 0..60 {
            let a = 0.5 * (lo + hi);
            if open(a) + ret > 0.0 {
                lo = a;
            } else {
                hi = a;
            }
        }
        let alpha = 0.5 * (lo + hi);
        let e0 = -1.0 / (libm::exp(alpha * te) * s_te);
        let mut s = LfShape {
            rd,
            ta_min,
            te,
            wg,
            alpha,
            e0,
            eps,
            k,
            floor,
            gain: 1.0,
        };
        // the cycle's RMS, on 256 points
        let mut acc = 0.0;
        for i in 0..256 {
            let x = s.at((i as f64 + 0.5) / 256.0);
            acc += x * x;
        }
        let rms = libm::sqrt(acc / 256.0);
        s.gain = if rms > 1e-9 { (1.0 / libm::sqrt(3.0)) / rms } else { 1.0 };
        s
    }

    /// The flow derivative at phase `p` (0..1), negative peak -1 (before `gain`).
    #[inline]
    pub fn at(&self, p: f64) -> f64 {
        if p < self.te {
            self.e0 * libm::exp(self.alpha * p) * libm::sin(self.wg * p)
        } else {
            -self.k * (libm::exp(-self.eps * (p - self.te)) - self.floor)
        }
    }

    /// The phase at which the glottis closes (the excitation's main instant).
    pub fn te(&self) -> f64 {
        self.te
    }
}

// MARK: noise

/// Klatt's frication and aspiration noise: near-Gaussian (four uniforms summed), low-passed
/// -6 dB/oct from about 460 Hz (his one-pole at 10 kHz, `y = x + 0.75 y1`, has its corner
/// there) and, for the parallel branch, first-differenced, which leaves it flat above 460 Hz
/// and rolled off below. Deterministic: its own xorshift.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct KlattNoise {
    rng: u32,
    lp: f64,
    prev: f64,
}

impl Default for KlattNoise {
    fn default() -> Self {
        KlattNoise::new(0x2545_F491)
    }
}

/// The noise's low-pass corner, Hz.
const NOISE_LP_HZ: f64 = 460.0;

impl KlattNoise {
    pub fn new(seed: u32) -> KlattNoise {
        KlattNoise {
            rng: if seed == 0 { 0x2545_F491 } else { seed },
            lp: 0.0,
            prev: 0.0,
        }
    }

    #[inline]
    fn uniform(&mut self) -> f64 {
        let mut v = self.rng;
        v ^= v << 13;
        v ^= v >> 17;
        v ^= v << 5;
        self.rng = v;
        (v as f64 / u32::MAX as f64) * 2.0 - 1.0
    }

    /// One sample: (the low-passed noise, the differenced noise), each with an RMS of about
    /// 0.58 where it is flat (the low-passed one below 460 Hz, the differenced one above).
    #[inline]
    pub fn next(&mut self, sr: f64) -> (f64, f64) {
        let g = 0.5 * (self.uniform() + self.uniform() + self.uniform() + self.uniform());
        let k = 1.0 - libm::exp(-2.0 * PI * NOISE_LP_HZ / sr);
        self.lp += k * (g - self.lp);
        let d = (self.lp - self.prev) / k;
        self.prev = self.lp;
        (self.lp, d)
    }
}

// MARK: the parallel branch

/// A consonant's frication (or burst) in Klatt's parallel branch: the amplitude of each of
/// F2..F6 and of the bypass (linear, from relative dB), and where F6 sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frication {
    /// A2..A6.
    pub a: [f64; 5],
    /// The bypass (flat noise, gently low-passed: the weak, diffuse f and th).
    pub ab: f64,
    /// F6 and its bandwidth, Hz.
    pub f6: f64,
    pub b6: f64,
}

/// Off: a branch that takes no part.
const OFF: f64 = -99.0;

/// A table row in relative dB (`OFF`: silent).
#[allow(clippy::too_many_arguments)]
fn fr(a2: f64, a3: f64, a4: f64, a5: f64, a6: f64, ab: f64, f6: f64, b6: f64) -> Frication {
    let g = |x: f64| if x <= OFF { 0.0 } else { libm::pow(10.0, x / 20.0) };
    Frication {
        a: [g(a2), g(a3), g(a4), g(a5), g(a6)],
        ab: g(ab),
        f6,
        b6,
    }
}

impl Frication {
    /// The fricative noise of `o` (None for a consonant without one), after Klatt (1980)
    /// Table III, F6 retuned for 48 kHz.
    pub fn fricative(o: Onset) -> Option<Frication> {
        Some(match o {
            // /s z/: A6 alone, a narrow band near 6.5 kHz (4.5-8.5 kHz at -6 dB), a little F5 under it
            Onset::S | Onset::Z => fr(OFF, OFF, OFF, -12.0, 0.0, OFF, 6500.0, 1700.0),
            // /ʃ ʒ/ (and the affricates' noise): A3 57, A4 48, A5 48, A6 46 dB
            // (+6 dB on the row: its narrower band must still sit ~12 dB under the vowel, as /s/'s does)
            Onset::Sh | Onset::Zh | Onset::Ch | Onset::Jh => {
                fr(OFF, 6.0, -3.0, -3.0, -6.0, OFF, 6000.0, 2000.0)
            }
            // /f v/: the bypass, weak and flat, and a little A6
            Onset::F | Onset::V => fr(OFF, OFF, OFF, OFF, -12.0, 0.0, 7500.0, 2500.0),
            // /θ ð/: A6 28 under the bypass's 48: mostly the bypass (+4 dB: Jongman's /θ/ is 18 under its vowel)
            Onset::Th | Onset::Dh => fr(OFF, OFF, OFF, OFF, -16.0, 4.0, 7000.0, 2500.0),
            _ => return None,
        })
    }

    /// The release burst of a stop or an affricate `o` (None for one without), by place:
    /// labials diffuse (the bypass), alveolars high (A5, A6), velars compact around F2-F3.
    pub fn burst(o: Onset) -> Option<Frication> {
        Some(match o {
            Onset::P | Onset::B => fr(-10.0, OFF, OFF, OFF, OFF, 0.0, 6000.0, 2000.0),
            Onset::T | Onset::D | Onset::Ch | Onset::Jh => {
                fr(OFF, OFF, -6.0, 0.0, -4.0, OFF, 4400.0, 1400.0)
            }
            Onset::K | Onset::G | Onset::Ng => fr(-3.0, 0.0, -10.0, OFF, OFF, OFF, 6000.0, 2000.0),
            _ => return None,
        })
    }
}

// MARK: pitch and formants

/// A sung note's pitch on its way to the note: an offset in cents that a spring-damper pulls
/// to 0 (Saitou et al. 2007), plus a delayed, slightly wandering vibrato.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "transfer", derive(serde::Serialize, serde::Deserialize))]
pub struct PitchSpring {
    /// Cents off the note, and how fast that is changing (cents/s).
    pub c: f64,
    pub v: f64,
}

impl PitchSpring {
    /// Start `c0` cents off (the last note's pitch, or a scoop from below).
    pub fn start(&mut self, c0: f64) {
        self.c = c0;
        self.v = 0.0;
    }

    /// Advance `dt` seconds toward 0 with natural frequency `hz` and damping `zeta` (semi-
    /// implicit Euler; stable while 2π hz dt < 1). `hz` 0: no transition, on the note at once.
    #[inline]
    pub fn step(&mut self, hz: f64, zeta: f64, dt: f64) -> f64 {
        if hz <= 0.0 {
            self.c = 0.0;
            self.v = 0.0;
            return 0.0;
        }
        let w = 2.0 * PI * hz;
        let a = -w * w * self.c - 2.0 * zeta.clamp(0.05, 2.0) * w * self.v;
        self.v += a * dt;
        self.c += self.v * dt;
        if libm::fabs(self.c) < 0.01 && libm::fabs(self.v) < 0.1 {
            self.c = 0.0;
            self.v = 0.0;
        }
        self.c
    }
}

/// A smooth maximum of `a` and `b` (Hz), softness `k` (1/Hz): `max` once they are far apart.
#[inline]
pub fn smooth_max(a: f64, b: f64, k: f64) -> f64 {
    let m = if a > b { a } else { b };
    let d = libm::fabs(a - b);
    if k * d > 30.0 {
        m
    } else {
        m + libm::log(1.0 + libm::exp(-k * d)) / k
    }
}

/// F1 (and F2 and the first bandwidth) for a note at `f0`: F1 kept `margin` Hz above F0, as a
/// singer's jaw keeps it on a high note; F2 kept clear of the moved F1; B1 widened at high F0 so
/// one harmonic landing on F1 does not ring out alone. `margin` 0: off, the vowel's own.
#[inline]
pub fn track_f1(f1: f64, f2: f64, b1: f64, f0: f64, margin: f64) -> (f64, f64, f64) {
    if margin <= 0.0 || f0 < 150.0 {
        return (f1, f2, b1);
    }
    let t1 = smooth_max(f1, f0 + margin, 0.035).min(1150.0_f64.max(f1));
    let t2 = f2.max(t1 + 250.0);
    let tb = if f0 > 220.0 { b1.max(0.16 * f0) } else { b1 };
    (t1, t2, tb)
}

// MARK: the tract's losses

/// The tract's damping strengths ([`VoiceParams::tract_damping`](super::formant::VoiceParams)):
/// light, medium (the Klatt presets'), heavy. 0 is Klatt's 1980 bandwidths as they stand.
pub const DAMPING_LIGHT: f64 = 0.35;
pub const DAMPING_MEDIUM: f64 = 0.7;
pub const DAMPING_HEAVY: f64 = 1.2;

/// How much of `tract_damping` each formant takes, F1..F5: a tract's losses grow with frequency
/// (wall vibration below 1 kHz, then viscosity, heat conduction and radiation above), so measured
/// bandwidths do too: F1 ~50-100 Hz with the glottis closed, F3 ~150-250, F4 and F5 ~250-500
/// (Hawks & Miller 1995; Fant 1972). Klatt's defaults sit at the narrow end of each.
const LOSS: [f64; 5] = [0.35, 0.6, 1.0, 1.0, 1.2];
/// F2, and F3 and up, are kept at least this × damping × F0 wide: once the harmonics are further
/// apart than a formant is wide, the one harmonic on its peak stands out alone and whistles.
const LOSS_F0: [f64; 2] = [0.4, 0.8];
/// How much wider again a formant gets as the voice closes on a coda (× damping × closure).
const LOSS_CLOSING: f64 = 2.0;
/// F1's extra width while the glottis is open, Hz × damping: the subglottal tract's losses
/// through the open glottis (Klatt & Klatt 1990's open-phase B1; Fant's source-tract
/// interaction). It is what kills F1's ring within each period.
pub const OPEN_B1_HZ: f64 = 180.0;

/// Formant `k`'s (0: F1) bandwidth `bw` with damping `d` at pitch `f0`, the voice `closing`
/// (0..1) into a coda. `d` 0: `bw` exactly.
#[inline]
pub fn damped_bw(k: usize, bw: f64, f0: f64, d: f64, closing: f64) -> f64 {
    if d <= 0.0 {
        return bw;
    }
    let mut b = bw * (1.0 + d * LOSS[k.min(LOSS.len() - 1)]);
    if k >= 1 {
        b = b.max(d * LOSS_F0[k.min(2) - 1] * f0);
    }
    b * (1.0 + LOSS_CLOSING * d * closing)
}

/// The level the damping takes from a vowel at pitch `f0`, given back (1 at `d` 0): wider
/// formants pass less of the harmonics near their peaks, and more so on a high note, where the
/// floor on F2 and up widens them most. Fitted to the Klatt presets' "a" at E4 and "ee" at A5
/// (`examples/klatt_ring.rs --sweep`), so damping changes the ring and not the loudness.
#[inline]
pub fn damping_makeup(d: f64, f0: f64) -> f64 {
    if d <= 0.0 {
        return 1.0;
    }
    libm::pow(10.0, d * (0.3 + 2.8 * f0.clamp(0.0, 1500.0) * 0.001) / 20.0)
}

/// F1's bandwidth while the glottis is open. `lifted` is the vowel's own F1 over where F1
/// tracking has put it (1: not lifted): on a high note F1 is tuned onto the first harmonic on
/// purpose (that is what makes it carry), so the open phase's extra loss fades out with the lift
/// and the high note keeps its level.
#[inline]
pub fn open_b1(b1: f64, d: f64, lifted: f64) -> f64 {
    b1 + d.max(0.0) * OPEN_B1_HZ * lifted.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_lf_cycle_has_no_net_flow_and_peaks_at_minus_one_on_closing() {
        for rd in [0.3, 0.6, 1.0, 1.5, 2.2, 2.7] {
            let s = LfShape::new(rd, 0.0);
            let n = 20_000;
            let mean: f64 = (0..n).map(|i| s.at((i as f64 + 0.5) / n as f64)).sum::<f64>() / n as f64;
            assert!(mean.abs() < 2e-3, "rd {rd}: mean {mean}");
            assert!((s.at(s.te()) + 1.0).abs() < 1e-6, "rd {rd}: {}", s.at(s.te()));
            // continuous at both ends of the cycle
            assert!(s.at(0.0).abs() < 1e-9 && s.at(0.999_999).abs() < 1e-3, "rd {rd}");
            let lo = (0..n).map(|i| s.at(i as f64 / n as f64)).fold(f64::MAX, f64::min);
            assert!((lo + 1.0).abs() < 0.02, "rd {rd}: min {lo}");
        }
    }

    #[test]
    fn a_tenser_voice_is_brighter() {
        // the share of the cycle's energy in its 10th-30th harmonics falls as Rd rises
        let hf = |rd: f64| {
            let s = LfShape::new(rd, 0.0);
            let n = 4096;
            let x: alloc::vec::Vec<f64> = (0..n).map(|i| s.at(i as f64 / n as f64)).collect();
            let mut hi = 0.0;
            let mut all = 0.0;
            for h in 1..60 {
                let (mut re, mut im) = (0.0, 0.0);
                for (i, v) in x.iter().enumerate() {
                    let w = 2.0 * PI * h as f64 * i as f64 / n as f64;
                    re += v * libm::cos(w);
                    im += v * libm::sin(w);
                }
                let e = re * re + im * im;
                all += e;
                if h >= 10 {
                    hi += e;
                }
            }
            hi / all
        };
        let (a, b, c) = (hf(0.4), hf(1.0), hf(2.4));
        assert!(a > b && b > c, "{a} {b} {c}");
    }

    #[test]
    fn the_pitch_spring_overshoots_a_little_and_settles() {
        let mut p = PitchSpring::default();
        p.start(-200.0);
        let dt = 32.0 / 48_000.0;
        let mut peak: f64 = -200.0;
        for _ in 0..(0.3 / dt) as usize {
            peak = peak.max(p.step(7.0, 0.55, dt));
        }
        assert!(peak > 5.0 && peak < 60.0, "overshoot {peak}");
        assert!(p.c.abs() < 5.0, "settled at {}", p.c);
        let mut q = PitchSpring::default();
        q.start(-200.0);
        assert_eq!(q.step(0.0, 0.5, dt), 0.0);
    }

    #[test]
    fn f1_stays_above_a_high_note() {
        let (f1, f2, b1) = track_f1(310.0, 870.0, 60.0, 600.0, 40.0);
        assert!(f1 >= 640.0 && f2 >= f1 + 250.0 && b1 >= 96.0, "{f1} {f2} {b1}");
        assert_eq!(track_f1(310.0, 870.0, 60.0, 600.0, 0.0), (310.0, 870.0, 60.0));
        let (low, _, _) = track_f1(730.0, 1090.0, 60.0, 130.0, 40.0);
        assert_eq!(low, 730.0);
    }

    #[test]
    fn damping_widens_the_high_formants_most_and_none_at_zero() {
        for k in 0..5 {
            assert_eq!(damped_bw(k, 130.0, 330.0, 0.0, 0.0), 130.0);
            assert_eq!(damped_bw(k, 130.0, 330.0, 0.0, 1.0), 130.0);
        }
        assert_eq!(open_b1(80.0, 0.0, 1.0), 80.0);
        assert_eq!(damping_makeup(0.0, 440.0), 1.0);
        let d = DAMPING_MEDIUM;
        // relative widening grows from F1 to F5
        let r: alloc::vec::Vec<f64> = (0..5).map(|k| damped_bw(k, 100.0, 110.0, d, 0.0) / 100.0).collect();
        assert!(r.windows(2).all(|w| w[1] >= w[0]) && r[4] > r[0], "{r:?}");
        // a high note's harmonics further apart than a formant: F3 is kept at least 0.8 d F0 wide
        assert!(damped_bw(2, 130.0, 880.0, d, 0.0) >= 0.8 * d * 880.0 - 1e-9);
        // closing on a coda widens it again; an open glottis widens F1, less once F1 is lifted
        assert!(damped_bw(2, 130.0, 330.0, d, 1.0) > 2.0 * damped_bw(2, 130.0, 330.0, d, 0.0));
        assert!(open_b1(80.0, d, 1.0) > open_b1(80.0, d, 0.3) && open_b1(80.0, d, 0.3) > 80.0);
        assert!(DAMPING_LIGHT < DAMPING_MEDIUM && DAMPING_MEDIUM < DAMPING_HEAVY);
    }

    #[test]
    fn the_noise_is_deterministic_and_bounded() {
        let mut a = KlattNoise::new(9);
        let mut b = KlattNoise::new(9);
        let mut e = 0.0;
        for _ in 0..48_000 {
            let (x, d) = a.next(48_000.0);
            assert_eq!((x, d), b.next(48_000.0));
            assert!(d.abs() < 40.0);
            e += d * d;
        }
        let rms = (e / 48_000.0f64).sqrt();
        assert!(rms > 0.3 && rms < 1.5, "{rms}");
    }
}
