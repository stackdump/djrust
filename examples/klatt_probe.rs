//! The Klatt voice against the others, one bare voice at 48 kHz: `cargo run --release --example klatt_probe`.
//!
//! For each preset and syllable: the consonant window's RMS (2-45 ms) against the settled vowel's
//! (200-350 ms), the share of the window's energy above 6 and 10 kHz, the vowel's level, and the time
//! the voicing takes to arrive (the first 5 ms window within 6 dB of the settled vowel's level).
//! Then the CPU cost per voice-second. Research tool for docs/research/klatt-voice.md; it changes nothing.
use djrust::fx::formant::{preset, FormantVoice, Syllable};
use std::time::Instant;

const SR: f64 = 48_000.0;

fn render(name: &str, syl: &str, hz: f64, ms: f64) -> Vec<f64> {
    let p = preset(name).unwrap().params;
    let mut v = FormantVoice::new(7);
    v.start(&p, hz, Syllable::parse(syl), SR);
    (0..(ms * 0.001 * SR) as usize).map(|_| v.sample(&p, 1.0, SR)).collect()
}
fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|s| s * s).sum::<f64>() / x.len().max(1) as f64).sqrt()
}
fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}
fn above(x: &[f64], fc: f64) -> f64 {
    let mut y = x.to_vec();
    for q in [0.5412, 1.3066] {
        let w = 2.0 * std::f64::consts::PI * fc / SR;
        let (cw, sw) = (w.cos(), w.sin());
        let a = sw / (2.0 * q);
        let a0 = 1.0 + a;
        let (b0, b1, b2) = ((1.0 + cw) / 2.0 / a0, -(1.0 + cw) / a0, (1.0 + cw) / 2.0 / a0);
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
    let voices = ["robot", "talkbox", "choir-aah", "klatt", "klatt-robot"];
    println!("{:12} {:4} {:>8} {:>8} {:>7} {:>7} {:>8}", "voice", "syl", "vowel", "vs vow", ">6k", ">10k", "voice@ms");
    for name in voices {
        let vowel = render(name, "aa", 329.63, 400.0);
        let vr = rms(&vowel[n(200.0)..n(350.0)]);
        for syl in ["sa", "sha", "fa", "tha", "za", "ka", "ta", "pa", "ha"] {
            let x = render(name, syl, 329.63, 400.0);
            // voicing's arrival: first 5 ms window within 6 dB of the vowel, little above 3 kHz
            let mut at = 80.0;
            for k in 0..80 {
                let s = &x[n(k as f64)..n(k as f64 + 5.0)];
                if db(rms(s) / vr) > -6.0 && above(s, 3000.0) < -10.0 {
                    at = k as f64;
                    break;
                }
            }
            // the consonant's window: from 2 ms to 3 ms before voicing (at most 45 ms, as before)
            let end = (at - 3.0).clamp(8.0, 45.0);
            let w = &x[n(2.0)..n(end)];
            println!(
                "{:12} {:4} {:8.1} {:8.1} {:7.1} {:7.1} {:8.0}",
                name, syl, db(vr), db(rms(w) / vr), above(w, 6000.0), above(w, 10000.0), at
            );
        }
        // high note: the vowel's level at A5 (F1 tracking)
        let hi = render(name, "ee", 880.0, 400.0);
        println!("{:12} ee@A5 {:8.1}", name, db(rms(&hi[n(200.0)..n(350.0)])));
    }
    println!("\nCPU, one voice, 'sa' notes of 250 ms for 60 s at 48 kHz:");
    for name in ["robot", "robot-choir", "talkbox", "choir-aah", "klatt", "klatt-robot"] {
        let p = preset(name).unwrap().params;
        let mut v = FormantVoice::new(3);
        let mut acc = 0.0;
        let t0 = Instant::now();
        let note = n(250.0);
        for k in 0..(60.0 * SR) as usize {
            if k % note == 0 {
                v.start(&p, 220.0 * (1.0 + (k / note % 5) as f64 * 0.12), Syllable::parse("sa"), SR);
            }
            acc += v.sample(&p, 1.0, SR);
        }
        let s = t0.elapsed().as_secs_f64();
        println!("{:12} {:7.2} ms per voice-second  ({:.3} % of one core) {}", name, s / 60.0 * 1000.0, s / 60.0 * 100.0, if acc.is_nan() { "nan" } else { "" });
    }
}
