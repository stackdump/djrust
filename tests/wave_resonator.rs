//! The resonator voice through the runner (`wave::resonator`, the `resonator-*` instruments), a
//! note's resonator knobs in its binding, and a note's `offset` (a cross-rhythm's note between
//! the sixteenths).

use djrust::json::JsonValue;
use djrust::pflow::{NoteExpr, ResExciter, OFFSET_DIVS};
use djrust::wave::*;
use djrust::Project;

const SR: f64 = 48_000.0;
const TEMPO: f64 = 120.0; // a sixteenth is 125 ms

fn envelope(part: &str, inst: Option<&str>, notes: &str) -> JsonValue {
    let inst = inst.map_or(String::new(), |i| format!(r#""instrument":"{i}","#));
    let params = format!(r#"{{"tempo":{TEMPO},"steps":16,"parts":{{"{part}":{{{inst}"notes":{notes}}}}}}}"#);
    djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap()
}

fn midi(env: &JsonValue, net: &str, t: usize) -> JsonValue {
    env.get("nets").and_then(|n| n.get(net)).and_then(|n| n.get("transitions")).and_then(|ts| ts.get(&format!("t{t}"))).and_then(|t| t.get("midi")).cloned().expect("a binding")
}

fn render(env: &JsonValue, seconds: f64, opts: WaveOptions) -> (Vec<f32>, Vec<HitRecord>) {
    let p = Project::from_json(env);
    let mut r = WaveRunner::new(SR, WaveOptions { record_hits: true, ..opts });
    r.load(&p);
    r.play();
    let frames = (seconds * SR) as usize;
    let mut out = vec![0f32; frames];
    let mut off = 0;
    while off < frames {
        let n = 256.min(frames - off);
        r.process_at(&mut out[off..off + n], None, n, off as i64);
        off += n;
    }
    (out, std::mem::take(&mut r.hits))
}

fn table() -> WaveOptions {
    WaveOptions { instruments: Some(InstrumentTable::shared()), master: Master::Linear, ..Default::default() }
}

#[test]
fn the_knobs_and_the_offset_ride_in_the_binding_only_where_set() {
    let env = envelope("melody", Some("resonator-bell"), r#"[[0,60,2,100,{"bright":70,"structure":40,"exciter":"noise","mix":10,"offset":320}]]"#);
    let m = midi(&env, "melody", 0);
    let e = NoteExpr::from_json(&m);
    assert_eq!((e.res.bright, e.res.structure, e.res.exciter, e.res.mix, e.offset), (Some(70), Some(40), Some(ResExciter::Noise), Some(10), 320));
    let plain = envelope("melody", Some("resonator-bell"), "[[0,60,2,100]]");
    let m = midi(&plain, "melody", 0);
    for k in ["bright", "structure", "exciter", "mix", "offset"] {
        assert!(m.get(k).is_none(), "{k} on a plain note");
    }
    // out of range is clamped: an offset is less than a step
    let e = NoteExpr::from_json(&JsonValue::parse(r#"{"offset":5000,"bright":300}"#).unwrap());
    assert_eq!((e.offset, e.res.bright), (OFFSET_DIVS - 1, Some(100)));
}

#[test]
fn an_offset_sounds_that_far_into_its_step() {
    // a third of a step: 3 against 4's second note, 16/3 sixteenths in, is step 5 and a third
    let (_, hits) = render(&envelope("hihat", None, r#"[[0,42,1,100],[5,42,1,100,{"offset":320}]]"#), 0.9, WaveOptions::default());
    assert!(hits.len() >= 2, "{hits:?}");
    let step = 60.0 / TEMPO / 4.0 * SR;
    let gap = (hits[1].frame - hits[0].frame) as f64;
    let want = (5.0 + 1.0 / 3.0) * step;
    assert!((gap - want).abs() <= 256.0 + 1.0, "the note {gap} frames after the first, want {want}");
}

#[test]
fn every_resonator_instrument_sounds_in_tune_through_the_runner() {
    for inst in ["resonator", "resonator-string", "resonator-bell", "resonator-bar", "resonator-membrane"] {
        let (x, _) = render(&envelope("melody", Some(inst), "[[0,57,2,100]]"), 1.0, table());
        let peak = x.iter().fold(0f32, |p, v| p.max(v.abs()));
        assert!(peak > 0.01 && peak < 1.5, "{inst}: peak {peak}");
        // it rings past the note's two steps (250 ms): a struck body is not gated by the note's length
        let tail: f32 = x[(0.4 * SR) as usize..(0.5 * SR) as usize].iter().map(|v| v.abs()).sum::<f32>();
        assert!(tail > 0.1, "{inst} does not ring on");
        // the same render twice is the same samples
        let (y, _) = render(&envelope("melody", Some(inst), "[[0,57,2,100]]"), 1.0, table());
        assert_eq!(x, y);
    }
}

#[test]
fn a_notes_knobs_change_how_the_body_sounds() {
    let plain = render(&envelope("melody", Some("resonator-bar"), "[[0,60,2,100]]"), 0.6, table()).0;
    let dark = render(&envelope("melody", Some("resonator-bar"), r#"[[0,60,2,100,{"bright":0,"decay":300}]]"#), 0.6, table()).0;
    assert_ne!(plain, dark);
    let e = |x: &[f32], a: f64, b: f64| x[(a * SR) as usize..(b * SR) as usize].iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
    // a 300 ms decay has fallen far further by half a second than the bar's own 1.8 s
    assert!(e(&dark, 0.45, 0.6) < 0.1 * e(&plain, 0.45, 0.6));
}
