//! The auto master: a finished sound for a program that sets no master of its own (docs/MASTER-BUS.md, "Auto"). It runs
//! first on the master bus, and is off in the engine's default: a host switches it on for a program.
//!
//! ```text
//! EQ (fixed, by genre)  ->  low end to mono  ->  glue compressor (light)  ->  level rider (slow, bounded)
//! ```
//!
//! - **EQ**: six bands, each moved by what the genre's tracks measure outside their target's tolerance
//!   ([`super::master_targets`]), held to [`EQ_MAX_DB`]. Fixed: it never listens to the track. A genre inside its targets,
//!   and a program with no known genre, gets no EQ at all.
//! - **Low end to mono**: a highpass at 120 Hz (12 dB an octave) on the side signal. A mono mix passes as it is.
//! - **Glue**: the bus's own compressor ([`super::master_bus::GlueComp`]) at [`GLUE`], at most 1.75 dB.
//! - **Rider**: one slow gain toward [`Targets::lufs`](super::master_targets::Targets::lufs), at most [`RIDE_MAX_DB`] either
//!   way, rising by [`RIDE_UP_DB_PER_SECOND`] and falling by [`RIDE_DOWN_DB_PER_SECOND`]. It follows the loudness of the track so far (as if [`PRIOR_SECONDS`] of it had already
//!   played at the target, so it starts at 0 dB), and does not hear a passage more than [`GATE_LU`] under
//!   that. So a level that is off is put right over the track's first half minute, and a breakdown stays down.
//!
//! The EQ and the mono low end are linear, so a stem that replays the mix's gains ([`super::limiter::GainTap`]) gets both
//! itself; the glue's and the rider's gains are recorded with the bus's own. Deterministic: `libm`, f64 state, sample by
//! sample, no clock, so the block size changes nothing. Allocation-free.

use libm::{cos, log10, pow, sin, sqrt};

use super::master_bus::GlueComp;
use super::master_targets::{self as targets, GENRES, MONO_BELOW_HZ};
use crate::musicality::loudness::KWeighting;

/// What the stage makes of a track. Bump it with any change to the sound (this file or the targets): a host that keeps
/// rendered audio keys it by this.
pub const AUTO_VERSION: &str = "am1";
/// The most an EQ band moves, dB.
pub const EQ_MAX_DB: f64 = 3.0;
/// The glue's amount ([`GlueComp`]).
pub const GLUE: f64 = 0.25;
pub const RIDE_MAX_DB: f64 = 6.0;
/// Up slowly (a quiet intro is not lifted into the drop after it), down sooner.
pub const RIDE_UP_DB_PER_SECOND: f64 = 0.25;
pub const RIDE_DOWN_DB_PER_SECOND: f64 = 1.0;
pub const PRIOR_SECONDS: f64 = 8.0;
/// The rider's memory: past this the oldest fades out.
pub const MEMORY_SECONDS: f64 = 60.0;
pub const GATE_LU: f64 = 8.0;
/// How long the stage takes to come in, go out, or change its genre while it sounds.
pub const FADE_SECONDS: f64 = 0.05;
/// The rider's step, seconds.
const TICK_SECONDS: f64 = 0.1;

/// Which targets the stage works to: a genre of [`GENRES`], or the broad ones. `Copy`, by index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoProfile(u8);

impl AutoProfile {
    /// No known genre.
    pub const BROAD: AutoProfile = AutoProfile(0);

    /// The profile a word names: a genre, or `on` / `broad`.
    pub fn named(word: &str) -> Option<AutoProfile> {
        if word.eq_ignore_ascii_case("on") || word.eq_ignore_ascii_case("broad") {
            return Some(Self::BROAD);
        }
        GENRES.iter().position(|g| g.name.eq_ignore_ascii_case(word)).map(|i| AutoProfile(i as u8 + 1))
    }

    /// The genre, when it is one.
    pub fn genre(self) -> Option<&'static targets::Genre> {
        (self.0 as usize).checked_sub(1).and_then(|i| GENRES.get(i))
    }

    /// The word that names it: the genre, or `on`.
    pub fn word(self) -> &'static str {
        self.genre().map_or("on", |g| g.name)
    }

    /// The EQ, dB a band.
    pub fn eq_db(self) -> [f64; 6] {
        self.genre().map_or([0.0; 6], eq_for)
    }

    fn lufs(self) -> f64 {
        self.genre().map_or(targets::BROAD, |g| g.targets).lufs
    }
}

/// What brings the tracks of a genre inside its targets, dB a band.
fn eq_for(g: &targets::Genre) -> [f64; 6] {
    core::array::from_fn(|b| 0.0 - g.targets.outside(b, g.made[b]).clamp(-EQ_MAX_DB, EQ_MAX_DB))
}

/// A second-order section, both channels.
#[derive(Clone, Copy, Debug, Default)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
    s: [[f64; 2]; 2],
}

#[derive(Clone, Copy)]
enum Shape {
    LowShelf,
    Peak(f64),
    HighShelf,
    /// Second-order Butterworth.
    Highpass,
}

impl Section {
    /// The RBJ cookbook's shelf or peak at `hz`, `db` up.
    fn eq(shape: Shape, hz: f64, db: f64, sr: f64) -> Section {
        let a = pow(10.0, db / 40.0);
        let w = 2.0 * core::f64::consts::PI * hz.min(0.45 * sr) / sr;
        let (c, s) = (cos(w), sin(w));
        let (b, d) = match shape {
            Shape::Peak(q) => {
                let al = s / (2.0 * q);
                ([1.0 + al * a, -2.0 * c, 1.0 - al * a], [1.0 + al / a, -2.0 * c, 1.0 - al / a])
            }
            Shape::Highpass => {
                let al = s * core::f64::consts::FRAC_1_SQRT_2;
                ([0.5 * (1.0 + c), -(1.0 + c), 0.5 * (1.0 + c)], [1.0 + al, -2.0 * c, 1.0 - al])
            }
            Shape::LowShelf | Shape::HighShelf => {
                let al = 2.0 * sqrt(a) * s / (2.0 * core::f64::consts::FRAC_1_SQRT_2);
                let k = if matches!(shape, Shape::LowShelf) { 1.0 } else { -1.0 };
                let (p, m) = (a + 1.0, a - 1.0);
                (
                    [a * (p - k * m * c + al), 2.0 * k * a * (m - k * p * c), a * (p - k * m * c - al)],
                    [p + k * m * c + al, -2.0 * k * (m + k * p * c), p + k * m * c - al],
                )
            }
        };
        Section { b: [b[0] / d[0], b[1] / d[0], b[2] / d[0]], a: [d[1] / d[0], d[2] / d[0]], s: [[0.0; 2]; 2] }
    }

    #[inline]
    fn run(&mut self, ch: usize, x: f64) -> f64 {
        let s = &mut self.s[ch];
        let y = self.b[0] * x + s[0];
        s[0] = self.b[1] * x - self.a[0] * y + s[1];
        s[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The stage ([module docs](self)).
#[derive(Clone, Debug)]
pub struct AutoMaster {
    sr: f64,
    /// What the program asked for.
    profile: Option<AutoProfile>,
    /// The listener's switch: the stage steps aside, and the rider goes on listening so it is right when it comes back.
    bypass: bool,
    /// What the linear half should run, and what it is running (they differ while the old one fades out).
    want: Option<AutoProfile>,
    now: Option<AutoProfile>,
    /// The linear half's share of the output, 0..1, in even steps.
    wet: f64,
    step: f64,
    eq: [Section; 6],
    /// Which sections move anything.
    eq_on: [bool; 6],
    /// The side's highpass at the mono corner.
    side: Section,
    glue: GlueComp,
    ride_on: bool,
    kw: [KWeighting; 2],
    tick: usize,
    acc: f64,
    count: usize,
    /// The last 3 s of ticks: the passage now.
    ring: [f64; 30],
    ring_at: usize,
    filled: usize,
    /// The track so far: its mean square, over this many ticks.
    mean: f64,
    weight: f64,
    /// The gain the rider wants, and the one it is given ([`AutoMaster::aim`]).
    ridden_db: f64,
    goal_db: f64,
    /// The most it moves in a frame, up and down.
    slew: (f64, f64),
    /// The next goal is reached over [`FADE_SECONDS`], not ridden to (a new track, or the listener's switch).
    jump: usize,
    /// The rider's gain now, dB.
    pub ride_db: f64,
}

fn mean_square(lufs: f64) -> f64 {
    pow(10.0, (lufs + 0.691) / 10.0)
}

fn lufs_of(ms: f64) -> f64 {
    -0.691 + 10.0 * log10(ms.max(1e-30))
}

impl AutoMaster {
    pub fn new(sr: f64) -> AutoMaster {
        AutoMaster {
            sr,
            profile: None,
            bypass: false,
            want: None,
            now: None,
            wet: 0.0,
            step: 1.0 / (FADE_SECONDS * sr).max(1.0),
            eq: [Section::default(); 6],
            eq_on: [false; 6],
            side: Section::eq(Shape::Highpass, MONO_BELOW_HZ, 0.0, sr),
            glue: GlueComp::new(sr),
            ride_on: false,
            kw: [KWeighting::new(sr), KWeighting::new(sr)],
            tick: ((TICK_SECONDS * sr) as usize).max(1),
            acc: 0.0,
            count: 0,
            ring: [0.0; 30],
            ring_at: 0,
            filled: 0,
            mean: 0.0,
            weight: 0.0,
            ridden_db: 0.0,
            goal_db: 0.0,
            slew: (RIDE_UP_DB_PER_SECOND / sr, RIDE_DOWN_DB_PER_SECOND / sr),
            jump: 0,
            ride_db: 0.0,
        }
    }

    /// Work to `profile` (None: off). `glue` and `ride` false leave that half to the program's own `comp` or `loudness`;
    /// `bypass` is the listener's switch.
    pub fn set(&mut self, profile: Option<AutoProfile>, glue: bool, ride: bool, bypass: bool) {
        self.want = if bypass { None } else { profile };
        self.glue.set(if self.want.is_some() && glue { GLUE } else { 0.0 });
        let ride = profile.is_some() && ride;
        if bypass != self.bypass {
            self.jump = self.fade_frames();
        }
        self.profile = profile;
        self.bypass = bypass;
        if ride && !self.ride_on {
            self.restart();
        }
        self.ride_on = ride;
        if !ride {
            self.ridden_db = 0.0;
        }
        self.aim();
        if self.wet == 0.0 && self.now != self.want {
            self.take();
        }
    }

    fn fade_frames(&self) -> usize {
        ((FADE_SECONDS * self.sr) as usize).max(1)
    }

    /// Where the gain is going: the rider's own, or nothing while the listener has it off.
    fn aim(&mut self) {
        self.goal_db = if self.bypass { 0.0 } else { self.ridden_db };
    }

    /// A track begins: the rider forgets the one before it.
    pub fn restart(&mut self) {
        self.mean = mean_square(self.profile.unwrap_or_default().lufs());
        self.weight = PRIOR_SECONDS / TICK_SECONDS;
        self.ring = [0.0; 30];
        self.ring_at = 0;
        self.filled = 0;
        self.acc = 0.0;
        self.count = 0;
        self.ridden_db = 0.0;
        self.jump = self.fade_frames();
        self.aim();
    }

    /// The profile asked for is the one that runs, from silence.
    fn take(&mut self) {
        self.now = self.want;
        self.side.s = [[0.0; 2]; 2];
        let db = self.now.map_or([0.0; 6], AutoProfile::eq_db);
        let shapes = [
            (Shape::LowShelf, 60.0),
            (Shape::Peak(0.7), 122.0),
            (Shape::Peak(1.4), 354.0),
            (Shape::Peak(0.7), 1000.0),
            (Shape::Peak(0.8), 3464.0),
            (Shape::HighShelf, 6000.0),
        ];
        for (i, (shape, hz)) in shapes.into_iter().enumerate() {
            self.eq_on[i] = db[i] != 0.0 && hz < 0.45 * self.sr;
            self.eq[i] = Section::eq(shape, hz, db[i], self.sr);
        }
    }

    /// Before the first frame: nothing to fade from.
    pub(crate) fn settle(&mut self) {
        self.take();
        self.wet = if self.now.is_some() { 1.0 } else { 0.0 };
        self.ride_db = self.goal_db;
        self.jump = 0;
        self.glue.settle();
    }

    /// It would change no sample.
    pub fn idle(&self) -> bool {
        self.want.is_none() && self.wet == 0.0 && self.glue.idle() && !self.ride_on && self.ride_db == 0.0
    }

    /// The reduction the glue makes now, dB.
    pub fn glue_db(&self) -> f64 {
        self.glue.gr_db
    }

    /// The EQ and the mono low end: what a replaying stem runs too.
    pub(crate) fn linear(&mut self, l: &mut [f32], r: &mut [f32]) {
        if self.want.is_none() && self.wet == 0.0 {
            return;
        }
        for i in 0..l.len() {
            if self.now != self.want {
                self.wet = (self.wet - self.step).max(0.0);
                if self.wet == 0.0 {
                    self.take();
                }
            } else if self.now.is_some() && self.wet < 1.0 {
                self.wet = (self.wet + self.step).min(1.0);
            }
            if self.now.is_none() {
                continue;
            }
            let (dl, dr) = (l[i] as f64, r[i] as f64);
            let (mut a, mut b) = (dl, dr);
            for (s, on) in self.eq.iter_mut().zip(self.eq_on) {
                if on {
                    a = s.run(0, a);
                    b = s.run(1, b);
                }
            }
            let mid = 0.5 * (a + b);
            let side = self.side.run(0, 0.5 * (a - b));
            a = mid + side;
            b = mid - side;
            l[i] = (dl + self.wet * (a - dl)) as f32;
            r[i] = (dr + self.wet * (b - dr)) as f32;
        }
    }

    /// The glue and the rider; each sample's gain is multiplied into `gains` too.
    pub(crate) fn dynamics(&mut self, l: &mut [f32], r: &mut [f32], gains: &mut [f64]) {
        if !self.glue.idle() {
            self.glue.process(l, r, gains);
        }
        if !self.ride_on && self.ride_db == 0.0 {
            return;
        }
        for i in 0..l.len() {
            if self.ride_on {
                let a = self.kw[0].process(l[i] as f64);
                let b = self.kw[1].process(r[i] as f64);
                self.acc += a * a + b * b;
                self.count += 1;
                if self.count == self.tick {
                    self.hear();
                }
            }
            if self.ride_db != self.goal_db {
                let d = self.goal_db - self.ride_db;
                let slew = if d > 0.0 { self.slew.0 } else { self.slew.1 };
                self.ride_db = if self.jump > 0 {
                    self.ride_db + d / self.jump as f64
                } else if d.abs() <= slew {
                    self.goal_db
                } else {
                    self.ride_db + slew.copysign(d)
                };
            }
            self.jump = self.jump.saturating_sub(1);
            if self.ride_db != 0.0 {
                let g = pow(10.0, self.ride_db / 20.0);
                l[i] = (l[i] as f64 * g) as f32;
                r[i] = (r[i] as f64 * g) as f32;
                gains[i] *= g;
            }
        }
    }

    /// One tick of the rider.
    fn hear(&mut self) {
        let e = self.acc / self.count as f64;
        self.acc = 0.0;
        self.count = 0;
        self.ring[self.ring_at] = e;
        self.ring_at = (self.ring_at + 1) % self.ring.len();
        self.filled = (self.filled + 1).min(self.ring.len());
        let passage = lufs_of(self.ring.iter().take(self.filled).sum::<f64>() / self.filled as f64);
        if passage < -60.0 || passage < lufs_of(self.mean) - GATE_LU {
            return;
        }
        self.weight = (self.weight + 1.0).min(MEMORY_SECONDS / TICK_SECONDS);
        self.mean += (e - self.mean) / self.weight;
        self.ridden_db = (self.profile.unwrap_or_default().lufs() - lufs_of(self.mean)).clamp(-RIDE_MAX_DB, RIDE_MAX_DB);
        self.aim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_names_a_profile_and_the_profile_its_word() {
        for g in GENRES {
            assert_eq!(AutoProfile::named(g.name).unwrap().word(), g.name);
        }
        assert_eq!(AutoProfile::named("on"), Some(AutoProfile::BROAD));
        assert_eq!(AutoProfile::BROAD.word(), "on");
        assert_eq!(AutoProfile::named("polka"), None);
        assert_eq!(AutoProfile::BROAD.eq_db(), [0.0; 6]);
    }

    #[test]
    fn the_eq_brings_a_genre_inside_its_targets_and_never_moves_more_than_its_bound() {
        // what the generator makes now is inside; what it made before (gen@7's acid and trap), and a genre far out, are not
        let was = |name: &str, made: [f64; 6]| targets::Genre { made, ..*targets::genre(name).unwrap() };
        let old = [was("acid", [-5.2, -5.3, -7.1, -8.3, -13.3, -17.3]), was("trap", [-3.4, -3.8, -11.3, -14.0, -20.6, -21.9]), was("house", [0.0, 0.0, 0.0, 0.0, 0.0, -60.0])];
        for g in &old {
            assert!(eq_for(g).iter().any(|e| *e != 0.0), "{}", g.name);
        }
        for g in GENRES.iter().chain(&old) {
            let eq = eq_for(g);
            for b in 0..6 {
                let was = g.targets.outside(b, g.made[b]);
                assert!(eq[b].abs() <= EQ_MAX_DB, "{} band {b}: {}", g.name, eq[b]);
                assert!(eq[b] * was <= 0.0, "{} band {b} moves the wrong way", g.name);
                if was.abs() <= EQ_MAX_DB {
                    assert!(g.targets.outside(b, g.made[b] + eq[b]).abs() < 1e-9, "{} band {b}", g.name);
                }
            }
        }
    }

    /// The response of one section at `hz`, dB.
    fn response(mut s: Section, hz: f64, sr: f64) -> f64 {
        let n = sr as usize;
        let mut e = 0.0;
        for i in 0..2 * n {
            let y = s.run(0, sin(2.0 * core::f64::consts::PI * hz * i as f64 / sr));
            if i >= n {
                e += y * y;
            }
        }
        10.0 * log10(2.0 * e / n as f64)
    }

    #[test]
    fn the_filters_do_what_their_names_say() {
        let sr = 48000.0;
        let near = |a: f64, b: f64| assert!((a - b).abs() < 0.15, "{a} for {b}");
        near(response(Section::eq(Shape::LowShelf, 60.0, 3.0, sr), 10.0, sr), 3.0);
        near(response(Section::eq(Shape::LowShelf, 60.0, 3.0, sr), 2000.0, sr), 0.0);
        near(response(Section::eq(Shape::HighShelf, 6000.0, -3.0, sr), 20000.0, sr), -3.0);
        near(response(Section::eq(Shape::HighShelf, 6000.0, -3.0, sr), 100.0, sr), 0.0);
        near(response(Section::eq(Shape::Peak(1.4), 354.0, -2.0, sr), 354.0, sr), -2.0);
        near(response(Section::eq(Shape::Peak(1.4), 354.0, -2.0, sr), 20.0, sr), 0.0);
        near(response(Section::eq(Shape::Highpass, 120.0, 0.0, sr), 2000.0, sr), 0.0);
        assert!(response(Section::eq(Shape::Highpass, 120.0, 0.0, sr), 40.0, sr) < -18.0);
    }
}
