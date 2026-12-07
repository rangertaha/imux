//! `move`, on worked examples: what i3 does with the same tree.

use ctm::{Axis, Direction, Layout, LayoutArg, Note, What};

use crate::shape::{now, open, opened};

#[test]
fn a_pane_swaps_with_the_pane_beside_it() {
    let mut tree = opened(3);
    assert_eq!(
        tree.move_direction(Direction::Left),
        Some(Note::Swapped(What::Pane, Direction::Left))
    );
    assert_eq!(now(&tree), "h[1 3* 2]");
    tree.move_direction(Direction::Left);
    assert_eq!(now(&tree), "h[3* 1 2]");
}

#[test]
fn at_the_edge_of_the_workspace_a_pane_stays() {
    let mut tree = opened(2);
    tree.focus_direction(Direction::Left);
    assert_eq!(
        tree.move_direction(Direction::Left),
        Some(Note::AtEdge(Direction::Left))
    );
    assert_eq!(now(&tree), "h[1* 2]");
}

#[test]
fn across_the_root_s_axis_the_workspace_is_wrapped_around_the_pane() {
    let mut tree = opened(3);
    assert_eq!(
        tree.move_direction(Direction::Up),
        Some(Note::Wrapped(What::Pane, Direction::Up, Axis::Vertical))
    );
    assert_eq!(now(&tree), "v[3* h[1 2]]");
    tree.move_direction(Direction::Down);
    assert_eq!(
        now(&tree),
        "v[h[1 2 3*]]",
        "into the split below, after its focused child"
    );
}

#[test]
fn wrapping_around_the_last_other_pane_leaves_its_split_of_one() {
    let mut tree = opened(2);
    tree.move_direction(Direction::Down);
    assert_eq!(now(&tree), "v[h[1] 2*]", "as i3 leaves it");
    assert!(tree.is_minimal());
}

#[test]
fn a_pane_goes_into_the_container_beside_it_after_its_focused_child() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_direction(Direction::Up);
    tree.focus_direction(Direction::Left);
    assert_eq!(now(&tree), "h[1* v[2 3]]");
    assert_eq!(
        tree.move_direction(Direction::Right),
        Some(Note::MovedInto(
            What::Pane,
            Direction::Right,
            Layout::SplitV
        ))
    );
    assert_eq!(
        now(&tree),
        "h[v[2 1* 3]]",
        "and the root keeps its one container, as in i3"
    );
}

#[test]
fn a_pane_goes_into_a_container_that_runs_the_same_way_at_its_near_end() {
    let mut tree = opened(3);
    tree.split(Layout::SplitH);
    open(&mut tree);
    tree.focus_direction(Direction::Left);
    tree.focus_direction(Direction::Left);
    assert_eq!(now(&tree), "h[1 2* h[3 4]]");
    tree.move_direction(Direction::Right);
    assert_eq!(now(&tree), "h[1 h[2* 3 4]]");
    tree.move_direction(Direction::Left);
    assert_eq!(
        now(&tree),
        "h[1 2* h[3 4]]",
        "past its near edge it leaves it again"
    );
}

#[test]
fn past_the_edge_of_its_container_a_pane_lands_beside_it() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    assert_eq!(now(&tree), "h[1 v[2 3*]]");
    assert_eq!(
        tree.move_direction(Direction::Right),
        Some(Note::MovedOut(What::Pane, Direction::Right))
    );
    assert_eq!(
        now(&tree),
        "h[1 v[2] 3*]",
        "and the split left with one pane stays, as in i3"
    );
}

#[test]
fn a_pane_leaves_tabs_sideways_and_a_stack_upwards() {
    let mut tree = opened(1);
    tree.split(Layout::SplitV);
    open(&mut tree);
    open(&mut tree);
    tree.split(Layout::SplitH);
    open(&mut tree);
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    assert_eq!(now(&tree), "v[1 2 t[3 4*]]");
    tree.move_direction(Direction::Up);
    assert_eq!(
        now(&tree),
        "v[1 2 4* t[3]]",
        "tabs of one stay tabs: only a split dissolves"
    );
    tree.focus_direction(Direction::Down);
    tree.set_layout(LayoutArg::Set(Layout::Stacking));
    open(&mut tree);
    assert_eq!(now(&tree), "v[1 2 4 s[3 5*]]");
    tree.move_direction(Direction::Left);
    assert_eq!(
        now(&tree),
        "h[5* v[1 2 4 s[3]]]",
        "nothing above runs sideways: the root is wrapped"
    );
}

#[test]
fn a_focused_container_moves_as_one_node_and_stays_the_focused_node() {
    let mut tree = opened(3);
    tree.focus_direction(Direction::Left);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    assert_eq!(now(&tree), "h[1 ^v[2 4*] 3]");
    assert_eq!(
        tree.move_direction(Direction::Left),
        Some(Note::Swapped(What::Container, Direction::Left))
    );
    assert_eq!(now(&tree), "h[^v[2 4*] 1 3]");
    assert_eq!(
        tree.move_direction(Direction::Down),
        Some(Note::Wrapped(
            What::Container,
            Direction::Down,
            Axis::Vertical
        ))
    );
    assert_eq!(now(&tree), "v[h[1 3] ^v[2 4*]]");
    assert_eq!(tree.check(), Ok(()));
}

#[test]
fn the_workspace_itself_does_not_move() {
    let mut tree = opened(2);
    tree.focus_parent();
    assert_eq!(
        tree.move_direction(Direction::Left),
        Some(Note::RootDoesNotMove)
    );
}

#[test]
fn a_moved_node_takes_an_even_share_where_it_lands() {
    let mut tree = opened(2);
    tree.split(Layout::SplitV);
    open(&mut tree);
    for _ in 0..5 {
        tree.resize(ctm::Dimension::Height, true);
    }
    tree.move_direction(Direction::Right);
    let weight = tree
        .scope_node()
        .and_then(|leaf| tree.node(leaf))
        .map(|node| node.weight);
    assert_eq!(weight, Some(1.0));
}
