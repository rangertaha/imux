//! An audit of the tiling tree against i3 (v4.2x source): each test
//! asserts what i3 does; one ignored names the phase that ports it.

use ctm::{Command, Dimension, Direction, Layout, LayoutArg, PaneId, Tree};

use crate::shape::{now, open, opened};
use crate::support::{manager, press};

fn leaf_share(tree: &Tree, pane: PaneId) -> f32 {
    let leaf = tree.leaf(pane).unwrap_or_else(|| panic!("leaf"));
    let parent = tree.parent(leaf).unwrap_or_else(|| panic!("parent"));
    let total: f32 = tree
        .container(parent)
        .unwrap_or_else(|| panic!("container"))
        .children
        .iter()
        .map(|c| tree.node(*c).unwrap_or_else(|| panic!("node")).weight)
        .sum();
    tree.node(leaf).unwrap_or_else(|| panic!("node")).weight / total
}

// ---------------------------------------------------------------- normalization

/// i3 `con_on_remove_child` closes only an EMPTY container: a split left
/// with one child stays (h[1 v[2]]), so the next window still opens below 2.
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
/// then `insert_con_into` beside the new split; `on_remove_child` keeps h[1].
#[test]
fn move_down_from_two_side_by_side_leaves_the_old_split_of_one() {
    let mut tree = opened(2);
    tree.move_direction(Direction::Down);
    assert_eq!(now(&tree), "v[h[1] 2*]");
}

// ---------------------------------------------------------------- move

/// i3 `tree_move`: at the edge of its column, `next` (the next column) is
/// not a leaf, so `con_descend_direction` goes into it and the window lands
/// after that column's focused window (AFTER, the column runs across).
#[test]
fn move_out_of_a_column_goes_into_the_neighbouring_column() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let d = open(&mut tree);
    tree.set_focus(a);
    tree.split(Layout::SplitV);
    let _b = open(&mut tree);
    let c = open(&mut tree);
    tree.set_focus(d);
    tree.split(Layout::SplitV);
    let _e = open(&mut tree);
    tree.set_focus(d);
    tree.set_focus(c);
    assert_eq!(now(&tree), "h[v[1 3 4*] v[2 5]]");
    tree.move_direction(Direction::Right);
    assert_eq!(now(&tree), "h[v[1 3] v[2 4* 5]]");
}

/// i3 `con_descend_direction` recurses to a leaf: moving right into
/// v[2 h[3 4]] (h focused) lands BEFORE 3 inside h, not after h in v.
#[test]
fn move_into_a_branch_descends_to_the_deepest_edge() {
    let mut tree = Tree::new();
    let x = open(&mut tree);
    let _b = open(&mut tree);
    tree.split(Layout::SplitV);
    let c = open(&mut tree);
    tree.split(Layout::SplitH);
    let _d = open(&mut tree);
    tree.set_focus(c);
    tree.set_focus(x);
    assert_eq!(now(&tree), "h[1* v[2 h[3 4]]]");
    tree.move_direction(Direction::Right);
    assert_eq!(now(&tree), "h[v[2 h[1* 3 4]]]");
}

/// i3 `con_set_layout` on a workspace's direct child wraps the children in
/// a new tabbed con; `tree_move` then takes the last tab out sideways
/// ("Moving into container above"): h[t[1] 2].
#[test]
fn a_tab_moves_out_of_workspace_level_tabs_sideways() {
    let mut tree = opened(2);
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    tree.move_direction(Direction::Right);
    assert_eq!(now(&tree), "h[t[1] 2*]");
}

/// i3 `tree_move` refuses (`move_to_output_directed`) a `CF_OUTPUT` fullscreen
/// container: the tree does not change under it.
#[test]
fn move_does_nothing_while_fullscreen() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    tree.move_direction(Direction::Left);
    assert_eq!(now(&tree), "h[1 2*!]");
}

/// i3 `con_move_to_workspace`: target = `con_descend_focused(ws)`; attached
/// after the focused window in its container, not at the end of the root.
#[test]
fn move_to_workspace_lands_after_the_focused_window_there() {
    let mut tree = Tree::new();
    tree.goto_workspace(2);
    let a = open(&mut tree);
    let _b = open(&mut tree);
    tree.set_focus(a);
    tree.goto_workspace(1);
    let _x = open(&mut tree);
    tree.move_to_workspace(2);
    tree.goto_workspace(2);
    assert_eq!(now(&tree), "h[1 3* 2]");
}

// ---------------------------------------------------------------- focus stack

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

/// i3 _`con_move_to_con`: `focus_next` = `con_next_focused(con)`.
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

// ---------------------------------------------------------------- new windows

/// i3 `tree_open_con`: con = focused->parent, attached after the focused
/// con: with a container focused, the new window opens beside it.
#[test]
fn a_new_window_opens_beside_a_focused_container_not_inside() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 v[2 3] 4*]");
}

/// i3 `tree_open_con` with the workspace focused: attached after the
/// workspace's focused child (_`con_attach`), not at its end.
#[test]
fn a_new_window_with_the_workspace_focused_opens_after_its_focused_child() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    open(&mut tree);
    open(&mut tree);
    tree.set_focus(a);
    tree.focus_parent();
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 4* 2 3]");
}

/// i3 manage.c: with a fullscreen con covering the workspace a new window
/// is not focused and fullscreen stays (`popup_during_fullscreen` aside).
#[test]
fn a_new_window_does_not_end_fullscreen() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+f $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*! 3]");
}

// ---------------------------------------------------------------- split

/// i3 `tree_split` on a workspace with >= 2 children always encapsulates,
/// even in the same orientation (h[h[1 2] 3]).
#[test]
fn split_on_the_workspace_encapsulates_even_in_the_same_orientation() {
    let mut tree = opened(2);
    tree.focus_parent();
    tree.split(Layout::SplitH);
    open(&mut tree);
    assert_eq!(now(&tree), "h[h[1 2] 3*]");
}

// ---------------------------------------------------------------- layout

/// i3 `con_set_layout`: `if (con->type != CT_WORKSPACE) con = con->parent;`
/// with a container focused the layout is its PARENT's (here the
/// workspace's: wrapped in a new tabbed con).
#[test]
fn layout_with_a_container_focused_changes_its_parent() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    assert_eq!(now(&tree), "h[t[1 ^v[2 3*]]]");
}

// ---------------------------------------------------------------- focus

/// i3 `focus_wrapping` defaults to `yes`: at the edge, focus wraps within
/// the container (`get_tree_next`'s `first_wrap`).
#[test]
fn focus_wraps_around_at_the_edge() {
    let mut tree = opened(3);
    tree.focus_direction(Direction::Right);
    assert_eq!(now(&tree), "h[1* 2 3]");
}

/// i3 `tree_next` ends in `con_activate(con_descend_focused(next))`: focus
/// left/right from a focused container lands on a window, not a container.
#[test]
fn focus_from_a_focused_container_lands_on_a_window() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    tree.set_focus(a);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.set_focus(b);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.set_focus(a);
    tree.focus_parent();
    assert_eq!(now(&tree), "h[^v[1* 3] v[2 4]]");
    tree.focus_direction(Direction::Right);
    assert_eq!(now(&tree), "h[v[1 3] v[2 4*]]");
}

/// i3 `focus next` is `tree_next` along the parent's orientation, with
/// wrapping (`focus_wrapping yes`, i3's default): from the bottom of a
/// column it wraps to the column's top.
#[test]
fn focus_next_wraps_inside_the_column() {
    let mut tree = opened(2);
    let _ = tree.focus_direction(Direction::Left);
    tree.split(Layout::SplitV);
    open(&mut tree);
    assert_eq!(now(&tree), "h[v[1 3*] 2]");
    tree.focus_cycle(true, true);
    assert_eq!(now(&tree), "h[v[1* 3] 2]");
}

/// i3 `get_tree_next` on a floating con: left/right go to the previous /
/// next floating window (wrapping).
#[test]
fn focus_left_right_cycles_floating_windows() {
    let mut tree = opened(1);
    let f1 = tree.new_pane();
    tree.add_float(f1, Tree::FLOAT_DEFAULT);
    let f2 = tree.new_pane();
    tree.add_float(f2, Tree::FLOAT_DEFAULT);
    tree.focus_direction(Direction::Left);
    assert_eq!(tree.focused(), Some(f1));
}

/// i3 `cmd_focus_level`: `focus parent` is refused when it would leave the
/// fullscreen container.
#[test]
fn focus_parent_is_refused_while_fullscreen() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    tree.focus_parent();
    assert_eq!(tree.scoped_container(), None);
}

/// i3 `cmd_focus_window_mode` uses `con_activate_unblock`, which disables a
/// fullscreen con covering the workspace and focuses the float.
#[test]
fn focus_mode_toggle_reaches_a_float_over_fullscreen() {
    let mut tree = opened(1);
    let f = tree.new_pane();
    tree.add_float(f, Tree::FLOAT_DEFAULT);
    tree.focus_mode_toggle();
    tree.fullscreen_toggle();
    tree.focus_mode_toggle();
    assert_eq!(tree.focused(), Some(f));
}

// ---------------------------------------------------------------- fullscreen, floating

/// i3 `con_toggle_fullscreen` works on any con: `focus parent; fullscreen`
/// makes the container fullscreen, not the window inside it.
#[test]
#[ignore = "i3 parity, phase B: fullscreen and floating on containers"]
fn fullscreen_applies_to_a_focused_container() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    let c = open(&mut tree);
    tree.focus_parent();
    tree.fullscreen_toggle();
    assert_ne!(tree.workspace(1).and_then(|ws| ws.fullscreen), Some(c));
}

/// i3 `floating_enable` works on any con: `focus parent; floating toggle`
/// floats the whole container.
#[test]
#[ignore = "i3 parity, phase B: fullscreen and floating on containers"]
fn floating_toggle_floats_a_focused_container_whole() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    tree.toggle_floating();
    assert_eq!(tree.tiled(1).len(), 1, "{}", now(&tree));
}

// ---------------------------------------------------------------- kill

/// i3 `con_close` on a workspace closes every child in its `focus_head`,
/// floating ones included.
#[test]
fn killing_the_workspace_closes_its_floats_too() {
    let mut tree = opened(2);
    let f = tree.new_pane();
    tree.add_float(f, Tree::FLOAT_DEFAULT);
    tree.focus_mode_toggle();
    tree.focus_parent();
    tree.kill();
    assert_eq!(tree.panes(), Vec::<PaneId>::new());
}

// ---------------------------------------------------------------- resize

/// i3's default resize mode is `10 px or 10 ppt`: ppt wins, so one grow
/// takes a half to 60 %.
#[test]
fn resize_grow_width_adds_ten_percentage_points() {
    let mut tree = opened(2);
    tree.resize(Dimension::Width, true);
    let share = leaf_share(&tree, tree.focused().unwrap_or_else(|| panic!("focus")));
    assert!((share - 0.6).abs() < 0.01, "share {share}");
}

// ---------------------------------------------------------------- workspaces

/// i3 `workspace_auto_back_and_forth` defaults to no: `workspace N` on N
/// does nothing.
#[test]
fn workspace_n_on_n_stays_without_auto_back_and_forth() {
    let mut tree = opened(1);
    tree.goto_workspace(2);
    open(&mut tree);
    tree.goto_workspace(2);
    assert_eq!(tree.current(), 2);
}

// ---------------------------------------------------------------- the grammar

/// i3 commands (commands.c / parser-specs/commands.spec) imux does not read.
#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn i3_commands_parse() {
    let i3 = [
        "split toggle",
        "split t",
        "layout toggle",
        "layout toggle all",
        "layout toggle split tabbed stacking",
        "layout stacked",
        "focus next sibling",
        "focus prev sibling",
        "focus floating",
        "focus tiling",
        "fullscreen enable",
        "fullscreen disable",
        "fullscreen toggle global",
        "floating enable",
        "floating disable",
        "sticky toggle",
        "resize grow width 10 px or 10 ppt",
        "resize shrink height 10 px",
        "resize grow left 10 px",
        "resize set 50 ppt 50 ppt",
        "move left 10 px",
        "move position center",
        "move container to workspace next",
        "move container to workspace back_and_forth",
        "move window to workspace 2",
        "move workspace to output right",
        "workspace mail",
        "workspace 11",
        "workspace next_on_output",
        "kill window",
        "mark a",
        "swap container with mark a",
        "move scratchpad",
        "scratchpad show",
        "border pixel 1",
    ];
    let refused: Vec<&str> = i3
        .iter()
        .copied()
        .filter(|line| line.parse::<Command>().is_err())
        .collect();
    assert!(refused.is_empty(), "not read: {refused:#?}");
}

// ---------------------------------------------------------------- default keys

/// i3's default config (etc/config), with vim's h j k l where i3 has
/// j k l ;: $mod+b split h (i3's $mod+h), $mod+s layout stacking,
/// $mod+space focus `mode_toggle`, $mod+Shift+l move right.
#[test]
fn mod_b_splits_horizontally() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    press(&mut m, "$mod+b $mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 h[3 4*]]]");
}

#[test]
fn i3_default_mod_s_is_layout_stacking() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+s");
    // i3's `con_set_layout` on a workspace's child: its children in a
    // new stacked container, the workspace a split.
    assert_eq!(now(m.tree()), "h[s[1 2*]]");
}

#[test]
fn mod_shift_l_moves_right() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+h $mod+Shift+l");
    assert_eq!(now(m.tree()), "h[2 1*]");
}

#[test]
fn i3_default_mod_space_is_focus_mode_toggle() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+Shift+space $mod+space",
    );
    assert_eq!(now(m.tree()), "h[1*] ~2");
}

// ---------------------------------------------------------------- more

/// i3 `workspace_show` closes the old workspace when it is empty and not
/// visible, whatever its name.
#[test]
fn an_empty_named_workspace_goes_when_left() {
    let mut tree = Tree::new();
    tree.name_workspace(1, "mail");
    tree.goto_workspace(2);
    assert!(tree.workspace(1).is_none());
}

/// i3 _`con_move_to_con` keeps the con's `fullscreen_mode`: a fullscreen
/// window moved to another workspace is fullscreen there.
#[test]
fn a_fullscreen_window_moved_to_a_workspace_stays_fullscreen() {
    let mut tree = opened(2);
    let p = tree.focused().unwrap_or_else(|| panic!("focus"));
    tree.fullscreen_toggle();
    tree.move_to_workspace(2);
    assert_eq!(tree.workspace(2).and_then(|ws| ws.fullscreen), Some(p));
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

/// i3 `con_set_layout` on an empty workspace sets `workspace_layout`: the
/// next window opens in a tabbed container.
#[test]
fn layout_tabbed_on_an_empty_workspace_tabs_the_next_window() {
    let mut tree = Tree::new();
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    open(&mut tree);
    // i3's `workspace_attach_to`: the window in a new tabbed container.
    assert_eq!(now(&tree), "h[t[1*]]");
}

/// i3 `tree_split` on an empty workspace sets its orientation.
#[test]
fn split_v_on_an_empty_workspace_stacks_the_next_windows() {
    let mut tree = Tree::new();
    tree.split(Layout::SplitV);
    open(&mut tree);
    open(&mut tree);
    assert_eq!(now(&tree), "v[1 2*]");
}
