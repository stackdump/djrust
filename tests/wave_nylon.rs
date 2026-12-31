//! The nylon string and the double bass (`wave::resonator`, the held bodies): in tune, even from note to note, held for the note's
//! length, one note at a time.

mod common;

use djrust::pflow::ResKnobs;
use djrust::wave::resonator::{Model, Play, ResonatorLane, ResonatorParams};

const SR: f64 = 48_000.0;

fn lane(m: Model, sr: f64) -> ResonatorLane {
    ResonatorLane::new(ResonatorParams::for_model(m), 4, sr)
}

fn play(l: &mut ResonatorLane, note: i64, vel: f64, hold: f64, secs: f64, sr: f64) -> Vec<f64> {
    l.strike_play(note, vel, 0, &ResKnobs::default(), None, &Play { hold, ..Play::default() });
    run(l, secs, sr)
}

fn run(l: &mut ResonatorLane, secs: f64, sr: f64) -> Vec<f64> {
    (0..(secs * sr) as usize).map(|_| (0..l.voices.len()).map(|k| l.sample(k)).sum()).collect()
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
}

/// How much of `hz` is in `x`.
fn at(x: &[f64], hz: f64, sr: f64) -> f64 {
    let (mut c, mut s) = (0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
        let p = std::f64::consts::TAU * hz * i as f64 / sr;
        c += v * w * p.cos();
        s += v * w * p.sin();
    }
    c.hypot(s)
}

fn hz(note: i64) -> f64 {
    440.0 * 2f64.powf((note as f64 - 69.0) / 12.0)
}

#[test]
fn they_are_in_tune_at_every_rate() {
    for sr in [44_100.0, SR] {
        for (m, notes) in [(Model::Nylon, [40, 52, 57, 64, 71]), (Model::Upright, [28, 33, 38, 43, 47])] {
            for n in notes {
                let x = play(&mut lane(m, sr), n, 100.0, 0.0, 1.0, sr);
                let f = hz(n);
                let best: i32 = (-60..=60).map(|c| (c, at(&x, f * 2f64.powf(f64::from(c) / 1200.0), sr))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
                assert!(best.abs() <= 6, "{m:?} {n} at {sr}: {best} cents");
            }
        }
    }
}

#[test]
fn the_guitar_is_as_loud_on_every_string() {
    let l: Vec<f64> = (40..=76).map(|n| 20.0 * rms(&play(&mut lane(Model::Nylon, SR), n, 127.0, 0.0, 0.1, SR)).log10()).collect();
    let (lo, hi) = l.iter().fold((f64::MAX, f64::MIN), |a, x| (a.0.min(*x), a.1.max(*x)));
    assert!(hi - lo < 1.5, "{lo:.1} to {hi:.1} dB");
}

#[test]
fn a_note_lasts_its_length_and_the_next_one_stops_it() {
    for m in [Model::Nylon, Model::Upright] {
        let long = play(&mut lane(m, SR), 45, 110.0, 0.0, 1.0, SR);
        let short = play(&mut lane(m, SR), 45, 110.0, 0.2, 1.0, SR);
        let k = (0.2 * SR) as usize;
        assert!(long[..k - 1] == short[..k - 1], "{m:?}: the same until the finger lifts");
        let end = |x: &[f64]| rms(&x[(0.6 * SR) as usize..(0.8 * SR) as usize]);
        assert!(end(&short) < end(&long) * 0.01, "{m:?}: {} of {}", end(&short), end(&long));
        // a second note stops the first in a few milliseconds
        let mut l = lane(m, SR);
        play(&mut l, 45, 110.0, 0.0, 0.3, SR);
        let both = play(&mut l, 52, 110.0, 0.0, 0.5, SR);
        let tail = &both[(0.1 * SR) as usize..];
        assert!(at(tail, hz(45), SR) < 0.05 * at(tail, hz(52), SR), "{m:?}: the old note goes on");
    }
}

#[test]
fn a_nail_is_brighter_than_a_thumb_and_the_same_note_is_the_same() {
    let with = |b: u8| {
        let mut l = lane(Model::Nylon, SR);
        l.strike_play(52, 100.0, 0, &ResKnobs { bright: Some(b), ..ResKnobs::default() }, None, &Play::default());
        run(&mut l, 0.5, SR)
    };
    let top = |x: &[f64]| (10..=24).map(|k| at(x, hz(52) * f64::from(k), SR)).sum::<f64>() / at(x, hz(52), SR);
    assert!(top(&with(100)) > 1.5 * top(&with(0)), "{} {}", top(&with(100)), top(&with(0)));
    assert!(with(50) == with(50));
    // it dies away, and the voice is free again
    let mut l = lane(Model::Nylon, SR);
    let x = play(&mut l, 64, 127.0, 0.1, 2.0, SR);
    assert!(x.iter().all(|v| v.is_finite() && v.abs() < 4.0) && l.voices.iter().all(|v| v.silent()));
}

/// A pad's chord is spread across the stage; a guitar's comes from where the guitarist sits.
#[test]
fn the_strings_of_a_guitar_stand_in_one_place() {
    let side = |inst: &str| {
        let params = format!(r#"{{"tempo":120,"steps":16,"parts":{{"harmony":{{"notes":[[0,57,8,100],[0,60,8,100],[0,64,8,100]],"instrument":"{inst}"}}}}}}"#);
        let p = djrust::Project::from_json(&djrust::roll::envelope(&djrust::json::JsonValue::parse(&params).unwrap()).unwrap());
        let o = djrust::wave::WaveOptions { musicality: djrust::musicality::fixes::Fixes::STEREO, master: djrust::wave::Master::Linear, ..djrust::wave::WaveOptions::extended() };
        let (l, r) = common::measure::render_stereo(&p, &o, SR, 1.0);
        let sum = |k: f32| l.iter().zip(&r).map(|(a, b)| f64::from(a + k * b).powi(2)).sum::<f64>();
        sum(-1.0) / sum(1.0)
    };
    assert!(side("resonator-string") > 0.01, "{}", side("resonator-string"));
    assert!(side("nylon-string") < 0.01 * side("resonator-string"), "{}", side("nylon-string"));
}
