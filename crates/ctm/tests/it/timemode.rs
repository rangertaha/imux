//! TIMELINE mode: `t` sets a time range live, every pane told; Esc
//! leaves it, the range kept on the bar and in the session; `x` clears
//! it.

use crate::support::{manager, ok, press, screen};

#[test]
fn t_sets_a_range_its_keys_move_it_and_esc_keeps_it() {
    let mut m = manager();
    // A pane with no `t` of its own (the probe takes every letter).
    ok(m.command("open list"), "a list opens");
    press(&mut m, "t");
    assert_eq!(m.chip(), "TIMELINE");
    let (from, until) = m.time_range().unwrap_or_default();
    assert_eq!(until - from, 7 * 86_400, "a week by the day");
    // l: a day later; L: its end a day later; <: a day shorter.
    press(&mut m, "l");
    assert_eq!(m.time_range(), Some((from + 86_400, until + 86_400)));
    press(&mut m, "L <");
    assert_eq!(
        m.time_range(),
        Some((from + 2 * 86_400, until + 2 * 86_400))
    );
    // + by the hour: the same ends.
    press(&mut m, "+");
    let shown = screen(&mut m, 100, 12);
    assert!(
        shown.contains("TIMELINE") && shown.contains("by the hour"),
        "{shown}"
    );
    // Esc: out, the range on the status line.
    press(&mut m, "Escape");
    assert_eq!(m.chip(), "NORMAL");
    let bar = screen(&mut m, 100, 12);
    assert!(
        bar.lines().last().is_some_and(|line| line.contains('⏱')),
        "{bar}"
    );
    // Kept in the session; x clears it.
    let stored = m.state();
    assert_eq!(stored.range, m.time_range());
    press(&mut m, "t x");
    assert_eq!(m.time_range(), None);
}

#[test]
fn a_pane_s_own_t_is_its_own() {
    let mut m = manager();
    press(&mut m, "$mod+Return t");
    assert_eq!(m.chip(), "NORMAL", "the probe binds t: its key");
    assert_eq!(m.time_range(), None);
}
