//! Regressions in the manager, the model and persistence: each test holds a
//! bug the bug hunt of 2026-11-28 found and that is fixed, its comment
//! saying what went wrong.

use ctm::persist::{Loaded, load};
use ctm::{Manager, PaneId, State};
use serde_json::Value;

use crate::support::{keys_of, manager, ok, press, some};

fn focused(m: &Manager) -> PaneId {
    some(m.tree().focused(), "a pane is focused")
}

/// The session as JSON, edited by `edit`, read back as a `State`.
fn edited(m: &Manager, edit: impl FnOnce(&mut Value)) -> Result<State, ctm::StateError> {
    let text = some(m.state().to_json(), "the session is written as JSON");
    let mut json: Value = ok(serde_json::from_str(&text), "it reads back");
    edit(&mut json);
    State::from_json(&json.to_string())
}

#[test]
fn undo_keeps_what_the_surviving_panes_learned_and_saved_since_the_kill() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let second = focused(&m);
    press(&mut m, "$mod+Shift+q");
    let first = focused(&m);
    press(&mut m, "i 1 2 1 2 $mod+Escape");
    let learned = m.state().panes[&first].model.steps();
    assert_eq!(learned, 3);
    press(&mut m, "$mod+u");
    assert!(m.tree().panes().contains(&second));
    assert_eq!(
        m.state().panes[&first].model.steps(),
        learned,
        "what the model learned since stays"
    );
    assert_eq!(keys_of(&m, first), "1212", "the first pane's own state");
}

#[test]
fn undo_does_not_close_a_pane_opened_after_the_kill() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    press(&mut m, "$mod+Shift+q");
    press(&mut m, "$mod+Return i a b c $mod+Escape");
    let opened = focused(&m);
    press(&mut m, "$mod+u");
    assert!(
        m.tree().panes().contains(&opened),
        "the pane opened after the kill is still there"
    );
}

#[test]
fn a_restored_session_starts_each_pane_s_model_afresh_too() {
    let mut m = manager();
    press(&mut m, "$mod+Return i 1 2");
    let pane = focused(&m);
    let mut again = manager();
    assert_eq!(again.restore(m.state()), Ok(Vec::new()));
    assert_eq!(
        again.state().panes[&pane].model.at,
        None,
        "every level is in no state at a new session"
    );
}

#[test]
fn a_state_file_that_is_not_utf8_is_set_aside() {
    let folder = ok(tempfile::tempdir(), "a folder of its own");
    let path = folder.path().join("state.json");
    ok(
        std::fs::write(&path, [0xff, 0xfe, 0x00, 0x7b]),
        "the file is written",
    );
    let loaded = load(&path);
    assert!(
        matches!(loaded, Ok(Loaded::SetAside { .. })),
        "got {loaded:?}"
    );
}

#[test]
fn a_floating_pane_far_past_the_edge_is_refused_not_a_panic() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Shift+Space");
    let read = edited(&m, |json| {
        json["tree"]["workspaces"]["1"]["floating"][0]["x"] = Value::from(65535);
        json["tree"]["workspaces"]["1"]["floating"][0]["w"] = Value::from(1);
    });
    assert!(read.is_err());
}

#[test]
fn a_restored_tree_at_the_last_pane_id_does_not_panic_on_open() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let read = edited(&m, |json| {
        json["tree"]["next_pane"] = Value::from(u32::MAX);
    });
    let Ok(state) = read else {
        return; // refused: fine
    };
    let mut again = manager();
    assert_eq!(again.restore(state), Ok(Vec::new()));
    press(&mut again, "$mod+Return $mod+Return");
}

#[test]
fn counts_near_the_top_of_u32_do_not_panic_the_stats() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let read = edited(&m, |json| {
        json["model"]["commands"]["transitions"] = serde_json::json!({
            "a": { "b": u32::MAX },
            "c": { "d": 1 },
        });
    });
    let Ok(state) = read else {
        return; // refused: fine
    };
    let mut again = manager();
    assert_eq!(again.restore(state), Ok(Vec::new()));
    let _ = again.stats();
}

#[test]
fn a_stats_pane_scrolled_to_the_end_of_usize_does_not_panic() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(m.command("stats").is_ok());
    let stats = focused(&m);
    let read = edited(&m, |json| {
        json["panes"][stats.get().to_string()]["state"]["top"] = Value::from(u64::MAX);
    });
    let mut again = manager();
    assert_eq!(
        again.restore(ok(read, "the edited session reads")),
        Ok(Vec::new())
    );
    assert_eq!(focused(&again), stats);
    press(&mut again, "j");
}

#[test]
fn a_second_unreadable_file_does_not_overwrite_the_first_set_aside() {
    let folder = ok(tempfile::tempdir(), "a folder of its own");
    let path = folder.path().join("state.json");
    ok(std::fs::write(&path, "first"), "the first file is written");
    let Ok(Loaded::SetAside { to, .. }) = load(&path) else {
        panic!("set aside");
    };
    ok(
        std::fs::write(&path, "second"),
        "the second file is written",
    );
    let _ = load(&path);
    assert_eq!(ok(std::fs::read_to_string(&to), "the aside reads"), "first");
}

#[test]
fn restoring_directly_takes_the_offer_away() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let mut again = manager();
    assert_eq!(again.offer(m.state()), Ok(()));
    assert_eq!(again.restore(m.state()), Ok(Vec::new()));
    assert!(again.offered().is_none());
}

/// Runs `line` as the command line would.
fn run(m: &mut ctm::Manager, line: &str) {
    let _ = m.command(line);
}

#[test]
fn a_floating_pane_is_sent_to_a_workspace_as_a_tiled_one_is() {
    let mut m = crate::support::plain_manager();
    crate::support::press(&mut m, "Return Return");
    let pane = crate::support::some(m.tree().focused(), "a pane");
    run(&mut m, "floating toggle");
    run(&mut m, "move container to workspace 3");
    assert_eq!(m.tree().workspace_of(pane), Some(3), "sent, floating");
    assert!(m.tree().float(pane).is_some(), "it floats there");
}

#[test]
fn a_locked_pane_stays_on_its_workspace_and_its_lock_comes_back_with_it() {
    let mut m = crate::support::plain_manager();
    crate::support::press(&mut m, "Return Return");
    let pane = crate::support::some(m.tree().focused(), "a pane");
    run(&mut m, "lock");
    assert!(m.tree().pane_locked(pane));
    run(&mut m, "move container to workspace 3");
    assert_eq!(m.tree().workspace_of(pane), Some(1), "locked: it stays");
    run(&mut m, "kill");
    run(&mut m, "undo");
    let back = crate::support::some(m.tree().focused(), "the pane back");
    assert!(m.tree().pane_locked(back), "undone, still locked");
}

#[test]
fn a_resize_that_gives_a_squeezed_pane_room_is_taken() {
    let mut m = crate::support::plain_manager();
    crate::support::press(&mut m, "Return Return Return");
    let panes = m.all_panes();
    assert!(m.focus_pane(panes[0]));
    let _ = crate::support::screen(&mut m, 200, 20);
    for _ in 0..80 {
        run(&mut m, "resize grow width");
    }
    // Narrower now: the weights leave the others short.
    let _ = crate::support::screen(&mut m, 12, 20);
    assert!(m.focus_pane(panes[1]));
    let before = m.tree().clone();
    run(&mut m, "resize grow width");
    assert_ne!(m.message(), Some("refused: no room"), "it helps");
    assert_ne!(
        serde_json::to_string(m.tree()).ok(),
        serde_json::to_string(&before).ok(),
        "the step taken"
    );
}

#[test]
fn a_locked_pane_is_not_floated_and_keeps_its_lock() {
    let mut m = crate::support::plain_manager();
    crate::support::press(&mut m, "Return Return");
    let pane = crate::support::some(m.tree().focused(), "a pane");
    run(&mut m, "lock");
    run(&mut m, "floating toggle");
    assert!(m.tree().float(pane).is_none(), "it stays tiled");
    assert!(m.tree().pane_locked(pane), "and locked");
}
