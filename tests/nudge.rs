//! A note's `nudge` (ms from its place, early or late) and the project's `ahead` (how long every
//! note waits, so that an early one can be): what BeatScript's `late=` and `strum=` write. Both are
//! written only when set, so no document without them changes.

use djrust::json::JsonValue;
use djrust::pflow::{NoteExpr, AHEAD_MS, NUDGE_MS};
use djrust::wave::*;
use djrust::Project;

const SR: f64 = 48_000.0;

fn envelope(tempo: f64, ahead: &str, part: &str, notes: &str) -> JsonValue {
    let params = format!(r#"{{"tempo":{tempo},"steps":16{ahead},"parts":{{"{part}":{{"notes":{notes}}}}}}}"#);
    djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap()
}

/// Every onset played in `seconds`, as (ms, note).
fn hits(env: &JsonValue, seconds: f64) -> Vec<(f64, i64)> {
    let opts = WaveOptions { record_hits: true, ..WaveOptions::default() };
    let mut r = WaveRunner::new(SR, opts);
    r.load(&Project::from_json(env));
    r.play();
    let frames = (seconds * SR) as usize;
    let mut out = vec![0f32; 128];
    let mut off = 0;
    while off < frames {
        r.process_at(&mut out, None, 128, off as i64);
        off += 128;
    }
    let mut h: Vec<(f64, i64)> = r.hits.iter().map(|h| (h.frame as f64 / SR * 1000.0, h.note)).collect();
    h.sort_by(|a, b| a.0.total_cmp(&b.0));
    h
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.1
}

#[test]
fn the_keys_are_written_only_when_set_and_read_back() {
    let plain = envelope(120.0, "", "harmony", "[[0,60,4,100]]");
    assert!(!plain.canonical_js().contains("nudge") && !plain.canonical_js().contains("ahead"));
    let env = envelope(120.0, r#","ahead":12"#, "harmony", r#"[[0,60,4,100,{"nudge":-7}],[4,60,4,100,{"nudge":30}]]"#);
    let p = Project::from_json(&env);
    assert_eq!(p.ahead, 12.0);
    let back = Project::from_json(&p.to_json());
    assert_eq!(back.ahead, 12.0);
    assert_eq!(back.to_json().canonical_js(), p.to_json().canonical_js());
    let e = |s: &str| NoteExpr::from_json(&JsonValue::parse(s).unwrap()).nudge;
    assert_eq!((e(r#"{"nudge":-7}"#), e(r#"{"nudge":0}"#), e(r#"{"nudge":9999}"#), e(r#"{"nudge":-9999}"#)), (-7, 0, NUDGE_MS.1, NUDGE_MS.0));
    let far = Project::from_json(&JsonValue::parse(r#"{"ahead":900}"#).unwrap());
    assert_eq!(far.ahead, AHEAD_MS);
}

#[test]
fn a_nudge_is_milliseconds_whatever_the_tempo() {
    for tempo in [90.0, 130.0, 174.0] {
        let step = 60_000.0 / tempo / 4.0;
        let h = hits(&envelope(tempo, "", "hihat", r#"[[0,42,1,100],[4,42,1,100,{"nudge":18}]]"#), 1.2);
        assert!(near(h[1].0 - h[0].0, 4.0 * step + 18.0), "{tempo}: {h:?}");
    }
}

#[test]
fn held_back_a_note_can_come_early_and_the_rest_keep_their_distance() {
    let on_the_grid = hits(&envelope(125.0, "", "hihat", "[[0,42,1,100],[4,42,1,100],[8,42,1,100]]"), 1.9);
    let played = hits(&envelope(125.0, r#","ahead":10"#, "hihat", r#"[[0,42,1,100,{"nudge":-10}],[4,42,1,100],[8,42,1,100,{"nudge":-4}]]"#), 1.9);
    assert_eq!(on_the_grid.len(), played.len(), "no note is lost or doubled at the turn of the bar");
    // against the straight bar, 10 ms later as a whole: the first is 10 early, the second on its step, the third 4 early
    let off: Vec<f64> = played.iter().zip(&on_the_grid).map(|(a, b)| a.0 - b.0 - 10.0).collect();
    assert!(near(off[0], -10.0) && near(off[1], 0.0) && near(off[2], -4.0), "{off:?}");
}

#[test]
fn a_note_with_no_room_plays_on_its_step() {
    let h = hits(&envelope(120.0, "", "hihat", r#"[[0,42,1,100],[4,42,1,100,{"nudge":-20}]]"#), 0.9);
    assert!(near(h[1].0 - h[0].0, 500.0), "{h:?}");
}

#[test]
fn a_strum_runs_past_its_step_and_keeps_every_note() {
    let h = hits(&envelope(200.0, "", "harmony", r#"[[15,60,4,100],[15,64,4,100,{"nudge":60}],[15,67,4,100,{"nudge":120}]]"#), 1.35);
    let notes: Vec<i64> = h.iter().map(|x| x.1).collect();
    assert_eq!(notes, [60, 64, 67], "{h:?}");
    assert!(near(h[1].0 - h[0].0, 60.0) && near(h[2].0 - h[0].0, 120.0), "{h:?}");
}
