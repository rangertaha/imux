//! A click goes to what is under it: a pane, the one on top when panes
//! overlap, a tab, or a workspace on the bar; the wheel scrolls the pane
//! under it without focusing it.

use ctm::Event;
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::shape::now;
use crate::support::{keys_of, manager, ok, press, terminal};

/// Pane `n`, by its number.
fn pane(m: &ctm::Manager, n: u64) -> ctm::PaneId {
    let Some(pane) = m
        .tree()
        .panes()
        .into_iter()
        .find(|pane| pane.to_string() == n.to_string())
    else {
        panic!("pane {n} is open");
    };
    pane
}

/// A left click at `column`, `row`.
fn click(m: &mut ctm::Manager, column: u16, row: u16) {
    // What is where comes from the last draw.
    let _ = terminal(m, 80, 24);
    let mouse = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(mouse));
}

/// A turn of the wheel at `column`, `row`.
fn wheel(m: &mut ctm::Manager, column: u16, row: u16, down: bool) {
    let _ = terminal(m, 80, 24);
    let mouse = MouseEvent {
        kind: if down {
            MouseEventKind::ScrollDown
        } else {
            MouseEventKind::ScrollUp
        },
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(mouse));
}

#[test]
fn the_wheel_scrolls_the_pane_under_it_without_focusing_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*]");
    wheel(&mut m, 10, 10, true);
    wheel(&mut m, 10, 10, true);
    wheel(&mut m, 10, 10, false);
    assert_eq!(now(m.tree()), "h[1 2*]", "the focus stays");
    assert_eq!(keys_of(&m, pane(&m, 1)), "⇣3⇣3⇡3");
    assert_eq!(keys_of(&m, pane(&m, 2)), "");
    assert!(
        !m.model()
            .nodes
            .emissions
            .values()
            .any(|row| row.contains_key("scroll")),
        "a turn of the wheel is not a step the model learns from"
    );
}

#[test]
fn a_click_focuses_the_pane_under_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    click(&mut m, 10, 10);
    assert_eq!(now(m.tree()), "h[1* v[2 3]]");
    click(&mut m, 60, 5);
    assert_eq!(now(m.tree()), "h[1 v[2* 3]]");
    click(&mut m, 60, 20);
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    assert!(
        m.model()
            .nodes
            .emissions
            .get("p3")
            .is_some_and(|row| row.get("click") == Some(&1))
    );
}

#[test]
fn a_click_on_a_tab_shows_it_and_on_a_floating_pane_takes_the_one_on_top() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+j");
    assert_eq!(now(m.tree()), "t[1 2* 3]");
    // ` 1  2  3 `: the third tab from column 6.
    click(&mut m, 7, 1);
    assert_eq!(
        now(m.tree()),
        "t[1 2 3*]",
        "the third tab, on the tabs' line"
    );
    press(&mut m, "Space s");
    assert!(m.command("focus mode_toggle").is_ok(), "back to the tiling");
    assert_eq!(now(m.tree()), "t[1 2 3*] ~4");
    click(&mut m, 60, 10);
    assert_eq!(
        now(m.tree()),
        "t[1 2 3] ~4*",
        "the floating pane lies over the third"
    );
    click(&mut m, 5, 10);
    assert_eq!(now(m.tree()), "t[1 2 3*] ~4", "beside it, the tiled one");
}

#[test]
fn the_wheel_over_a_tabs_line_goes_from_tab_to_tab() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+j");
    assert_eq!(now(m.tree()), "t[1 2* 3]");
    // Down: the next tab; up: the one before; at an end, it stays.
    wheel(&mut m, 5, 1, true);
    assert_eq!(now(m.tree()), "t[1 2 3*]");
    wheel(&mut m, 5, 1, true);
    assert_eq!(now(m.tree()), "t[1 2 3*]", "the last stays the last");
    wheel(&mut m, 5, 1, false);
    wheel(&mut m, 5, 1, false);
    assert_eq!(now(m.tree()), "t[1* 2 3]");
    wheel(&mut m, 5, 1, false);
    assert_eq!(now(m.tree()), "t[1* 2 3]", "the first stays the first");
}

#[test]
fn the_wheel_over_a_tabs_line_past_its_labels_goes_from_tab_to_tab_too() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+j");
    assert_eq!(now(m.tree()), "t[1 2* 3]");
    wheel(&mut m, 75, 1, true);
    assert_eq!(now(m.tree()), "t[1 2 3*]", "past the labels, on the line");
}

#[test]
fn a_click_on_a_floating_pane_over_a_tabs_line_takes_the_floating_pane() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+v $mod+Return $mod+b $mod+Return $mod+w",
    );
    assert_eq!(now(m.tree()), "v[1 t[2 3*]]");
    press(&mut m, "Space s");
    assert_eq!(now(m.tree()), "v[1 t[2 3]] ~4*");
    // The tabs' line runs under the floating pane; a click there, within
    // the floating pane, is on it and not on the tab beneath.
    assert!(m.command("focus mode_toggle").is_ok(), "back to the tiling");
    assert_eq!(now(m.tree()), "v[1 t[2 3*]] ~4");
    click(&mut m, 38, 12);
    assert_eq!(
        now(m.tree()),
        "v[1 t[2 3]] ~4*",
        "the floating pane, not the second tab under it"
    );
}

#[test]
fn a_click_on_the_bar_s_right_end_is_on_its_menu() {
    let mut m = crate::support::manager_with(
        "workspace 1 aaaaaaaaaaaaaaaaaaaa\nworkspace 2 bbbbbbbbbbbbbbbbbbbb\n\
         workspace 3 cccccccccccccccccccc\n",
    );
    press(
        &mut m,
        "$mod+Return $mod+2 $mod+Return $mod+3 $mod+Return $mod+1",
    );
    m.set_clock("12:34");
    // `MENU ` first, then three chips of 24 cells from column 5, the last
    // cut short at 73 by the clock at the bar's right end.
    click(&mut m, 64, 0);
    assert_eq!(m.tree().current(), 3, "the third chip, where it is drawn");
    click(&mut m, 1, 0);
    assert_eq!(m.tree().current(), 3);
    assert!(m.overlay_open(), "the workspace menu");
}

#[test]
fn a_command_the_wheel_asks_for_is_a_step_of_its_own() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let Some(_) = m.open_saved("table", &serde_json::json!(["wheel:kill"])) else {
        panic!("a pane the wheel kills");
    };
    assert_eq!(now(m.tree()), "h[1 2*]");
    wheel(&mut m, 60, 10, true);
    assert_eq!(now(m.tree()), "h[1*]", "killed, and the tree tidied");
    press(&mut m, "$mod+Return");
    assert_eq!(
        m.model()
            .nodes
            .emissions
            .get("p1")
            .and_then(|row| row.get("new")),
        Some(&1),
        "the kill was its own step: the next step is counted as its own action"
    );
}

#[test]
fn a_click_on_the_bar_goes_to_that_workspace_and_a_click_off_an_overlay_closes_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+2 $mod+Return $mod+1");
    // The chips, after the bar's `MENU `: ` 1 `, then ` 2 `.
    click(&mut m, 9, 0);
    assert_eq!(m.tree().current(), 2, "the second chip on the bar");
    assert_eq!(m.model().commands.at.as_deref(), Some("workspace 2"));
    press(&mut m, "$mod+d");
    click(&mut m, 8, 0);
    assert!(
        !m.overlay_open() && m.tree().current() == 2,
        "the picker closed, as Esc would; nothing behind it moved"
    );
    click(&mut m, 40, 23);
    assert_eq!(
        m.tree().current(),
        2,
        "the command line is nothing to click"
    );
}

#[test]
fn a_click_on_a_vertical_tab_shows_it_and_the_wheel_steps_them() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+Shift+w");
    assert_eq!(now(m.tree()), "T[1 2 3*]");
    // The column at the left, a tab a row under the bar.
    click(&mut m, 2, 1);
    assert_eq!(now(m.tree()), "T[1* 2 3]", "the first tab, its row");
    click(&mut m, 2, 2);
    assert_eq!(now(m.tree()), "T[1 2* 3]");
    // The wheel over the column: the next tab, the one before.
    wheel(&mut m, 2, 5, true);
    assert_eq!(now(m.tree()), "T[1 2 3*]");
    wheel(&mut m, 2, 5, false);
    assert_eq!(now(m.tree()), "T[1 2* 3]");
}

#[test]
fn the_bar_s_mark_opens_the_workspace_menu_and_it_goes_to_one() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+2 $mod+Return");
    // The bar's MENU, at its left end; its WORKSPACES.
    click(&mut m, 1, 0);
    assert!(m.overlay_open(), "the menu");
    let shown = crate::support::screen(&mut m, 80, 24);
    let (x, y) = find(&shown, "WORKSPACES");
    click(&mut m, x + 1, y);
    let shown = crate::support::screen(&mut m, 80, 24);
    for item in ["● 2", "  1", "New", "Rename", "Close", "Save layout", "Map"] {
        assert!(shown.contains(item), "{item}: {shown}");
    }
    // Down to workspace 1 (the first), Enter: there.
    press(&mut m, "Return");
    assert_eq!(m.tree().current(), 1, "{shown}");
}

#[test]
fn close_workspace_closes_every_pane_of_the_one_showing() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+Return Space s $mod+2 $mod+Return $mod+1",
    );
    assert_eq!(m.tree().panes().len(), 4);
    ok(m.command("close workspace"), "it runs");
    assert_eq!(m.tree().panes().len(), 1, "workspace 2's pane alone");
    assert_eq!(m.message(), Some("workspace 1 closed"));
}

/// Where `text` is on the screen: its column and row.
fn find(shown: &str, text: &str) -> (u16, u16) {
    shown
        .lines()
        .enumerate()
        .find_map(|(row, line)| {
            line.find(text).map(|at| {
                let column = line[..at].chars().count();
                (
                    u16::try_from(column).unwrap_or(0),
                    u16::try_from(row).unwrap_or(0),
                )
            })
        })
        .unwrap_or_else(|| panic!("no {text} on the screen: {shown}"))
}

#[test]
fn a_pane_is_renamed_from_its_menu() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    // The bar's menu, open on the active pane's PANE (the command line's
    // row says what the item chosen does): Rename.
    click(&mut m, 1, 0);
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("items  →"), "{shown}");
    let (x, y) = find(&shown, "Rename");
    click(&mut m, x + 1, y);
    // The command line, `label` typed: a name, Enter.
    crate::support::type_in(&mut m, " build logs");
    press(&mut m, "Return");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("2 · build logs"), "its title: {shown}");
    assert!(!m.overlay_open(), "the command line closed");
}

#[test]
fn the_bar_s_menu_lists_the_binding_modes_and_enters_one() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = crate::support::screen(&mut m, 80, 24);
    // The bar's MENU, at its left end.
    click(&mut m, 1, 0);
    let shown = crate::support::screen(&mut m, 80, 24);
    let (x, y) = find(&shown, "MODES");
    click(&mut m, x + 1, y);
    let shown = crate::support::screen(&mut m, 80, 24);
    // Every mode in one list, each with the key that enters it from
    // COMMAND; COMMAND with the key back to it.
    for (mode, key) in [
        ("COMMAND", "Escape"),
        ("INPUT", "i"),
        ("VISUAL", "v"),
        ("RESIZE", "r"),
    ] {
        let line = shown
            .lines()
            .find(|line| line.contains(&format!(" {mode} ")))
            .unwrap_or_else(|| panic!("{mode}: {shown}"));
        assert!(line.contains(key), "{mode} {key}: {shown}");
    }
    assert!(shown.contains("● COMMAND"), "the mode on: {shown}");
    // Never a container's key block, nor a pane's mode taking text.
    assert!(!shown.contains("LAYOUT:"), "{shown}");
    assert!(!shown.contains("NORMAL"), "{shown}");
    let (x, y) = find(&shown, "RESIZE");
    click(&mut m, x + 1, y);
    assert_eq!(m.mode(), "resize");
    // On again: RESIZE marked.
    click(&mut m, 1, 0);
    let shown = crate::support::screen(&mut m, 80, 24);
    let (x, y) = find(&shown, "MODES");
    click(&mut m, x + 1, y);
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("● RESIZE"), "{shown}");
}

#[test]
fn a_floating_pane_is_dragged_by_its_top_border_and_moved_by_keys() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert!(m.command("floating toggle").is_ok());
    let pane = m
        .tree()
        .focused()
        .unwrap_or_else(|| panic!("a focused pane"));
    let before = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    // Its top border: the row its title is on, a little in from the left.
    let shown = crate::support::screen(&mut m, 80, 24);
    let (row, column) = shown
        .lines()
        .enumerate()
        .skip(1)
        .find_map(|(row, line)| {
            line.find("┌ 2 ")
                .map(|at| (row, line[..at].chars().count() + 12))
        })
        .unwrap_or_else(|| panic!("a floating pane's top border: {shown}"));
    let row = u16::try_from(row).unwrap_or(0);
    let column = u16::try_from(column).unwrap_or(0);
    click(&mut m, column, row);
    let held = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(held(
        MouseEventKind::Drag(MouseButton::Left),
        column + 8,
        row + 4,
    )));
    m.update(Event::Mouse(held(
        MouseEventKind::Up(MouseButton::Left),
        column + 8,
        row + 4,
    )));
    let dragged = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    assert_eq!(
        (dragged.x, dragged.y),
        (before.x + 10, before.y + 17),
        "8 cells of 80 across, 4 rows of 23 down"
    );
    assert_eq!(
        (dragged.w, dragged.h),
        (before.w, before.h),
        "its size kept"
    );
    // $mod+Shift+j j k l: a step at a time.
    press(&mut m, "$mod+Shift+j $mod+Shift+l");
    let moved = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    assert_eq!((moved.x, moved.y), (dragged.x - 4, dragged.y - 4));
}

#[test]
fn right_on_a_menu_item_moves_to_the_next_menu_and_never_runs_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = crate::support::screen(&mut m, 80, 24);
    click(&mut m, 1, 0);
    let shown = crate::support::screen(&mut m, 80, 24);
    let (x, y) = find(&shown, "WORKSPACES");
    click(&mut m, x + 1, y);
    // Down to New, then across: New is no submenu, so MODES drops down
    // and no workspace is made.
    press(&mut m, "j l");
    assert!(m.overlay_open(), "the menu stays open");
    assert_eq!(m.tree().current(), 1, "New did not run");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("RESIZE"), "MODES dropped down: {shown}");
}

#[test]
fn the_menu_is_searched_with_a_slash_and_enter_runs_the_one_found() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = crate::support::screen(&mut m, 100, 30);
    click(&mut m, 1, 0);
    crate::support::type_in(&mut m, "/opens below");
    let shown = crate::support::screen(&mut m, 100, 30);
    // Found at any depth, with where it is and what it runs.
    assert!(shown.contains("Next opens below"), "{shown}");
    assert!(shown.contains("PANE"), "where it is: {shown}");
    assert!(shown.contains("> opens below"), "the query: {shown}");
    assert!(shown.contains(":split v"), "what it runs: {shown}");
    // Another: Float, found by its command's words.
    for _ in 0.."opens below".len() {
        press(&mut m, "BackSpace");
    }
    crate::support::type_in(&mut m, "floating");
    let shown = crate::support::screen(&mut m, 100, 30);
    assert!(shown.contains(":floating toggle"), "{shown}");
    press(&mut m, "Return");
    assert!(!m.overlay_open(), "it ran and closed");
    let pane = crate::support::some(m.tree().focused(), "a focused pane");
    assert!(m.tree().float(pane).is_some(), "floating");
    // Esc goes back to the menu, not out of it.
    click(&mut m, 1, 0);
    crate::support::type_in(&mut m, "/zzzz");
    let shown = crate::support::screen(&mut m, 100, 30);
    assert!(shown.contains("nothing matches"), "{shown}");
    // A $mod key is not a letter of the search.
    press(&mut m, "$mod+x");
    let shown = crate::support::screen(&mut m, 100, 30);
    assert!(
        shown.contains("> zzzz ") && !shown.contains("> zzzzx"),
        "{shown}"
    );
    press(&mut m, "Escape");
    assert!(m.overlay_open(), "back at the menu");
}

#[test]
fn the_menu_s_keys_list_every_key_by_mode_and_task() {
    let mut m = crate::support::plain_manager();
    assert!(m.command("open").is_ok());
    let _ = crate::support::screen(&mut m, 100, 40);
    click(&mut m, 1, 0);
    let mut shown = crate::support::screen(&mut m, 100, 40);
    // KEYS on the bar, then COMMAND, then its Focus: i3's keys, a
    // command's keys together.
    for step in ["KEYS", "COMMAND", "Focus"] {
        let (x, y) = find(&shown, step);
        click(&mut m, x + 1, y);
        shown = crate::support::screen(&mut m, 100, 40);
    }
    let line = shown
        .lines()
        .find(|line| line.contains("Focus left"))
        .unwrap_or_else(|| panic!("focus left: {shown}"));
    assert!(line.contains("j, Left"), "{shown}");
    // Every mode on KEYS, each with the key into it; the leader,
    // COMMAND's Space, inside COMMAND; VISUAL's register.
    click(&mut m, 1, 0);
    click(&mut m, 1, 0);
    shown = crate::support::screen(&mut m, 100, 40);
    let (x, y) = find(&shown, "KEYS");
    click(&mut m, x + 1, y);
    shown = crate::support::screen(&mut m, 100, 40);
    for mode in ["COMMAND", "INPUT", "VISUAL", "RESIZE"] {
        assert!(shown.contains(mode), "{mode}: {shown}");
    }
    let (x, y) = find(&shown, "COMMAND");
    click(&mut m, x + 1, y);
    shown = crate::support::screen(&mut m, 100, 40);
    assert!(shown.contains("Leader (Space)"), "{shown}");
    click(&mut m, 1, 0);
    click(&mut m, 1, 0);
    shown = crate::support::screen(&mut m, 100, 40);
    let (x, y) = find(&shown, "KEYS");
    click(&mut m, x + 1, y);
    shown = crate::support::screen(&mut m, 100, 40);
    let (x, y) = find(&shown, "VISUAL");
    click(&mut m, x + 1, y);
    shown = crate::support::screen(&mut m, 100, 40);
    assert!(shown.contains("Enter VISUAL"), "{shown}");
    let (x, y) = find(&shown, "Panes");
    click(&mut m, x + 1, y);
    shown = crate::support::screen(&mut m, 100, 40);
    for item in ["Yank", "Delete", "Put", "Scroll up half"] {
        assert!(shown.contains(item), "{item}: {shown}");
    }
}

#[test]
fn a_pane_s_mode_taking_text_is_no_mode_under_visual() {
    // Only a reading mode (a terminal's SCROLL) is VISUAL's.
    let mut m = crate::support::manager_with("bindsym $mod+y pane input\n");
    press(&mut m, "$mod+Return");
    let _ = crate::support::screen(&mut m, 100, 40);
    click(&mut m, 1, 0);
    let shown = crate::support::screen(&mut m, 100, 40);
    let (x, y) = find(&shown, "MODES");
    click(&mut m, x + 1, y);
    let shown = crate::support::screen(&mut m, 100, 40);
    assert!(!shown.contains("VISUAL › INPUT"), "{shown}");
}

#[test]
fn undo_brings_back_every_pane_of_a_closed_workspace_however_many() {
    // Past the undo depth of kills, the first panes' entries were cut and
    // undo left them out.
    let mut m = manager();
    for _ in 0..24 {
        ok(m.command("open"), "a pane");
    }
    let before = m.tree().panes().len();
    assert!(before > 20, "{before}");
    ok(m.command("close workspace"), "it runs");
    ok(m.command("undo"), "undone");
    assert_eq!(m.tree().panes().len(), before, "every one back");
}

#[test]
fn a_drag_in_a_pane_with_no_room_inside_does_nothing() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = terminal(&mut m, 80, 2);
    let at = |kind, column| MouseEvent {
        kind,
        column,
        row: 1,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(at(MouseEventKind::Down(MouseButton::Left), 5)));
    m.update(Event::Mouse(at(MouseEventKind::Drag(MouseButton::Left), 6)));
    let _ = terminal(&mut m, 80, 2);
}
