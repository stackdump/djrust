//! A person's own audio on a deck, in the browser: decoded by the page, copied in here in pieces, and played by the engine's own
//! sample deck ([`Engine::load_sample`], `crate::deck::turntable`), the one the booth plays a file on. Nothing here
//! reads a file or the network.
//!
//! The page writes the samples a second or so at a time ([`AudioFiles::begin`], [`AudioFiles::write`],
//! [`AudioFiles::finish`]), so no block of the audio thread copies a whole song, and a memory the browser will not give is an answer
//! ("not enough memory"), not a trap: the instance that refuses the file is the one the music plays in.
//!
//! Starting is [`Engine::launch`] (full speed at once), not `play` (the motor takes 45 ms to come up, which would leave the
//! recording that much behind the grid for as long as it plays).

use std::sync::Arc;

use crate::deck::turntable::{SampleBuffer, TurntableCommand};
use crate::deck::waveform::WaveformOverview;
use crate::host::deck::sample::PreparedSample;
use crate::host::deck::Engine;

/// One file the page handed over.
struct File {
    id: String,
    frames: usize,
    left: Vec<f32>,
    right: Option<Vec<f32>>,
    ready: Option<Arc<SampleBuffer>>,
}

/// The files the page handed over, by the name it gave each (their SHA-256).
#[derive(Default)]
pub struct AudioFiles {
    files: Vec<File>,
}

/// Where a deck's recording is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub playing: bool,
    /// Seconds into the file (wrapped: a file goes round at its end, as on the booth).
    pub seconds: f64,
    /// The platter's speed now (1: as recorded).
    pub rate: f64,
}

fn room(frames: usize) -> Result<Vec<f32>, String> {
    let mut v = Vec::new();
    v.try_reserve_exact(frames).map_err(|_| "not enough memory for this audio".to_string())?;
    Ok(v)
}

impl AudioFiles {
    /// Make room for `frames` frames of `id` (two channels, or one). A file of that name is replaced.
    pub fn begin(&mut self, id: &str, frames: usize, stereo: bool) -> Result<(), String> {
        if frames == 0 {
            return Err("empty audio".into());
        }
        self.files.retain(|f| f.id != id);
        let left = room(frames)?;
        let right = if stereo { Some(room(frames)?) } else { None };
        self.files.push(File { id: id.to_string(), frames, left, right, ready: None });
        Ok(())
    }

    /// The next samples of `id`. `right` is not read for a file of one channel.
    pub fn write(&mut self, id: &str, left: &[f32], right: &[f32]) -> Result<(), String> {
        let f = self.files.iter_mut().find(|f| f.id == id && f.ready.is_none()).ok_or("no audio is being written under that name")?;
        // (never past what was reserved: growing would copy the whole file on the audio thread)
        if f.left.len() + left.len() > f.frames || f.right.is_some() && right.len() != left.len() {
            return Err("the audio is not the length it was said to be".into());
        }
        f.left.extend_from_slice(left);
        if let Some(r) = &mut f.right {
            r.extend_from_slice(right);
        }
        Ok(())
    }

    /// `id` is all in: a deck can have it.
    pub fn finish(&mut self, id: &str, sample_rate: f64) -> Result<(), String> {
        let f = self.files.iter_mut().find(|f| f.id == id && f.ready.is_none()).ok_or("no audio is being written under that name")?;
        if f.left.len() != f.frames {
            return Err(format!("{} of {} frames came in", f.left.len(), f.frames));
        }
        f.ready = Some(Arc::new(SampleBuffer::new(std::mem::take(&mut f.left), f.right.take(), sample_rate)));
        Ok(())
    }

    /// Let `id` go, off the decks that play it too, so that its memory comes back (at the next block rendered; a deck that
    /// has since been given a net keeps the last file it had until the next one).
    pub fn drop_file(&mut self, engine: &mut Engine, id: &str) {
        let Some(i) = self.files.iter().position(|f| f.id == id) else { return };
        let f = self.files.remove(i);
        let Some(b) = f.ready else { return };
        for deck in ["A", "B"] {
            if holds(engine, deck, &b) {
                // (not `eject`: a deck that leaves sample mode does not look at its platter again, which would keep the samples)
                engine.pause(deck);
                engine.load_sample(deck, prepared(Arc::new(silence(b.sample_rate))));
            }
        }
    }

    /// Bytes of samples held (with those a file still coming in has reserved).
    pub fn bytes(&self) -> usize {
        self.files
            .iter()
            .map(|f| {
                let channels = f.ready.as_ref().map_or(f.right.is_some(), |b| b.right.is_some()) as usize + 1;
                f.frames * channels * core::mem::size_of::<f32>()
            })
            .sum()
    }

    /// Put `id` on `deck`: the deck is a sample deck from here, stopped or playing as it was. A deck that has it already
    /// keeps its place.
    pub fn put(&self, engine: &mut Engine, deck: &str, id: &str) -> Result<(), String> {
        let b = self.files.iter().find(|f| f.id == id).and_then(|f| f.ready.clone()).ok_or("that audio is not here")?;
        if holds(engine, deck, &b) {
            return Ok(());
        }
        engine.load_sample(deck, prepared(b));
        Ok(())
    }

    /// Play `deck`'s recording from `seconds` at `rate` (1: as recorded), at full speed from the next sample rendered.
    pub fn start(&self, engine: &mut Engine, deck: &str, seconds: f64, rate: f64) -> Result<(), String> {
        if !engine.is_sample_deck(deck) {
            return Err(format!("deck {deck} has no audio on it"));
        }
        if !(seconds.is_finite() && rate.is_finite() && rate > 0.0) {
            return Err("audio starts at a time and a speed".into());
        }
        engine.turntable(deck, TurntableCommand::Pitch(rate - 1.0));
        // (the platter moves, then reads: one step back, so that the first sample heard is the one at `seconds`)
        engine.seek(deck, seconds * engine.sample_rate - rate);
        engine.launch(deck);
        Ok(())
    }

    /// Where `deck`'s recording is, as of the last block (None: the deck has none).
    pub fn place(&self, engine: &Engine, deck: &str) -> Option<Place> {
        let p = engine.sample_position(deck)?;
        let d = engine.deck(deck)?;
        Some(Place { playing: d.mirror.is_playing(), seconds: p / engine.sample_rate, rate: d.mirror.turntable_rate() })
    }
}

/// `b` ready for a deck, without its overview: that is what a booth's window draws. Nothing draws it here, and measuring it
/// reads every sample, which the audio thread cannot spare.
fn prepared(b: Arc<SampleBuffer>) -> PreparedSample {
    let overview = WaveformOverview::new(&silence(b.sample_rate), 1);
    PreparedSample { title: "audio".into(), buffer: b, overview, grid: None }
}

fn silence(sample_rate: f64) -> SampleBuffer {
    SampleBuffer::new(vec![0.0], None, sample_rate)
}

fn holds(engine: &Engine, deck: &str, b: &Arc<SampleBuffer>) -> bool {
    engine.deck(deck).and_then(|d| d.sample.as_ref()).is_some_and(|s| Arc::ptr_eq(&s.buffer, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::deck::{engine, EngineConfig, Renderer};

    const SR: f64 = 48_000.0;

    fn rig() -> (Engine, Renderer) {
        let mut c = EngineConfig::new(SR);
        c.history_beats = None;
        let (mut e, r) = engine(c);
        e.set_crossfader(0.0);
        e.set_volume("A", 1.0);
        (e, r)
    }

    /// A second of silence with a click of one sample at each of `at`.
    fn clicks(at: &[usize], frames: usize) -> Vec<f32> {
        let mut v = vec![0.0; frames];
        for i in at {
            v[*i] = 0.5;
        }
        v
    }

    fn hand_over(f: &mut AudioFiles, id: &str, left: &[f32], right: Option<&[f32]>) {
        f.begin(id, left.len(), right.is_some()).unwrap();
        for i in (0..left.len()).step_by(1000) {
            let e = (i + 1000).min(left.len());
            f.write(id, &left[i..e], right.map_or(&[][..], |r| &r[i..e])).unwrap();
        }
        f.finish(id, SR).unwrap();
    }

    fn play(r: &mut Renderer, frames: usize) -> Vec<f32> {
        let mut out = Vec::new();
        while out.len() < frames {
            let (mut l, mut rr) = ([0f32; 128], [0f32; 128]);
            r.render_block(&mut l, &mut rr);
            out.extend_from_slice(&l);
        }
        out
    }

    fn loudest(v: &[f32]) -> usize {
        (0..v.len()).max_by(|a, b| v[*a].abs().total_cmp(&v[*b].abs())).unwrap()
    }

    /// How late the deck's own bus is (its limiter looks ahead): what a click at the start of a file is heard at.
    fn latency(e: &mut Engine, r: &mut Renderer) -> usize {
        let mut f = AudioFiles::default();
        hand_over(&mut f, "zero", &clicks(&[0], 48_000), None);
        f.put(e, "A", "zero").unwrap();
        f.start(e, "A", 0.0, 1.0).unwrap();
        loudest(&play(r, 4096))
    }

    #[test]
    fn a_start_lands_on_its_sample() {
        let (mut e, mut r) = rig();
        let lag = latency(&mut e, &mut r);
        let mut f = AudioFiles::default();
        hand_over(&mut f, "x", &clicks(&[24_000], 48_000), None);
        f.put(&mut e, "A", "x").unwrap();
        // the click is 0.5 s in: from 0.48 s it is heard 960 samples on, and at half speed twice that
        f.start(&mut e, "A", 0.48, 1.0).unwrap();
        assert_eq!(loudest(&play(&mut r, 4096)), 960 + lag);
        f.start(&mut e, "A", 0.48, 0.5).unwrap();
        let at = loudest(&play(&mut r, 4096)) as i64;
        assert!((at - (1920 + lag as i64)).abs() <= 1, "{at}");
        let p = f.place(&e, "A").unwrap();
        assert!(p.playing && (p.rate - 0.5).abs() < 1e-9, "{p:?}");
        // and it stops
        e.pause("A");
        play(&mut r, 48_000);
        assert!(play(&mut r, 1024).iter().all(|v| v.abs() < 1e-4));
        assert!(!f.place(&e, "A").unwrap().playing);
    }

    #[test]
    fn a_file_is_what_it_was_said_to_be() {
        let mut f = AudioFiles::default();
        assert!(f.begin("x", 0, false).is_err());
        f.begin("x", 10, true).unwrap();
        assert!(f.write("x", &[0.0; 4], &[0.0; 3]).is_err(), "channels of one length");
        f.write("x", &[0.0; 6], &[0.0; 6]).unwrap();
        assert!(f.write("x", &[0.0; 6], &[0.0; 6]).is_err(), "more than was said");
        assert!(f.finish("x", SR).is_err(), "less than was said");
        f.write("x", &[0.0; 4], &[0.0; 4]).unwrap();
        f.finish("x", SR).unwrap();
        assert_eq!(f.bytes(), 80);
        assert!(f.write("x", &[0.0], &[0.0]).is_err(), "it is in");
        assert!(f.write("y", &[0.0], &[0.0]).is_err());
        // more than there is: an answer, not an abort
        assert!(f.begin("huge", usize::MAX / 8, true).is_err());
        assert_eq!(f.bytes(), 80);
    }

    #[test]
    fn putting_it_again_keeps_its_place_and_dropping_it_frees_it() {
        let (mut e, mut r) = rig();
        let mut f = AudioFiles::default();
        hand_over(&mut f, "x", &vec![0.1; 48_000], Some(&vec![0.1; 48_000]));
        assert!(f.start(&mut e, "A", 0.0, 1.0).is_err(), "nothing on the deck");
        assert!(f.put(&mut e, "A", "y").is_err());
        f.put(&mut e, "A", "x").unwrap();
        f.start(&mut e, "A", 0.25, 1.0).unwrap();
        play(&mut r, 4800);
        f.put(&mut e, "A", "x").unwrap();
        play(&mut r, 128);
        assert!(f.place(&e, "A").unwrap().seconds > 0.34);
        let held = Arc::downgrade(f.files[0].ready.as_ref().unwrap());
        f.drop_file(&mut e, "x");
        for _ in 0..8 {
            play(&mut r, 128);
            e.service();
        }
        assert!(held.upgrade().is_none(), "the samples are freed");
        assert_eq!(f.bytes(), 0);
        assert!(!f.place(&e, "A").unwrap().playing);
    }
}
