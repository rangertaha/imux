//! Pass 34: the focus and fullscreen put back by pane, never lost to a
//! container giving way or an operation tidying halfway.

use ctm::ops::{Owns, Shape};
use ctm::{Layout, Tree};

use crate::shape::now;

fn split(layout: Layout, parts: Vec<Shape>) -> Shape {
    Shape::Container {
        layout,
        parts: parts.into_iter().map(|p| (1.0, p)).collect(),
        locked: false,
        owns: Owns::default(),
    }
}

/// The map's Esc puts the focus back where it was. A split dissolving
/// while the map is open (a pane in it ended) leaves the root's stored
/// child, the split, gone: the root's focus is not put back at all, and
/// tidy then drops the fullscreen the restore just put back.
#[test]
fn map_escape_after_a_split_dissolved_puts_focus_back() {
    let mut tree = Tree::new();
    let [a, p, q] = [tree.new_pane(), tree.new_pane(), tree.new_pane()];
    let shape = split(
        Layout::SplitH,
        vec![
            Shape::pane(a),
            split(Layout::SplitV, vec![Shape::pane(p), Shape::pane(q)]),
        ],
    );
    tree.graft_workspace(1, Some(&shape), &[], "", None);
    assert!(tree.set_focus(p));
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 v[2*! 3]]");
    // The map opens: where Esc goes back to.
    let origin = tree.focus_state();
    // Browsing the map goes to pane 1.
    assert!(tree.set_focus(a));
    // Pane 3's program ends while the map is open.
    tree.close_pane(q);
    assert_eq!(now(&tree), "h[1* v[2]]");
    // Esc.
    tree.restore_focus(&origin);
    assert_eq!(
        now(&tree),
        "h[1 v[2*!]]",
        "the focus and fullscreen back on 2"
    );
}

/// The same without fullscreen: Esc leaves the focus where the browsing
/// went.
#[test]
fn map_escape_after_a_split_dissolved_puts_focus_back_plain() {
    let mut tree = Tree::new();
    let [a, p, q] = [tree.new_pane(), tree.new_pane(), tree.new_pane()];
    let shape = split(
        Layout::SplitH,
        vec![
            Shape::pane(a),
            split(Layout::SplitV, vec![Shape::pane(p), Shape::pane(q)]),
        ],
    );
    tree.graft_workspace(1, Some(&shape), &[], "", None);
    assert!(tree.set_focus(p));
    let origin = tree.focus_state();
    assert!(tree.set_focus(a));
    tree.close_pane(q);
    tree.restore_focus(&origin);
    assert_eq!(now(&tree), "h[1 v[2*]]", "the focus back on 2");
}

/// Through the manager and the map itself.
#[test]
fn map_escape_through_the_manager_after_a_split_dissolved() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "Return Return");
    let _ = m.command("split v");
    crate::support::press(&mut m, "Return");
    let panes = m.tree().panes();
    let (a, p, q) = (panes[0], panes[1], panes[2]);
    assert!(m.focus_pane(p));
    let _ = m.command("fullscreen toggle");
    let before = now(m.tree());
    assert_eq!(before, "h[1 v[2*! 3]]");
    let _ = m.command("map");
    assert!(m.overlay_open());
    // Browse to pane 1 (the row after the workspace's).
    for _ in 0..8 {
        if m.tree().focused() == Some(a) {
            break;
        }
        crate::support::press(&mut m, "Up");
    }
    assert_eq!(
        m.tree().focused(),
        Some(a),
        "browsed to 1: {}",
        now(m.tree())
    );
    m.close_pane(q);
    crate::support::press(&mut m, "Escape");
    assert!(!m.overlay_open());
    assert_eq!(now(m.tree()), "h[1 v[2*!]]", "from {before}");
}

/// A tidy ending a tiled fullscreen whose pane the focus is not on ran
/// before `move_direction` put the focus back on the pane it moved
/// (`keep_scope`): a swap moves the container's focus index to the
/// sibling, so moving the fullscreen pane ends fullscreen. Its parent
/// kept it: `h[2*! 1 3]`.
#[test]
fn moving_the_fullscreen_pane_keeps_fullscreen() {
    let mut tree = Tree::new();
    let _a = crate::shape::open(&mut tree);
    let b = crate::shape::open(&mut tree);
    let _c = crate::shape::open(&mut tree);
    assert!(tree.set_focus(b));
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 2*! 3]");
    // i3's `tree_move` moves no fullscreen container: it stays.
    let _ = tree.move_direction(ctm::Direction::Left);
    assert_eq!(now(&tree), "h[1 2*! 3]", "still in place, fullscreen");
}

/// The same for a move into a container's neighbour and out of it.
#[test]
fn moving_the_fullscreen_pane_down_keeps_fullscreen() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "Return Return Return");
    let p = m.tree().panes()[1];
    assert!(m.focus_pane(p));
    let _ = m.command("fullscreen toggle");
    assert_eq!(now(m.tree()), "h[1 2*! 3]");
    let _ = m.command("move down");
    assert_eq!(now(m.tree()), "h[1 2*! 3]", "still in place, fullscreen");
}
