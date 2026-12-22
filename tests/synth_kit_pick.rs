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
