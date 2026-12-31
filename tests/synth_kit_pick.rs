//! `Deck.setKit` with one of beats' synth kits (`drums-808`, `drums-cr78`, ...): the drums play that kit's voices. It used to
//! look only for an installed sampled kit of that name, find none, and play the net's own kit, so every BeatScript `kit=`
//! rendered the same audio.

use djrust::json::JsonValue;
use djrust::wave::synth::synth_drum_kits;
use djrust::wave::*;
use djrust::Project;

const SR: f64 = 48_000.0;

fn project(instrument: &str) -> Project {
    let params = format!(
        r#"{{"tempo":120,"steps":16,"parts":{{"kick":{{"notes":[[0,36,4,110]],"instrument":"{instrument}"}}}}}}"#
    );
    Project::from_json(&djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap())
}

fn render(p: &Project, opts: WaveOptions) -> Vec<f32> {
    let mut r = WaveRunner::new(SR, opts);
    r.load(p);
    r.play();
    let mut out = vec![0f32; SR as usize];
    let frames = out.len();
    for off in (0..frames).step_by(128) {
        let n = 128.min(frames - off);
        r.process_at(&mut out[off..off + n], None, n, off as i64);
    }
    assert!(out.iter().any(|v| v.abs() > 0.01), "a kick is heard");
    out
}

fn picked(kit: &str) -> Project {
    let mut p = project("drums");
    p.set_drum_kit(Some(kit));
    p
}

/// A pick sounds exactly as the net whose own instrument is that kit, for each kit, and the kits differ.
#[test]
fn a_synth_kit_pick_plays_that_kits_voices() {
    let mut heard: Vec<Vec<f32>> = Vec::new();
    for kit in synth_drum_kits() {
        let got = render(&picked(kit), WaveOptions::extended());
        assert!(
            got == render(&project(kit), WaveOptions::extended()),
            "setKit {kit} is not the {kit} kit"
        );
        assert!(!heard.contains(&got), "{kit} sounds as another kit does");
        heard.push(got);
    }
}

/// The role option's spelling is the same kit.
#[test]
fn a_synth_option_is_the_same_kit() {
    assert!(
        render(&picked("synth:drums-808"), WaveOptions::extended())
            == render(&picked("drums-808"), WaveOptions::extended())
    );
}

/// A kit that is neither installed nor a synth kit plays the net's own, as before.
#[test]
fn an_unknown_kit_still_plays_the_nets_own() {
    let own = render(&project("drums-cr78"), WaveOptions::extended());
    let mut p = project("drums-cr78");
    p.set_drum_kit(Some("NotInstalled.sf2#128:0"));
    assert!(render(&p, WaveOptions::extended()) == own);
}

/// The parity path (Swift's, no instrument table) never reads the pick.
#[test]
fn the_parity_path_does_not_read_the_pick() {
    assert!(
        render(&picked("drums-808"), WaveOptions::default())
            == render(&project("drums"), WaveOptions::default())
    );
}

/// Note 57 is a crash on the kit that has one, and on every other kit the open hat it always was (note 49).
#[test]
fn only_the_606_kit_has_a_crash() {
    use djrust::wave::synth::KIT_606;
    let hat = |kit: &str, note: i64, picked: bool| {
        let own = if picked { "drums" } else { kit };
        let params = format!(r#"{{"tempo":120,"steps":16,"parts":{{"hihat":{{"notes":[[0,{note},4,110]],"instrument":"{own}"}}}}}}"#);
        let mut p = Project::from_json(&djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap());
        if picked {
            p.set_drum_kit(Some(kit));
        }
        render(&p, WaveOptions::extended())
    };
    for kit in synth_drum_kits() {
        assert!(hat(kit, 57, false) == hat(kit, 49, false), "{kit}'s note 57 is not its open hat");
    }
    let (open, crash) = (hat(KIT_606, 49, false), hat(KIT_606, 57, false));
    let tail = |x: &[f32]| x[(0.3 * SR) as usize..(0.5 * SR) as usize].iter().map(|v| f64::from(v * v)).sum::<f64>();
    assert!(tail(&crash) > 100.0 * tail(&open), "the crash rings on: {} over {}", tail(&crash), tail(&open));
    assert!(crash == hat(KIT_606, 57, true), "a picked 606 plays it too");
    assert!(hat(KIT_606, 42, false) != hat("drums", 42, false));
}

/// The small acoustic kit has a stick on the rim (note 37) and a shaker (note 44); on every other kit they are the snare and the closed
/// hat they always were. A pitched part of the same program keeps its notes.
#[test]
fn only_the_brushes_kit_has_a_rim_and_a_shaker() {
    use djrust::wave::synth::{KIT_606, KIT_BRUSHES, RIM_NOTE, SHAKER_NOTE};
    let play = |kit: &str, part: &str, note: i64| {
        let params = format!(r#"{{"tempo":120,"steps":16,"parts":{{"{part}":{{"notes":[[0,{note},4,110]],"instrument":"{kit}"}}}}}}"#);
        render(&Project::from_json(&djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap()), WaveOptions::extended())
    };
    for kit in synth_drum_kits().into_iter().chain([KIT_606]) {
        assert!(play(kit, "snare", RIM_NOTE) == play(kit, "snare", 38), "{kit}'s 37 is not its snare");
        assert!(play(kit, "hihat", SHAKER_NOTE) == play(kit, "hihat", 42), "{kit}'s 44 is not its hat");
    }
    let rms = |x: &[f32]| (x.iter().map(|v| f64::from(v * v)).sum::<f64>() / x.len() as f64).sqrt();
    let sounds: Vec<Vec<f32>> = [("snare", RIM_NOTE), ("snare", 38), ("hihat", SHAKER_NOTE), ("hihat", 42), ("kick", 36)].iter().map(|(p, n)| play(KIT_BRUSHES, p, *n)).collect();
    for (i, a) in sounds.iter().enumerate() {
        assert!(rms(a) > 1e-4, "sound {i} is silent");
        assert!(sounds[i + 1..].iter().all(|b| a != b), "sound {i} is another's");
    }
    let mut picked = Project::from_json(&djrust::roll::envelope(&JsonValue::parse(r#"{"tempo":120,"steps":16,"parts":{"snare":{"notes":[[0,37,4,110]],"instrument":"drums"}}}"#).unwrap()).unwrap());
    picked.set_drum_kit(Some(KIT_BRUSHES));
    assert!(render(&picked, WaveOptions::extended()) == sounds[0], "a picked kit has its rim too");
    let mut bass = Project::from_json(&djrust::roll::envelope(&JsonValue::parse(r#"{"tempo":120,"steps":16,"parts":{"bass":{"notes":[[0,37,4,110]],"instrument":"bass"}}}"#).unwrap()).unwrap());
    let plain = render(&bass, WaveOptions::extended());
    bass.set_drum_kit(Some(KIT_BRUSHES));
    assert!(render(&bass, WaveOptions::extended()) == plain, "a bass note 37 is no stick");
}
