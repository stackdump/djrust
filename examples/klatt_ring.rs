//! Why does the sung voice ring? One bare voice at 48 kHz: `cargo run --release --example klatt_ring`.
//!
//! For each voice (robot, talkbox, klatt, klatt-robot), pitch and vowel, a held vowel's steady part
//! (300-500 ms; vibrato, spring, scoop and drift off, so the harmonics stand still) is measured:
//!
//! - **whistle**: the strongest harmonic's share of the 1.8-6 kHz band's harmonic power, dB (0: one
//!   harmonic is the whole band, a whistle; a damped vowel spreads it over several).
//! - **neff**: the band's effective number of harmonics (1 / sum of squared shares).
//! - **prom**: F3-F5's peak prominence: the harmonic nearest each formant over the mean of the
//!   harmonics two either side, dB, averaged.
//! - **sustain**: how much of the 2-6 kHz band's energy survives to the quietest quarter of each
//!   pitch period (phase-folded over the window), dB against its loudest quarter. Near 0: the high
//!   formants ring through the whole period and never die between glottal pulses; a damped tract
//!   falls 15-25 dB between them.
//! - **f1sus**: the same for 200-1000 Hz (F1's ring).
//!
//! Then a coda's tail (`a.t`: the level after voicing stops) and an aspiration's spectral crest
//! (`ka`), and, with `--wav FILE [secs-per-section]`, a rendered program's 10 ms envelope per
//! section: the floor between notes says whether a reverb or an echo is sounding there.
//!
//! `KLATT_DAMP=x` (env) overrides the Klatt presets' `damping`. Research tool for
//! docs/research/klatt-ring.md; it changes nothing.
use djrust::fx::formant::{preset, FormantVoice, Syllable, VoiceParams};
use std::f64::consts::PI;

const SR: f64 = 48_000.0;

fn params(name: &str, still: bool) -> VoiceParams {
    let mut p = preset(name).unwrap().params;
    if let Ok(d) = std::env::var("KLATT_DAMP") {
        if name.starts_with("klatt") {
            p.tract_damping = d.parse().unwrap();
        }
    }
    if still {
        p.vibrato_depth = 0.0;
        p.pitch_spring = 0.0;
        p.scoop = 0.0;
        p.drift = 0.0;
        p.vibrato_wander = 0.0;
    }
    p
}

fn render(p: &VoiceParams, syl: &str, hz: f64, ms: f64) -> Vec<f64> {
    let mut v = FormantVoice::new(7);
    v.start(p, hz, Syllable::parse(syl), SR);
    (0..(ms * 0.001 * SR) as usize).map(|_| v.sample(p, 1.0, SR)).collect()
}

/// A note held `hold_ms`, then its coda begun (as the runner does when the vowel's time is up).
fn render_coda(p: &VoiceParams, syl: &str, hz: f64, hold_ms: f64, after_ms: f64) -> Vec<f64> {
    let mut v = FormantVoice::new(7);
    v.start(p, hz, Syllable::parse(syl), SR);
    let mut out: Vec<f64> = (0..(hold_ms * 0.001 * SR) as usize).map(|_| v.sample(p, 1.0, SR)).collect();
    v.begin_coda(p, SR);
    out.extend((0..(after_ms * 0.001 * SR) as usize).map(|_| v.sample(p, 1.0, SR)));
    out
}

fn rms(x: &[f64]) -> f64 {
    (x.iter().map(|s| s * s).sum::<f64>() / x.len().max(1) as f64).sqrt()
}
fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

fn biquad(x: &mut [f64], high: bool, fc: f64, q: f64) {
    let w = 2.0 * PI * fc / SR;
    let (cw, sw) = (w.cos(), w.sin());
    let a = sw / (2.0 * q);
    let a0 = 1.0 + a;
    let (b0, b1, b2) = if high {
        ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0)
    } else {
        ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0)
    };
    let (b0, b1, b2, a1, a2) = (b0 / a0, b1 / a0, b2 / a0, -2.0 * cw / a0, (1.0 - a) / a0);
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    for s in x.iter_mut() {
        let o = b0 * *s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = *s;
        y2 = y1;
        y1 = o;
        *s = o;
    }
}
fn band(x: &[f64], lo: f64, hi: f64) -> Vec<f64> {
    let mut y = x.to_vec();
    for q in [0.5412, 1.3066] {
        biquad(&mut y, true, lo, q);
    }
    for q in [0.5412, 1.3066] {
        biquad(&mut y, false, hi, q);
    }
    y
}

/// Harmonic `h`'s amplitude (Hann-windowed projection).
fn harmonic(x: &[f64], f: f64) -> f64 {
    let n = x.len();
    let (mut re, mut im, mut wsum) = (0.0, 0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / n as f64).cos());
        let a = 2.0 * PI * f * i as f64 / SR;
        re += w * v * a.cos();
        im += w * v * a.sin();
        wsum += w;
    }
    2.0 * (re * re + im * im).sqrt() / wsum
}

/// Phase-folded band energy: the quietest quarter against the loudest, dB.
fn sustain(x: &[f64], f0: f64, lo: f64, hi: f64) -> f64 {
    let y = band(x, lo, hi);
    let nb = 48;
    let mut e = vec![0.0; nb];
    for (i, v) in y.iter().enumerate().skip(2000) {
        let ph = (i as f64 * f0 / SR).fract();
        e[((ph * nb as f64) as usize).min(nb - 1)] += v * v;
    }
    let mut s = e.clone();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = nb / 4;
    let lo_e: f64 = s[..q].iter().sum::<f64>();
    let hi_e: f64 = s[nb - q..].iter().sum::<f64>();
    10.0 * (lo_e / hi_e.max(1e-30)).max(1e-12).log10()
}

struct M {
    whistle: f64,
    neff: f64,
    prom: f64,
    sus: f64,
    f1sus: f64,
    sfl: f64,
}

fn measure(p: &VoiceParams, vowel: &str, hz: f64) -> M {
    let x = render(p, vowel, hz, 520.0);
    let w = &x[(0.3 * SR) as usize..(0.5 * SR) as usize];
    // harmonics in the 1.8-6 kHz band
    let mut amps = vec![];
    let hmax = (7000.0 / hz) as usize;
    let a: Vec<f64> = (0..=hmax).map(|h| if h == 0 { 0.0 } else { harmonic(w, h as f64 * hz) }).collect();
    for h in 1..=hmax {
        let f = h as f64 * hz;
        if (1800.0..6000.0).contains(&f) {
            amps.push(a[h] * a[h]);
        }
    }
    let tot: f64 = amps.iter().sum();
    let mx = amps.iter().cloned().fold(0.0, f64::max);
    let neff = if tot > 0.0 { tot * tot / amps.iter().map(|q| q * q).sum::<f64>() } else { 0.0 };
    // F3-F5 prominence, at the vowel's own formants (formant() gives where the voice is)
    let mut v = FormantVoice::new(7);
    v.start(p, hz, Syllable::parse(vowel), SR);
    for _ in 0..(0.3 * SR) as usize {
        v.sample(p, 1.0, SR);
    }
    let fs = v.formants();
    let mut pr = vec![];
    for &f in &fs[2..5] {
        let h = (f / hz).round() as usize;
        if h >= 3 && h + 2 <= hmax {
            pr.push(db(a[h]) - 0.5 * (db(a[h - 2]) + db(a[h + 2])));
        }
    }
    let prom = if pr.is_empty() { f64::NAN } else { pr.iter().sum::<f64>() / pr.len() as f64 };
    M {
        whistle: 10.0 * (mx / tot.max(1e-30)).log10(),
        neff,
        prom,
        sfl: db(rms(&band(w, 2000.0, 4000.0))) - db(rms(&band(w, 60.0, 2000.0))),
        sus: sustain(w, hz, 2000.0, 6000.0),
        f1sus: sustain(w, hz, 200.0, 1000.0),
    }
}

fn wav(path: &str, sec: f64) {
    let b = std::fs::read(path).unwrap();
    // find "data"
    let mut i = 12;
    let (mut ch, mut sr) = (2usize, 48000usize);
    let mut data = &b[..0];
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if id == b"fmt " {
            ch = u16::from_le_bytes(b[i + 10..i + 12].try_into().unwrap()) as usize;
            sr = u32::from_le_bytes(b[i + 12..i + 16].try_into().unwrap()) as usize;
        }
        if id == b"data" {
            data = &b[i + 8..(i + 8 + len).min(b.len())];
            break;
        }
        i += 8 + len + (len & 1);
    }
    let x: Vec<f64> = data
        .chunks_exact(2 * ch)
        .map(|f| (0..ch).map(|c| i16::from_le_bytes([f[2 * c], f[2 * c + 1]]) as f64 / 32768.0).sum::<f64>() / ch as f64)
        .collect();
    let hop = sr / 100;
    let env: Vec<f64> = x.chunks(hop).map(|c| db(rms(c))).collect();
    let per = (sec * 100.0) as usize;
    println!("{path}: {} s, sections of {sec} s; 10 ms envelope dBFS: p5 p25 p50 p95, and the runs of >=150 ms under p50-30 dB", x.len() / sr);
    for (k, s) in env.chunks(per).enumerate() {
        let mut v = s.to_vec();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pc = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
        let floor = pc(0.5) - 30.0;
        let mut run = 0;
        let mut runs = 0;
        for &e in s {
            if e < floor {
                run += 1;
            } else {
                if run >= 15 {
                    runs += 1;
                }
                run = 0;
            }
        }
        println!("  {:2} {:6.1} {:6.1} {:6.1} {:6.1}   silent runs {}", k, pc(0.05), pc(0.25), pc(0.5), pc(0.95), runs);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--ltas") {
        for f in &args[i + 1..] {
            ltas(f);
        }
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--wav") {
        let sec = args.get(i + 2).map_or(6.857, |s| s.parse().unwrap());
        wav(&args[i + 1], sec);
        return;
    }
    if args.iter().any(|a| a == "--sweep") {
        sweep();
        return;
    }
    let voices = ["robot", "talkbox", "klatt", "klatt-robot"];
    println!("held vowels, still pitch, 300-500 ms");
    println!("{:12} {:5} {:4} {:>8} {:>6} {:>6} {:>8} {:>7}", "voice", "hz", "vow", "whistle", "neff", "prom", "sustain", "f1sus");
    let mut summary = vec![];
    for name in voices {
        let p = params(name, true);
        let mut acc = [0.0; 5];
        let mut n = 0.0;
        for hz in [164.81, 246.94, 329.63, 493.88, 659.26, 880.0] {
            for vw in ["a", "e", "i", "o", "ah"] {
                let m = measure(&p, vw, hz);
                println!("{:12} {:5.0} {:4} {:8.1} {:6.1} {:6.1} {:8.1} {:7.1}", name, hz, vw, m.whistle, m.neff, m.prom, m.sus, m.f1sus);
                acc[0] += m.whistle;
                acc[1] += m.neff;
                acc[2] += if m.prom.is_nan() { 0.0 } else { m.prom };
                acc[3] += m.sus;
                acc[4] += m.f1sus;
                n += 1.0;
            }
        }
        summary.push((name, acc.map(|a| a / n)));
    }
    println!("\nmeans over 6 pitches x 5 vowels");
    println!("{:12} {:>8} {:>6} {:>6} {:>8} {:>7}", "voice", "whistle", "neff", "prom", "sustain", "f1sus");
    for (name, a) in &summary {
        println!("{:12} {:8.1} {:6.1} {:6.1} {:8.1} {:7.1}", name, a[0], a[1], a[2], a[3], a[4]);
    }
    // as sung (vibrato, spring and drift on): the same at E4 and B4
    println!("\nas sung (vibrato etc. on), E4/B4 'a' and 'i': whistle / sustain");
    for name in voices {
        let p = params(name, false);
        let mut s = String::new();
        for hz in [329.63, 493.88] {
            for vw in ["a", "i"] {
                let m = measure(&p, vw, hz);
                s += &format!("  {:.0}{}: {:5.1} / {:5.1}", hz, vw, m.whistle, m.sus);
            }
        }
        println!("{:12}{s}", name);
    }
    // the tail after voicing stops: `a.t` held 250 ms, then its coda; level per 5 ms against the vowel
    println!("\ncoda tail, 'a.t' at E4: 5 ms RMS after the coda starts, dB re the vowel (0-60 ms)");
    for name in voices {
        let p = params(name, true);
        let x = render_coda(&p, "a.t", 329.63, 250.0, 80.0);
        let n = |ms: f64| (ms * 0.001 * SR) as usize;
        let vr = rms(&x[n(150.0)..n(250.0)]);
        let mut s = String::new();
        for k in 0..12 {
            let a = n(250.0 + k as f64 * 5.0);
            s += &format!(" {:6.1}", db(rms(&x[a..a + n(5.0)]) / vr));
        }
        println!("{:12}{s}", name);
    }
    // the decay after a vowel-less burst, and the aspiration's crest
    println!("\n'ka' at E4: the 1-6 kHz spectral crest of 15-35 ms (dB, max bin over mean), level per 5 ms 0-60 ms re vowel");
    for name in voices {
        let p = params(name, true);
        let x = render(&p, "ka", 329.63, 400.0);
        let n = |ms: f64| (ms * 0.001 * SR) as usize;
        let vr = rms(&x[n(250.0)..n(350.0)]);
        let w = &x[n(15.0)..n(15.0) + 1024];
        let mut fft = djrust::musicality::fft::Fft::new(1024);
        let win: Vec<f64> = w.iter().enumerate().map(|(i, v)| v * 0.5 * (1.0 - (2.0 * PI * i as f64 / 1024.0).cos())).collect();
        let pk = fft.zrip(&win);
        let mags: Vec<f64> = (0..512).map(|k| pk.re[k] * pk.re[k] + pk.im[k] * pk.im[k]).collect();
        let (lo, hi) = ((1000.0 / SR * 1024.0) as usize, (6000.0 / SR * 1024.0) as usize);
        let sl = &mags[lo..hi];
        let crest = 10.0 * (sl.iter().cloned().fold(0.0, f64::max) / (sl.iter().sum::<f64>() / sl.len() as f64)).log10();
        let mut s = String::new();
        for k in 0..12 {
            let a = n(k as f64 * 5.0);
            s += &format!(" {:6.1}", db(rms(&x[a..a + n(5.0)]) / vr));
        }
        println!("{:12} crest {:5.1} |{s}", name, crest);
    }
}

/// The Klatt presets' means at a range of `tract_damping`, with the vowel's level (E4 "a", A5 "ee")
/// and the coda tail (`a.t`, 10-15 and 20-25 ms after the coda starts, re the vowel).
fn sweep() {
    println!("{:12} {:>5} {:>8} {:>6} {:>6} {:>8} {:>7} {:>7} {:>7} {:>7} {:>7}", "voice", "damp", "2-4k", "promHi", "prom", "sustain", "f1sus", "E4a dB", "A5ee dB", "coda15", "coda25");
    for name in ["robot", "talkbox", "klatt", "klatt-robot"] {
        let ds: &[f64] = if name.starts_with("klatt") { &[0.0, 0.35, 0.7, 1.0, 1.2, 2.0, 3.0] } else { &[0.0] };
        for &d in ds {
            let mut p = params(name, true);
            p.tract_damping = d;
            let mut acc = [0.0; 6];
            let mut n = 0.0;
            for hz in [164.81, 246.94, 329.63, 493.88, 659.26, 880.0] {
                for vw in ["a", "e", "i", "o", "ah"] {
                    let m = measure(&p, vw, hz);
                    acc[0] += m.sfl;
                    acc[1] += m.neff;
                    acc[2] += if m.prom.is_nan() { 0.0 } else { m.prom };
                    acc[3] += m.sus;
                    acc[4] += m.f1sus;
                    if hz > 600.0 && !m.prom.is_nan() {
                        acc[5] += m.prom;
                    }
                    n += 1.0;
                }
            }
            let mut a = acc.map(|x| x / n);
            a[5] = acc[5] / 10.0;
            a[1] = a[5];
            let nn = |ms: f64| (ms * 0.001 * SR) as usize;
            let e4 = render(&p, "a", 329.63, 500.0);
            let a5 = render(&p, "ee", 880.0, 500.0);
            let x = render_coda(&p, "a.t", 329.63, 250.0, 80.0);
            let vr = rms(&x[nn(150.0)..nn(250.0)]);
            println!(
                "{:12} {:5.2} {:8.1} {:6.1} {:6.1} {:8.1} {:7.1} {:7.1} {:7.1} {:7.1} {:7.1}",
                name, d, a[0], a[1], a[2], a[3], a[4],
                db(rms(&e4[nn(300.0)..nn(500.0)])),
                db(rms(&a5[nn(300.0)..nn(500.0)])),
                db(rms(&x[nn(260.0)..nn(265.0)]) / vr),
                db(rms(&x[nn(270.0)..nn(275.0)]) / vr),
            );
        }
    }
}

fn read_mono(path: &str) -> Vec<f64> {
    let b = std::fs::read(path).unwrap();
    let mut i = 12;
    let mut ch = 2usize;
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
        if id == b"fmt " {
            ch = u16::from_le_bytes(b[i + 10..i + 12].try_into().unwrap()) as usize;
        }
        if id == b"data" {
            return b[i + 8..(i + 8 + len).min(b.len())]
                .chunks_exact(2 * ch)
                .map(|f| (0..ch).map(|c| i16::from_le_bytes([f[2 * c], f[2 * c + 1]]) as f64 / 32768.0).sum::<f64>() / ch as f64)
                .collect();
        }
        i += 8 + len + (len & 1);
    }
    vec![]
}

/// A rendered phrase's long-term spectrum: how far its 1.5-5 kHz formant peaks stand over a
/// 700 Hz-smoothed copy of itself (dB: the mean of the positive excess, and the largest), the 2-4 kHz
/// band against 60 Hz-2 kHz, and the floor between notes (5th percentile of the 10 ms envelope
/// against its 95th).
fn ltas(path: &str) {
    let x = read_mono(path);
    let n = 4096;
    let mut fft = djrust::musicality::fft::Fft::new(n);
    let win: Vec<f64> = (0..n).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / n as f64).cos())).collect();
    let mut acc = vec![0.0; n / 2];
    let mut k = 0;
    let mut frames = 0;
    while k + n <= x.len() {
        let seg: Vec<f64> = (0..n).map(|i| x[k + i] * win[i]).collect();
        if rms(&seg) > 1e-4 {
            let pk = fft.zrip(&seg);
            for b in 0..n / 2 {
                acc[b] += pk.re[b] * pk.re[b] + pk.im[b] * pk.im[b];
            }
            frames += 1;
        }
        k += n / 4;
    }
    let hz = SR / n as f64;
    let dbs: Vec<f64> = acc.iter().map(|a| 10.0 * (a / frames.max(1) as f64 + 1e-30).log10()).collect();
    let half = (350.0 / hz) as usize;
    let (lo, hi) = ((1500.0 / hz) as usize, (5000.0 / hz) as usize);
    let mut ex = vec![];
    for b in lo..hi {
        let sm: f64 = dbs[b - half..=b + half].iter().sum::<f64>() / (2 * half + 1) as f64;
        ex.push(dbs[b] - sm);
    }
    let pos: Vec<f64> = ex.iter().cloned().filter(|e| *e > 0.0).collect();
    let mean_pos = pos.iter().sum::<f64>() / pos.len().max(1) as f64;
    let max_ex = ex.iter().cloned().fold(f64::MIN, f64::max);
    let band = |a: f64, b: f64| -> f64 {
        10.0 * (acc[(a / hz) as usize..(b / hz) as usize].iter().sum::<f64>()).log10()
    };
    let env: Vec<f64> = x.chunks(480).map(|c| db(rms(c))).collect();
    let mut v = env.clone();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pc = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    println!(
        "{:34} peaks {:5.2} dB (max {:5.1})  2-4k {:6.1} dB  floor {:6.1} dB",
        path.rsplit('/').next().unwrap(),
        mean_pos,
        max_ex,
        band(2000.0, 4000.0) - band(60.0, 2000.0),
        pc(0.05) - pc(0.95)
    );
}
