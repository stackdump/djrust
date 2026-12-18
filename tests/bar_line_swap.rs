//! The hand-over at a bar line with `WaveOptions::bar_line_swap` (on in `WaveOptions::extended`, what the app and
//! BeatScript's renderers play): the playing project plays its bar's last step, the waiting one goes in after it
//! and plays its first step on the bar line, and the same song carried on is prepared from that bar line. Swift's
//! hand-over (the option off, what the parity fixtures run) takes the swap tick for itself and plays nothing in it.
//!
//! Found by BeatScript's section-slip regression (2026-12): a render whose parts set a `kit=` played each section a
//! sixteenth later than the one before, dropped the last sixteenth before every section change, and started each
//! later section on its last bar.

use djrust::wave::*;
use djrust::{compose, JsonObject, Project};

const SR: f64 = 22_050.0;

fn project(genre: &str, seed: f64) -> Project {
    let mut ov = JsonObject::new();
    ov.set("seed", seed.into());
    compose(genre, &ov.into())
}

fn opts(bar_line_swap: bool) -> WaveOptions {
    WaveOptions {
        bar_line_swap,
        ..WaveOptions::default()
    }
}

/// A runner playing `p` from its top (at the song's own tempo), recording its anchors.
fn playing(p: &Project, o: &WaveOptions) -> WaveRunner {
    let mut r = WaveRunner::new(SR, o.clone());
    r.record_events = true;
    r.load_prepared(WaveRunner::prepare(p, SR, o, 0));
    r.play();
    r
}

fn run(r: &mut WaveRunner, from: i64, blocks: usize) -> i64 {
    let mut l = vec![0f32; 128];
    let mut rr = vec![0f32; 128];
    let mut frame = from;
    for _ in 0..blocks {
        r.process_at(&mut l, Some(&mut rr), 128, frame);
        frame += 128;
    }
    frame
}

/// The anchors of the steps that played (a swap's own anchor is not a step), as (frame, generation, tick).
fn steps(r: &mut WaveRunner) -> Vec<(i64, i32, i32)> {
    std::mem::take(&mut r.anchors)
        .into_iter()
        .filter(|a| !a.flags.contains(TickAnchorFlags::SWAP))
        .map(|a| (a.frame, a.generation, a.tick))
        .collect()
}

/// Frames a step of `p` lasts.
fn spt(p: &Project) -> f64 {
    SR * 60.0
        / WaveRunner::prepare(p, SR, &WaveOptions::default(), 0)
            .graph
            .tempo
        / 4.0
}

/// Every played step is one step after the one before it: no tick goes by without a step.
fn assert_no_gap(s: &[(i64, i32, i32)], spt: f64) {
    for w in s.windows(2) {
        let d = (w[1].0 - w[0].0) as f64;
        assert!(
            (d - spt).abs() <= 1.0,
            "a step {d} frames after the one before ({:?} -> {:?})",
            w[0],
            w[1]
        );
    }
}

#[test]
fn a_new_project_goes_in_after_the_bars_last_step_and_starts_on_the_bar_line() {
    let o = opts(true);
    let p = project("techno", 42.0);
    let mut r = playing(&p, &o);
    let first = r.generation();
    let f = run(&mut r, 0, 50); // into the first bar
    let next = WaveRunner::prepare(&p, SR, &o, 0);
    let g = next.generation;
    r.load_prepared(next);
    run(&mut r, f, 800);
    let s = steps(&mut r);
    assert_no_gap(&s, spt(&p));
    let k = s
        .iter()
        .position(|x| x.1 == g)
        .expect("the new project played");
    // the old one played its whole bar (its tick counts steps played: 16 a bar), the new one its first step next
    assert_eq!(s[k - 1].1, first);
    assert_eq!(
        s[k - 1].2 % 16,
        0,
        "the old project's last step was its bar's last: {:?}",
        s[k - 1]
    );
    assert_eq!(s[k].2, 1, "the new project's first step");
    assert_eq!(
        ((s[k].0 as f64) / spt(&p)).round() as i64 % 16,
        0,
        "on a bar line"
    );
}

#[test]
fn the_same_song_carried_on_from_the_bar_line_keeps_its_grid() {
    let o = opts(true);
    let p = project("house", 7.0);
    let mut r = playing(&p, &o);
    let f = run(&mut r, 0, 37); // a few steps into the first bar
    let tick = r.graph().map(|g| g.tick).unwrap();
    let from = djrust::deck::perform::next_bar_tick(tick);
    let again = WaveRunner::prepare(&p, SR, &o, from);
    let g = again.generation;
    r.load_prepared(again);
    run(&mut r, f, 800);
    let s = steps(&mut r);
    let spt = spt(&p);
    assert_no_gap(&s, spt);
    // the song's step n plays at frame n * spt whichever project plays it
    let t0 = s[0].0 as f64 - f64::from(s[0].2 - 1) * spt;
    for (frame, _, t) in &s {
        let want = t0 + f64::from(t - 1) * spt;
        assert!(
            (*frame as f64 - want).abs() <= 1.0,
            "step {} at {frame}, the grid says {want}",
            t - 1
        );
    }
    assert!(
        s.iter().any(|x| x.1 == g && x.2 == (from + 1) as i32),
        "the carried-on project played the bar line's step"
    );
}

#[test]
fn a_song_prepared_again_before_its_first_step_goes_in_at_once() {
    let o = opts(true);
    let p = project("techno", 3.0);
    let mut r = WaveRunner::new(SR, o.clone());
    r.record_events = true;
    let first = WaveRunner::prepare(&p, SR, &o, 0);
    let serial = first.track_serial;
    r.load_prepared(first);
    r.play();
    // (a kit chosen the moment it starts: the same song, prepared again from its top)
    let again = WaveRunner::prepare_serial(&p, SR, &o, 0, Some(serial));
    let g = again.generation;
    r.load_prepared(again);
    run(&mut r, 0, 100);
    let s = steps(&mut r);
    assert!(
        s.iter().all(|x| x.1 == g),
        "every step is the new project's"
    );
    assert_eq!(s[0].2, 1, "from its first step");
}

/// The booth's section change with a `kit=` (2026-12-18, djrust b35d918): the section goes in at the bar line, and
/// the retarget its kit makes reaches the deck on a worker after that but before the section's first step. Prepared
/// from the next bar line (`next_bar_tick`), it must wait for that bar line: going in at once skipped the section's
/// first bar, so every section after the first was a bar short and the runtime's clock a bar ahead.
#[test]
fn a_song_carried_on_from_the_next_bar_waits_for_it_even_before_the_first_step() {
    let o = opts(true);
    let p = project("techno", 42.0);
    let mut r = playing(&p, &o);
    let mut f = run(&mut r, 0, 50); // into the first bar
    let section = WaveRunner::prepare(&p, SR, &o, 0);
    let (g, serial) = (section.generation, section.track_serial);
    r.load_prepared(section);
    // until the section has gone in at the bar line, before its first step (a step is ~20 blocks)
    while r.generation() != g {
        f = run(&mut r, f, 1);
    }
    let tick = r.graph().map(|x| x.tick).unwrap();
    assert_eq!(tick, 0, "the section has not played a step");
    let from = djrust::deck::perform::next_bar_tick(tick);
    let again = WaveRunner::prepare_serial(&p, SR, &o, from, Some(serial));
    let g2 = again.generation;
    r.load_prepared(again);
    run(&mut r, f, 1600);
    let s = steps(&mut r);
    assert_no_gap(&s, spt(&p));
    let first_bar: Vec<i32> = s.iter().filter(|x| x.1 == g).map(|x| x.2).collect();
    assert_eq!(first_bar, (1..=16).collect::<Vec<i32>>(), "the section's first bar plays whole");
    let k = s.iter().position(|x| x.1 == g2).expect("the carried-on project played");
    assert_eq!(s[k].2, (from + 1) as i32, "it plays on from the bar line's step");
    assert_eq!(((s[k].0 as f64) / spt(&p)).round() as i64 % 16, 0, "on a bar line");
}

#[test]
fn swifts_hand_over_takes_the_swap_tick() {
    let o = opts(false);
    let p = project("techno", 42.0);
    let mut r = playing(&p, &o);
    let first = r.generation();
    let f = run(&mut r, 0, 50);
    let next = WaveRunner::prepare(&p, SR, &o, 0);
    let g = next.generation;
    r.load_prepared(next);
    run(&mut r, f, 800);
    let s = steps(&mut r);
    let k = s.iter().position(|x| x.1 == g).unwrap();
    assert_eq!(s[k - 1].1, first);
    assert_eq!(
        (s[k - 1].2 + 1) % 16,
        0,
        "Swift's old project stops a step short of its bar"
    );
    let d = (s[k].0 - s[k - 1].0) as f64;
    assert!(
        (d - 2.0 * spt(&p)).abs() <= 1.0,
        "and the swap tick plays nothing"
    );
}
