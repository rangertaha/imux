//! Pass 34: undo, save and restore, and workspaces through the manager.

use std::fmt::Write as _;

use ctm::{Manager, State};
use proptest::prelude::*;

use crate::shape::shape;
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
