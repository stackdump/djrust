//! `effects fire` / `release`: what a BeatScript `macro` line (stackdump/beatscript docs/beatscript/ext-control.md) does
//! to the engine, in one place, so the booth's render, the browser's `Dj` (its `live_op("effects", ..)`) and the phone
//! play the same macro the same way.
//!
//! A macro is an entry of [`crate::fx::catalogue`] engaged on a target's next bar ([`Engine::engage`] on a deck,
//! [`Engine::engage_slot`] on a strip with no deck). [`Engine::fire_effect`] reads the line's length into an
//! [`Engagement`]: `bars` (1 to [`FIRE_MAX_BARS`]) runs it that many whole bars and ends it; `latch` holds it until it
//! is let go. A transition takes neither: it runs its own length ([`Engagement::Momentary`]), except the riser, whose
//! length is its sweep: `bars` is how many bars the noise rises over (its own 4 when it has none). A transition that is
//! held (tape stop, spin back, reverb freeze) is on until [`Engine::release_effect`].
//!
//! Targets: a deck (`A`, `B`, any deck by name), `Master`, `Wheel` (the input strip labelled [`WHEEL_STRIP`], the booth's
//! tonewheel) or `input:LABEL`.

use crate::fx::catalogue::{self, Family};
use crate::fx::tricks::{TrickArgs, TrickKind};
use crate::json::JsonValue;

use super::engage::Engagement;
use super::engine::Engine;
use super::slot_fx::TrickSlot;
use super::tricks::TrickQuant;

/// The most whole bars a macro is engaged for: the engine's own bound on [`Engagement::Bars`].
pub const FIRE_MAX_BARS: u32 = 64;

/// The label of the Wheel's input strip (djhost `insert_view::WHEEL_STRIP`): the `Wheel` target.
pub const WHEEL_STRIP: &str = "Windwheel";

/// Where a macro's target lands: a deck, or a strip with no deck.
#[derive(Debug, Clone, PartialEq)]
pub enum FireTarget {
    Deck(String),
    Slot(TrickSlot),
}

impl Engine {
    /// A target as a program names it: a deck, `Master`, `Wheel` or `input:LABEL`.
    pub fn fire_target(&self, t: &str) -> Result<FireTarget, String> {
        let t = t.trim();
        if t.eq_ignore_ascii_case("master") {
            return Ok(FireTarget::Slot(TrickSlot::Master));
        }
        if t.eq_ignore_ascii_case("wheel") {
            return self.input_index(WHEEL_STRIP).map(|i| FireTarget::Slot(TrickSlot::Input(i))).ok_or_else(|| "no input strip for the wheel".to_string());
        }
        if let Some(label) = t.strip_prefix("input:") {
            return self.input_index(label).map(|i| FireTarget::Slot(TrickSlot::Input(i))).ok_or_else(|| format!("no input strip {label:?}"));
        }
        let d = t.to_uppercase();
        if self.index(&d).is_some() {
            return Ok(FireTarget::Deck(d));
        }
        Err(format!("no target {t} (a deck, Wheel or Master)"))
    }

    /// `effects fire`: engage catalogue entry `id` on `t`'s next bar for `bars` whole bars, latched, or (a transition)
    /// its own length. Refused, with the reason: an id the catalogue does not have, a length on a one-shot or none on
    /// the rest, `bars` out of range, a latch where the category has none, and what the engine refuses (a net, pan or
    /// shape entry on a deck that plays no net).
    pub fn fire_effect(&mut self, t: &str, id: &str, bars: Option<u32>, latch: bool) -> Result<(), String> {
        let entry = catalogue::find(id).ok_or_else(|| format!("no effect {id:?}: catalogue lists every id"))?;
        if bars.is_some() && latch {
            return Err(format!("{id}: bars or latch, not both"));
        }
        if let Some(n) = bars {
            if !(1..=FIRE_MAX_BARS).contains(&n) {
                return Err(format!("{id}: bars is a whole number from 1 to {FIRE_MAX_BARS}, not {n}"));
            }
        }
        let mode = match (entry.transition(), bars, latch) {
            (true, None, false) => Engagement::Momentary,
            (true, _, true) => return Err(format!("{id} is a one-shot ({}): it cannot latch", entry.category.label())),
            (true, Some(n), _) => {
                if let Family::Trick(TrickKind::Riser) = entry.family {
                    // the riser's own length is its sweep's: the trick, with its bars, on the deck's next bar (as `engage` places it)
                    return match self.fire_target(t)? {
                        FireTarget::Deck(d) => {
                            let args = TrickArgs { bars: f64::from(n), ..TrickKind::Riser.default_args() };
                            self.trick(&d, TrickKind::Riser, true, Some(args), TrickQuant::Beats(4.0))
                        }
                        FireTarget::Slot(_) => Err(format!("{id}: a riser's bars are a deck's sweep; on the Wheel or the Master it runs its own (no bars)")),
                    };
                }
                return Err(match entry.family {
                    Family::Trick(_) => format!("{id} is a one-shot that runs while it is held: fire it with no bars, then release it"),
                    _ => format!("{id} is a one-shot: it runs its own length, so it takes no bars"),
                });
            }
            (false, Some(n), _) => Engagement::Bars(n as u8),
            (false, None, true) if !entry.latchable() => return Err(format!("{id} cannot latch ({}): give it bars", entry.category.label())),
            (false, None, true) => Engagement::Latch,
            (false, None, false) => return Err(format!("{id} needs a length: bars (1 to {FIRE_MAX_BARS}) or latch")),
        };
        match self.fire_target(t)? {
            FireTarget::Deck(d) => self.engage(&d, id, mode),
            FireTarget::Slot(s) => self.engage_slot(s, id, mode),
        }
    }

    /// `effects release`: a held macro let go, off at once (a transition runs its own length).
    pub fn release_effect(&mut self, t: &str, id: &str) -> Result<(), String> {
        match self.fire_target(t)? {
            FireTarget::Deck(d) => self.release(&d, id),
            FireTarget::Slot(s) => self.release_slot(s, id),
        }
    }

    /// The `effects` live op: `{action: fire | release, target, id, bars?, latch?}` (the registry call a `macro` line
    /// lowers to; `deck` is taken for `target`, and with neither the focused deck).
    pub(super) fn live_effects(&mut self, p: &JsonValue) -> Result<(), String> {
        let target = p
            .get("target")
            .or_else(|| p.get("deck"))
            .and_then(JsonValue::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| self.focus.clone());
        let id = p.get("id").and_then(JsonValue::as_str).ok_or("effects: no id")?;
        match p.get("action").and_then(JsonValue::as_str).unwrap_or("fire") {
            "fire" => {
                let bars = match super::live_ops::num(p, "bars") {
                    None => None,
                    Some(b) if b.fract() == 0.0 && b >= 0.0 && b <= f64::from(u32::MAX) => Some(b as u32),
                    Some(b) => return Err(format!("{id}: bars is a whole number from 1 to {FIRE_MAX_BARS}, not {b}")),
                };
                let latch = matches!(p.get("latch"), Some(JsonValue::Bool(true))) || p.get("latch").and_then(JsonValue::as_str) == Some("true");
                self.fire_effect(&target, id, bars, latch)
            }
            "release" => self.release_effect(&target, id),
            o => Err(format!("effects action {o:?}: fire or release")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::JsonValue;

    fn engine() -> Engine {
        let (e, _r) = crate::host::deck::host_engine(crate::host::deck::EngineConfig::new(48_000.0), false, true);
        e
    }

    #[test]
    fn the_live_op_reads_a_macro_line_as_fire_effect_does() {
        let mut e = engine();
        let op = |e: &mut Engine, j: &str| e.apply_live_op("effects", &JsonValue::parse(j).unwrap());
        assert!(op(&mut e, r#"{"action":"fire","target":"A","id":"nope"}"#).unwrap_err().contains("no effect"));
        assert!(op(&mut e, r#"{"action":"fire","target":"Q","id":"riser"}"#).unwrap_err().contains("no target"));
        assert!(op(&mut e, r#"{"action":"fire","target":"A","id":"riser","latch":true}"#).unwrap_err().contains("cannot latch"));
        assert!(op(&mut e, r#"{"action":"fire","target":"A","id":"riser","bars":4,"latch":true}"#).unwrap_err().contains("not both"));
        assert!(op(&mut e, r#"{"action":"fire","target":"A","id":"riser","bars":99}"#).unwrap_err().contains("1 to 64"));
        assert!(op(&mut e, r#"{"action":"fire","target":"A","id":"riser","bars":2.5}"#).unwrap_err().contains("whole number"));
        assert!(op(&mut e, r#"{"action":"wobble","target":"A","id":"riser"}"#).unwrap_err().contains("fire or release"));
        op(&mut e, r#"{"action":"fire","target":"A","id":"riser","bars":4}"#).unwrap();
        // the same refusals and the same engagement as the Rust call
        assert_eq!(e.fire_effect("A", "riser", None, true).unwrap_err(), op(&mut e, r#"{"action":"fire","target":"a","id":"riser","latch":"true"}"#).unwrap_err());
    }
}
