//! A pane that says what it draws keeps its cells while that is the
//! same: drawn again for a new key, a new area, the focus, an overlay
//! closed over it leaving no trace.

use crate::support::{manager, ok, press, screen};

/// The still pane's count of draws, as the screen shows it.
fn draws(shown: &str) -> u64 {
    shown
        .split("still:")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[test]
fn a_pane_keeps_its_cells_until_what_it_draws_at_changes() {
    let mut m = manager();
    ok(m.command("open still"), "a still pane");
    let first = draws(&screen(&mut m, 80, 24));
    let again = screen(&mut m, 80, 24);
    assert_eq!(draws(&again), first, "kept: not drawn again");
    assert!(again.contains(" v0"), "its cells put back: {again}");
    assert!(m.kept_draws() > 0);
    // Its key moves: drawn again.
    press(&mut m, "i b $mod+Escape");
    let bumped = screen(&mut m, 80, 24);
    assert!(draws(&bumped) > first && bumped.contains(" v1"), "{bumped}");
    // Another area: drawn again.
    let wider = draws(&screen(&mut m, 100, 24));
    assert!(wider > draws(&bumped));
    // The focus elsewhere: drawn again (unfocused), then kept.
    press(&mut m, "$mod+Return");
    let unfocused = draws(&screen(&mut m, 100, 24));
    assert!(unfocused > wider);
    assert_eq!(draws(&screen(&mut m, 100, 24)), unfocused);
}

#[test]
fn an_overlay_over_a_kept_pane_leaves_no_trace_when_it_closes() {
    let mut m = manager();
    ok(m.command("open still"), "a still pane");
    let before = screen(&mut m, 80, 24);
    // The help over it, then gone: the pane's cells as they were.
    press(&mut m, "?");
    let over = screen(&mut m, 80, 24);
    assert_ne!(over, before, "the help shows");
    press(&mut m, "Escape");
    let after = screen(&mut m, 80, 24);
    assert_eq!(after.lines().nth(2), before.lines().nth(2), "{after}");
    assert!(after.contains("still:") && after.contains(" v0"), "{after}");
}
