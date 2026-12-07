//! The scope below a pane: its items (fields, columns, tabs, parts).
//! `$mod+j k l ;` goes item to item and on to the next pane at the last;
//! `$mod+Shift+j k l Right` moves the item, strictly; `$mod+a` lifts the scope
//! to the pane and `$mod+Shift+a` takes it back down; `lock` locks what
//! the scope is on, and a locked container is no level of its own.

use crate::shape::now;
use crate::support::{manager, manager_with, ok, press, screen};

/// The list's line on the screen.
fn list_line(m: &mut ctm::Manager) -> String {
    screen(m, 100, 10)
        .lines()
        .find_map(|line| {
            let at = line.find("list:")?;
            let rest = &line[at..];
            let end = rest.find(['▏', '│', '┃']).unwrap_or(rest.len());
            Some(rest[..end].trim_end().to_owned())
        })
        .unwrap_or_default()
}

/// A table, then a list to its right, focused.
fn table_and_list() -> ctm::Manager {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    ok(m.command("open list"), "a list opens");
    m
}

#[test]
fn focus_goes_item_to_item_then_on_to_the_next_pane() {
    let mut m = table_and_list();
    assert!(m.on_items(), "a pane the focus comes to: on its items");
    assert_eq!(m.scoped_item().as_deref(), Some("a"));
    press(&mut m, "$mod+semicolon");
    assert_eq!(m.scoped_item().as_deref(), Some("b"));
    // Past the first item, on to the pane to the left (it has none).
    press(&mut m, "$mod+j $mod+j");
    assert_eq!(m.scoped_item(), None);
    // Back in from the left: the first item from that side.
    press(&mut m, "$mod+semicolon");
    assert_eq!(m.scoped_item().as_deref(), Some("a"));
    // The bar names no layout path.
    assert!(
        !screen(&mut m, 100, 10)
            .lines()
            .next()
            .unwrap_or_default()
            .contains('›')
    );
}

#[test]
fn a_move_moves_the_item_strictly_and_a_locked_one_keeps_its_place() {
    let mut m = table_and_list();
    let before = now(m.tree());
    press(&mut m, "$mod+Shift+Right");
    assert_eq!(list_line(&mut m), "list: b [a] c");
    assert_eq!(now(m.tree()), before, "the pane stays where it is");
    // At its end it stays: a move never climbs to the pane.
    press(&mut m, "$mod+Shift+Right $mod+Shift+Right");
    assert_eq!(list_line(&mut m), "list: b  c [a]");
    assert_eq!(now(m.tree()), before);
    // c locked; a moved left jumps over it, c keeps the middle.
    press(&mut m, "$mod+j Space t x");
    assert_eq!(m.message(), Some("locked: it stays where it is"));
    press(&mut m, "$mod+semicolon");
    press(&mut m, "$mod+Shift+j");
    assert_eq!(list_line(&mut m), "list:[a] #c  b");
    press(&mut m, "$mod+semicolon $mod+Shift+Right");
    assert_eq!(
        list_line(&mut m),
        "list: a [#c] b",
        "a locked item does not move"
    );
}

#[test]
fn focus_parent_lifts_the_scope_to_the_pane_and_child_takes_it_back() {
    let mut m = table_and_list();
    press(&mut m, "$mod+a");
    assert!(!m.on_items());
    // The pane moves now, not the item.
    press(&mut m, "$mod+Shift+j");
    assert_eq!(list_line(&mut m), "list:[a] b  c");
    press(&mut m, "Shift+a");
    assert!(m.on_items());
    // Another pane: the scope on its items again.
    press(&mut m, "$mod+a $mod+semicolon $mod+j");
    assert!(m.on_items());
}

#[test]
fn a_locked_container_is_no_level_of_its_own() {
    let mut m = manager();
    // h[1 v[2 3]], the v container locked.
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+v $mod+Return $mod+a Space t x",
    );
    let tree = m.tree();
    let root = tree.workspace(tree.current()).map(|ws| ws.root);
    // Down again into 3, then up: past the locked v, to the root.
    press(&mut m, "Shift+a $mod+a");
    assert_eq!(m.tree().scoped_container(), root, "{}", now(m.tree()));
}

/// Two lists as tabs, the second focused.
fn tabbed_lists() -> ctm::Manager {
    let mut m = manager();
    ok(m.command("open list"), "a list opens");
    ok(m.command("open list"), "a second list opens");
    ok(m.command("layout tabbed"), "they are tabs");
    m
}

#[test]
fn tabs_are_a_container_across_h_and_l_go_tab_to_tab() {
    let mut m = tabbed_lists();
    let second = m.tree().focused();
    // Past the second tab's first item: the tab to its left, on its last.
    press(&mut m, "$mod+j");
    assert_ne!(m.tree().focused(), second, "{}", now(m.tree()));
    assert_eq!(m.scoped_item().as_deref(), Some("c"));
    // Past its last item: back to the second tab, on its first.
    press(&mut m, "$mod+semicolon");
    assert_eq!(m.tree().focused(), second);
    assert_eq!(m.scoped_item().as_deref(), Some("a"));
}

#[test]
fn j_and_k_leave_the_tabs_for_what_is_above_or_below() {
    let mut m = tabbed_lists();
    let second = m.tree().focused();
    // The tab itself moved down: out of the tabs, below them.
    press(&mut m, "$mod+a $mod+Shift+k");
    let shape = now(m.tree());
    assert_eq!(m.tree().focused(), second, "{shape}");
    // Up: into the tabs above; down: back to it.
    press(&mut m, "$mod+l");
    assert_ne!(m.tree().focused(), second, "into the tabs: {shape}");
    press(&mut m, "$mod+k");
    assert_eq!(m.tree().focused(), second, "{shape}");
    // Back into the tabs, a move along them: the tab's place among them.
    press(&mut m, "$mod+a $mod+Shift+l");
    let before = now(m.tree());
    press(&mut m, "$mod+Shift+j");
    assert_ne!(now(m.tree()), before, "the tab moved left: {before}");
    assert_eq!(m.tree().focused(), second);
}

/// Three tables side by side, the last focused.
fn three_tables() -> ctm::Manager {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    m
}

#[test]
fn a_locked_pane_stays_and_another_moving_past_jumps_its_place() {
    let mut m = three_tables();
    let before = now(m.tree());
    // The middle one locked: it does not move.
    press(&mut m, "$mod+j Space t x");
    assert_eq!(m.message(), Some("locked: it stays where it is"));
    let middle = m.tree().focused();
    assert!(middle.is_some_and(|pane| m.tree().pane_locked(pane)));
    press(&mut m, "$mod+Shift+Right");
    assert_eq!(
        now(m.tree()).replace('*', ""),
        before.replace('*', ""),
        "a locked pane stays"
    );
    // The last moved left jumps over it: first and last swap.
    press(&mut m, "$mod+semicolon $mod+Shift+j");
    let after = now(m.tree());
    assert_ne!(after, before);
    let tree = m.tree();
    let root = tree.workspace(tree.current()).map(|ws| ws.root);
    let order = root
        .and_then(|root| tree.container(root))
        .map(|con| {
            con.children
                .iter()
                .filter_map(|node| tree.pane_at(*node))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert_eq!(
        order.get(1).copied(),
        middle,
        "the locked one kept the middle: {after}"
    );
    // Its lock is in the session, and goes when it closes.
    let saved = ok(serde_json::to_string(m.tree()), "the tree saves");
    assert!(saved.contains("locked_panes"), "{saved}");
    // The moved one is first now: the locked one to its right.
    press(&mut m, "$mod+semicolon Space t x");
    assert_eq!(m.message(), Some("unlocked"));
}

#[test]
fn lock_on_a_container_locks_it_as_a_group() {
    let mut m = three_tables();
    press(&mut m, "$mod+v $mod+Return $mod+a Space t x");
    assert_eq!(m.message(), Some("locked: it moves and closes as one"));
    assert!(m.tree().focused_lock().is_some());
    // Inside it, which the scope passes over, lock frees it.
    press(&mut m, "Space t x");
    assert_eq!(m.message(), Some("unlocked"));
    assert!(m.tree().focused_lock().is_none());
}

#[test]
fn a_pane_moving_toward_a_locked_group_does_not_go_into_it() {
    let mut m = manager();
    // h[1 v[2 3]], the v group locked.
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+v $mod+Return $mod+a Space t x",
    );
    let before = now(m.tree()).replace(['*', '^'], "");
    // Pane 1, moved right: the group is jumped, and nothing is past it.
    press(&mut m, "$mod+j $mod+Shift+Right");
    assert_eq!(
        now(m.tree()).replace(['*', '^'], ""),
        before,
        "1 stays out of the group"
    );
}

/// The stack's parts as drawn, left to right.
fn parts_line(m: &mut ctm::Manager) -> String {
    let shown = screen(m, 60, 6);
    let line = shown
        .lines()
        .find(|line| line.contains("one") || line.contains("two"))
        .unwrap_or_default();
    line.split(['│', ' '])
        .filter(|word| ["one", "two", "three"].contains(word))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_stack_s_parts_are_items_moved_locked_and_saved() {
    let mut m = manager();
    ok(m.command("open stack"), "a stack opens");
    assert_eq!(m.scoped_item().as_deref(), Some("part 1"));
    press(&mut m, "$mod+semicolon");
    assert_eq!(m.scoped_item().as_deref(), Some("part 2"));
    // Part 2 moved right, past part 3.
    press(&mut m, "$mod+Shift+Right");
    assert_eq!(parts_line(&mut m), "one three two");
    // Part 3 locked; part 1 moved right jumps it.
    press(&mut m, "$mod+j Space t x");
    assert_eq!(m.scoped_item().as_deref(), Some("part 3 · locked"));
    press(&mut m, "$mod+j $mod+Shift+Right");
    assert_eq!(parts_line(&mut m), "two three one");
    // The session saved and restored: the order and the lock with it.
    let Some(text) = m.state().to_json() else {
        panic!("a session is JSON");
    };
    let read = ok(ctm::State::from_json(&text), "its JSON reads back");
    let mut again = manager();
    assert_eq!(again.restore(read), Ok(Vec::new()));
    assert_eq!(parts_line(&mut again), "two three one");
    // On its first part, the locked one next.
    assert_eq!(again.scoped_item().as_deref(), Some("part 2"));
    press(&mut again, "$mod+semicolon");
    assert_eq!(again.scoped_item().as_deref(), Some("part 3 · locked"));
}

#[test]
fn vertical_tabs_are_a_column_at_the_left_j_and_k_along_it() {
    // Each node by its place, as node_numbers on shows it.
    let mut m = manager_with("node_numbers on\n");
    press(&mut m, "$mod+Return $mod+Return $mod+Return Space l t");
    assert_eq!(now(m.tree()), "h[T[1 2 3*]]");
    let shown = screen(&mut m, 60, 8);
    // The column: a pane a row, by its number, down the left; the shown
    // pane beside it.
    let rows: Vec<&str> = shown.lines().skip(1).take(4).collect();
    for (row, number) in rows[..3].iter().zip(["1", "2", "3"]) {
        assert!(
            format!("{row} ").starts_with(&format!(" {number} ")),
            "{shown}"
        );
    }
    assert!(!rows[3].starts_with(" 4 "), "three tabs: {shown}");
    // The shown pane, the third, beside the column.
    assert!(rows[1].contains(" Table 3"), "{shown}");
    // j and k go tab to tab; h and l leave for what is beside.
    press(&mut m, "$mod+l");
    assert_eq!(now(m.tree()), "h[T[1 2* 3]]");
    assert_eq!(m.message(), None);
    press(&mut m, "$mod+j");
    assert_eq!(now(m.tree()), "h[T[1 2* 3]]", "nothing to the left");
    // Moved along the column: its place among the tabs.
    press(&mut m, "$mod+Shift+l");
    assert_eq!(now(m.tree()), "h[T[2* 1 3]]");
    // The bar names no layout.
    assert!(
        screen(&mut m, 100, 8)
            .lines()
            .next()
            .is_some_and(|bar| !bar.contains("tabbed v"))
    );
}

#[test]
fn a_tabs_widget_in_a_column_goes_along_it_with_j_and_k() {
    let mut m = manager();
    ok(m.command("open vtabs"), "vertical tabs open");
    let shown = screen(&mut m, 60, 8);
    let row = |shown: &str, at: usize| shown.lines().nth(at).unwrap_or_default().to_owned();
    // A tab a row down the left, the shown part beside the first.
    assert!(
        row(&shown, 1).starts_with(" ONE ") && row(&shown, 1).contains("first"),
        "{shown}"
    );
    assert!(row(&shown, 2).trim_end() == " TWO", "{shown}");
    assert_eq!(m.scoped_item().as_deref(), Some("ONE"));
    press(&mut m, "$mod+k");
    assert_eq!(m.scoped_item().as_deref(), Some("TWO"));
    assert!(row(&screen(&mut m, 60, 8), 1).contains("second"));
    // Moved down past THREE; h and l are not along the column.
    press(&mut m, "$mod+Shift+k");
    let shown = screen(&mut m, 60, 8);
    assert!(
        row(&shown, 2).trim_end() == " THREE" && row(&shown, 3).trim_end() == " TWO",
        "{shown}"
    );
    press(&mut m, "$mod+Shift+Right");
    assert_eq!(m.message(), Some("it stays: locked, or at its end"));
}

#[test]
fn a_scope_on_a_container_holding_a_locked_group_kills_it_all() {
    let mut m = manager();
    // h[1 v[2 3]], the v group locked, the scope lifted past it to h.
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+v $mod+Return $mod+a Space t x",
    );
    assert_eq!(now(m.tree()), "h[1 ^v[2 3*]]");
    press(&mut m, "$mod+a");
    assert_eq!(now(m.tree()), "^h[1 v[2 3*]]");
    // The scope's container goes whole, not the group alone.
    ok(m.command("kill"), "kill");
    assert_eq!(now(m.tree()), "h[]");
}
