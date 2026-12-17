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
    press(&mut m, "u");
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
    press(&mut m, "u");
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

/// Panes 1 and the group v[2 3] side by side, the group locked.
fn beside_a_locked_group() -> (ctm::Manager, Vec<PaneId>) {
    let mut m = crate::support::plain_manager();
    press(&mut m, "Return Return");
    run(&mut m, "split v");
    press(&mut m, "Return");
    run(&mut m, "focus parent");
    run(&mut m, "lock");
    let panes = m.all_panes();
    assert_eq!(panes.len(), 3);
    assert!(
        m.tree()
            .lock_of(some(m.tree().leaf(panes[2]), "a leaf"))
            .is_some(),
        "locked"
    );
    (m, panes)
}

#[test]
fn a_locked_group_left_alone_never_becomes_the_root_and_a_new_pane_still_opens() {
    let (mut m, panes) = beside_a_locked_group();
    assert!(m.focus_pane(panes[0]));
    run(&mut m, "kill");
    assert_eq!(m.tree().check(), Ok(()));
    assert!(
        m.tree()
            .lock_of(some(m.tree().leaf(panes[1]), "a leaf"))
            .is_some(),
        "still locked"
    );
    press(&mut m, "Return");
    assert_eq!(m.all_panes().len(), 3, "the new pane is placed");
    assert_eq!(m.tree().check(), Ok(()));
    let new = some(
        m.all_panes().into_iter().find(|pane| !panes.contains(pane)),
        "the new pane",
    );
    assert!(
        m.tree()
            .lock_of(some(m.tree().leaf(new), "a leaf"))
            .is_none(),
        "beside the group, never in it"
    );
}

#[test]
fn a_float_tiled_again_from_a_locked_group_goes_beside_it() {
    let (mut m, panes) = beside_a_locked_group();
    assert!(m.focus_pane(panes[0]));
    run(&mut m, "floating toggle");
    assert!(m.tree().float(panes[0]).is_some());
    assert!(m.focus_pane(panes[2]));
    assert!(m.focus_pane(panes[0]));
    run(&mut m, "floating toggle");
    assert!(m.tree().float(panes[0]).is_none(), "tiled");
    assert!(
        m.tree()
            .lock_of(some(m.tree().leaf(panes[0]), "a leaf"))
            .is_none(),
        "beside the group, never in it"
    );
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn a_locked_group_that_loses_a_member_stays_locked() {
    let mut m = crate::support::plain_manager();
    let focused = |m: &ctm::Manager| some(m.tree().focused(), "a pane");
    press(&mut m, "Return Return");
    let two = focused(&m);
    run(&mut m, "split v");
    press(&mut m, "Return");
    run(&mut m, "split h");
    press(&mut m, "Return");
    let four = focused(&m);
    // h[1 v[2 h[3 4]]]: the v group locked, then 2's process ends.
    assert!(m.focus_pane(two));
    run(&mut m, "focus parent");
    run(&mut m, "lock");
    m.reap_these(vec![two]);
    assert_eq!(m.tree().check(), Ok(()));
    assert!(
        m.tree()
            .lock_of(some(m.tree().leaf(four), "a leaf"))
            .is_some(),
        "still one group"
    );
}

/// Every container's label, in the tree's order.
fn labels(m: &ctm::Manager) -> Vec<String> {
    m.tree()
        .containers()
        .into_iter()
        .filter_map(|id| m.tree().container(id).and_then(|con| con.label.clone()))
        .collect()
}

#[test]
fn undo_brings_a_closed_container_back_whole() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return $mod+a");
    ok(m.command("label logs"), "label");
    // i3's `layout` lays out the focused node's container: from a pane
    // in it.
    ok(m.command("focus child"), "into it");
    ok(m.command("layout tabbed"), "tabbed");
    ok(m.command("focus parent"), "the container again");
    assert_eq!(labels(&m), ["logs"]);
    press(&mut m, "$mod+Shift+q");
    assert_eq!(labels(&m), Vec::<String>::new());
    press(&mut m, "u");
    assert_eq!(labels(&m), ["logs"], "its label comes back");
    let back = m.tree().containers().into_iter().find_map(|id| {
        m.tree()
            .container(id)
            .filter(|con| con.label.is_some())
            .cloned()
    });
    assert_eq!(
        back.and_then(|con| con.last_split),
        Some(ctm_core::tree::Layout::SplitV),
        "and the split it goes back to"
    );
}

#[test]
fn a_session_stored_with_a_locked_root_by_an_older_build_still_loads() {
    // Written by 65e11f8, when a lone locked group took its root's place.
    let text = include_str!("fixtures/locked-root-v65e11f8.json");
    let state = ok(State::from_json(text), "an older build's file reads");
    assert_eq!(state.tree.check(), Ok(()));
    let mut m = manager();
    ok(m.restore(state), "restores");
    assert_eq!(m.tree().panes().len(), 2);
    assert!(m.tree().is_minimal());
}

#[test]
fn a_save_with_the_map_open_stores_where_the_focus_is_not_where_the_map_browsed() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+3");
    ok(m.command("map"), "map");
    press(&mut m, "Up");
    let state = m.state();
    let mut again = manager();
    ok(again.restore(state), "restores");
    press(&mut m, "Escape");
    assert_eq!(again.tree().current(), m.tree().current());
    let numbers = |m: &ctm::Manager| m.tree().workspaces().map(|(n, _)| n).collect::<Vec<_>>();
    assert_eq!(numbers(&again), numbers(&m), "no empty workspace kept");
}

#[test]
fn a_layout_added_comes_whole_and_minimal() {
    let mut src = manager();
    press(&mut src, "$mod+Return $mod+Return $mod+a");
    ok(src.command("layout tabbed"), "tabbed");
    ok(src.command("label logs"), "label");
    let state = src.state();
    let mut m = manager();
    press(&mut m, "$mod+Return");
    ok(m.add_layout(&state), "added");
    assert_eq!(m.tree().check(), Ok(()));
    assert!(m.tree().is_minimal(), "{}", crate::shape::now(m.tree()));
    assert_eq!(labels(&m), ["logs"], "its label kept");
}

#[test]
fn a_layout_added_keeps_its_fullscreen_pane() {
    let mut src = manager();
    press(&mut src, "$mod+Return $mod+Return");
    ok(src.command("fullscreen toggle"), "fullscreen");
    let state = src.state();
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let made = ok(m.add_layout(&state), "added");
    let ws = some(m.tree().workspace(made[0]), "the workspace made");
    assert!(ws.fullscreen.is_some(), "shown fullscreen still");
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn a_restored_unshown_pane_s_id_is_never_given_again() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let mut state = m.state();
    let one = *some(state.panes.keys().next(), "a pane");
    let stored = state.panes[&one].clone();
    // Pane 2 kept unshown: no view shows it.
    let two: PaneId = some(serde_json::from_str("2").ok(), "an id");
    state.panes.insert(two, stored);
    state.unshown.insert(two);
    let state = ok(State::from_json(&some(state.to_json(), "json")), "reads");
    let mut again = manager();
    ok(again.restore(state), "restores");
    let before = again.all_panes();
    press(&mut again, "$mod+Return");
    assert_eq!(
        again.all_panes().len(),
        before.len() + 1,
        "a new pane, none replaced"
    );
}

#[test]
fn a_restore_draws_the_restored_panes_not_the_replaced_ones_kept_cells() {
    let mut m = manager();
    ok(m.command("open still"), "a still pane");
    let _ = crate::support::screen(&mut m, 80, 24);
    let _ = crate::support::screen(&mut m, 100, 24);
    let mut other = manager();
    ok(other.command("open still"), "a still pane");
    ok(m.restore(other.state()), "restores");
    let new = crate::support::screen(&mut m, 100, 24);
    assert!(
        new.contains("still:1 "),
        "the restored pane drew itself: {new}"
    );
}

#[test]
fn a_pane_closed_by_a_program_closes_as_kill_does() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let first = m.all_panes()[0];
    let focused = some(m.tree().focused(), "a pane");
    m.close_pane(first);
    assert!(!m.all_panes().contains(&first));
    assert_eq!(m.tree().focused(), Some(focused), "the focus stays");
    ok(m.command("undo"), "undo");
    assert_eq!(m.all_panes().len(), 2, "undo brings it back");
}

#[test]
fn a_refusal_fails_the_call_that_asked() {
    let (mut m, _) = beside_a_locked_group();
    // In the locked group: split refused, and the call told.
    let _ = m.command("focus down");
    let _ = m.command("split h");
    let said = m.message().map(str::to_owned);
    assert!(
        said.as_deref()
            .is_some_and(|s| s.starts_with("locked: ") && s.ends_with(" unlocks it")),
        "{said:?}"
    );
    assert!(m.take_failure().is_some(), "failed, not only said");
    // A move refused by the lock fails its call alike.
    let mut m = crate::support::plain_manager();
    press(&mut m, "Return Return");
    run(&mut m, "lock");
    let _ = m.command("move container to workspace 3");
    assert!(
        m.message().is_some_and(|s| s.starts_with("locked")),
        "{:?}",
        m.message()
    );
    assert!(
        m.take_failure().is_some(),
        "a refused move fails, not only says"
    );
    // No room: refused and failed.
    let _ = crate::support::screen(&mut m, 8, 4);
    let _ = m.command("open");
    if m.message() == Some("refused: no room") {
        assert!(m.take_failure().is_some(), "failed, not only said");
    }
}

#[test]
fn a_pane_closed_by_a_program_moves_nothing_else() {
    // The fullscreen pane stays so.
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let panes = m.all_panes();
    assert!(m.focus_pane(panes[0]));
    ok(m.command("fullscreen toggle"), "fullscreen");
    m.close_pane(panes[1]);
    let n = m.tree().current();
    assert_eq!(some(m.tree().workspace(n), "ws").fullscreen, Some(panes[0]));
    // The workspace gone back to stays.
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+2 $mod+Return $mod+3 $mod+Return");
    let first = m.all_panes()[0];
    m.close_pane(first);
    assert_eq!(
        (m.tree().current(), m.tree().previous()),
        (3, Some(2)),
        "back_and_forth still goes back"
    );
}

#[test]
fn a_view_swapped_out_with_its_map_open_is_read_as_its_map_would_leave_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+3");
    ok(m.command("map"), "map");
    press(&mut m, "Up");
    let mut other = m.new_view();
    m.swap_view(&mut other);
    // `other` holds the view with the map open, swapped out.
    assert_eq!(
        other.arrangement().current(),
        3,
        "where its focus is, not the map's row"
    );
}

// Round fourteen: room made as tabs for an extension's pane, and its
// layouts, act on the panes named, never by moving the focus.

/// The tree as JSON: compared whole, every node and focus in it, but
/// for the next pane number (a pane made and refused takes one, as any
/// open refused does).
fn tree_json(m: &Manager) -> Value {
    let mut json = ok(serde_json::to_value(m.tree()), "the tree is written");
    if let Some(tree) = json.as_object_mut() {
        tree.remove("next_pane");
    }
    json
}

#[test]
fn room_as_tabs_leaves_a_pane_shown_fullscreen_so_and_focused() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let full = focused(&m);
    let _ = m.command("fullscreen toggle");
    let _ = crate::support::screen(&mut m, 60, 16);
    let opened = m.open_saved_as_tabs("table", &Value::Null, None);
    assert!(opened.is_some(), "{:?}", m.take_failure());
    assert_eq!(focused(&m), full, "{}", crate::shape::now(m.tree()));
    let shown = m.tree().current_workspace().and_then(|ws| ws.fullscreen);
    assert_eq!(shown, Some(full), "{}", crate::shape::now(m.tree()));
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn room_as_tabs_with_a_float_focused_shares_the_focused_tiled_pane() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let tiled = focused(&m);
    let float = some(
        m.open_saved_floating("table", &Value::Null),
        "a float opens",
    );
    assert_eq!(focused(&m), float);
    let _ = crate::support::screen(&mut m, 60, 16);
    let opened = some(
        m.open_saved_as_tabs("table", &Value::Null, None),
        "opened beside the tiled pane, never refused for the float",
    );
    let leaf = some(m.tree().leaf(opened), "tiled");
    let parent = some(m.tree().parent(leaf), "in a container");
    assert_eq!(m.tree().panes_under(parent), [tiled, opened]);
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn room_as_tabs_refused_leaves_the_tree_exactly_as_it_was() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let first = focused(&m);
    let _ = m.command("layout cards");
    let _ = crate::support::screen(&mut m, 60, 16);
    // Filled, one above another, until even tabs are refused: the tabs'
    // line wants a row no pane has to spare.
    let mut refused = false;
    for _ in 0..40 {
        if m.open_saved("table", &Value::Null).is_some() {
            continue;
        }
        let _ = m.take_failure();
        let before = tree_json(&m);
        if m.open_saved_as_tabs("table", &Value::Null, None).is_none() {
            assert_eq!(tree_json(&m), before, "{}", crate::shape::now(m.tree()));
            refused = true;
            break;
        }
        // Room found, in tabs: the next beside a pane outside them.
        m.focus_pane(first);
    }
    assert!(
        refused,
        "the screen filled: {}",
        crate::shape::now(m.tree())
    );
}

#[test]
fn a_container_made_for_room_goes_with_the_panes_made_room_for() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let person = focused(&m);
    let _ = crate::support::screen(&mut m, 60, 16);
    let first = some(m.open_saved_as_tabs("table", &Value::Null, None), "one");
    let second = some(m.open_saved_as_tabs("table", &Value::Null, None), "two");
    // The second shares the same tabs, never tabs in tabs.
    let leaf = some(m.tree().leaf(second), "tiled");
    let parent = some(m.tree().parent(leaf), "in tabs");
    assert_eq!(m.tree().panes_under(parent).len(), 3);
    m.close_pane(first);
    m.close_pane(second);
    let leaf = some(m.tree().leaf(person), "the person's pane");
    let root = some(m.tree().current_workspace(), "a workspace").root;
    assert_eq!(
        m.tree().parent(leaf),
        Some(root),
        "{}",
        crate::shape::now(m.tree())
    );
    assert!(m.tree().is_minimal());
}

#[test]
fn a_pane_laid_out_by_name_leaves_the_focus_and_fullscreen() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let named = focused(&m);
    press(&mut m, "$mod+Return");
    let full = focused(&m);
    let _ = m.command("fullscreen toggle");
    let _ = crate::support::screen(&mut m, 60, 16);
    ok(
        m.lay_out_pane(named, ctm::Layout::Cards),
        "the pane named is laid out",
    );
    assert_eq!(focused(&m), full);
    let shown = m.tree().current_workspace().and_then(|ws| ws.fullscreen);
    assert_eq!(shown, Some(full));
    let leaf = some(m.tree().leaf(named), "tiled");
    let deck = some(m.tree().parent(leaf), "in a container");
    let con = some(m.tree().container(deck), "a container");
    assert_eq!(con.layout, ctm::Layout::Cards);
    assert_eq!(con.children.len(), 1, "of its own");
    let leaf = some(m.tree().leaf(full), "tiled");
    assert_ne!(
        m.tree().parent(leaf),
        Some(deck),
        "the focused pane untouched"
    );
    assert_eq!(m.tree().check(), Ok(()));
}

/// Closing a pane by hand asks first: `y` closes it, `n`, Esc and any
/// other key keep it; a command from a script closes it unasked.
#[test]
fn closing_a_pane_by_hand_asks_y_closes_n_and_esc_keep_it() {
    let mut m = crate::support::manager_with("confirm_kill on");
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(m.tree().panes().len(), 2);
    for keep in ["n", "Escape", "x"] {
        press(&mut m, "$mod+Shift+q");
        let shown = crate::support::screen(&mut m, 80, 24);
        assert!(shown.contains("Close Table 2? y/n"), "asked: {shown}");
        press(&mut m, keep);
        assert_eq!(m.tree().panes().len(), 2, "{keep} keeps it");
        assert!(!m.overlay_open(), "{keep} answers it");
    }
    press(&mut m, "$mod+Shift+q y");
    assert_eq!(m.tree().panes().len(), 1, "y closes it");
    // The `:` line asks too.
    press(&mut m, "colon");
    crate::support::type_in(&mut m, "kill");
    press(&mut m, "Return");
    assert_eq!(m.tree().panes().len(), 1, "asked, not closed yet");
    press(&mut m, "Escape");
    assert_eq!(m.tree().panes().len(), 1);
    // A container asks by how many panes go with it.
    press(&mut m, "$mod+Return $mod+a $mod+Shift+q");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("Close 2 panes? y/n"), "{shown}");
    press(&mut m, "y");
    assert_eq!(m.tree().panes(), Vec::<ctm::PaneId>::new());
    // A script's kill never asks.
    press(&mut m, "$mod+Return");
    assert!(m.command("kill").is_ok());
    assert_eq!(m.tree().panes(), Vec::<ctm::PaneId>::new());
}

#[test]
fn close_workspace_by_hand_closes_every_pane_without_a_question_each() {
    let mut m = crate::support::manager_with("confirm_kill on");
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    assert_eq!(m.tree().panes().len(), 3);
    press(&mut m, "colon");
    crate::support::type_in(&mut m, "tabc");
    press(&mut m, "Return");
    assert!(!m.overlay_open(), "no question for each of its kills");
    assert_eq!(m.tree().panes(), Vec::<ctm::PaneId>::new());
}

#[test]
fn y_closes_only_the_pane_asked_about() {
    let mut m = crate::support::manager_with("confirm_kill on");
    press(&mut m, "$mod+Return $mod+Return");
    let asked = m.tree().focused();
    press(&mut m, "$mod+Shift+q");
    assert!(m.overlay_open());
    // The focus moves under the question (a pane ended, a popup).
    assert!(m.command("focus left").is_ok());
    assert_ne!(m.tree().focused(), asked);
    press(&mut m, "y");
    assert_eq!(
        m.tree().panes().len(),
        2,
        "the pane focused now was never asked about"
    );
    assert!(!m.overlay_open());
}

#[test]
fn a_chain_with_a_kill_is_asked_about_whole_and_run_whole_on_y() {
    let mut m = crate::support::manager_with("confirm_kill on\nbindsym $mod+t kill; focus left\n");
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let asked = m.tree().focused();
    press(&mut m, "$mod+t");
    assert_eq!(
        m.tree().focused(),
        asked,
        "nothing of it ran before the answer"
    );
    assert_eq!(m.tree().panes().len(), 3);
    press(&mut m, "y");
    assert_eq!(m.tree().panes().len(), 2, "the pane asked about closed");
    assert!(asked.is_some_and(|asked| !m.tree().panes().contains(&asked)));
}

#[test]
fn the_question_counts_the_locked_group_a_kill_closes_whole() {
    let mut m = crate::support::manager_with("confirm_kill on");
    press(&mut m, "$mod+Return $mod+Return");
    assert!(m.command("split v").is_ok());
    press(&mut m, "$mod+Return");
    assert!(m.command("focus parent").is_ok());
    assert!(m.command("lock").is_ok());
    assert!(m.command("focus child").is_ok());
    press(&mut m, "$mod+Shift+q");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("Close 2 panes? y/n"), "{shown}");
}

/// A chain that moves the focus before it closes is asked about by what
/// it runs, never by the pane focused now, which it may not close.
#[test]
fn a_chain_that_moves_first_is_asked_about_by_what_it_runs() {
    let mut m = crate::support::manager_with("confirm_kill on\nbindsym $mod+t focus left; kill\n");
    press(&mut m, "$mod+Return $mod+Return");
    let (left, right) = (m.tree().panes()[0], m.tree().panes()[1]);
    press(&mut m, "$mod+t");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(
        shown.contains("Run “focus left; kill”, which closes? y/n"),
        "{shown}"
    );
    press(&mut m, "y");
    assert_eq!(m.tree().panes(), [right], "the pane it moved to closed");
    assert!(!m.tree().panes().contains(&left));
}

/// With nothing focused a kill closes nothing: a chain with one is not
/// held up by a question, the rest of it runs.
#[test]
fn a_chain_with_a_kill_and_nothing_focused_runs_the_rest() {
    let mut m = crate::support::manager_with("confirm_kill on\nbindsym $mod+t kill; workspace 2\n");
    assert!(m.tree().focused().is_none());
    press(&mut m, "$mod+t");
    assert!(!m.overlay_open(), "nothing to ask about");
    assert_eq!(m.tree().current(), 2);
}

/// Nothing focused, but a chain that goes where a pane is before its
/// kill: that pane would close, so it is asked about, and `n` keeps it.
#[test]
fn a_chain_that_moves_to_a_pane_then_kills_asks_with_nothing_focused() {
    let mut m = crate::support::manager_with("confirm_kill on\nbindsym $mod+t workspace 2; kill\n");
    press(&mut m, "$mod+Return");
    let there = m.tree().panes();
    ok(m.command("move container to workspace 2"), "sent to 2");
    assert!(m.tree().focused().is_none(), "workspace 1 left empty");
    press(&mut m, "$mod+t");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(
        shown.contains("Run “workspace 2; kill”, which closes? y/n"),
        "{shown}"
    );
    press(&mut m, "n");
    assert_eq!(m.tree().current(), 1, "nothing of it ran");
    press(&mut m, "$mod+t y");
    assert_eq!(m.tree().current(), 2);
    assert!(
        there.iter().all(|pane| !m.tree().panes().contains(pane)),
        "closed once asked"
    );
}

/// A pane's own command that closes, answered `y`, runs as it would
/// have unasked: the same panes close.
#[test]
fn a_pane_s_own_chain_answered_yes_runs_for_that_pane() {
    let run = |confirm: &str| {
        let mut m = crate::support::manager_with(&format!(
            "confirm_kill {confirm}\npane \"table\" {{\n    command x focus right; kill\n}}\n"
        ));
        press(&mut m, "$mod+Return $mod+Return");
        ok(m.command("focus left"), "the left pane");
        press(&mut m, ": x Return");
        if confirm == "on" {
            press(&mut m, "y");
        }
        m.tree().panes().len()
    };
    assert_eq!(run("on"), run("off"), "asked and answered: as unasked");
}

/// A question no one asks any more (the person asking a follow has
/// gone) closes by its list's key, and only it: what the person opened
/// since is theirs.
#[test]
fn a_chooser_no_longer_asked_closes_by_its_key_and_only_it() {
    let mut m = crate::support::plain_manager();
    m.choose(Box::new(crate::support::Letters { several: false }));
    assert!(!m.close_chooser("Follow"), "another list's stays");
    assert!(m.overlay_open());
    assert!(m.close_chooser("Choose a word"));
    assert!(!m.overlay_open());
    assert!(!m.close_chooser("Choose a word"), "closed once");
}
