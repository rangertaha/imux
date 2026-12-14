//! Pass 34: undo, save and restore, and workspaces through the manager.

use std::fmt::Write as _;

use ctm::ops::Shape;
use ctm::{Manager, State, Tree};
use proptest::prelude::*;

use crate::shape::{now, shape};
use crate::support::manager;

const LINES: &[&str] = &[
    "open",
    "open",
    "open",
    "kill",
    "undo",
    "workspace 1",
    "workspace 2",
    "workspace 3",
    "move container to workspace 2",
    "move container to workspace 3",
    "rename workspace to mail",
    "rename workspace to \"a b\"",
    "close workspace",
    "floating toggle",
    "fullscreen toggle",
    "split h",
    "split v",
    "layout tabbed",
    "layout stacking",
    "layout splith",
    "focus left",
    "focus right",
    "focus up",
    "focus down",
    "focus parent",
    "focus child",
    "move left",
    "move right",
    "move up",
    "yank",
    "delete",
    "put",
    "put before",
    "lock",
    "label foo",
    "collapse",
    "expand",
    "resize grow width",
    "focus mode_toggle",
    "workspace back_and_forth",
    "tab next",
    "numbers",
    "statusbar",
    "layout cards",
    "layout carousel",
    "layout tabbed v",
    "focus sibling next",
    "focus child 2",
    "move down",
    "workspace new",
    "workspace next",
    "workspace prev",
    "vs",
    "sp",
    "q",
];

fn all(m: &Manager) -> String {
    let tree = m.tree();
    let mut out = format!("cur={} ", tree.current());
    for (n, ws) in tree.workspaces() {
        let _ = write!(out, "{n}:{:?}={} | ", ws.name, shape(tree, n));
    }
    out
}

fn labels(m: &Manager) -> Vec<(ctm::PaneId, Option<String>)> {
    m.tree()
        .panes()
        .into_iter()
        .map(|p| (p, m.pane_label(p)))
        .collect()
}

fn round(m: &Manager) -> Result<Manager, String> {
    let text = m.state().to_json().ok_or("json")?;
    let state = State::from_json(&text).map_err(|e| format!("from_json: {e}"))?;
    let mut again = manager();
    again.restore(state).map_err(|e| format!("restore: {e}"))?;
    Ok(again)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn every_line_keeps_the_session_and_reads_back(
        lines in prop::collection::vec(prop::sample::select(LINES.to_vec()), 1..60),
    ) {
        let mut m = manager();
        m.start();
        let mut done = Vec::new();
        for line in &lines {
            done.push(*line);
            let _ = m.command(line);
            while m.overlay_open() {
                crate::support::press(&mut m, "Escape");
            }
            prop_assert_eq!(m.tree().check(), Ok(()), "after {:?}: {}", done, all(&m));
            prop_assert!(m.tree().is_minimal(), "not minimal after {:?}: {}", done, all(&m));
            let has = !m.tree().tiled(m.tree().current()).is_empty();
            prop_assert!(!has || m.tree().focused().is_some(), "no focus after {:?}: {}", done, all(&m));
            prop_assert!(m.state().check().is_ok(), "state after {:?}: {:?}", done, m.state().check());
            let again = round(&m).map_err(|e| TestCaseError::fail(format!("{e} after {done:?}")))?;
            prop_assert_eq!(all(&again), all(&m), "round trip after {:?}", done);
            prop_assert!(again.tree().is_minimal(), "restored not minimal after {:?}", done);
            let numbers = |m: &Manager| m.state().panes.values().map(|p| (p.numbers, p.bar, p.label.clone())).collect::<Vec<_>>();
            prop_assert_eq!(numbers(&again), numbers(&m), "pane settings after {:?}", done);
            prop_assert_eq!(labels(&again), labels(&m), "labels after {:?}", done);
        }
    }

    #[test]
    fn kill_then_undo_is_no_change(
        lines in prop::collection::vec(prop::sample::select(LINES.to_vec()), 1..40),
        close in any::<bool>(),
    ) {
        let mut m = manager();
        m.start();
        // A split waiting for its second pane is not kept by an undo
        // (an owner's question): none made here.
        for line in lines.iter().filter(|l| !l.starts_with("split") && !matches!(**l, "vs" | "sp")) {
            let _ = m.command(line);
            while m.overlay_open() {
                crate::support::press(&mut m, "Escape");
            }
        }
        if m.tree().panes().is_empty() {
            return Ok(());
        }
        let before = all(&m);
        // A container holding one pane, waiting for a second (as `vs`
        // makes), is not kept by an undo: the owner's question.
        let waiting = before.match_indices('[').any(|(at, _)| {
            let root = before[..at].ends_with(|c: char| c.is_ascii_alphabetic())
                && before[..at.saturating_sub(1)].ends_with('=');
            let inner = before[at + 1..].split(']').next().unwrap_or("");
            !root && !inner.is_empty() && !inner.contains([' ', '['])
        });
        if waiting {
            return Ok(());
        }
        let before_labels = labels(&m);
        let what = if close { "close workspace" } else { "kill" };
        let _ = m.command(what);
        if m.tree().panes().len() == before_labels.len() {
            return Ok(());
        }
        let _ = m.command("undo");
        prop_assert_eq!(m.tree().check(), Ok(()));
        let strip = |s: String| s.replace(['!', '^', '*'], "");
        prop_assert_eq!(strip(all(&m)), strip(before), "{} then undo after {:?}", what, lines);
        prop_assert_eq!(labels(&m), before_labels);
    }
}

#[test]
fn killing_the_tiled_pane_leaves_the_float_unfocused() {
    let mut m = manager();
    m.start();
    for line in ["open", "floating toggle", "open", "kill"] {
        let _ = m.command(line);
    }
    assert!(
        m.tree().focused().is_some(),
        "a float is left and nothing has the focus: {}",
        all(&m)
    );
    // The next kill closes it, the float having the focus.
    let _ = m.command("kill");
    assert!(m.tree().panes().is_empty(), "{}", all(&m));
}

#[test]
fn a_layout_added_never_makes_a_workspace_past_the_last() {
    let mut saved = manager();
    let _ = saved.command("open");
    let state = saved.state();
    let mut m = manager();
    let _ = m.command("workspace 10");
    let _ = m.command("open");
    let made = m.add_layout(&state);
    assert!(made.is_ok_and(|made| made.iter().all(|n| *n <= ctm::Tree::WORKSPACES)));
    assert!(
        m.tree()
            .workspaces()
            .all(|(n, _)| n <= ctm::Tree::WORKSPACES),
        "a workspace past {}: {}",
        ctm::Tree::WORKSPACES,
        all(&m)
    );
}

#[test]
fn deleted_panes_survive_a_restore_but_cannot_be_put() {
    let mut m = manager();
    for line in ["open", "open", "delete"] {
        let _ = m.command(line);
    }
    let state = m.state();
    let mut again = manager();
    assert!(again.restore(state).is_ok());
    let _ = again.command("put");
    assert_eq!(
        again.tree().panes().len(),
        2,
        "the deleted pane put back after a restore"
    );
}

#[test]
fn undoing_close_workspace_leaves_kill_closing_one_pane() {
    let mut m = manager();
    for line in ["open", "open", "close workspace", "undo"] {
        let _ = m.command(line);
    }
    let _ = m.command("kill");
    assert_eq!(
        m.tree().panes().len(),
        1,
        "kill after the undo closed {}",
        all(&m)
    );
}

#[test]
fn undoing_the_kill_of_a_fullscreen_pane() {
    let mut m = manager();
    for line in ["open", "open", "fullscreen toggle", "kill", "undo"] {
        let _ = m.command(line);
    }
    assert_eq!(all(&m), "cur=1 1:\"\"=h[1 2*!] | ");
}

/// A root of two whose pane goes: the other child takes the root's
/// place, and the undo splits the root again as it was.
#[test]
fn undoing_a_kill_beside_a_container_that_took_the_root_splits_it_again() {
    let mut m = manager();
    for line in ["open", "open", "open", "open", "move down"] {
        let _ = m.command(line);
    }
    let before = all(&m);
    assert_eq!(before, "cur=1 1:\"\"=v[h[1 2 3] 4*] | ");
    let _ = m.command("kill");
    let _ = m.command("undo");
    assert_eq!(all(&m), before);
}

// Pass 35: what older builds stored still reads; undo leaves a focus it did not take.
/// A session saved by an older build (`add_layout` numbered past the
/// last: workspace 11) still reads: `upgrade` meets the 1 to 10 rule of
/// `Tree::check`.
#[test]
fn a_session_stored_with_workspace_11_still_reads() {
    let mut m = manager();
    let _ = m.command("open");
    let mut state = m.state();
    let mut tree = Tree::new();
    let pane = tree.new_pane();
    assert_eq!(Some(pane), m.tree().focused());
    tree.graft_workspace(11, Some(&Shape::pane(pane)), &[], "", None);
    state.tree = tree;
    let json = crate::support::some(state.to_json(), "json");
    let read = State::from_json(&json);
    assert!(
        read.is_ok(),
        "an older build's session refused: {:?}",
        read.err()
    );
}

/// Views: a pane shown in two views, deleted in one. What was deleted
/// is kept only where it is unshown, so the session saved reads back.
#[test]
fn a_pane_deleted_in_one_view_and_shown_in_another_saves_a_readable_layout() {
    let mut m = manager();
    for line in ["open", "open"] {
        let _ = m.command(line);
    }
    let shared = crate::support::some(m.tree().focused(), "pane 2");
    // Bob's view brings pane 2 in.
    let mut other = m.new_view();
    m.swap_view(&mut other);
    assert!(m.bring_into_view(shared).is_ok());
    m.swap_view(&mut other);
    // Alice deletes it from hers.
    let _ = m.command("delete");
    assert!(m.tree().leaf(shared).is_none());
    // As server.rs layout() builds what it saves.
    let mut state = m.state();
    state.views.insert("bob".to_owned(), other.arrangement());
    state.unshown.retain(|id| !other.shows(*id));
    let json = crate::support::some(state.to_json(), "json");
    let read = State::from_json(&json)
        .map(|_| ())
        .map_err(|e| e.to_string());
    assert_eq!(read, Ok(()), "the saved layout refused");
}

/// A pane hidden behind a fullscreen pane, closed by a program, then
/// undone: the focus and the fullscreen stay where they are.
#[test]
fn undo_of_a_hidden_pane_closed_keeps_the_fullscreen() {
    let mut m = manager();
    for line in ["open", "open", "fullscreen toggle"] {
        let _ = m.command(line);
    }
    assert_eq!(now(m.tree()), "h[1 2*!]");
    let first = m.tree().tiled(1)[0];
    m.close_pane(first);
    assert_eq!(now(m.tree()), "h[2*!]");
    let _ = m.command("undo");
    assert_eq!(now(m.tree()), "h[1 2*!]");
}
/// A config naming its workspaces (i3 style: all ten named): an empty
/// one is free for a layout added.
#[test]
fn a_layout_added_with_every_workspace_named_and_empty() {
    let mut saved = manager();
    let _ = saved.command("open");
    let state = saved.state();
    let mut names = String::new();
    for n in 1..=10 {
        let _ = writeln!(names, "workspace {n} w{n}");
    }
    let mut m = crate::support::manager_with(&names);
    m.start();
    let _ = m.command("open");
    let made = m.add_layout(&state);
    assert!(
        made.is_ok(),
        "refused: {:?}",
        made.err().map(|e| e.to_string())
    );
}

#[test]
fn a_workspace_closed_then_undone_puts_back_a_pane_its_place_still_shows() {
    let mut m = manager();
    m.start();
    for line in [
        "workspace new",
        "yank",
        "open",
        "open",
        "put",
        "move container to workspace 3",
    ] {
        let _ = m.command(line);
    }
    let before = all(&m);
    let _ = m.command("close workspace");
    let _ = m.command("undo");
    let strip = |s: String| s.replace(['!', '^', '*'], "");
    assert_eq!(strip(all(&m)), strip(before));
}

/// A kill undone gives back the workspace's own split around a lone
/// container (`h[v[h[2 3] 4]]`), never that container in its place: the
/// direction new panes go in stays as it was. A case proptest found.
#[test]
fn undoing_a_kill_keeps_the_split_around_a_lone_container() {
    let mut m = manager();
    m.start();
    for line in [
        "workspace 2",
        "workspace new",
        "open",
        "yank",
        "put",
        "move down",
        "workspace new",
        "workspace next",
        "put",
        "move left",
        "move container to workspace 2",
    ] {
        let _ = m.command(line);
        while m.overlay_open() {
            crate::support::press(&mut m, "Escape");
        }
    }
    let before = all(&m);
    let _ = m.command("kill");
    let _ = m.command("undo");
    assert_eq!(m.tree().check(), Ok(()));
    let strip = |s: String| s.replace(['!', '^', '*'], "");
    assert_eq!(strip(all(&m)), strip(before));
}
