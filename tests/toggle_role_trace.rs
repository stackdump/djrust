//! A controller's role toggle (`Action::ToggleRole`) is traced with the state the toggle left
//! the role at, so the `do deck role` line it makes says what the hand did and replays to it.
//! The mute reaches the audio thread with the next block: the trace used to read the mute
//! mirror right after the toggle, got the state from before, and a replayed line undid the
//! move (the djrust-vevr-se round-trip harness found it).

mod common_track;

use common_track::Stepper;
use djrust::control::controller::{Action, SurfaceHost};
use djrust::host::deck::PerformCtx;
use djrust::session::action::DeckAction;
use djrust::session::arrangement::ArrangeOp;
use djrust::session::model::DeckSource;
use djrust::TrackSpec;

const SR: f64 = 22_050.0;

/// Deck A playing techno 42, with `hit2` and `hit3` (stinger nets, which no section touches)
/// unmuted.
fn playing() -> Stepper {
    let mut st = Stepper::new(SR, true);
    st.e.perform(
        &DeckAction::Load {
            deck: "A".into(),
            source: DeckSource::Net(TrackSpec::new("techno", 42.0, None)),
        },
        PerformCtx::default(),
    );
    st.e.perform(
        &DeckAction::Play {
            deck: "A".into(),
            on: true,
        },
        PerformCtx::default(),
    );
    st.step(60);
    for role in ["hit2", "hit3"] {
        assert!(st.e.set_mute("A", role, false));
    }
    st.step(2);
    assert!(st.e.is_role_audible("A", "hit2") && st.e.is_role_audible("A", "hit3"));
    st
}

/// The hand toggles `role` on A: the traced line's words and its one op.
fn toggle(st: &mut Stepper, role: &str) -> (String, ArrangeOp) {
    st.e.trace = Some(Vec::new());
    SurfaceHost::perform(
        &mut st.e,
        Action::ToggleRole {
            deck: "A".into(),
            role: role.into(),
        },
    );
    let traced = st.e.trace.take().unwrap();
    let key = format!("role:A:{role}");
    let t = traced
        .iter()
        .find(|t| t.entry.key == key)
        .unwrap_or_else(|| panic!("no {key} in {traced:?}"));
    assert_eq!(t.ops.len(), 1, "{t:?}");
    (t.entry.text.clone(), t.ops[0].clone())
}

fn role_op(role: &str, on: bool) -> ArrangeOp {
    ArrangeOp::Deck(DeckAction::Role {
        deck: "A".into(),
        role: role.into(),
        on,
    })
}

#[test]
fn a_toggled_role_is_traced_as_the_toggle_left_it_and_replays_to_that() {
    let mut st = playing();
    let mut fresh = playing();

    // off: the line says off, and the op mutes it
    let (text, op) = toggle(&mut st, "hit2");
    assert!(text.ends_with("hit2 off on A"), "{text}");
    assert_eq!(op, role_op("hit2", false));
    st.step(2);
    assert!(!st.e.is_role_audible("A", "hit2"), "the hand switched it off");
    assert!(fresh.e.apply_arrange_op(&op));
    fresh.step(2);
    assert_eq!(
        fresh.e.is_role_audible("A", "hit2"),
        st.e.is_role_audible("A", "hit2"),
        "the replayed line ends where the hand did"
    );

    // and on again
    let (text, op) = toggle(&mut st, "hit2");
    assert!(text.ends_with("hit2 on on A"), "{text}");
    assert_eq!(op, role_op("hit2", true));
    st.step(2);
    assert!(st.e.is_role_audible("A", "hit2"), "the hand switched it back on");
    assert!(fresh.e.apply_arrange_op(&op));
    fresh.step(2);
    assert!(fresh.e.is_role_audible("A", "hit2"), "and so does the replay");
}

#[test]
fn a_disabled_role_stays_off_and_is_traced_off() {
    let mut st = playing();
    let mut fresh = playing();
    for s in [&mut st, &mut fresh] {
        s.e.set_role_disabled("A", "hit3", true);
        s.step(2);
        assert!(!s.e.is_role_audible("A", "hit3"), "disabling muted it");
    }

    let (text, op) = toggle(&mut st, "hit3");
    assert!(text.ends_with("hit3 off on A"), "{text}");
    assert_eq!(op, role_op("hit3", false));
    st.step(2);
    assert!(!st.e.is_role_audible("A", "hit3"), "a disabled role stays off");
    assert!(fresh.e.apply_arrange_op(&op));
    fresh.step(2);
    assert!(!fresh.e.is_role_audible("A", "hit3"));
}
