//! Regressions in the chrome and drawing: each test holds a bug the bug
//! hunt of 2026-11-28 found and that is fixed, its comment saying what went
//! wrong.

use ctm::text::{fit, width};

use crate::shape::now;
use crate::support::{manager, manager_with, press, screen, terminal, type_in};

/// Emoji with VS16: one char of width 1 plus a selector of width 0, a
/// two-cell glyph as a string.
const HEART: &str = "\u{2764}\u{FE0F}";

#[test]
fn hunt_fit_never_gives_more_cells_than_asked() {
    let text = HEART.repeat(6);
    for cells in 0..=12 {
        let cut = fit(&text, cells);
        assert!(
            width(&cut) <= cells,
            "fit({text:?}, {cells}) = {cut:?}, {} cells",
            width(&cut)
        );
    }
}

#[test]
fn hunt_bar_with_an_emoji_status_on_a_narrow_screen() {
    let mut m = manager();
    m.set_status(HEART.repeat(10));
    m.set_clock(HEART.repeat(10));
    for w in 1..=30 {
        let _ = screen(&mut m, w, 5);
    }
}

#[test]
fn hunt_picker_ctrl_u_empties_the_query() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+d");
    type_in(&mut m, "zzz");
    assert!(screen(&mut m, 80, 24).contains("nothing matches"));
    press(&mut m, "Ctrl+u");
    let shown = screen(&mut m, 80, 24);
    assert!(
        !shown.contains("nothing matches"),
        "Ctrl+u empties the picker's line: {shown}"
    );
}

#[test]
fn hunt_leader_panel_stays_off_the_bar_on_a_one_line_screen() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    press(&mut m, "space");
    assert!(m.overlay_open());
    let shown = screen(&mut m, 80, 1);
    let line = shown.lines().next().unwrap_or_default();
    assert!(
        !line.contains("SPC"),
        "the tiling has no rows; the panel is drawn over the bar: {shown:?}"
    );
}

#[test]
fn hunt_leader_panel_on_a_screen_of_no_rows_under_a_bar_at_the_foot() {
    for h in 0..=2 {
        let mut m = manager_with("bar {\n position bottom\n}");
        press(&mut m, "$mod+Return space");
        assert!(m.overlay_open());
        let _ = terminal(&mut m, 80, h);
    }
}

#[test]
fn hunt_every_overlay_on_every_tiny_screen() {
    let opens = [
        "$mod+d", "$mod+g", "space", "n", "question", "colon", "comma", "$mod+o",
    ];
    for open in opens {
        for w in 0..=14 {
            for h in 0..=6 {
                let mut m = manager();
                press(&mut m, "$mod+Return $mod+Return $mod+w");
                assert!(m.command(&format!("label 日本{HEART}語")).is_ok());
                m.set_status(format!("時計{HEART}"));
                m.set_clock(format!("時計{HEART}"));
                press(&mut m, open);
                type_in(&mut m, "t");
                let _ = terminal(&mut m, w, h);
            }
        }
    }
}

#[test]
fn hunt_map_escape_from_a_floating_origin() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Shift+space");
    let before = (m.tree().current(), now(m.tree()), m.tree().focused());
    press(&mut m, "$mod+g Up Up Escape");
    assert_eq!(
        (m.tree().current(), now(m.tree()), m.tree().focused()),
        before
    );
    press(&mut m, "$mod+g");
    type_in(&mut m, "table 1");
    press(&mut m, "Escape");
    assert_eq!(
        (m.tree().current(), now(m.tree()), m.tree().focused()),
        before
    );
}

#[test]
fn hunt_map_escape_after_visiting_an_empty_workspace() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+2");
    let before = (m.tree().current(), now(m.tree()));
    press(&mut m, "$mod+g Up Up Down Down Escape");
    assert_eq!((m.tree().current(), now(m.tree())), before);
}

#[test]
fn hunt_many_tabs_on_a_narrow_screen() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+Return $mod+Return $mod+Return $mod+w",
    );
    for w in 1..=12 {
        let _ = terminal(&mut m, w, 6);
    }
}

/// The widths `count` panes side by side share, weights alone:
/// compacting off (on, the focused part opens).
fn widths(count: usize, width: u16) -> Vec<u16> {
    let mut m = crate::support::manager_with("compact off");
    for _ in 0..count {
        press(&mut m, "$mod+Return");
    }
    m.shown(ratatui::layout::Rect::new(0, 0, width, 10))
        .iter()
        .map(|(_, area)| area.width)
        .collect()
}

fn spread(widths: &[u16]) -> u16 {
    widths.iter().max().copied().unwrap_or(0) - widths.iter().min().copied().unwrap_or(0)
}

#[test]
fn hunt_ten_equal_panes_in_thirty_cells_are_all_shown_at_their_minimum() {
    // Rounding once squeezed one out; now each pane is at least its
    // minimum (a cell inside, and its right line): two cells.
    let shown = widths(10, 21);
    assert_eq!(shown.len(), 10, "every pane is shown: {shown:?}");
    assert!(shown.iter().all(|width| *width >= 2), "{shown:?}");
    // Too small for every minimum: the focused pane alone.
    assert_eq!(widths(10, 19).len(), 1);
}

#[test]
fn hunt_seven_equal_panes_in_eighty_cells_share_evenly() {
    let shown = widths(7, 80);
    assert!(spread(&shown) <= 1, "equal weights: {shown:?}");
}

/// Round eleven: at 7 columns the bar cut the time to ` 2`, read as a
/// workspace's chip. The time is drawn whole, or not at all.
#[test]
fn hunt_bar_time_is_whole_or_gone() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    m.set_clock("23:45");
    for w in 1..=30 {
        let shown = screen(&mut m, w, 3);
        let bar = shown.lines().next().unwrap_or_default();
        assert!(
            bar.contains("23:45") || !bar.contains(['2', '3', '4', '5', ':']),
            "{w} columns: {bar:?}"
        );
    }
}
