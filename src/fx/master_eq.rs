//! The master bus's EQ: `low`, `mid` and `high`, dB, as a program writes them for the whole mix (docs/MASTER-BUS.md, "EQ").
//!
//! The bands, their range and their filters are the listener's EQ's ([`super::listener_eq`]): a low shelf at 250 Hz, a peak at
//! 1 kHz (1.5 octaves), a high shelf at 4 kHz, ±[`MAX_DB`] each. So a value written in a program is the filter of the same
//! slider. It sits where the listener's does too, after everything that reacts to level (the auto master, the compressor, the
//! loudness stage) and before the bus's true-peak limiter: nothing on the bus hears it and turns it back.
//!
//! At 0 dB a band is no filter at all: with all three there the stage is skipped, and no sample changes. A new value is glided
//! to at [`GLIDE_DB_PER_SECOND`], in steps counted in frames from the first one, so the block size changes nothing. Linear, so
//! a stem that replays the mix's gains gets it as the mix did.

use super::listener_eq::{Knob, CHUNK, GLIDE_DB_PER_SECOND};

pub use super::listener_eq::MAX_DB;

/// The stage ([module docs](self)).
#[derive(Clone, Debug)]
pub struct MasterEq {
    sr: f64,
    want: [f64; 3],
    knobs: [Knob; 3],
    /// Frames until the next step of a glide.
    left: usize,
}

impl MasterEq {
    pub fn new(sr: f64) -> MasterEq {
        MasterEq { sr, want: [0.0; 3], knobs: [Knob::FLAT; 3], left: 0 }
    }

    /// `[low, mid, high]`, dB: they glide there.
    pub fn set(&mut self, db: [f64; 3]) {
        if self.idle() {
            self.left = 0; // the glide starts on the next frame, however long the stage has been out
        }
        self.want = db.map(|x| if x.is_finite() { x.clamp(-MAX_DB, MAX_DB) } else { 0.0 });
    }

    /// At their gains now (before the first frame: nothing to glide from).
    pub(crate) fn settle(&mut self) {
        for (i, k) in self.knobs.iter_mut().enumerate() {
            k.to(i, self.want[i], self.sr);
            k.z = [[0.0; 2]; 2];
        }
    }

    /// Flat, and nothing left in the filters: it would change no sample.
    pub fn idle(&self) -> bool {
        self.want == [0.0; 3] && self.knobs.iter().all(|k| k.db == 0.0 && k.z == [[0.0; 2]; 2])
    }

    /// In place. Real-time safe.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let step = GLIDE_DB_PER_SECOND * CHUNK as f64 / self.sr;
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            if self.left == 0 {
                self.left = CHUNK;
                for (i, k) in self.knobs.iter_mut().enumerate() {
                    let d = self.want[i] - k.db;
                    if d != 0.0 {
                        // (the last step lands on the value itself)
                        k.to(i, if d.abs() <= step { self.want[i] } else { k.db + d.clamp(-step, step) }, self.sr);
                    }
                }
            }
            self.left -= 1;
            let y = self.knobs.iter_mut().fold([*l as f64, *r as f64], |[a, b], k| [k.run(0, a), k.run(1, b)]);
            // (a sample that is not a number must not stay in the filters)
            if y[0].is_finite() && y[1].is_finite() {
                (*l, *r) = (y[0] as f32, y[1] as f32);
            } else {
                self.knobs.iter_mut().for_each(|k| k.z = [[0.0; 2]; 2]);
                (*l, *r) = (0.0, 0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::listener_eq::{ListenerEq, ListenerEqSettings};
    use alloc::vec::Vec;

    const SR: f64 = 48_000.0;

    fn noise(n: usize, seed: u64, gain: f32) -> Vec<f32> {
        let mut s = seed | 1;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) as f32 * gain
            })
            .collect()
    }

    fn sine(n: usize, hz: f64, amp: f64) -> Vec<f32> {
        (0..n).map(|i| (amp * libm::sin(core::f64::consts::TAU * hz * i as f64 / SR)) as f32).collect()
    }

    fn eq(db: [f64; 3]) -> MasterEq {
        let mut e = MasterEq::new(SR);
        e.set(db);
        e.settle();
        e
    }

    /// The gain at `hz`, dB.
    fn gain(db: [f64; 3], hz: f64) -> f64 {
        let x = sine(48_000, hz, 0.05);
        let (mut l, mut r) = (x.clone(), x.clone());
        eq(db).process(&mut l, &mut r);
        let ms = |v: &[f32]| v[24_000..].iter().map(|a| (*a as f64) * (*a as f64)).sum::<f64>();
        10.0 * libm::log10(ms(&l) / ms(&x))
    }

    #[test]
    fn each_band_moves_its_own_part() {
        for v in [-9.0, -3.0, 4.5, 9.0] {
            assert!((gain([v, 0.0, 0.0], 40.0) - v).abs() < 0.2, "low {v}: {}", gain([v, 0.0, 0.0], 40.0));
            assert!((gain([0.0, v, 0.0], 1000.0) - v).abs() < 0.05, "mid {v}");
            assert!((gain([0.0, 0.0, v], 15_000.0) - v).abs() < 0.3, "high {v}: {}", gain([0.0, 0.0, v], 15_000.0));
            assert!(gain([v, 0.0, 0.0], 5000.0).abs() < 0.1 && gain([0.0, 0.0, v], 150.0).abs() < 0.1);
        }
    }

    /// A value written in a program is the listener's slider: the same filters, sample for sample, where neither limiter works.
    #[test]
    fn it_is_the_listeners_filter() {
        let (l, r) = (noise(24_000, 3, 0.02), noise(24_000, 5, 0.02));
        let db = [6.0, -4.5, 3.5];
        let (mut a, mut b) = (l.clone(), r.clone());
        eq(db).process(&mut a, &mut b);
        let mut ear = ListenerEq::new(SR);
        ear.restart(ListenerEqSettings::new(db[0], db[1], db[2]));
        let late = ear.latency_samples();
        let (mut c, mut d) = (l, r);
        ear.process(&mut c, &mut d);
        assert_eq!(c[late..], a[..24_000 - late]);
        assert_eq!(d[late..], b[..24_000 - late]);
    }

    #[test]
    fn flat_is_idle_and_back_at_flat_it_is_transparent() {
        let mut e = MasterEq::new(SR);
        assert!(e.idle());
        let x = noise(9600, 9, 0.5);
        let (mut l, mut r) = (x.clone(), x.clone());
        e.set([9.0, -9.0, 9.0]);
        assert!(!e.idle());
        e.process(&mut l, &mut r);
        e.set([0.0; 3]);
        let (mut l, mut r) = (x.clone(), x.clone());
        e.process(&mut l, &mut r);
        assert!(e.idle());
        // (9 dB at 150 dB a second is 60 ms: from there on it is the sound as it came)
        assert_eq!(l[3200..], x[3200..]);
    }

    #[test]
    fn the_block_size_changes_nothing_while_it_glides() {
        let x = noise(48_000, 11, 0.3);
        let mut outs = Vec::new();
        for block in [16usize, 100, 512, 1000] {
            let mut e = MasterEq::new(SR);
            let (mut l, mut r) = (x.clone(), x.clone());
            for (i, v) in [[0.0; 3], [9.0, 0.0, -9.0], [0.0; 3], [-3.0, 5.0, 0.1]].into_iter().enumerate() {
                e.set(v);
                let (a, b) = (i * 12_000, (i + 1) * 12_000);
                for (l, r) in l[a..b].chunks_mut(block).zip(r[a..b].chunks_mut(block)) {
                    // (as the bus does)
                    if !e.idle() {
                        e.process(l, r);
                    }
                }
            }
            outs.push(l);
        }
        assert!(outs.iter().all(|o| *o == outs[0]));
    }

    #[test]
    fn a_turn_has_no_click() {
        let x = sine(48_000, 100.0, 0.2);
        let step = |v: &[f32]| v.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        let mut e = MasterEq::new(SR);
        let (mut l, mut r) = (x.clone(), x.clone());
        e.process(&mut l[..12_000], &mut r[..12_000]);
        e.set([9.0, 0.0, 0.0]);
        e.process(&mut l[12_000..30_000], &mut r[12_000..30_000]);
        e.set([0.0; 3]);
        e.process(&mut l[30_000..], &mut r[30_000..]);
        // never steeper than the boosted sine itself
        let settled = step(&l[20_000..30_000]);
        assert!(step(&l) <= settled * 1.02, "{} against {settled}", step(&l));
    }

    #[test]
    fn what_is_not_a_number_does_not_stay() {
        let mut e = eq([9.0, 9.0, 9.0]);
        let (mut l, mut r) = (sine(4800, 300.0, 0.1), sine(4800, 300.0, 0.1));
        l[100] = f32::NAN;
        e.process(&mut l, &mut r);
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        assert!(l[2000..].iter().any(|x| x.abs() > 0.05));
        // nor does a gain that is none
        e.set([f64::NAN, 40.0, -40.0]);
        e.settle();
        assert_eq!(e.knobs.map(|k| k.db), [0.0, MAX_DB, -MAX_DB]);
    }
}
