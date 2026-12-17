//! A click goes to what is under it: a pane, the one on top when panes
//! overlap, a tab, or a workspace on the bar; the wheel scrolls the pane
//! under it without focusing it.

use ctm::Event;
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::shape::now;
use crate::support::{keys_of, manager, manager_with, ok, press, terminal};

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
    // Another pane clicked is in INPUT, to type in at once, and stays
    // so as the next click moves on.
    assert_eq!(m.mode(), "input");
    click(&mut m, 10, 10);
    assert_eq!(
        (now(m.tree()).as_str(), m.mode()),
        ("h[1* v[2 3]]", "input")
    );
    // The pane already focused, clicked: INPUT too, to type in it.
    press(&mut m, "$mod+Escape");
    assert_eq!(m.mode(), "default");
    click(&mut m, 10, 10);
    assert_eq!(m.mode(), "input");
    // VISUAL stays, a click in its pane moving the selection.
    press(&mut m, "$mod+Escape");
    press(&mut m, "v");
    assert_eq!(m.mode(), "visual");
    click(&mut m, 10, 10);
    assert_eq!(m.mode(), "visual");
}

#[test]
fn a_click_on_a_tab_shows_it_and_on_a_floating_pane_takes_the_one_on_top() {
    // Each node by its place, as node_numbers on shows it.
    let mut m = manager_with("node_numbers on\n");
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+h");
    assert_eq!(now(m.tree()), "h[t[1 2* 3]]");
    // ` 1  2  3 `: the third tab from column 6.
    click(&mut m, 7, 1);
    assert_eq!(
        now(m.tree()),
        "h[t[1 2 3*]]",
        "the third tab, on the tabs' line"
    );
    press(&mut m, "Space s s");
    assert!(m.command("focus mode_toggle").is_ok(), "back to the tiling");
    assert_eq!(now(m.tree()), "h[t[1 2 3*]] ~4");
    click(&mut m, 60, 10);
    assert_eq!(
        now(m.tree()),
        "h[t[1 2 3]] ~4*",
        "the floating pane lies over the third"
    );
    click(&mut m, 5, 10);
    assert_eq!(now(m.tree()), "h[t[1 2 3*]] ~4", "beside it, the tiled one");
}

#[test]
fn the_wheel_over_a_tabs_line_goes_from_tab_to_tab() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+h");
    assert_eq!(now(m.tree()), "h[t[1 2* 3]]");
    // Down: the next tab; up: the one before; at an end, it stays.
    wheel(&mut m, 5, 1, true);
    assert_eq!(now(m.tree()), "h[t[1 2 3*]]");
    wheel(&mut m, 5, 1, true);
    assert_eq!(now(m.tree()), "h[t[1 2 3*]]", "the last stays the last");
    wheel(&mut m, 5, 1, false);
    wheel(&mut m, 5, 1, false);
    assert_eq!(now(m.tree()), "h[t[1* 2 3]]");
    wheel(&mut m, 5, 1, false);
    assert_eq!(now(m.tree()), "h[t[1* 2 3]]", "the first stays the first");
}

#[test]
fn the_wheel_over_a_tabs_line_past_its_labels_goes_from_tab_to_tab_too() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+w $mod+h");
    assert_eq!(now(m.tree()), "h[t[1 2* 3]]");
    wheel(&mut m, 75, 1, true);
    assert_eq!(
        now(m.tree()),
        "h[t[1 2 3*]]",
        "past the labels, on the line"
    );
}

#[test]
fn a_click_on_a_floating_pane_over_a_tabs_line_takes_the_floating_pane() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+v $mod+Return $mod+b $mod+Return $mod+w",
    );
    assert_eq!(now(m.tree()), "v[1 t[2 3*]]");
    press(&mut m, "Space s s");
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
    // cut short at 64 by the clock and the mode at the bar's right end.
    click(&mut m, 58, 0);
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
    press(&mut m, "$mod+Return $mod+Return $mod+Return Space l t");
    assert_eq!(now(m.tree()), "h[T[1 2 3*]]");
    // The column at the left, a tab a row under the bar.
    click(&mut m, 2, 1);
    assert_eq!(now(m.tree()), "h[T[1* 2 3]]", "the first tab, its row");
    click(&mut m, 2, 2);
    assert_eq!(now(m.tree()), "h[T[1 2* 3]]");
    // The wheel over the column: the next tab, the one before.
    wheel(&mut m, 2, 5, true);
    assert_eq!(now(m.tree()), "h[T[1 2 3*]]");
    wheel(&mut m, 2, 5, false);
    assert_eq!(now(m.tree()), "h[T[1 2* 3]]");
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
    for item in ["● 2", "  1", "New", "Rename", "Close", "Map"] {
        assert!(shown.contains(item), "{item}: {shown}");
    }
    // No host here saves layouts: no item that runs nothing.
    assert!(
        !shown.contains("Save layout") && !shown.contains("Load layout"),
        "{shown}"
    );
    // Down to workspace 1 (the first), Enter: there.
    press(&mut m, "Return");
    assert_eq!(m.tree().current(), 1, "{shown}");
}

#[test]
fn close_workspace_closes_every_pane_of_the_one_showing() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return Space s s $mod+2");
    // Workspace 2 made with a pane of its own; back by name (`$mod+1`
    // straight after `$mod+2` would walk down its tree).
    ok(m.command("workspace 1"), "back");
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
    assert!(
        shown.contains("─ build logs") || shown.contains(" build logs ─"),
        "its title: {shown}"
    );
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
fn a_floating_pane_is_dragged_by_its_mode_letter_and_moved_by_keys() {
    // The mode's letter shown: the grip a pane is moved by. The tiling's
    // 23 rows under the bar alone: no status line of the screen's own.
    let mut m = crate::support::plain_manager();
    assert!(m.command("set statusbars off").is_ok());
    press(&mut m, "$mod+Return $mod+Return");
    assert!(m.command("floating toggle").is_ok());
    // Named, so its top line has a title to find it by.
    assert!(m.command("label Float").is_ok());
    let pane = m
        .tree()
        .focused()
        .unwrap_or_else(|| panic!("a focused pane"));
    let before = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    // Its mode's letter: its top left corner, its title right of it.
    let shown = crate::support::screen(&mut m, 80, 24);
    let (row, column) = shown
        .lines()
        .enumerate()
        .skip(1)
        .find_map(|(row, line)| {
            line.find(" Float ")
                .map(|at| (row, line[..at].chars().count() - 1))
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
    press(&mut m, "$mod+Shift+h $mod+Shift+k");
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
    crate::support::type_in(&mut m, "floating toggle");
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
    assert!(line.contains("h, Left"), "{shown}");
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
    assert!(shown.contains("Scroll up half"), "{shown}");
    assert!(!shown.contains("Yank"), "the map's alone: {shown}");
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

#[test]
fn a_pane_s_action_from_the_menu_does_what_its_key_does() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    ok(m.command("layout tabbed"), "tabbed");
    // On the first tab: a next one to go to (i3's siblings do not wrap).
    ok(m.command("focus left"), "the first tab");
    let first = crate::support::some(m.tree().focused(), "a focused pane");
    let _ = crate::support::screen(&mut m, 100, 30);
    // The menu's search finds the action gt runs: the next tab.
    click(&mut m, 1, 0);
    crate::support::type_in(&mut m, "/sibling next");
    let shown = crate::support::screen(&mut m, 100, 30);
    assert!(shown.contains("Focus sibling next"), "found: {shown}");
    press(&mut m, "Return");
    assert_ne!(
        m.tree().focused(),
        Some(first),
        "on the next tab, as gt goes"
    );
}

/// A press goes to whoever takes it, and its drag and release with it;
/// tabs stepped by the wheel are the ones the line shows; a double click
/// is two on one pane; a margin a component draws is ctm's.
mod gestures {
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::rc::Rc;

    use ctm::{Component, Components, Event, Manager, PaneView};
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;

    use crate::shape::now;
    use crate::support::{press, terminal};

    #[derive(Default)]
    struct Seen {
        mice: Vec<(MouseEventKind, u16)>,
        hidden: Vec<usize>,
        made: usize,
        clicks: Vec<(usize, bool)>,
        picks: Vec<usize>,
        released: Vec<usize>,
        no_mouse: bool,
        margin: u16,
    }

    /// A program in mouse mode 1000: presses and releases, no motion.
    struct Prog(Rc<RefCell<Seen>>, usize);

    impl Component for Prog {
        fn title(&self) -> Cow<'_, str> {
            Cow::Borrowed("Prog")
        }
        fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}
        fn margin(&self, _: Rect, _: &PaneView<'_>) -> u16 {
            self.0.borrow().margin
        }
        fn raw_keys(&self) -> bool {
            true
        }
        fn mouse(&mut self, mouse: MouseEvent) -> bool {
            if self.0.borrow().no_mouse || matches!(mouse.kind, MouseEventKind::Drag(_)) {
                return false;
            }
            self.0.borrow_mut().mice.push((mouse.kind, mouse.column));
            true
        }
        fn click(
            &mut self,
            _at: ratatui::layout::Position,
            double: bool,
            _pane: &mut ctm::PaneCtx<'_>,
        ) -> ctm::Outcome {
            self.0.borrow_mut().clicks.push((self.1, double));
            ctm::Outcome::Handled
        }
        fn select(
            &mut self,
            _at: ratatui::layout::Position,
            _how: ctm::Pick,
            _pane: &mut ctm::PaneCtx<'_>,
        ) -> ctm::Outcome {
            self.0.borrow_mut().picks.push(self.1);
            ctm::Outcome::Handled
        }
        fn released(&mut self, _pane: &mut ctm::PaneCtx<'_>) -> ctm::Outcome {
            self.0.borrow_mut().released.push(self.1);
            ctm::Outcome::Handled
        }
        fn hidden(&self) -> bool {
            self.0.borrow().hidden.contains(&self.1)
        }
    }

    struct Parts(Rc<RefCell<Seen>>);

    impl Components for Parts {
        fn names(&self) -> Vec<String> {
            vec!["prog".to_owned()]
        }
        fn default_name(&self) -> String {
            "prog".to_owned()
        }
        fn title(&self, _: &str) -> Option<String> {
            Some("Prog".to_owned())
        }
        fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
            let n = {
                let mut seen = self.0.borrow_mut();
                seen.made += 1;
                seen.made
            };
            Some(Box::new(Prog(Rc::clone(&self.0), n)))
        }
    }

    fn prog_manager() -> (Manager, Rc<RefCell<Seen>>) {
        let seen = Rc::new(RefCell::new(Seen::default()));
        let manager = Manager::new(
            crate::support::i3_config(),
            Box::new(Parts(Rc::clone(&seen))),
        );
        (manager, seen)
    }

    fn mouse(m: &mut Manager, kind: MouseEventKind, column: u16, row: u16) {
        let _ = terminal(m, 80, 24);
        m.update(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn kinds(seen: &Rc<RefCell<Seen>>) -> Vec<MouseEventKind> {
        seen.borrow().mice.iter().map(|(kind, _)| *kind).collect()
    }

    #[test]
    fn a_program_without_motion_is_told_of_the_release_outside_its_pane() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        assert_eq!(now(m.tree()), "h[1 2*]");
        // Pane 2 is on the right half; press in it, drag to pane 1, let go there.
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 30, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 10, 10);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 10, 10);
        assert_eq!(
            kinds(&seen),
            vec![
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left)
            ],
            "the press and its release"
        );
    }

    #[test]
    fn a_focusing_click_hands_the_program_no_lone_release() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        assert_eq!(now(m.tree()), "h[1 2*]");
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 10, 10);
        assert_eq!(now(m.tree()), "h[1* 2]");
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 10, 10);
        assert!(kinds(&seen).is_empty(), "a release without its press");
        // The next press is the program's.
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 10, 10);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 10, 10);
        assert_eq!(kinds(&seen).len(), 2);
    }

    #[test]
    fn the_wheel_over_tabs_skips_a_hidden_tab() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return Return $mod+w");
        seen.borrow_mut().hidden.push(2);
        let _ = terminal(&mut m, 80, 24);
        // Focus on 3 (last); wheel up: tab 1, past the hidden 2.
        mouse(&mut m, MouseEventKind::ScrollUp, 75, 1);
        let _ = terminal(&mut m, 80, 24);
        assert_eq!(now(m.tree()), "h[t[1* 2 3]]", "up past the hidden tab");
    }

    #[test]
    fn the_wheel_down_at_the_last_shown_tab_stays() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return Return $mod+w $mod+h");
        seen.borrow_mut().hidden.push(3);
        let _ = terminal(&mut m, 80, 24);
        assert_eq!(now(m.tree()), "h[t[1 2* 3]]");
        mouse(&mut m, MouseEventKind::ScrollDown, 75, 1);
        let _ = terminal(&mut m, 80, 24);
        assert_eq!(now(m.tree()), "h[t[1 2* 3]]", "the last shown stays");
    }

    #[test]
    fn a_drag_ctm_picks_with_ends_with_the_release_told_to_its_pane() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        seen.borrow_mut().no_mouse = true;
        // Pane 2's program does not take the mouse: the drag is ctm's,
        // and its release pane 2's, even let go over pane 1.
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 62, 10);
        assert!(seen.borrow().released.is_empty(), "not before the release");
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 10, 10);
        assert_eq!(seen.borrow().released, vec![2], "told once, to pane 2");
        // A program taking the mouse has its release as a mouse event.
        seen.borrow_mut().no_mouse = false;
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 60, 10);
        assert_eq!(seen.borrow().released, vec![2], "not a pick's");
    }

    #[test]
    fn a_press_on_a_panes_border_picks_nothing_as_it_drags_inside() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        seen.borrow_mut().no_mouse = true;
        // Column 39 is the line between the two: no place of a
        // component's to pick from (a drag there moves the line).
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 39, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 55, 10);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 55, 10);
        assert_eq!(seen.borrow().picks, [] as [usize; 0]);
        assert_eq!(seen.borrow().released, [] as [usize; 0]);
        // Inside a pane, a drag picks (the line dragged to 55 above).
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 65, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 70, 10);
        assert_eq!(seen.borrow().picks, vec![2]);
    }

    /// A pick's press, an overlay opened before its release: its pane is
    /// told of the release all the same.
    #[test]
    fn a_picks_release_is_told_when_an_overlay_opened_mid_press() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        seen.borrow_mut().no_mouse = true;
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 62, 10);
        let _ = m.command("menu");
        let _ = terminal(&mut m, 80, 24);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 62, 10);
        assert_eq!(seen.borrow().released, vec![2]);
    }

    #[test]
    fn a_double_click_is_two_clicks_on_one_pane() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        assert_eq!(now(m.tree()), "h[1 2*]");
        seen.borrow_mut().no_mouse = true;
        // Pane 1's program does not take the mouse; ctm's click.
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 10, 10);
        let _ = m.command("kill");
        assert_eq!(now(m.tree()), "h[2*]");
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 10, 10);
        let clicks = seen.borrow().clicks.clone();
        assert_eq!(clicks, vec![(1, false), (2, false)], "one click on each");
    }

    #[test]
    fn a_margin_the_component_draws_is_ctms_and_the_program_starts_past_it() {
        let (mut m, seen) = prog_manager();
        seen.borrow_mut().margin = 4;
        press(&mut m, "Return");
        let _ = terminal(&mut m, 80, 24);
        // A lone pane has no border: column 2 is in the margin, column 7
        // the program's fourth (its 3).
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 2, 10);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 2, 10);
        assert!(kinds(&seen).is_empty(), "the margin is ctm's");
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 7, 10);
        let mice = seen.borrow().mice.clone();
        assert_eq!(mice, vec![(MouseEventKind::Down(MouseButton::Left), 3)]);
    }

    /// A program's press, an overlay opened before its release (a key, a
    /// script, an agent): the program is never told of the release.
    #[test]
    fn a_program_is_told_of_its_release_when_an_overlay_opened_mid_press() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        assert_eq!(now(m.tree()), "h[1 2*]");
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        let _ = m.command("menu");
        let _ = terminal(&mut m, 80, 24);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 60, 10);
        assert_eq!(
            kinds(&seen),
            vec![
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left)
            ],
            "the press and its release"
        );
    }

    /// A program's press, its pane gone from view before the release (a
    /// workspace switched by a key): the release is lost.
    #[test]
    fn a_program_is_told_of_its_release_when_its_pane_left_the_view_mid_press() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 60, 10);
        let _ = m.command("workspace 2");
        let _ = terminal(&mut m, 80, 24);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 60, 10);
        assert_eq!(
            kinds(&seen),
            vec![
                MouseEventKind::Down(MouseButton::Left),
                MouseEventKind::Up(MouseButton::Left)
            ],
            "the press and its release"
        );
    }

    /// ctm's drag-pick in pane 1, an overlay opened that eats the release; a
    /// click that closes the overlay then dragged: the old pane's pick goes on.
    #[test]
    fn a_drag_after_a_click_that_closed_an_overlay_picks_nothing() {
        let (mut m, seen) = prog_manager();
        press(&mut m, "Return Return");
        seen.borrow_mut().no_mouse = true;
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 10, 10);
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 12, 10);
        let picks_before = seen.borrow().picks.len();
        assert!(picks_before > 0, "ctm's drag picks in pane 1");
        let _ = m.command("menu");
        let _ = terminal(&mut m, 80, 24);
        mouse(&mut m, MouseEventKind::Up(MouseButton::Left), 12, 10);
        // A click far from the menu closes it; the button held, dragged.
        mouse(&mut m, MouseEventKind::Down(MouseButton::Left), 70, 20);
        assert!(!m.overlay_open(), "the menu closed");
        mouse(&mut m, MouseEventKind::Drag(MouseButton::Left), 71, 20);
        assert_eq!(
            seen.borrow().picks.len(),
            picks_before,
            "a drag of a press an overlay took picks in no pane"
        );
    }
}

#[test]
fn explode_outlines_each_group_with_a_gap_and_a_click_on_it_selects_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    // Above the command line's row (a message there comes and goes).
    let tiling = |shown: String| shown.lines().take(23).collect::<Vec<_>>().join("\n");
    let flat = tiling(crate::support::screen(&mut m, 80, 24));
    press(&mut m, "Space l x");
    let shown = crate::support::screen(&mut m, 80, 24);
    let rows: Vec<&str> = shown.lines().collect();
    // The column's outline, named, from the tiling's top; its panes a
    // cell inside it, each boxed: pane 2 closed below, pane 3 above.
    // The cell a text starts at (the lines' glyphs are bytes apart).
    let at = |row: usize, text: &str| {
        rows[row]
            .find(text)
            .map(|byte| rows[row][..byte].chars().count())
    };
    let group = crate::support::some(at(1, "vsplit (2)"), "the group's name on its outline");
    assert!(rows[3].contains("──"), "pane 2's top, a gap in: {shown}");
    assert!(rows[2].starts_with('│'), "pane 1's left side: {shown}");
    // Every pane closed on all four sides: pane 1's bottom at the foot,
    // and the group's.
    assert!(rows[23].starts_with('╰'), "{shown}");
    assert!(rows[23].ends_with('╯'), "{shown}");
    // A click on the outline selects the group, its panes the focus's.
    let column = u16::try_from(group).unwrap_or(0);
    click(&mut m, column + 2, 1);
    assert_eq!(
        m.tree()
            .scoped_container()
            .map(|node| m.container_name(node))
            .as_deref(),
        Some("vsplit (2)")
    );
    // A click inside a pane of the group is the pane's: it is focused.
    click(&mut m, column + 4, 5);
    assert_eq!(m.tree().focused().map(ctm::PaneId::get), Some(2), "{shown}");
    // a and A as ever: up from a pane is its group.
    press(&mut m, "$mod+j a");
    assert!(m.tree().scoped_container().is_some());
    // Imploded: as it was.
    assert!(m.command("implode").is_ok());
    press(&mut m, "A $mod+semicolon");
    assert_eq!(tiling(crate::support::screen(&mut m, 80, 24)), flat);
}

#[test]
fn a_click_runs_a_waiting_sequence_s_first_key_where_the_focus_was() {
    // `]` alone and `] e`: `]` waits; a click is another key.
    let mut m = manager_with(
        "timeoutlen 0\nbindsym bracketright focus right\nbindsym bracketright e kill\n",
    );
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    ok(m.command("focus left"), "focus left");
    ok(m.command("focus left"), "focus left");
    let (one, two) = (pane(&m, 1), pane(&m, 2));
    assert_eq!(m.tree().focused(), Some(one));
    press(&mut m, "bracketright");
    // Pane 2's middle, three panes side by side in 80 columns.
    click(&mut m, 40, 10);
    let _ = m.tick();
    assert_eq!(m.tree().focused(), Some(two), "] from 1, then the click");
}

#[test]
fn a_drag_on_the_line_between_panes_resizes_them_past_their_minimums() {
    // Every pane at least 30 across: the line dragged goes past that.
    let mut m = manager_with("min_width 30\n");
    press(&mut m, "$mod+Return $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let widths = |m: &ctm::Manager| -> Vec<u16> {
        let mut shown = m.shown(area);
        shown.sort_by_key(|(_, area)| area.x);
        shown.iter().map(|(_, area)| area.width).collect()
    };
    // The left pane focused: the focused pane opens wide while
    // compacting is on, whatever the line says.
    click(&mut m, 5, 5);
    let before = widths(&m);
    assert_eq!(before.len(), 2);
    // The left pane's right line, half way down.
    let line = before[0] - 1;
    click(&mut m, line, 12);
    let held = |kind, column| MouseEvent {
        kind,
        column,
        row: 12,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(held(
        MouseEventKind::Drag(MouseButton::Left),
        59,
    )));
    m.update(Event::Mouse(held(
        MouseEventKind::Up(MouseButton::Left),
        59,
    )));
    let _ = terminal(&mut m, 80, 24);
    let after = widths(&m);
    assert_eq!(after[0], 60, "the line where the mouse let go: {after:?}");
    assert!(after[1] < 30, "the right pane under its minimum: {after:?}");
    // Kept, drawn again.
    let _ = terminal(&mut m, 80, 24);
    assert_eq!(widths(&m), after);
    // A pane below another (the left one split): its top line moves up
    // and down.
    click(&mut m, 5, 5);
    press(&mut m, "$mod+v $mod+Return");
    let _ = terminal(&mut m, 80, 24);
    let mut shown = m.shown(area);
    shown.sort_by_key(|(_, area)| (area.x, area.y));
    let lower = shown
        .iter()
        .filter(|(_, area)| area.x == 0)
        .max_by_key(|(_, area)| area.y)
        .map_or_else(|| panic!("a pane below: {shown:?}"), |(_, area)| *area);
    // By the right button: the left one on a top line lifts the pane.
    let held = |kind, row| MouseEvent {
        kind,
        column: 10,
        row,
        modifiers: KeyModifiers::NONE,
    };
    m.update(Event::Mouse(held(
        MouseEventKind::Down(MouseButton::Right),
        lower.y,
    )));
    m.update(Event::Mouse(held(
        MouseEventKind::Drag(MouseButton::Right),
        lower.y + 4,
    )));
    m.update(Event::Mouse(held(
        MouseEventKind::Up(MouseButton::Right),
        lower.y + 4,
    )));
    assert!(!m.overlay_open(), "a right press on a line opens no menu");
    let _ = terminal(&mut m, 80, 24);
    let moved = m
        .shown(area)
        .iter()
        .filter(|(_, area)| area.x == 0)
        .map(|(_, area)| area.y)
        .max()
        .unwrap_or(0);
    assert_eq!(moved, lower.y + 4, "the line moved down 4");
}

#[test]
fn a_pane_dragged_by_its_mode_letter_floats_and_follows_the_mouse() {
    let mut m = crate::support::plain_manager();
    // v[1 2*]: pane 2 has a top line, under pane 1.
    press(&mut m, "$mod+Return $mod+v $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let lower = m
        .shown(area)
        .iter()
        .map(|(_, area)| *area)
        .max_by_key(|area| area.y)
        .unwrap_or_else(|| panic!("two panes"));
    let at = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    // Pressed and let go where it went down: a click, nothing floats.
    m.update(Event::Mouse(at(
        MouseEventKind::Down(MouseButton::Left),
        lower.x,
        lower.y,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Up(MouseButton::Left),
        lower.x,
        lower.y,
    )));
    let _ = terminal(&mut m, 80, 24);
    assert_eq!(now(m.tree()), "v[1 2*]");
    // Dragged: out of the tiling, floating, its corner where the mouse
    // went, and on with it.
    m.update(Event::Mouse(at(
        MouseEventKind::Down(MouseButton::Left),
        lower.x,
        lower.y,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Drag(MouseButton::Left),
        30,
        6,
    )));
    let _ = terminal(&mut m, 80, 24);
    let float = |m: &ctm::Manager| {
        m.tree()
            .focused()
            .and_then(|pane| m.tree().float_of(pane))
            .unwrap_or_else(|| panic!("the pane floats: {}", now(m.tree())))
    };
    let first = float(&m);
    m.update(Event::Mouse(at(
        MouseEventKind::Drag(MouseButton::Left),
        40,
        10,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Up(MouseButton::Left),
        40,
        10,
    )));
    let _ = terminal(&mut m, 80, 24);
    let moved = float(&m);
    assert!(
        moved.x > first.x && moved.y > first.y,
        "{first:?} then {moved:?}"
    );
    // The other pane has the tiling to itself.
    let shown = m.shown(area);
    assert!(
        shown
            .iter()
            .any(|(_, shown)| shown.width == 80 && shown.height >= 20),
        "{shown:?}"
    );
}

/// A left drag on a pane's lines, anywhere but its mode's letter, sizes
/// it: a tiled pane's top line moves the line between it and the one
/// above; a floating pane's edges move as they are dragged.
#[test]
fn a_left_drag_on_any_line_but_the_mode_letter_sizes_the_pane() {
    let mut m = crate::support::plain_manager();
    press(&mut m, "$mod+Return $mod+v $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let lower = |m: &ctm::Manager| {
        m.shown(area)
            .iter()
            .map(|(_, area)| *area)
            .max_by_key(|area| area.y)
            .unwrap_or_else(|| panic!("two panes"))
    };
    let at = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    // The lower pane's top line, its name's cells included: up 4 rows.
    let before = lower(&m);
    for (kind, row) in [
        (MouseEventKind::Down(MouseButton::Left), before.y),
        (MouseEventKind::Drag(MouseButton::Left), before.y - 4),
        (MouseEventKind::Up(MouseButton::Left), before.y - 4),
    ] {
        m.update(Event::Mouse(at(kind, 3, row)));
    }
    let _ = terminal(&mut m, 80, 24);
    assert_eq!(now(m.tree()), "v[1 2*]", "still tiled");
    assert_eq!(lower(&m).y, before.y - 4, "its line moved up");

    // Floating: its bottom right corner dragged out, its left edge in.
    assert!(m.command("floating toggle").is_ok());
    let _ = terminal(&mut m, 80, 24);
    let pane = m.tree().focused().unwrap_or_else(|| panic!("a pane"));
    let was = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    let placed = m
        .shown(area)
        .iter()
        .find(|(id, _)| *id == pane)
        .map_or_else(|| panic!("shown"), |(_, area)| *area);
    let (right, bottom) = (placed.right() - 1, placed.bottom() - 1);
    for (kind, (x, y)) in [
        (MouseEventKind::Down(MouseButton::Left), (right, bottom)),
        (
            MouseEventKind::Drag(MouseButton::Left),
            (right + 8, bottom + 2),
        ),
        (
            MouseEventKind::Up(MouseButton::Left),
            (right + 8, bottom + 2),
        ),
    ] {
        m.update(Event::Mouse(at(kind, x, y)));
    }
    let grown = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    assert_eq!((grown.x, grown.y), (was.x, was.y), "its corner stays");
    assert!(grown.w > was.w && grown.h > was.h, "{was:?} then {grown:?}");
    let _ = terminal(&mut m, 80, 24);
    let placed = m
        .shown(area)
        .iter()
        .find(|(id, _)| *id == pane)
        .map_or_else(|| panic!("shown"), |(_, area)| *area);
    let middle = placed.y + placed.height / 2;
    for (kind, x) in [
        (MouseEventKind::Down(MouseButton::Left), placed.x),
        (MouseEventKind::Drag(MouseButton::Left), placed.x + 8),
        (MouseEventKind::Up(MouseButton::Left), placed.x + 8),
    ] {
        m.update(Event::Mouse(at(kind, x, middle)));
    }
    let narrowed = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    assert!(narrowed.x > grown.x, "{grown:?} then {narrowed:?}");
    assert_eq!(
        narrowed.x + narrowed.w,
        grown.x + grown.w,
        "its right edge stays"
    );
}

/// A double click on a floating pane's mode letter tiles it again where
/// it floated from: beside the pane it was next to, on the same side.
#[test]
fn a_double_click_on_a_floating_pane_s_mode_letter_puts_it_back_where_it_was() {
    let mut m = crate::support::plain_manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+h");
    assert_eq!(now(m.tree()), "h[1 2* 3]");
    assert!(m.command("floating toggle").is_ok());
    // Focus elsewhere, so `floating toggle` alone would tile it after 3.
    press(&mut m, "$mod+space $mod+l");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let pane = m
        .tree()
        .panes()
        .into_iter()
        .find(|pane| m.tree().float_of(*pane).is_some())
        .unwrap_or_else(|| panic!("a floating pane: {}", now(m.tree())));
    let corner = m
        .shown(area)
        .iter()
        .find(|(id, _)| *id == pane)
        .map_or_else(|| panic!("shown"), |(_, area)| *area);
    let at = |kind| MouseEvent {
        kind,
        column: corner.x,
        row: corner.y,
        modifiers: KeyModifiers::NONE,
    };
    for _ in 0..2 {
        m.update(Event::Mouse(at(MouseEventKind::Down(MouseButton::Left))));
        m.update(Event::Mouse(at(MouseEventKind::Up(MouseButton::Left))));
    }
    assert_eq!(now(m.tree()), "h[1 2* 3]");
}

/// A floating pane sized by its lines with the right button too, as the
/// left: a right press on its line holds it, never opens the menu.
#[test]
fn a_right_drag_on_a_floating_pane_s_line_sizes_it() {
    let mut m = crate::support::plain_manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert!(m.command("floating toggle").is_ok());
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let pane = m.tree().focused().unwrap_or_else(|| panic!("a pane"));
    let was = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    let placed = m
        .shown(area)
        .iter()
        .find(|(id, _)| *id == pane)
        .map_or_else(|| panic!("shown"), |(_, area)| *area);
    let (right, bottom) = (placed.right() - 1, placed.bottom() - 1);
    for (kind, (x, y)) in [
        (MouseEventKind::Down(MouseButton::Right), (right, bottom)),
        (
            MouseEventKind::Drag(MouseButton::Right),
            (right + 6, bottom + 2),
        ),
        (
            MouseEventKind::Up(MouseButton::Right),
            (right + 6, bottom + 2),
        ),
    ] {
        m.update(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
    }
    let grown = m
        .tree()
        .float_of(pane)
        .unwrap_or_else(|| panic!("it floats"));
    assert!(grown.w > was.w && grown.h > was.h, "{was:?} then {grown:?}");
    assert!(!m.overlay_open(), "no menu");
}

/// A pane lifted out of the tiling by a drag, let go: its release ends
/// the lift, never the first click of a double one, so a click on its
/// letter soon after leaves it floating.
#[test]
fn a_click_soon_after_a_lift_leaves_the_pane_floating() {
    let mut m = crate::support::plain_manager();
    press(&mut m, "$mod+Return $mod+v $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let lower = m
        .shown(area)
        .iter()
        .map(|(_, area)| *area)
        .max_by_key(|area| area.y)
        .unwrap_or_else(|| panic!("two panes"));
    let at = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let (x, y) = (lower.x, lower.y);
    m.update(Event::Mouse(at(
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Drag(MouseButton::Left),
        x + 1,
        y - 1,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Up(MouseButton::Left),
        x + 1,
        y - 1,
    )));
    let pane = m.tree().focused().unwrap_or_else(|| panic!("a pane"));
    assert!(
        m.tree().float_of(pane).is_some(),
        "lifted: {}",
        now(m.tree())
    );
    let _ = terminal(&mut m, 80, 24);
    let corner = m
        .shown(area)
        .iter()
        .find(|(id, _)| *id == pane)
        .map_or_else(|| panic!("shown"), |(_, area)| *area);
    m.update(Event::Mouse(at(
        MouseEventKind::Down(MouseButton::Left),
        corner.x,
        corner.y,
    )));
    m.update(Event::Mouse(at(
        MouseEventKind::Up(MouseButton::Left),
        corner.x,
        corner.y,
    )));
    assert!(
        m.tree().float_of(pane).is_some(),
        "still floating: {}",
        now(m.tree())
    );
}

/// A pane locked in place dragged by its corner: the lift is refused
/// once, and the drag holds nothing after, so letting go is no click
/// (which would put it in INPUT).
#[test]
fn a_refused_lift_holds_nothing_and_ends_as_no_click() {
    let mut m = crate::support::plain_manager();
    press(&mut m, "$mod+Return $mod+v $mod+Return");
    ok(m.command("lock"), "the lower pane locked");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = terminal(&mut m, 80, 24);
    let lower = m
        .shown(area)
        .iter()
        .map(|(_, area)| *area)
        .max_by_key(|area| area.y)
        .unwrap_or_else(|| panic!("two panes"));
    let at = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let (x, y) = (lower.x, lower.y);
    let pane = m.tree().focused().unwrap_or_else(|| panic!("a pane"));
    m.update(Event::Mouse(at(
        MouseEventKind::Down(MouseButton::Left),
        x,
        y,
    )));
    for step in 1..4 {
        m.update(Event::Mouse(at(
            MouseEventKind::Drag(MouseButton::Left),
            x + step,
            y - 1,
        )));
    }
    m.update(Event::Mouse(at(
        MouseEventKind::Up(MouseButton::Left),
        x + 3,
        y - 1,
    )));
    assert!(m.tree().float_of(pane).is_none(), "locked: still tiled");
    assert_ne!(m.mode(), "input", "the drag ended as no click");
}
