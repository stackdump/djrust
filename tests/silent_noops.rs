//! Settings the engine took and did not play, each heard now: pads whose envelope cancelled itself, a note's gain, length,
//! glide and pitch drop on the resonator voices, the bends on plucked and sung voices, the clap and the lo-fi kit, and the
//! stinger names that all played one saw.

use djrust::json::JsonValue;
use djrust::musicality::fixes::Fixes;
use djrust::wave::runner::{pad_lift, PAD_PEAK};
use djrust::wave::synth::{drum_voice, kit_voice, synth_drum_kits};
use djrust::wave::*;
use djrust::Project;

const SR: f64 = 48_000.0;
const RESONATORS: [&str; 4] = [
    "resonator-string",
    "resonator-bell",
    "resonator-bar",
    "resonator-membrane",
];

fn table() -> WaveOptions {
    WaveOptions {
        instruments: Some(InstrumentTable::shared()),
        voice_fixes: true,
        master: Master::Linear,
        ..Default::default()
    }
}

fn render_with(
    part: &str,
    inst: &str,
    tempo: f64,
    notes: &str,
    seconds: f64,
    opts: WaveOptions,
) -> Vec<f64> {
    let params = format!(
        r#"{{"tempo":{tempo},"steps":64,"parts":{{"{part}":{{"instrument":"{inst}","notes":{notes}}}}}}}"#
    );
    let p =
        Project::from_json(&djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap());
    let mut r = WaveRunner::new(SR, opts);
    r.load(&p);
    r.play();
    let frames = (seconds * SR) as usize;
    let mut out = vec![0f32; frames];
    for off in (0..frames).step_by(128) {
        let n = 128.min(frames - off);
        r.process_at(&mut out[off..off + n], None, n, off as i64);
    }
    out.into_iter().map(f64::from).collect()
}

/// A melody part at 120 BPM (a sixteenth is 125 ms).
fn render(inst: &str, notes: &str, seconds: f64) -> Vec<f64> {
    render_with("melody", inst, 120.0, notes, seconds, table())
}

fn db(x: &[f64]) -> f64 {
    10.0 * (x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64)
        .max(1e-20)
        .log10()
}

fn span(x: &[f64], a: f64, b: f64) -> &[f64] {
    &x[(a * SR) as usize..(b * SR) as usize]
}

/// The pitch, Hz, by the first strong peak of the autocorrelation between `lo` and `hi`.
fn pitch(x: &[f64], lo: f64, hi: f64) -> f64 {
    let (min, max) = ((SR / hi) as usize, (SR / lo) as usize);
    let r: Vec<f64> = (min..=max)
        .map(|lag| {
            let n = x.len() - max;
            let (mut s, mut a, mut b) = (0.0, 0.0, 0.0);
            for i in 0..n {
                s += x[i] * x[i + lag];
                a += x[i] * x[i];
                b += x[i + lag] * x[i + lag];
            }
            s / (a * b).sqrt().max(1e-30)
        })
        .collect();
    let best = r.iter().cloned().fold(f64::MIN, f64::max);
    let mut i = r.iter().position(|v| *v > 0.93 * best).unwrap();
    while i + 1 < r.len() && r[i + 1] > r[i] {
        i += 1;
    }
    SR / (min + i) as f64
}

/// The strongest partial between `lo` and `hi` semitones of `f0`, Hz.
fn partial(x: &[f64], f0: f64, lo: f64, hi: f64) -> f64 {
    let mag = |f: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / x.len() as f64).cos();
            let p = std::f64::consts::TAU * f * i as f64 / SR;
            re += w * v * p.cos();
            im += w * v * p.sin();
        }
        re.hypot(im)
    };
    let n = ((hi - lo) * 10.0) as usize;
    (0..=n)
        .map(|i| f0 * 2f64.powf((lo + i as f64 / 10.0) / 12.0))
        .max_by(|a, b| mag(*a).total_cmp(&mag(*b)))
        .unwrap()
}

fn hz(note: i64) -> f64 {
    440.0 * 2f64.powf((note as f64 - 69.0) / 12.0)
}

fn semis(f: f64, note: i64) -> f64 {
    12.0 * (f / hz(note)).log2()
}

// ---- pads

#[test]
fn a_lifted_envelope_peaks_at_the_floor_and_a_loud_one_is_left() {
    for attack in [0.06, 0.15, 0.2, 0.25] {
        for i in 0..400 {
            let tau = 0.03 + i as f64 * 0.01;
            let peak = |k: f64, tau: f64| {
                (0..40_000)
                    .map(|n| n as f64 * 1e-4)
                    .map(|t| k * ((-t / tau).exp() - (-t / attack).exp()))
                    .fold(0.0f64, |p, v| if v.abs() > p.abs() { v } else { p })
            };
            match pad_lift(tau, attack) {
                Some((k, t)) => assert!(
                    (peak(k, t) - PAD_PEAK).abs() < 2e-3,
                    "tau {tau} attack {attack}: {}",
                    peak(k, t)
                ),
                None => assert!(
                    peak(1.0, tau).abs() > PAD_PEAK - 1e-3,
                    "tau {tau} attack {attack} is quiet and not lifted"
                ),
            }
            // a decay 1.6 times the attack or more is what it was
            assert!(tau < 1.6 * attack || pad_lift(tau, attack).is_none());
        }
    }
    // the fast voices' notes, down to the shortest there is, are never touched
    assert!(pad_lift(0.03, 0.005).is_none() && pad_lift(0.03, 0.001).is_none());
    assert!(pad_lift(0.2, 0.0).is_none());
}

/// Every slow voice, at every tempo, for one step to a bar: within 16 dB of its own whole-bar note, never silent.
#[test]
fn a_pad_is_heard_at_every_tempo_and_length() {
    for inst in [
        "warm-pad",
        "pad",
        "dark-pad",
        "glass-pad",
        "am-pad",
        "strings",
        "choir",
        "brass",
        "flute",
    ] {
        for tempo in [
            60.0, 90.0, 96.0, 100.0, 119.0, 120.0, 121.0, 140.0, 160.0, 174.0,
        ] {
            let peak = |steps: usize| {
                let x = render_with(
                    "harmony",
                    inst,
                    tempo,
                    &format!("[[0,60,{steps},100]]"),
                    2.0,
                    table(),
                );
                x.iter().fold(0f64, |p, v| p.max(v.abs()))
            };
            let bar = peak(16);
            for steps in [1, 2, 3, 4, 8] {
                let at = 20.0 * (peak(steps) / bar).log10();
                assert!(
                    at > -16.0,
                    "{inst} {steps} steps at {tempo}: {at:.1} dB under its whole bar"
                );
            }
        }
    }
}

/// The voices' levels were set on half-second notes (tests/instruments.rs): there, and on anything longer, none is lifted.
#[test]
fn no_voice_moves_from_the_level_it_was_given() {
    for name in InstrumentTable::shared().names() {
        let v = InstrumentTable::shared().voice(Some(name), None);
        for i in 0..40 {
            let tau = ((0.5 + i as f64 * 0.1) * v.decay_scale).min(v.max_decay);
            assert!(
                pad_lift(tau, v.attack).is_none(),
                "{name} at {tau} s, attack {}",
                v.attack
            );
        }
    }
}

/// The deck's loudness is set from a probe of the track, which hears the pad as it plays: at 120 BPM, where the two halves
/// of a two-step pad cancel exactly, it is as loud as at the tempos beside it (it was 17 dB under them while the probe
/// still heard silence there).
#[test]
fn the_loudness_probe_hears_a_lifted_pad() {
    let level = |tempo: f64| {
        let o = WaveOptions {
            musicality: Fixes::LOUDNESS,
            ..table()
        };
        db(&render_with(
            "harmony",
            "warm-pad",
            tempo,
            "[[0,60,2,100],[8,64,2,100],[16,67,2,100],[24,64,2,100]]",
            3.0,
            o,
        ))
    };
    let at_120 = level(120.0);
    for tempo in [100.0, 112.0, 119.0, 121.0, 124.0, 132.0, 140.0] {
        let l = level(tempo);
        assert!(
            (l - at_120).abs() < 2.0,
            "{l:.1} dB at {tempo} BPM, {at_120:.1} at 120"
        );
    }
}

/// Off, the option is Swift's engine: the same samples as before it was there.
#[test]
fn the_fixes_are_the_apps_and_can_be_turned_off() {
    assert!(WaveOptions::extended().voice_fixes && !WaveOptions::default().voice_fixes);
    let as_swift = || WaveOptions {
        voice_fixes: false,
        ..table()
    };
    let short = |o| render_with("harmony", "dark-pad", 120.0, "[[0,60,2,100]]", 1.0, o);
    assert!(db(&short(table())) > db(&short(as_swift())) + 6.0);
    let long = |o| {
        render_with(
            "harmony",
            "dark-pad",
            120.0,
            "[[0,60,8,100],[8,64,4,90]]",
            3.0,
            o,
        )
    };
    assert!(long(table()) == long(as_swift()));
}

/// The two parts of a lifted note are large and cancel: a voice taken over while one sounds goes on from its level.
#[test]
fn lifted_notes_that_steal_each_other_stay_in_bounds() {
    let notes: Vec<String> = (0..48)
        .map(|i| format!("[{i},{},2,127]", 48 + i % 12))
        .collect();
    let x = render_with(
        "harmony",
        "warm-pad",
        120.0,
        &format!("[{}]", notes.join(",")),
        6.0,
        table(),
    );
    let peak = x.iter().fold(0f64, |p, v| p.max(v.abs()));
    assert!(peak > 0.02 && peak < 2.0, "peak {peak}");
    let step = x
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0f64, f64::max);
    assert!(step < 0.2 * peak.max(0.1), "a step of {step}");
}

/// beats' own path is beats' envelope still: Swift's and the JS engine's goldens are rendered on it.
#[test]
fn the_parity_path_keeps_beats_envelope() {
    // `harmony` on beats' voice: attack 60 ms; two steps at 200 BPM decay in 120 ms, one in 60 ms
    let parity = WaveOptions {
        master: Master::Linear,
        ..Default::default()
    };
    let quiet = render_with("harmony", "warm-pad", 200.0, "[[0,60,1,100]]", 1.0, parity);
    assert!(db(&quiet) < -100.0, "{}", db(&quiet));
}

// ---- resonators

#[test]
fn a_resonator_takes_a_notes_gain() {
    for inst in RESONATORS {
        let at = |g: i32| {
            db(&render(
                inst,
                &format!(r#"[[0,57,2,100,{{"gain":{g}}}]]"#),
                0.8,
            ))
        };
        let plain = db(&render(inst, "[[0,57,2,100]]", 0.8));
        for g in [-12, -6, 6] {
            assert!(
                (at(g) - plain - f64::from(g)).abs() < 0.2,
                "{inst} gain {g}: {:.2} dB",
                at(g) - plain
            );
        }
    }
}

/// Two steps (what `len` is when nothing says otherwise) is the voice's own ring; a longer note rings longer, a shorter one
/// less, and a `decay` of the note's own is what it says whatever the length.
#[test]
fn a_longer_note_rings_a_resonator_longer() {
    for inst in RESONATORS {
        let tail = |n: &str| db(span(&render(inst, n, 1.2), 0.6, 1.1));
        let (one, two, four, eight) = (
            tail("[[0,57,1,100]]"),
            tail("[[0,57,2,100]]"),
            tail("[[0,57,4,100]]"),
            tail("[[0,57,8,100]]"),
        );
        assert!(
            one < two - 2.0 && two < four - 1.0 && four < eight - 0.5,
            "{inst}: {one:.1} {two:.1} {four:.1} {eight:.1}"
        );
        assert_eq!(
            render(inst, r#"[[0,57,2,100,{"decay":700}]]"#, 0.8),
            render(inst, r#"[[0,57,8,100,{"decay":700}]]"#, 0.8),
            "{inst}"
        );
    }
}

#[test]
fn a_resonator_falls_onto_its_note_and_ends_in_tune() {
    for inst in RESONATORS {
        let x = render(inst, r#"[[0,69,8,100,{"pitchDrop":12}]]"#, 0.6);
        // (by the lowest partial itself: a membrane's second, 1.594 up, is the louder)
        let early = semis(partial(span(&x, 0.004, 0.014), hz(69), -1.0, 13.0), 69);
        let late = semis(partial(span(&x, 0.2, 0.3), hz(69), -2.0, 2.0), 69);
        assert!(early > 5.0, "{inst} starts {early:.2} semitones up");
        assert!(late.abs() < 0.3, "{inst} ends {late:.2} semitones off");
    }
}

#[test]
fn a_resonator_glides_from_the_note_before_in_the_time_it_is_given() {
    for inst in ["resonator-string", "resonator-bar", "resonator-membrane"] {
        let run = |ms: u32| {
            render(
                inst,
                &format!(r#"[[0,69,4,100],[2,76,8,100,{{"glide":{ms}}}]]"#),
                1.2,
            )
        };
        // 40 ms into the second note (at 250 ms)
        let at = |x: &[f64]| semis(pitch(span(x, 0.275, 0.305), 400.0, 740.0), 69);
        let (quick, slow) = (at(&run(30)), at(&run(300)));
        assert!(
            quick > 6.0,
            "{inst}: 30 ms is there, {quick:.2} semitones up"
        );
        assert!(
            slow > 0.2 && slow < 3.0,
            "{inst}: 300 ms is on its way, {slow:.2} semitones up"
        );
        let end = semis(pitch(span(&run(300), 0.75, 0.85), 400.0, 740.0), 76);
        assert!(end.abs() < 0.3, "{inst} lands {end:.2} semitones off");
    }
}

/// A slide is one body going on: no louder than a struck note, no click, and heard as loud as the note asks.
#[test]
fn a_slide_on_a_resonator_is_smooth_and_as_loud_as_its_note() {
    for inst in RESONATORS {
        let peak = |x: &[f64]| x.iter().fold(0f64, |p, v| p.max(v.abs()));
        let struck = render(inst, "[[0,57,4,100],[8,64,4,100]]", 2.0);
        let slid = render(inst, r#"[[0,57,4,100],[8,64,4,100,{"glide":80}]]"#, 2.0);
        assert!(
            peak(&slid) < 1.6 * peak(&struck),
            "{inst}: {} against {}",
            peak(&slid),
            peak(&struck)
        );
        let (a, b) = (db(span(&slid, 1.1, 1.4)), db(span(&struck, 1.1, 1.4)));
        assert!(
            (a - b).abs() < 7.0,
            "{inst}: the slid note is {:.1} dB from the struck one",
            a - b
        );
        // back and forth, fast and far, it stays bounded
        let wild: Vec<String> = (0..32)
            .map(|i| {
                format!(
                    r#"[{i},{},4,127,{{"glide":60}}]"#,
                    if i % 2 == 0 { 36 } else { 84 }
                )
            })
            .collect();
        let x = render(inst, &format!("[{}]", wild.join(",")), 4.5);
        assert!(
            x.iter().all(|v| v.is_finite()) && peak(&x) < 3.0,
            "{inst}: {}",
            peak(&x)
        );
    }
}

// ---- plucked and sung

#[test]
fn a_plucked_and_a_sung_note_fall_and_glide() {
    for inst in [
        "acoustic-guitar",
        "electric-guitar",
        "pluck",
        "sitar",
        "voice-robot",
    ] {
        let plain = render(inst, "[[0,57,4,100]]", 0.6);
        let drop = render(inst, r#"[[0,57,4,100,{"pitchDrop":12}]]"#, 0.6);
        assert!(
            db(&drop
                .iter()
                .zip(&plain)
                .map(|(a, b)| a - b)
                .collect::<Vec<_>>())
                > db(&plain) - 20.0,
            "{inst} pitch-drop"
        );
        let end = pitch(span(&drop, 0.2, 0.35), 180.0, 520.0);
        assert!(
            semis(end, 57).abs() < 0.6,
            "{inst} falls onto its note: {:.2}",
            semis(end, 57)
        );
        let run = |ms: u32| {
            render(
                inst,
                &format!(r#"[[0,57,4,100],[2,64,8,100,{{"glide":{ms}}}]]"#),
                1.2,
            )
        };
        let at = |x: &[f64]| semis(pitch(span(x, 0.28, 0.32), 200.0, 345.0), 57);
        let (quick, slow) = (at(&run(30)), at(&run(600)));
        assert!(
            quick > 5.5 && slow < 3.0,
            "{inst}: 40 ms on, 30 ms is {quick:.2} up and 600 ms {slow:.2}"
        );
    }
}

// ---- drums

#[test]
fn every_kit_has_its_own_clap_and_the_lofi_kit_its_own_snare_and_hats() {
    for kind in ["kick", "snare", "clap", "hat", "openhat", "crash"] {
        assert_eq!(
            kit_voice(kind, "drums"),
            drum_voice(kind, "drums"),
            "the default kit is beats' own"
        );
        assert_eq!(kit_voice(kind, "not-a-kit"), drum_voice(kind, "drums"));
    }
    let hit = |note: i64, kit: &str| {
        let params = format!(
            r#"{{"tempo":120,"steps":16,"parts":{{"clap":{{"notes":[[0,{note},1,110]],"instrument":"{kit}"}}}}}}"#
        );
        let p = Project::from_json(
            &djrust::roll::envelope(&JsonValue::parse(&params).unwrap()).unwrap(),
        );
        let mut r = WaveRunner::new(SR, table());
        r.load(&p);
        r.play();
        let mut out = vec![0f32; (0.5 * SR) as usize];
        let n = out.len();
        r.process_at(&mut out, None, n, 0);
        out.into_iter().map(f64::from).collect::<Vec<f64>>()
    };
    let claps: Vec<Vec<f64>> = synth_drum_kits().iter().map(|k| hit(39, k)).collect();
    let own = db(&hit(39, "drums"));
    for (i, a) in claps.iter().enumerate() {
        assert!(
            (db(a) - own).abs() < 3.0,
            "{}'s clap is {:.1} dB from the default's",
            synth_drum_kits()[i],
            db(a) - own
        );
        assert!(
            claps[..i].iter().all(|b| a != b),
            "{}'s clap is another kit's",
            synth_drum_kits()[i]
        );
    }
    for note in [38, 42] {
        let (lofi, plain) = (hit(note, "drums-lofi"), hit(note, "drums"));
        assert!(
            lofi != plain && (db(&lofi) - db(&plain)).abs() < 4.0,
            "note {note}: {:.1} dB",
            db(&lofi) - db(&plain)
        );
    }
}

// ---- the stingers' names

#[test]
fn the_stinger_names_are_voices_of_their_own() {
    let mut heard = vec![render("supersaw", "[[0,60,4,100]]", 1.0)];
    for inst in ["airhorn", "booj", "metallic", "noise-hit"] {
        let x = render(inst, "[[0,60,4,100]]", 1.0);
        assert!(db(&x) > -45.0, "{inst} at {}", db(&x));
        assert!(!heard.contains(&x), "{inst} is a voice already heard");
        heard.push(x);
    }
}

// ---- the sub family's names

/// `sub-bass`, `808-bass` and `subdrop` were one sine. The sub is as it was; the 808 and the drop fall onto its note.
#[test]
fn the_808_and_the_subdrop_are_not_the_sub() {
    let note = "[[0,36,8,100]]";
    let sub = render("sub-bass", note, 1.0);
    let (e, d) = (render("808-bass", note, 1.0), render("subdrop", note, 1.0));
    for (name, x) in [("808-bass", &e), ("subdrop", &d)] {
        assert!((db(x) - db(&sub)).abs() < 8.0, "{name} at {} dB, the sub at {}", db(x), db(&sub));
    }
    // cycles a second, off the rising zero crossings: high at first, on the note once the fall is over
    let sr = SR as usize;
    let hz = |x: &[f64], from: f64, to: f64| {
        let x = &x[(from * sr as f64) as usize..(to * sr as f64) as usize];
        x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (to - from)
    };
    assert!(hz(&d, 0.0, 0.1) > 1.8 * hz(&sub, 0.0, 0.1), "the drop starts high: {}", hz(&d, 0.0, 0.1));
    assert!((hz(&d, 0.6, 0.95) - hz(&sub, 0.6, 0.95)).abs() < 4.0 && (hz(&e, 0.3, 0.8) - hz(&sub, 0.3, 0.8)).abs() < 4.0, "both end on the note");
}
