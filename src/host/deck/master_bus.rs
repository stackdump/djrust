//! The master bus on the engine (docs/MASTER-BUS.md): [`crate::fx::master_bus`] after the post
//! chain and before the master level, set from the main thread by value (`Msg::MasterBus`) and
//! read back through [`MasterBusMirror`]'s atomics.
//!
//! As a live op (`{"op": "master_bus", …}`): `trim` (dB, -12..12), `comp` (0..1, `"on"` = 0.5,
//! `"off"`), `loudness` (LUFS, or `"off"`), `limit` (dBTP, or `"off"`), the colour stages `tape`
//! (0..1), `tone` (-1..1, `"dark"`, `"bright"`, `"flat"`) and `noise` (0..1), the EQ `low`, `mid`, `high` (dB, -9..9), `auto` (`"on"`, a genre, `"off"`: the auto master),
//! `auto_restart` (true: a new track begins, its level rider starts over), `auto_bypass` (the listener's switch), `reset` (true: the
//! default first: trim 0, comp off, loudness off, limit -1 dBTP, no colour, a flat EQ). Only the keys given change.
//! Traced into the action log and the journal with every key, so an arrangement or a journal
//! replays it, offline too; an arrangement's start carries it when it is not the default.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::fx::master_bus::{MasterBus, MasterBusMeter, MasterBusSettings};
use crate::json::{JsonObject, JsonValue};
use crate::session::arrangement::ArrangeOp;

use super::engine::{Engine, Msg};

/// What the render thread reports of the bus.
#[derive(Default)]
pub struct MasterBusMirror {
    trim_db: AtomicU32,
    comp_db: AtomicU32,
    loudness_gain_db: AtomicU32,
    short_term_lufs: AtomicU32,
    limiter_db: AtomicU32,
    limiter_max_db: AtomicU32,
    comp_max_db: AtomicU32,
    comp_mean_db: AtomicU32,
    auto_gain_db: AtomicU32,
    auto_glue_db: AtomicU32,
    limited_frames: AtomicU64,
    frames: AtomicU64,
    latency: AtomicU32,
}

fn put(a: &AtomicU32, x: f64) {
    a.store((x as f32).to_bits(), Ordering::Relaxed);
}

fn get(a: &AtomicU32) -> f64 {
    f32::from_bits(a.load(Ordering::Relaxed)) as f64
}

impl MasterBusMirror {
    /// Render thread, once a block.
    pub(crate) fn publish(&self, bus: &MasterBus) {
        let m = bus.meter();
        put(&self.trim_db, m.trim_db);
        put(&self.comp_db, m.comp_db);
        put(&self.loudness_gain_db, m.loudness_gain_db);
        put(&self.short_term_lufs, m.short_term_lufs);
        put(&self.limiter_db, m.limiter_db);
        put(&self.limiter_max_db, m.limiter_max_db);
        put(&self.comp_max_db, m.comp_max_db);
        put(&self.comp_mean_db, m.comp_mean_db);
        put(&self.auto_gain_db, m.auto_gain_db);
        put(&self.auto_glue_db, m.auto_glue_db);
        self.limited_frames.store(m.limited_frames, Ordering::Relaxed);
        self.frames.store(m.frames, Ordering::Relaxed);
        self.latency.store(bus.latency() as u32, Ordering::Relaxed);
    }

    /// The bus's figures as of the last block rendered (since the engine was made, for the
    /// running ones: `limiter_max_db`, `limited_frames`, `frames`, `comp_max_db`, `comp_mean_db`).
    pub fn meter(&self) -> MasterBusMeter {
        MasterBusMeter {
            trim_db: get(&self.trim_db),
            comp_db: get(&self.comp_db),
            loudness_gain_db: get(&self.loudness_gain_db),
            short_term_lufs: get(&self.short_term_lufs),
            limiter_db: get(&self.limiter_db),
            limiter_max_db: get(&self.limiter_max_db),
            limited_frames: self.limited_frames.load(Ordering::Relaxed),
            frames: self.frames.load(Ordering::Relaxed),
            comp_max_db: get(&self.comp_max_db),
            comp_mean_db: get(&self.comp_mean_db),
            auto_gain_db: get(&self.auto_gain_db),
            auto_glue_db: get(&self.auto_glue_db),
        }
    }

    /// Frames the bus delays the master by now.
    pub fn latency_frames(&self) -> u32 {
        self.latency.load(Ordering::Relaxed)
    }
}

impl Engine {
    /// Set the master bus; traced as a `master_bus` live op with every key.
    pub fn set_master_bus(&mut self, s: MasterBusSettings) {
        self.master_bus = s;
        self.send(Msg::MasterBus(s));
        self.note_resolved("master_bus".into(), s.words(), true, "master_bus", s.json());
    }

    /// The `master_bus` live op ([module docs](self)).
    pub(crate) fn live_master(&mut self, p: &JsonValue) -> Result<(), String> {
        let s = self.master_bus.with_json(p)?;
        if p.get("auto_restart").and_then(JsonValue::as_bool) != Some(true) {
            self.set_master_bus(s);
            return Ok(());
        }
        self.master_bus = s;
        self.send(Msg::MasterBus(s));
        self.send(Msg::MasterAutoRestart);
        let mut traced = s.json();
        if let JsonValue::Object(o) = &mut traced {
            o.set("auto_restart", JsonValue::Bool(true));
        }
        self.note_resolved("master_bus".into(), s.words(), true, "master_bus", traced);
        Ok(())
    }

    /// The bus as JSON: its settings, and the meters (dB; `limited_share`: the frames the
    /// limiter turned down over the frames rendered).
    pub fn master_bus_json(&self) -> JsonValue {
        let m = self.master_bus_mirror.meter();
        let r = |x: f64| {
            if x.is_finite() {
                JsonValue::Number((x * 100.0).round() / 100.0)
            } else {
                JsonValue::Null
            }
        };
        let mut o = match self.master_bus.json() {
            JsonValue::Object(o) => o,
            _ => JsonObject::new(),
        };
        o.set("comp_db", r(m.comp_db));
        o.set("comp_max_db", r(m.comp_max_db));
        o.set("comp_mean_db", r(m.comp_mean_db));
        o.set("auto_gain_db", r(m.auto_gain_db));
        o.set("auto_glue_db", r(m.auto_glue_db));
        o.set("auto_version", JsonValue::str(crate::fx::master_auto::AUTO_VERSION));
        o.set("loudness_gain_db", r(m.loudness_gain_db));
        o.set("short_term_lufs", r(m.short_term_lufs));
        o.set("limiter_db", r(m.limiter_db));
        o.set("limiter_max_db", r(m.limiter_max_db));
        o.set(
            "limited_share",
            r(if m.frames > 0 { m.limited_frames as f64 / m.frames as f64 } else { 0.0 }),
        );
        o.set(
            "latency_ms",
            r(self.master_bus_mirror.latency_frames() as f64 / self.sample_rate * 1000.0),
        );
        JsonValue::Object(o)
    }

    /// The live op that sets the bus as it is now, for an arrangement's `start` and a snapshot
    /// (nothing when it is the default).
    pub fn master_setup_ops(&self) -> Vec<ArrangeOp> {
        let Some(JsonValue::Object(mut o)) = self.master_bus.delta_json() else {
            return Vec::new();
        };
        o.set("reset", JsonValue::Bool(true));
        vec![ArrangeOp::Live {
            method: "master_bus".into(),
            params: JsonValue::Object(o),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::deck::engine::{engine, EngineConfig};

    #[test]
    fn the_live_op_sets_and_replays_the_bus() {
        let (mut e, _r) = engine(EngineConfig::new(48000.0));
        assert_eq!(e.master_bus, MasterBusSettings::default());
        assert!(e.master_setup_ops().is_empty());
        let p = JsonValue::parse(r#"{"trim":2,"comp":"on","loudness":-14,"limit":-1.5,"low":3,"high":-2}"#).unwrap();
        e.apply_live_op("master_bus", &p).unwrap();
        assert_eq!(e.master_bus.trim_db, 2.0);
        assert_eq!(e.master_bus.limit, Some(-1.5));
        assert_eq!(e.master_bus.eq_db, [3.0, 0.0, -2.0]);
        let ops = e.master_setup_ops();
        let ArrangeOp::Live { method, params } = &ops[0] else { panic!() };
        let (mut f, _r2) = engine(EngineConfig::new(48000.0));
        f.apply_live_op(method, params).unwrap();
        assert_eq!(f.master_bus, e.master_bus);
        assert!(e.apply_live_op("master_bus", &JsonValue::parse(r#"{"trim":40}"#).unwrap()).is_err());
        assert!(crate::session::arrangement::LIVE_METHODS.contains(&"master_bus"));
    }

    /// The auto master over the live op: off by default, set by a word, replayed by the setup ops, and the listener's switch
    /// outlives a program's `reset`.
    #[test]
    fn the_live_op_switches_the_auto_master() {
        let set = |e: &mut crate::host::deck::engine::Engine, j: &str| e.apply_live_op("master_bus", &JsonValue::parse(j).unwrap());
        let (mut e, _r) = engine(EngineConfig::new(48000.0));
        assert_eq!(e.master_bus.auto, None);
        set(&mut e, r#"{"auto":"acid","auto_restart":true}"#).unwrap();
        assert_eq!(e.master_bus.auto.map(|a| a.word()), Some("acid"));
        let ops = e.master_setup_ops();
        let ArrangeOp::Live { method, params } = &ops[0] else { panic!() };
        let (mut f, _r2) = engine(EngineConfig::new(48000.0));
        f.apply_live_op(method, params).unwrap();
        assert_eq!(f.master_bus, e.master_bus);
        assert!(set(&mut e, r#"{"auto":"polkacore"}"#).is_err());
        set(&mut e, r#"{"auto_bypass":true}"#).unwrap();
        set(&mut e, r#"{"reset":true}"#).unwrap();
        assert!(e.master_bus.auto_bypass && e.master_bus.auto.is_none());
        let j = e.master_bus_json();
        assert_eq!(j.get("auto_version").and_then(|v| v.as_str()), Some(crate::fx::master_auto::AUTO_VERSION));
    }
}
