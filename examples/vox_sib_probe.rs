//! A sibilant against its vowel, per voice preset: `cargo run --release --example vox_sib_probe`.
//!
//! Sings `sa`, `sha`, `fa`, `ka` and a plain `aa` on one formant voice at 48 kHz (E4) and prints, in dB:
//! the consonant's RMS over its noise window against the vowel's RMS once it has settled (Jongman,
//! Wayland & Wong measured an English /s/ about 10 dB under its vowel, /sh/ 9, /f/ 17), and the share
//! of the consonant window's energy above 6 kHz and 10 kHz. Research tool for
//! docs/research/vox-sibilance.md; it changes nothing.
use djrust::fx::formant::{preset, FormantVoice, Syllable, PRESETS};

const SR: f64 = 48_000.0;

fn render(name: &str, syl: &str, ms: f64) -> Vec<f64> {
    let p = preset(name).unwrap().params;
    let mut v = FormantVoice::new(7);
    v.start(&p, 329.63, Syllable::parse(syl), SR);
    (0..(ms * 0.001 * SR) as usize)
        .map(|_| v.sample(&p, 1.0, SR))
        .collect()
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|s| s * s).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// Energy share above `fc`: a 4th-order Butterworth high-pass (two RBJ sections).
fn above(x: &[f64], fc: f64) -> f64 {
    let mut y = x.to_vec();
    for q in [0.5412, 1.3066] {
        let w = 2.0 * std::f64::consts::PI * fc / SR;
        let (cw, sw) = (w.cos(), w.sin());
        let a = sw / (2.0 * q);
        let a0 = 1.0 + a;
        let (b0, b1, b2) = (
            (1.0 + cw) / 2.0 / a0,
            -(1.0 + cw) / a0,
            (1.0 + cw) / 2.0 / a0,
        );
        let (a1, a2) = (-2.0 * cw / a0, (1.0 - a) / a0);
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        for s in y.iter_mut() {
            let o = b0 * *s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
            x2 = x1;
            x1 = *s;
            y2 = y1;
            y1 = o;
            *s = o;
        }
    }
    db(rms(&y) / rms(x).max(1e-12))
}

fn main() {
    let n = |ms: f64| (ms * 0.001 * SR) as usize;
    println!(
        "{:12} {:4} {:>9} {:>9} {:>9} {:>9}",
        "voice", "syl", "cons dB", "vs vowel", ">6k", ">10k"
    );
    for pr in PRESETS.iter() {
        let vowel = render(pr.name, "aa", 400.0);
        let vr = rms(&vowel[n(200.0)..n(350.0)]);
        for syl in ["sa", "sha", "fa", "ka"] {
            let x = render(pr.name, syl, 400.0);
            // the noise window: from the note's start to the onset's voicing (ka: its burst and aspiration)
            let w = &x[n(2.0)..n(45.0)];
            println!(
                "{:12} {:4} {:9.1} {:9.1} {:9.1} {:9.1}",
                pr.name,
                syl,
                db(rms(w)),
                db(rms(w) / vr),
                above(w, 6000.0),
                above(w, 10000.0)
            );
        }
    }
}
