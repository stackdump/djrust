//! The listener's EQ: three knobs (low, mid, high) on what one device plays, and a true-peak
//! limiter after them so a boost cannot clip. It is the listener's, not the program's: it runs on
//! the finished sound, after the master bus and the auto master ([`super::master_auto`]), at the
//! device's output ([`crate::host::audio`]) or a player's. No renderer has one, so no render, stem
//! or measurement can hear it, and nothing before it can react to it.
//!
//! The bands are the deck strip's ([`super::strip`]): a low shelf at 250 Hz, a peak at 1 kHz
//! (1.5 octaves), a high shelf at 4 kHz; ±[`MAX_DB`] each, in steps of 0.1 dB.
//!
//! **Flat is no stage at all.** With every knob at 0 the block is not touched, not even read. The
//! limiter looks ahead ([`ListenerEq::latency_samples`], about 2 ms), so the way in is a fade of
//! [`FADE_SECONDS`] from the sound as it came to the sound through the stage, the knobs then glide,
//! and the way out is the same fade back: no gap and no click either way, and no delay when flat.
//!
//! Real-time safe: everything is allocated in [`ListenerEq::new`].

use core::sync::atomic::{AtomicU32, Ordering};
use libm::round;

use super::limiter::PeakLimiter;
use super::strip::{Coefficients, HIGH_SHELF_HZ, LOW_SHELF_HZ, MID_BANDWIDTH, MID_PEAK_HZ};

/// The most a knob boosts or cuts, dB.
pub const MAX_DB: f64 = 9.0;
/// The fade between the sound as it came and the sound through the stage.
pub const FADE_SECONDS: f64 = 0.02;
/// How fast a knob's gain follows it, dB a second: the whole boost in 60 ms.
pub(crate) const GLIDE_DB_PER_SECOND: f64 = 150.0;
/// Samples between two steps of a gliding gain.
pub(crate) const CHUNK: usize = 16;

/// The knobs, in tenths of a dB, each within ±[`MAX_DB`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListenerEqSettings {
    tenths: [i8; 3],
}

impl ListenerEqSettings {
    pub const FLAT: ListenerEqSettings = ListenerEqSettings { tenths: [0; 3] };

    /// From dB: out of range is the nearest end, not a number is 0.
    pub fn new(low_db: f64, mid_db: f64, high_db: f64) -> ListenerEqSettings {
        let t = |db: f64| {
            if db.is_nan() {
                0
            } else {
                round(db.clamp(-MAX_DB, MAX_DB) * 10.0) as i8
            }
        };
        ListenerEqSettings {
            tenths: [t(low_db), t(mid_db), t(high_db)],
        }
    }

    /// `[low, mid, high]`, dB.
    pub fn db(&self) -> [f64; 3] {
        self.tenths.map(|t| t as f64 / 10.0)
    }

    pub fn is_flat(&self) -> bool {
        self.tenths == [0; 3]
    }
}

/// The knobs, shared between the thread that turns them and the audio thread that reads them.
/// One word, so the three are always from the same turn; no lock.
#[derive(Debug, Default)]
pub struct ListenerEqControl(AtomicU32);

impl ListenerEqControl {
    pub const fn new() -> ListenerEqControl {
        ListenerEqControl(AtomicU32::new(0))
    }

    pub fn set(&self, s: ListenerEqSettings) {
        let [l, m, h] = s.tenths.map(|t| t as u8);
        self.0
            .store(u32::from_le_bytes([l, m, h, 0]), Ordering::Relaxed);
    }

    pub fn get(&self) -> ListenerEqSettings {
        let [l, m, h, _] = self.0.load(Ordering::Relaxed).to_le_bytes();
        ListenerEqSettings {
            tenths: [l as i8, m as i8, h as i8],
        }
    }
}

/// One knob's filter: its gain now, gliding to where the knob is. The master bus's own EQ
/// ([`super::master_eq`]) runs the same three.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Knob {
    pub(crate) db: f64,
    c: Coefficients,
    pub(crate) z: [[f64; 2]; 2],
}

impl Knob {
    pub(crate) const FLAT: Knob = Knob {
        db: 0.0,
        c: Coefficients::UNITY,
        z: [[0.0; 2]; 2],
    };

    pub(crate) fn to(&mut self, band: usize, db: f64, sr: f64) {
        self.db = db;
        // at 0 dB a band's filter passes its input and holds no state, so off and on are the same
        // sample there: no step
        self.c = if db == 0.0 {
            Coefficients::UNITY
        } else {
            match band {
                0 => Coefficients::shelf(true, LOW_SHELF_HZ, db, sr),
                1 => Coefficients::peak(MID_PEAK_HZ, db, MID_BANDWIDTH, sr),
                _ => Coefficients::shelf(false, HIGH_SHELF_HZ, db, sr),
            }
        };
    }

    #[inline]
    pub(crate) fn run(&mut self, ch: usize, x: f64) -> f64 {
        let (c, z) = (&self.c, &mut self.z[ch]);
        let y = c.b0 * x + z[0];
        z[0] = c.b1 * x - c.a1 * y + z[1];
        z[1] = c.b2 * x - c.a2 * y;
        y
    }
}

/// The stage on one stereo stream.
pub struct ListenerEq {
    sample_rate: f64,
    settings: ListenerEqSettings,
    knobs: [Knob; 3],
    limiter: PeakLimiter,
    /// How much of the output is the stage's: 0 the sound as it came, 1 the stage's alone.
    wet: f64,
    /// Samples the limiter still has to take in before its output is the sound (the fade waits).
    fill: usize,
}

impl ListenerEq {
    /// Flat, out of the way.
    pub fn new(sample_rate: f64) -> ListenerEq {
        ListenerEq {
            sample_rate,
            settings: ListenerEqSettings::FLAT,
            knobs: [Knob::FLAT; 3],
            limiter: PeakLimiter::new(sample_rate),
            wet: 0.0,
            fill: 0,
        }
    }

    /// Turn the knobs; they glide there.
    pub fn set(&mut self, s: ListenerEqSettings) {
        if self.is_idle() && !s.is_flat() {
            self.clear();
        }
        self.settings = s;
    }

    pub fn settings(&self) -> ListenerEqSettings {
        self.settings
    }

    /// A stream starts here (nothing sounded before it): the knobs are where they are set from its
    /// first sample, with no fade and no glide. Also after a seek.
    pub fn restart(&mut self, s: ListenerEqSettings) {
        self.clear();
        self.settings = s;
        if !s.is_flat() {
            for (i, db) in s.db().into_iter().enumerate() {
                self.knobs[i].to(i, db, self.sample_rate);
            }
            self.wet = 1.0;
            self.fill = 0;
        }
    }

    fn clear(&mut self) {
        self.knobs = [Knob::FLAT; 3];
        self.limiter.reset();
        self.wet = 0.0;
        self.fill = self.limiter.lookahead;
    }

    /// Flat and faded out: [`process`](Self::process) leaves the block as it is.
    pub fn is_idle(&self) -> bool {
        self.settings.is_flat() && self.wet == 0.0
    }

    /// How late the sound is while a knob is off its middle (0 when idle).
    pub fn latency_samples(&self) -> usize {
        self.limiter.lookahead
    }

    /// The limiter's gain reduction over the last few samples, dB (0: it is not working).
    pub fn gain_reduction_db(&self) -> f64 {
        if self.is_idle() {
            0.0
        } else {
            self.limiter.gain_reduction_db()
        }
    }

    /// In place, both channels the same length. Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.chunks_mut(CHUNK).zip(right.chunks_mut(CHUNK)) {
            if self.is_idle() {
                return;
            }
            self.chunk(l, r);
        }
    }

    fn chunk(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        let glide = GLIDE_DB_PER_SECOND * n as f64 / self.sample_rate;
        for (i, want) in self.settings.db().into_iter().enumerate() {
            let k = &mut self.knobs[i];
            if k.db != want {
                let d = (want - k.db).clamp(-glide, glide);
                // the last step lands on the knob's own value
                let db = if (want - k.db).abs() <= glide {
                    want
                } else {
                    k.db + d
                };
                k.to(i, db, self.sample_rate);
            }
        }
        let (mut a, mut b) = ([0f32; CHUNK], [0f32; CHUNK]);
        for (ch, (from, to)) in [(&*l, &mut a), (&*r, &mut b)].into_iter().enumerate() {
            for (x, y) in from[..n].iter().zip(to.iter_mut()) {
                *y = self.knobs.iter_mut().fold(*x as f64, |v, k| k.run(ch, v)) as f32;
            }
        }
        // a sample that is not a number must not stay in the filters
        if self
            .knobs
            .iter()
            .any(|k| k.z.iter().flatten().any(|z| !z.is_finite()))
        {
            self.knobs.iter_mut().for_each(|k| k.z = [[0.0; 2]; 2]);
            self.limiter.reset();
            (a, b) = ([0f32; CHUNK], [0f32; CHUNK]);
        }
        self.limiter.process(&mut a[..n], Some(&mut b[..n]), n);
        // out again once the knobs are back at 0: until then the fade would skip part of the glide
        let leaving = self.settings.is_flat() && self.knobs.iter().all(|k| k.db == 0.0);
        let step = 1.0 / (FADE_SECONDS * self.sample_rate);
        for i in 0..n {
            if self.fill > 0 {
                self.fill -= 1;
            } else if leaving {
                self.wet = (self.wet - step).max(0.0);
            } else if self.wet < 1.0 {
                self.wet = (self.wet + step).min(1.0);
            }
            if self.wet >= 1.0 {
                l[i] = a[i];
                r[i] = b[i];
            } else if self.wet > 0.0 {
                let w = self.wet as f32;
                l[i] += w * (a[i] - l[i]);
                r[i] += w * (b[i] - r[i]);
            }
        }
    }

    /// [`process`](Self::process) on frames of `channels` samples: the first two are left and
    /// right, one channel is both, the others are left alone.
    pub fn process_interleaved(&mut self, data: &mut [f32], channels: usize) {
        self.frames(data, channels, |x| x, |y| y);
    }

    /// The same on 16-bit samples (a decoded file). Idle, they are not touched.
    pub fn process_i16(&mut self, data: &mut [i16], channels: usize) {
        self.frames(
            data,
            channels,
            |x| x as f32 / 32_768.0,
            |y| libm::roundf(y * 32_768.0).clamp(-32_768.0, 32_767.0) as i16,
        );
    }

    fn frames<T: Copy>(
        &mut self,
        data: &mut [T],
        channels: usize,
        from: impl Fn(T) -> f32,
        to: impl Fn(f32) -> T,
    ) {
        if channels == 0 {
            return;
        }
        let right = if channels > 1 { 1 } else { 0 };
        for block in data.chunks_mut(CHUNK * channels) {
            if self.is_idle() {
                return;
            }
            let n = block.len() / channels;
            let (mut l, mut r) = ([0f32; CHUNK], [0f32; CHUNK]);
            for (i, f) in block.chunks_exact(channels).enumerate() {
                (l[i], r[i]) = (from(f[0]), from(f[right]));
            }
            self.process(&mut l[..n], &mut r[..n]);
            for (i, f) in block.chunks_exact_mut(channels).enumerate() {
                f[0] = to(l[i]);
                if channels > 1 {
                    f[1] = to(r[i]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::strip::{StripEq, StripKnob};
    use crate::fx::true_peak;
    use alloc::vec::Vec;

    const SR: f64 = 48_000.0;

    /// A loud, busy, stereo signal: noise, a low sine and a click track, peaks near `peak`.
    fn busy(n: usize, peak: f32) -> (Vec<f32>, Vec<f32>) {
        let mut s = 0x2545_f491u32;
        let mut noise = || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s as f32 / u32::MAX as f32 * 2.0 - 1.0
        };
        let mut l = Vec::with_capacity(n);
        let mut r = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / SR;
            let low = libm::sin(t * 60.0 * core::f64::consts::TAU) as f32;
            let click = if i % 6000 < 40 { 1.0 } else { 0.0 };
            l.push(peak * (0.45 * low + 0.25 * noise() + 0.3 * click));
            r.push(peak * (0.45 * low + 0.25 * noise() - 0.3 * click));
        }
        (l, r)
    }

    fn sine(f: f64, n: usize, a: f32) -> Vec<f32> {
        (0..n)
            .map(|i| a * libm::sin(i as f64 / SR * f * core::f64::consts::TAU) as f32)
            .collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn flat_changes_no_bit() {
        let (l, r) = busy(48_000, 1.4); // over full scale, and it is still not this stage's business
        let (mut a, mut b) = (l.clone(), r.clone());
        (a[7], b[9]) = (f32::NAN, -0.0);
        let want: Vec<u32> = a.iter().chain(&b).map(|v| v.to_bits()).collect();
        let mut eq = ListenerEq::new(SR);
        eq.set(ListenerEqSettings::new(0.0, -0.04, 0.04)); // under a tenth of a dB is flat
        eq.process(&mut a, &mut b);
        assert_eq!(
            a.iter().chain(&b).map(|v| v.to_bits()).collect::<Vec<_>>(),
            want
        );
        let mut pcm: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let was = pcm.clone();
        eq.process_i16(&mut pcm, 2);
        assert_eq!(pcm, was);
    }

    #[test]
    fn back_at_flat_the_sound_is_as_it_came_again() {
        let (l, r) = busy(96_000, 0.5);
        let (mut a, mut b) = (l.clone(), r.clone());
        let mut eq = ListenerEq::new(SR);
        eq.set(ListenerEqSettings::new(9.0, -9.0, 4.0));
        eq.process(&mut a[..24_000], &mut b[..24_000]);
        assert!(!eq.is_idle());
        eq.set(ListenerEqSettings::FLAT);
        eq.process(&mut a[24_000..48_000], &mut b[24_000..48_000]);
        assert!(eq.is_idle(), "out of the way within half a second");
        eq.process(&mut a[48_000..], &mut b[48_000..]);
        assert_eq!((&a[48_000..], &b[48_000..]), (&l[48_000..], &r[48_000..]));
        assert_ne!(a[..24_000], l[..24_000]);
    }

    /// The knobs are the deck strip's EQ: the same dB gives the same curve.
    #[test]
    fn the_bands_are_the_strips() {
        for (db, v) in [(-9.0, 0.5 - 9.0 / 48.0), (6.0, 1.0)] {
            for f in [60.0, 250.0, 1_000.0, 4_000.0, 10_000.0] {
                let mut eq = ListenerEq::new(SR);
                eq.restart(ListenerEqSettings::new(db, 0.0, db));
                let (mut a, mut b) = (sine(f, 48_000, 0.05), sine(f, 48_000, 0.05));
                eq.process(&mut a, &mut b);
                let mut strip = StripEq::new(SR);
                strip.set(StripKnob::EqLow, v);
                strip.set(StripKnob::EqHigh, v);
                let got =
                    20.0 * (rms(&a[24_000..]) / rms(&sine(f, 48_000, 0.05)[24_000..])).log10();
                assert!(
                    (got - strip.response_db(f)).abs() < 0.02,
                    "{db} dB at {f} Hz: {got}"
                );
            }
        }
    }

    #[test]
    fn a_boost_stays_under_the_ceiling() {
        for sr in [44_100.0, 48_000.0] {
            for s in [
                [9.0, 9.0, 9.0],
                [9.0, 0.0, 0.0],
                [0.0, 0.0, 9.0],
                [-9.0, 9.0, -9.0],
            ] {
                for peak in [0.3, 1.0, 4.0] {
                    let (mut l, mut r) = busy(96_000, peak);
                    let mut eq = ListenerEq::new(sr);
                    eq.restart(ListenerEqSettings::new(s[0], s[1], s[2]));
                    eq.process(&mut l, &mut r);
                    let tp = true_peak::dbtp(&l, Some(&r));
                    assert!(
                        tp <= PeakLimiter::CEILING_DB,
                        "{s:?} at {peak}, {sr} Hz: {tp:.3} dBTP"
                    );
                }
            }
        }
    }

    /// A knob turned all the way while a tone sounds: no sample steps further than the loudest
    /// tone there steps by itself, and there is no hole.
    #[test]
    fn a_turn_makes_no_click_and_no_gap() {
        for f in [80.0, 440.0, 3_000.0] {
            let (mut l, mut r) = (sine(f, 96_000, 0.1), sine(f, 96_000, 0.1));
            let mut eq = ListenerEq::new(SR);
            let turns = [
                (12_000, [9.0, 9.0, 9.0]),
                (36_000, [-9.0, -9.0, -9.0]),
                (60_000, [9.0, 0.0, 0.0]),
                (72_000, [0.0, 0.0, 0.0]),
            ];
            let mut at = 0;
            for (i, (l, r)) in l.chunks_mut(128).zip(r.chunks_mut(128)).enumerate() {
                if at < turns.len() && i * 128 >= turns[at].0 {
                    let s = turns[at].1;
                    eq.set(ListenerEqSettings::new(s[0], s[1], s[2]));
                    at += 1;
                }
                eq.process(l, r);
            }
            // +9 on all three adds up to at most +13 dB in between the bands
            let loudest = 0.1 * 10f64.powf(13.0 / 20.0);
            let step = loudest * core::f64::consts::TAU * f / SR * 1.05 + 0.1 / (FADE_SECONDS * SR);
            let worst = l
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max) as f64;
            assert!(worst <= step, "{f} Hz: a step of {worst}, at most {step}");
            let quiet = 0.1 * 10f64.powf(-20.0 / 20.0) / 2f64.sqrt();
            let period = (SR / f) as usize * 2;
            for (i, w) in l.chunks_exact(period).enumerate() {
                assert!(rms(w) > quiet * 0.8, "{f} Hz: a hole at {}", i * period);
            }
        }
    }

    #[test]
    fn block_sizes_do_not_matter_where_nothing_glides() {
        let (l, r) = busy(20_000, 0.8);
        let run = |n: usize| {
            let (mut l, mut r) = (l.clone(), r.clone());
            let mut eq = ListenerEq::new(SR);
            eq.restart(ListenerEqSettings::new(6.0, -3.0, 9.0));
            for (l, r) in l.chunks_mut(n).zip(r.chunks_mut(n)) {
                eq.process(l, r);
            }
            (l, r)
        };
        let whole = run(20_000);
        for n in [1, 13, 128, 441] {
            assert!(run(n) == whole, "blocks of {n}");
        }
    }

    #[test]
    fn a_stream_that_starts_has_its_knobs_from_the_first_sample() {
        let mut eq = ListenerEq::new(SR);
        eq.restart(ListenerEqSettings::new(-9.0, -9.0, -9.0));
        let (mut l, mut r) = (sine(100.0, 4_800, 0.5), sine(100.0, 4_800, 0.5));
        eq.process(&mut l, &mut r);
        let late = eq.latency_samples();
        assert!(l[..late].iter().all(|v| *v == 0.0));
        assert!((late as f64) < 0.0025 * SR, "{late} samples late");
        assert!(l.iter().fold(0f32, |m, v| m.max(v.abs())) < 0.25);
    }

    #[test]
    fn not_a_number_does_not_stay() {
        let mut eq = ListenerEq::new(SR);
        eq.restart(ListenerEqSettings::new(9.0, 9.0, 9.0));
        let (mut l, mut r) = busy(48_000, 0.3);
        l[1_000] = f32::NAN;
        r[2_000] = f32::INFINITY;
        eq.process(&mut l, &mut r);
        assert!(l[4_000..].iter().chain(&r[4_000..]).all(|v| v.is_finite()));
        assert!(rms(&l[4_000..]) > 0.01);
    }

    #[test]
    fn frames_of_any_width() {
        let (l, r) = busy(4_800, 0.4);
        let s = ListenerEqSettings::new(9.0, 0.0, -9.0);
        let (mut a, mut b) = (l.clone(), r.clone());
        let mut eq = ListenerEq::new(SR);
        eq.restart(s);
        eq.process(&mut a, &mut b);
        let mut quad: Vec<f32> = l
            .iter()
            .zip(&r)
            .flat_map(|(l, r)| [*l, *r, 0.7, -0.7])
            .collect();
        eq.restart(s);
        eq.process_interleaved(&mut quad, 4);
        for (i, f) in quad.chunks(4).enumerate() {
            assert_eq!(f, [a[i], b[i], 0.7, -0.7]);
        }
        let (mut m1, mut m2) = (l.clone(), l.clone());
        eq.restart(s);
        eq.process(&mut m1, &mut m2);
        let mut mono = l.clone();
        eq.restart(s);
        eq.process_interleaved(&mut mono, 1);
        assert_eq!(mono, m1);
        let mut pcm: Vec<i16> = l
            .iter()
            .zip(&r)
            .flat_map(|(l, r)| [l, r].map(|v| (v * 32_767.0) as i16))
            .collect();
        eq.restart(s);
        eq.process_i16(&mut pcm, 2);
        for (i, f) in pcm.chunks(2).enumerate() {
            assert!((f[0] as f32 / 32_768.0 - a[i]).abs() < 2e-4, "{i}");
        }
    }

    #[test]
    fn the_knobs_are_bounded_and_cross_threads_whole() {
        let c = ListenerEqControl::new();
        assert!(c.get().is_flat());
        for (v, want) in [
            ([-9.0, 4.5, 9.0], [-9.0, 4.5, 9.0]),
            ([-40.0, 0.04, 1e9], [-9.0, 0.0, 9.0]),
            (
                [f64::NAN, f64::INFINITY, f64::NEG_INFINITY],
                [0.0, 9.0, -9.0],
            ),
        ] {
            c.set(ListenerEqSettings::new(v[0], v[1], v[2]));
            assert_eq!(c.get().db(), want);
        }
    }
}
