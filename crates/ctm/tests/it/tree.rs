//! The tree's commands other than moves, on worked examples.

use ctm::{Dimension, Direction, Focus, Layout, LayoutArg, Note, Resized, ScopeStep, Tree};

use crate::shape::{now, open, opened, shape};

fn valid(tree: &Tree) {
    assert_eq!(tree.check(), Ok(()));
    assert!(tree.is_minimal(), "{}", now(tree));
}

#[test]
fn a_new_tree_is_one_empty_workspace() {
    let tree = Tree::new();
    assert_eq!(now(&tree), "h[]");
    assert_eq!(tree.current(), 1);
    assert_eq!(tree.focused(), None);
    assert_eq!(tree.scope(), None);
    valid(&tree);
}

#[test]
fn a_new_pane_opens_after_the_focused_one_and_takes_the_focus() {
    let mut tree = opened(3);
    assert_eq!(now(&tree), "h[1 2 3*]");
    tree.focus_direction(Direction::Left);
    tree.focus_direction(Direction::Left);
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 4* 2 3]");
    valid(&tree);
}

#[test]
fn split_wraps_the_focused_pane_and_the_next_pane_opens_in_the_wrap() {
    let mut tree = opened(2);
    assert_eq!(
        tree.split(Layout::SplitV),
        Some(Note::Split(Layout::SplitV, false))
    );
    assert_eq!(now(&tree), "h[1 v[2*]]");
    valid(&tree);
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    valid(&tree);
}

#[test]
fn split_on_a_pane_alone_in_its_container_sets_that_container_s_layout() {
    let mut tree = opened(1);
    tree.split(Layout::SplitV);
    assert_eq!(now(&tree), "v[1*]");
    open(&mut tree);
    assert_eq!(now(&tree), "v[1 2*]");
}

#[test]
fn split_on_a_pane_left_alone_in_tabs_holds_the_direction_it_promises() {
    // Tabs of two, one moved out: tabs of one that no longer wait.
    let mut tree = opened(3);
    tree.split(Layout::SplitH);
    open(&mut tree);
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    assert_eq!(now(&tree), "h[1 2 t[3 4*]]");
    tree.move_direction(Direction::Right);
    tree.tidy();
    assert_eq!(now(&tree), "h[1 2 t[3] 4*]");
    tree.focus_direction(Direction::Left);
    assert_eq!(
        tree.split(Layout::SplitV),
        Some(Note::Split(Layout::SplitV, false))
    );
    tree.tidy();
    valid(&tree);
    open(&mut tree);
    assert_eq!(
        now(&tree),
        "h[1 2 v[3 5*] 4]",
        "the next pane opens below, as the split said; set on the tabs, \
         the split would have gone with them and it would open to the right"
    );
    valid(&tree);
}

#[test]
fn a_wrap_that_waits_goes_when_its_pane_is_closed() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    tree.kill();
    assert_eq!(now(&tree), "h[1*]");
    valid(&tree);
}

#[test]
fn split_on_a_focused_container_wraps_the_container() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    assert_eq!(now(&tree), "h[1 ^v[2 3*]]");
    assert_eq!(
        tree.split(Layout::SplitH),
        Some(Note::Split(Layout::SplitH, true))
    );
    tree.tidy();
    assert_eq!(now(&tree), "h[1 h[^v[2 3*]]]");
    valid(&tree);
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 h[v[2 3 4*]]]");
}

#[test]
fn focus_goes_into_a_container_by_its_last_focused_child() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_direction(Direction::Up);
    assert_eq!(now(&tree), "h[1 v[2* 3]]");
    tree.focus_direction(Direction::Left);
    assert_eq!(now(&tree), "h[1* v[2 3]]");
    tree.focus_direction(Direction::Right);
    assert_eq!(now(&tree), "h[1 v[2* 3]]");
    assert_eq!(
        tree.focus_direction(Direction::Right),
        Some(Note::NoPane(Direction::Right))
    );
}

#[test]
fn focus_parent_and_child_walk_the_path_to_the_pane() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    let leaf = tree.scope();
    assert!(matches!(leaf, Some(Focus::Node(_))));
    assert!(matches!(tree.focus_parent(), Some(Note::ScopeContainer(_))));
    assert_eq!(now(&tree), "h[1 ^v[2 3*]]");
    tree.focus_parent();
    assert_eq!(now(&tree), "^h[1 v[2 3*]]");
    assert_eq!(tree.focus_parent(), Some(Note::TopOfTree));
    tree.focus_child();
    assert_eq!(now(&tree), "h[1 ^v[2 3*]]");
    assert!(matches!(tree.focus_child(), Some(Note::ScopePane(_))));
    assert_eq!(tree.scope(), leaf);
    valid(&tree);
}

#[test]
fn with_a_container_focused_focus_goes_to_its_sibling_as_a_unit() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    assert!(matches!(
        tree.focus_direction(Direction::Left),
        Some(Note::ScopePane(_))
    ));
    assert_eq!(now(&tree), "h[1* v[2 3]]");
    tree.focus_parent();
    assert_eq!(tree.focus_direction(Direction::Up), Some(Note::NoNode));
}

#[test]
fn the_scope_line_names_the_path_and_marks_the_focused_node() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    let line = tree.scope_line();
    let steps: Vec<(&ScopeStep, bool)> = line.iter().map(|part| (&part.step, part.on)).collect();
    assert!(matches!(
        steps[..],
        [
            (ScopeStep::Workspace(1, None, Layout::SplitH), false),
            (ScopeStep::Container(None, Layout::SplitV), true),
            (ScopeStep::Pane(_, false), false),
        ]
    ));
}

#[test]
fn layout_sets_the_container_of_the_focused_pane_and_toggles_back_to_its_split() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    assert_eq!(
        tree.set_layout(LayoutArg::Set(Layout::TabbedH)),
        Some(Note::LayoutSet(false, Layout::TabbedH))
    );
    assert_eq!(now(&tree), "h[1 t[2 3*]]");
    tree.set_layout(LayoutArg::Set(Layout::Stacking));
    assert_eq!(now(&tree), "h[1 s[2 3*]]");
    tree.set_layout(LayoutArg::ToggleSplit);
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    tree.set_layout(LayoutArg::ToggleSplit);
    assert_eq!(now(&tree), "h[1 h[2 3*]]");
    tree.set_layout(LayoutArg::Default);
    assert_eq!(now(&tree), "h[1 h[2 3*]]");
    valid(&tree);
}

#[test]
fn tabs_take_focus_left_and_right_and_a_stack_up_and_down() {
    let mut tree = opened(3);
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    tree.focus_direction(Direction::Left);
    assert_eq!(now(&tree), "t[1 2* 3]");
    assert_eq!(
        tree.focus_direction(Direction::Up),
        Some(Note::NoPane(Direction::Up))
    );
    tree.set_layout(LayoutArg::Set(Layout::Stacking));
    tree.focus_direction(Direction::Up);
    assert_eq!(now(&tree), "s[1* 2 3]");
}

#[test]
fn collapse_folds_a_split_into_tabs_and_expand_unfolds_it() {
    let mut tree = opened(1);
    assert_eq!(tree.collapse(), Some(Note::NothingToFold));
    open(&mut tree);
    tree.split(Layout::SplitV);
    open(&mut tree);
    assert_eq!(tree.collapse(), Some(Note::Folded(2)));
    assert_eq!(now(&tree), "h[1 t[2 3*]]");
    assert_eq!(tree.collapse(), Some(Note::AlreadyFolded));
    assert_eq!(tree.expand(), Some(Note::Unfolded(Layout::SplitV)));
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    assert_eq!(tree.expand(), Some(Note::NotFolded));
}

#[test]
fn kill_closes_the_focused_pane_and_focus_stays_in_its_container() {
    let mut tree = opened(3);
    tree.focus_direction(Direction::Left);
    let Some(Note::Killed(panes, false)) = tree.kill() else {
        panic!("a pane is closed");
    };
    assert_eq!(panes.len(), 1);
    assert_eq!(now(&tree), "h[1 3*]");
    valid(&tree);
}

#[test]
fn kill_on_a_focused_container_closes_every_pane_in_it() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    let Some(Note::Killed(panes, true)) = tree.kill() else {
        panic!("a container is closed");
    };
    assert_eq!(panes.len(), 2);
    assert_eq!(now(&tree), "h[1*]");
    valid(&tree);
    tree.focus_parent();
    tree.kill();
    assert_eq!(now(&tree), "h[]");
    valid(&tree);
}

#[test]
fn resize_changes_the_weight_of_the_branch_that_splits_that_way() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    let Some(Note::Resized(Resized::Pane, weight)) = tree.resize(Dimension::Height, true) else {
        panic!("the pane's height grows");
    };
    assert!(weight > 1.0);
    assert!(matches!(
        tree.resize(Dimension::Width, false),
        Some(Note::Resized(Resized::Ancestor, _))
    ));
    assert_eq!(tree.resize_even(), Some(Note::Even));
    let mut alone = opened(1);
    assert_eq!(
        alone.resize(Dimension::Width, true),
        Some(Note::NothingToResize)
    );
    valid(&tree);
}

#[test]
fn a_weight_stays_within_its_bounds() {
    let mut tree = opened(2);
    for _ in 0..100 {
        tree.resize(Dimension::Width, true);
    }
    assert_eq!(tree.check(), Ok(()));
    for _ in 0..100 {
        tree.resize(Dimension::Width, false);
    }
    assert_eq!(tree.check(), Ok(()));
}

#[test]
fn a_pane_floats_over_the_tiling_and_is_tiled_again_after_the_focused_pane() {
    let mut tree = opened(3);
    assert_eq!(tree.toggle_floating(), Some(Note::Floated));
    assert_eq!(now(&tree), "h[1 2] ~3*");
    assert_eq!(tree.scope(), tree.focused().map(Focus::Floating));
    assert_eq!(
        tree.focus_direction(Direction::Left),
        Some(Note::FloatingHasFocus)
    );
    assert_eq!(
        tree.set_layout(LayoutArg::ToggleSplit),
        Some(Note::FloatingNoLayout)
    );
    assert!(matches!(
        tree.move_direction(Direction::Left),
        Some(Note::FloatAt(18, 14))
    ));
    assert!(matches!(
        tree.resize(Dimension::Width, true),
        Some(Note::FloatSize(60, 62))
    ));
    assert_eq!(tree.focus_mode_toggle(), Some(Note::FocusTiling));
    assert_eq!(now(&tree), "h[1 2*] ~3");
    tree.focus_direction(Direction::Left);
    assert_eq!(tree.focus_mode_toggle(), Some(Note::FocusFloating));
    assert_eq!(tree.toggle_floating(), Some(Note::Tiled));
    assert_eq!(now(&tree), "h[1 3* 2]");
    assert_eq!(tree.focus_mode_toggle(), Some(Note::NoFloating));
    valid(&tree);
}

#[test]
fn a_floating_pane_stays_within_the_workspace() {
    let mut tree = opened(1);
    tree.toggle_floating();
    for dir in Direction::ALL {
        for _ in 0..40 {
            tree.move_direction(dir);
            tree.resize(Dimension::Width, true);
            tree.resize(Dimension::Height, true);
        }
        assert_eq!(tree.check(), Ok(()));
    }
    for _ in 0..40 {
        tree.resize(Dimension::Width, false);
        tree.resize(Dimension::Height, false);
    }
    assert_eq!(tree.check(), Ok(()));
}

#[test]
fn fullscreen_shows_the_focused_pane_alone_until_toggled_or_closed() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 2*!]");
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 2*]");
    tree.fullscreen_toggle();
    tree.kill();
    assert_eq!(now(&tree), "h[1*]");
    valid(&tree);
}

#[test]
fn going_to_a_workspace_makes_it_and_leaving_an_empty_one_drops_it() {
    let mut tree = opened(1);
    tree.goto_workspace(3);
    assert_eq!((tree.current(), tree.previous()), (3, Some(1)));
    assert_eq!(now(&tree), "h[]");
    tree.goto_workspace(3);
    assert_eq!(tree.current(), 1, "asked for the one showing, it goes back");
    assert!(
        tree.workspace(3).is_none(),
        "an empty workspace is dropped when left"
    );
    assert_eq!(tree.previous(), None);
    valid(&tree);
}

#[test]
fn a_named_or_floating_only_workspace_is_kept() {
    let mut tree = opened(1);
    tree.name_workspace(2, "mail");
    tree.goto_workspace(3);
    open(&mut tree);
    tree.toggle_floating();
    tree.goto_workspace(1);
    assert_eq!(shape(&tree, 2), "h[]");
    assert_eq!(shape(&tree, 3), "h[] ~2");
    valid(&tree);
}

#[test]
fn sending_a_node_to_a_workspace_leaves_focus_here() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    assert_eq!(tree.move_to_workspace(1), Some(Note::AlreadyOn(1)));
    assert_eq!(
        tree.move_to_workspace(2),
        Some(Note::Sent(ctm::What::Container, 2))
    );
    assert_eq!(now(&tree), "h[1*]");
    assert_eq!(shape(&tree, 2), "v[2 3]");
    tree.focus_parent();
    assert_eq!(tree.move_to_workspace(2), Some(Note::CannotSend));
    valid(&tree);
}

#[test]
fn focus_node_focuses_a_container_as_a_unit_on_any_workspace() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    let Some(container) = tree.scope_node().and_then(|leaf| tree.parent(leaf)) else {
        panic!("the pane is in a container");
    };
    tree.goto_workspace(2);
    assert!(tree.focus_node(container));
    assert_eq!(tree.current(), 1);
    assert_eq!(now(&tree), "h[1 ^v[2 3*]]");
    assert_eq!(tree.scope(), Some(Focus::Node(container)));
    valid(&tree);
}

#[test]
fn a_stored_tree_reads_back_the_same() {
    let mut tree = opened(3);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.toggle_floating();
    tree.goto_workspace(2);
    open(&mut tree);
    let Ok(text) = serde_json::to_string(&tree) else {
        panic!("a tree is written as JSON");
    };
    let Ok(back) = serde_json::from_str::<Tree>(&text) else {
        panic!("its JSON is read back");
    };
    assert_eq!(back.check(), Ok(()));
    assert_eq!(
        (shape(&back, 1), shape(&back, 2)),
        (shape(&tree, 1), shape(&tree, 2))
    );
    assert_eq!(back.focused(), tree.focused());
}

#[test]
fn check_refuses_a_tree_no_command_could_have_made() {
    let Ok(text) = serde_json::to_string(&opened(2)) else {
        panic!("a tree is written as JSON");
    };
    let broken = text.replace("\"current\":1", "\"current\":7");
    let Ok(tree) = serde_json::from_str::<Tree>(&broken) else {
        panic!("it still reads");
    };
    assert!(tree.check().is_err());
}

#[test]
fn a_pop_out_goes_toward_its_side_beside_or_in_a_wrap() {
    // In a split that runs the move's way: before or after the pane.
    let mut tree = opened(2);
    let pane = tree.new_pane();
    tree.insert_pane_toward(pane, Direction::Left);
    assert_eq!(now(&tree), "h[1 3* 2]");
    valid(&tree);
    // Across it: the pane wrapped in a split that runs that way.
    let mut tree = opened(2);
    let pane = tree.new_pane();
    tree.insert_pane_toward(pane, Direction::Down);
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    valid(&tree);
    let mut tree = opened(2);
    let pane = tree.new_pane();
    tree.insert_pane_toward(pane, Direction::Up);
    assert_eq!(now(&tree), "h[1 v[3* 2]]");
    valid(&tree);
}
