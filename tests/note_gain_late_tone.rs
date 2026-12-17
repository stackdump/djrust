//! A note's `gain` (dB on its amplitude), `late` (hundredths of a sixteenth after its step: a
//! part's swing) and, on the acid voice, `tone` (its oscillator from a sine to its saw): what
//! BeatScript's `gain=`, `swing=` and `tone=` on a part write. Each is written to a binding only
//! when set, so no document without them changes.

use djrust::json::JsonValue;
use djrust::pflow::NoteExpr;
use djrust::wave::*;
use djrust::Project;

const SR: f64 = 48_000.0;
const TEMPO: f64 = 120.0; // a sixteenth is 125 ms

fn envelope(part: &str, instrument: Option<&str>, notes: &str) -> JsonValue {
    let inst = instrument.map_or(String::new(), |i| format!(r#","instrument":"{i}""#));
    let params =
        format!(r#"{{"tempo":{TEMPO},"steps":16,"parts":{{"{part}":{{"notes":{notes}{inst}}}}}}}"#);
    djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap()
}

fn midi(env: &JsonValue, net: &str, t: usize) -> JsonValue {
    env.get("nets")
        .and_then(|n| n.get(net))
        .and_then(|n| n.get("transitions"))
        .and_then(|ts| ts.get(&format!("t{t}")))
        .and_then(|t| t.get("midi"))
        .cloned()
        .expect("a binding")
}

fn render(env: &JsonValue, seconds: f64) -> Vec<f32> {
    render_with(env, seconds, WaveOptions::default())
}

/// The app's engine (`WaveOptions::extended`): the instrument table, so `acid` is the acid voice.
fn render_app(env: &JsonValue, seconds: f64) -> Vec<f32> {
    render_with(env, seconds, WaveOptions::extended())
}

fn render_with(env: &JsonValue, seconds: f64, opts: WaveOptions) -> Vec<f32> {
    let p = Project::from_json(env);
    let mut r = WaveRunner::new(SR, opts);
    r.load(&p);
    r.play();
    let frames = (seconds * SR) as usize;
    let mut out = vec![0f32; frames];
    let mut off = 0;
    while off < frames {
        let n = 128.min(frames - off);
        r.process_at(&mut out[off..off + n], None, n, off as i64);
        off += n;
    }
    out
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / x.len() as f64).sqrt()
}

/// The first sample over a tenth of the peak, from `from`.
fn onset(x: &[f32], from: usize) -> usize {
    let peak = x.iter().fold(0f32, |m, v| m.max(v.abs()));
    from + x[from..]
        .iter()
        .position(|v| v.abs() > 0.1 * peak)
        .expect("a note")
}

/// Spectral centroid over the fundamental: how much top a note has (FFT-free, by its first differences).
fn brightness(x: &[f32]) -> f64 {
    let e: f64 = x.iter().map(|v| f64::from(*v) * f64::from(*v)).sum();
    let d: f64 = x
        .windows(2)
        .map(|w| f64::from(w[1] - w[0]) * f64::from(w[1] - w[0]))
        .sum();
    (d / e.max(1e-30)).sqrt()
}

#[test]
fn the_keys_are_written_only_when_set_and_read_back() {
    let plain = envelope("harmony", None, "[[0,60,4,100]]");
    let m = midi(&plain, "harmony", 0);
    assert!(m.get("gain").is_none() && m.get("late").is_none() && m.get("tone").is_none());
    let ex = envelope(
        "bass",
        Some("acid"),
        r#"[[0,36,2,100,{"gain":6,"late":12,"tone":20}]]"#,
    );
    let m = midi(&ex, "bass", 0);
    assert_eq!(
        (
            m.get("gain").and_then(JsonValue::as_i64),
            m.get("late").and_then(JsonValue::as_i64),
            m.get("tone").and_then(JsonValue::as_i64)
        ),
        (Some(6), Some(12), Some(20))
    );
    let e = NoteExpr::from_json(&m);
    assert_eq!((e.gain_db, e.late, e.acid.tone), (6, 12, Some(20)));
    // out of range is clamped; zero is none
    let e = NoteExpr::from_json(&JsonValue::parse(r#"{"gain":99,"late":400,"tone":-3}"#).unwrap());
    assert_eq!((e.gain_db, e.late, e.acid.tone), (24, 100, Some(0)));
    assert_eq!(
        NoteExpr::from_json(&JsonValue::parse(r#"{"gain":0,"late":0}"#).unwrap()),
        NoteExpr::default()
    );
}

#[test]
fn gain_moves_a_synth_notes_level_by_its_decibels() {
    let plain = render(
        &envelope("harmony", Some("warm-pad"), "[[0,60,8,100]]"),
        0.6,
    );
    let up = render(
        &envelope("harmony", Some("warm-pad"), r#"[[0,60,8,100,{"gain":6}]]"#),
        0.6,
    );
    let down = render(
        &envelope(
            "harmony",
            Some("warm-pad"),
            r#"[[0,60,8,100,{"gain":-12}]]"#,
        ),
        0.6,
    );
    let db = |a: &[f32], b: &[f32]| 20.0 * (rms(a) / rms(b)).log10();
    assert!(
        (db(&up, &plain) - 6.0).abs() < 0.5,
        "+6 dB is {:.2} dB",
        db(&up, &plain)
    );
    assert!(
        (db(&down, &plain) + 12.0).abs() < 0.5,
        "-12 dB is {:.2} dB",
        db(&down, &plain)
    );
}

#[test]
fn gain_on_the_acid_voice_is_its_level_not_its_accent() {
    let plain = render_app(&envelope("bass", Some("acid"), "[[0,36,4,100]]"), 0.5);
    let up = render_app(
        &envelope("bass", Some("acid"), r#"[[0,36,4,100,{"gain":6}]]"#),
        0.5,
    );
    let db = 20.0 * (rms(&up) / rms(&plain)).log10();
    assert!((db - 6.0).abs() < 0.7, "{db:.2} dB");
    // the same filter: the shape of the sound is the plain note's, louder
    assert!((brightness(&up) / brightness(&plain) - 1.0).abs() < 0.02);
}

#[test]
fn late_sounds_the_note_its_share_of_a_sixteenth_after_its_step() {
    let step = 60.0 / TEMPO / 4.0 * SR; // 6000 frames
    let plain = render(&envelope("hihat", None, "[[1,42,1,100]]"), 0.5);
    let late = render(
        &envelope("hihat", None, r#"[[1,42,1,100,{"late":20}]]"#),
        0.5,
    );
    let (a, b) = (onset(&plain, 0), onset(&late, 0));
    let d = (b as f64 - a as f64) - 0.2 * step;
    assert!(
        d.abs() <= 2.0,
        "late 20 sounds {} frames after the plain note, want {}",
        b as i64 - a as i64,
        0.2 * step
    );
    // a tonal note too
    let plain = render(&envelope("bass", Some("acid"), "[[1,36,1,100]]"), 0.5);
    let late = render(
        &envelope("bass", Some("acid"), r#"[[1,36,1,100,{"late":50}]]"#),
        0.5,
    );
    let d = (onset(&late, 0) as f64 - onset(&plain, 0) as f64) - 0.5 * step;
    assert!(d.abs() <= 2.0, "{d}");
}

#[test]
fn tone_rounds_the_acid_voice_and_keeps_its_accent_and_slide() {
    let at = |tone: &str, vel: i64| {
        render_app(
            &envelope("bass", Some("acid"), &format!(r#"[[0,38,4,{vel}{tone}]]"#)),
            0.5,
        )
    };
    let saw = at("", 100);
    let full = at(r#",{"tone":100}"#, 100);
    assert_eq!(saw, full, "tone 100 is the voice as it was");
    let round = at(r#",{"tone":0}"#, 100);
    let half = at(r#",{"tone":40}"#, 100);
    assert!(
        brightness(&round) < brightness(&half) && brightness(&half) < brightness(&saw),
        "{} < {} < {}",
        brightness(&round),
        brightness(&half),
        brightness(&saw)
    );
    // an accent (velocity 127) is still louder on a round tone
    let acc = at(r#",{"tone":0}"#, 127);
    assert!(
        rms(&acc) > rms(&round) * 1.2,
        "{} vs {}",
        rms(&acc),
        rms(&round)
    );
    // and a slide still bends: d2 then a2 gliding in
    let slide = render_app(
        &envelope(
            "bass",
            Some("acid"),
            r#"[[0,38,2,100,{"tone":0,"slide":true}],[2,45,2,100,{"tone":0,"glide":60}]]"#,
        ),
        0.6,
    );
    assert!(
        rms(&slide[(0.26 * SR) as usize..(0.45 * SR) as usize]) > 1e-3,
        "the slid note sounds"
    );
}
