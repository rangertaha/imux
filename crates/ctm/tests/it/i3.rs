//! The tiling as i3 (4.25) has it: each test asserts what i3 does,
//! read from its source (con.c, tree.c, move.c). The i3 baseline grows
//! here as each difference is taken away.

use ctm::{Direction, Layout, Tree};

use crate::shape::{now, open, opened};
use crate::support::{manager, press};

// ---------------------------------------------------------------- focus stack and tidy

/// i3 `con_next_focused`: the next in the parent's focus stack (the window
/// focused before), not the index neighbour.
#[test]
fn kill_focuses_the_window_focused_before() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    let _c = open(&mut tree);
    tree.set_focus(a);
    tree.set_focus(b);
    tree.kill();
    assert_eq!(now(&tree), "h[1* 3]");
}

/// Same for a container killed after `focus parent`.
#[test]
fn killing_a_container_focuses_the_sibling_focused_before() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    let d = open(&mut tree);
    tree.set_focus(b);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.set_focus(d);
    tree.set_focus(a);
    tree.set_focus(b);
    tree.focus_parent();
    tree.kill();
    assert_eq!(now(&tree), "h[1* 3]");
}

/// i3 `con_next_focused` on a floating window: the workspace focus stack's
/// next entry, here the other float focused before it.
#[test]
fn closing_a_float_focuses_the_float_focused_before() {
    let mut tree = opened(1);
    let f1 = tree.new_pane();
    tree.add_float(f1, Tree::FLOAT_DEFAULT);
    let f2 = tree.new_pane();
    tree.add_float(f2, Tree::FLOAT_DEFAULT);
    tree.set_focus(f1);
    tree.set_focus(f2);
    tree.kill();
    assert_eq!(tree.focused(), Some(f1));
}

/// i3 `con_next_focused` on a workspace's direct child: the workspace's
/// focus stack holds the floating cons too, so the float focused before
/// the closed window gets the focus.
#[test]
fn closing_a_tiled_window_can_focus_the_float_focused_before() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    let f = tree.new_pane();
    tree.add_float(f, Tree::FLOAT_DEFAULT);
    tree.set_focus(a);
    tree.set_focus(f);
    tree.set_focus(b);
    tree.kill();
    assert_eq!(tree.focused(), Some(f));
}

/// i3 `_con_move_to_con`: `focus_next = con_next_focused(con)`.
#[test]
fn moving_to_a_workspace_focuses_the_window_focused_before() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    let _c = open(&mut tree);
    tree.set_focus(a);
    tree.set_focus(b);
    tree.move_to_workspace(2);
    assert_eq!(now(&tree), "h[1* 3]");
}

/// i3 `con_on_remove_child` closes only an EMPTY container: a split left
/// with one child stays (`h[1 v[2]]`), so the next window still opens below 2.
#[test]
fn closing_a_window_leaves_its_split_of_one_in_place() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    tree.kill();
    assert_eq!(now(&tree), "h[1 v[2*]]");
}

/// i3 `tree_move` with no parent of that orientation: `ws_force_orientation`
/// then `insert_con_into` beside the new split; `on_remove_child` keeps `h[1]`.
#[test]
fn move_down_from_two_side_by_side_leaves_the_old_split_of_one() {
    let mut tree = opened(2);
    tree.move_direction(Direction::Down);
    assert_eq!(now(&tree), "v[h[1] 2*]");
}

/// i3: the window focused after one is moved away is the one focused
/// before it (`con_next_focused`: the focus stack), not its neighbour.
#[test]
fn move_to_workspace_leaves_focus_on_the_one_focused_before() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let panes = m.tree().panes();
    assert!(m.focus_pane(panes[0]));
    assert!(m.focus_pane(panes[1]));
    // focus history: 2, then 1, then 3
    assert_eq!(now(m.tree()), "h[1 2* 3]");
    let _ = m.command("move container to workspace 2");
    assert_eq!(now(m.tree()), "h[1* 3]");
}

/// i3 `con_activate_unblock`: the focus moved to the tiling takes the
/// fullscreen from the float that had it.
#[test]
fn focus_mode_toggle_from_a_fullscreen_float_ends_its_fullscreen() {
    let mut tree = Tree::new();
    let _a = open(&mut tree);
    let b = open(&mut tree);
    tree.fullscreen_toggle();
    let _ = tree.toggle_floating();
    assert!(tree.float(b).is_some(), "b floats");
    let _ = tree.focus_mode_toggle();
    assert_eq!(tree.check(), Ok(()));
    assert_ne!(tree.focused(), Some(b));
}

/// i3 `con_set_layout` on a workspace: `layout splitv` and `layout
/// toggle split` change the workspace's own split, nesting nothing.
#[test]
fn a_split_layout_on_the_workspace_s_windows_is_the_workspace_s_own() {
    let mut tree = Tree::new();
    let _a = open(&mut tree);
    let _b = open(&mut tree);
    let _ = tree.set_layout(ctm::LayoutArg::Set(Layout::SplitV));
    assert_eq!(now(&tree), "v[1 2*]");
    let _ = tree.set_layout(ctm::LayoutArg::ToggleSplit);
    assert_eq!(now(&tree), "h[1 2*]");
}
