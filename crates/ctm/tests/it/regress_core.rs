//! Regressions in the pure tree core: each test holds a bug the bug hunt of
//! 2026-11-28 found and that is fixed, its comment saying what went wrong.

use ctm::ops::Shape;
use ctm::{Dimension, Direction, Layout, LayoutArg, Note, Tree};

use crate::shape::{now, open, opened};
use crate::support::{ok, some};

fn json_of(tree: &Tree) -> String {
    ok(serde_json::to_string(tree), "a tree is written as JSON")
}

#[test]
fn check_on_a_stored_float_far_off_the_workspace_says_invalid_not_panic() {
    let mut tree = opened(1);
    tree.toggle_floating();
    let text = json_of(&tree).replace("\"x\":22", "\"x\":65535");
    let back: Tree = ok(serde_json::from_str(&text), "it still reads");
    let result = std::panic::catch_unwind(|| back.check());
    assert!(
        matches!(result, Ok(Err(_))),
        "check panics instead of refusing"
    );
}

#[test]
fn a_stored_next_pane_at_the_top_is_refused_or_new_pane_does_not_panic() {
    let tree = opened(1);
    let text = json_of(&tree).replace("\"next_pane\":2", "\"next_pane\":4294967295");
    let mut back: Tree = ok(serde_json::from_str(&text), "it still reads");
    if back.check().is_ok() {
        let result = std::panic::catch_unwind(move || back.new_pane());
        assert!(result.is_ok(), "check passed, then new_pane panicked");
    }
}

#[test]
fn check_refuses_a_previous_workspace_that_does_not_exist() {
    let mut tree = opened(1);
    tree.goto_workspace(2);
    open(&mut tree);
    let text = json_of(&tree).replace("\"previous\":1", "\"previous\":9");
    let mut back: Tree = ok(serde_json::from_str(&text), "it still reads");
    let ok = back.check().is_ok();
    back.goto_workspace(2); // back_and_forth
    assert!(
        !ok || back.workspace(9).is_none(),
        "check passed and back_and_forth made workspace 9 from nothing"
    );
}

#[test]
fn shrinking_a_small_floating_pane_does_not_grow_it() {
    let mut tree = Tree::new();
    let pane = tree.new_pane();
    tree.add_float(pane, (0, 0, 10, 10));
    let Some(Note::FloatSize(w, h)) = tree.resize(Dimension::Width, false) else {
        panic!("a floating pane is resized");
    };
    assert!(w <= 10, "shrink took width 10 to {w} (h {h})");
}

#[test]
fn split_on_a_focused_workspace_of_two_keeps_their_layout() {
    // i3's tree_split on a workspace of 2+ children encapsulates them,
    // then sets the workspace's orientation: v[h[1 2]].
    let mut tree = opened(2);
    tree.focus_parent();
    assert_eq!(now(&tree), "^h[1 2*]");
    tree.split(Layout::SplitV);
    tree.tidy();
    let shape = now(&tree);
    assert!(
        shape.contains("h[1 2*]"),
        "panes 1 and 2 were re-laid out: {shape}"
    );
}

#[test]
fn moving_the_only_pane_keeps_the_workspace_s_label() {
    let mut tree = opened(1);
    tree.set_layout(LayoutArg::Set(Layout::TabbedH));
    let root = some(tree.current_workspace(), "a workspace shows").root;
    tree.label_container(root, Some("mine".to_owned()));
    let note = tree.move_direction(Direction::Up);
    let ws = some(tree.current_workspace(), "a workspace shows");
    let con = some(tree.container(ws.root), "its root");
    assert_eq!(
        (note, con.layout, con.label.clone()),
        (
            // i3's `tree_move`: out of the tabs, the workspace made
            // to run that way (`ws_force_orientation`).
            Some(Note::Wrapped(
                ctm::What::Pane,
                Direction::Up,
                ctm::Axis::Vertical
            )),
            Layout::SplitV,
            Some("mine".to_owned())
        ),
        "shape now {}",
        now(&tree)
    );
}

#[test]
fn focus_does_not_leave_a_fullscreen_pane_for_a_hidden_one() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 2*!]");
    tree.focus_direction(Direction::Left);
    let full = tree.current_workspace().and_then(|ws| ws.fullscreen);
    assert!(
        full.is_none() || full == tree.focused(),
        "focus on a pane the fullscreen one hides: {}",
        now(&tree)
    );
}

#[test]
fn a_pane_opened_behind_a_fullscreen_one_leaves_it_the_focus() {
    // Opening a pane moved the focus to it, hidden behind the pane shown
    // fullscreen: keys went where nothing could be seen.
    let mut tree = opened(1);
    tree.fullscreen_toggle();
    open(&mut tree);
    assert_eq!(
        tree.focused().map(ctm::PaneId::get),
        Some(1),
        "{}",
        now(&tree)
    );
    assert_eq!(tree.check(), Ok(()));
    // Leaving fullscreen shows the new pane beside it, the focus kept.
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1* 2]");
}

#[test]
fn going_to_another_pane_on_purpose_leaves_fullscreen_to_show_it() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    let first = some(tree.tiled(1).first().copied(), "a first pane");
    assert!(tree.set_focus(first));
    assert_eq!(now(&tree), "h[1* 2]", "shown, not hidden behind pane 2");
}

#[test]
fn a_pane_sent_to_a_workspace_showing_one_fullscreen_goes_behind_it() {
    let mut tree = opened(1);
    tree.goto_workspace(2);
    open(&mut tree);
    open(&mut tree);
    tree.move_to_workspace(1);
    tree.goto_workspace(1);
    assert_eq!(tree.check(), Ok(()));
    tree.goto_workspace(2);
    tree.fullscreen_toggle();
    tree.goto_workspace(1);
    open(&mut tree);
    tree.move_to_workspace(2);
    assert_eq!(tree.check(), Ok(()), "{}", now(&tree));
}

#[test]
fn killing_a_container_focuses_its_neighbour_not_the_first_pane() {
    let mut tree = opened(3);
    tree.split(Layout::SplitV);
    open(&mut tree);
    tree.focus_parent();
    assert_eq!(now(&tree), "h[1 2 ^v[3 4*]]");
    tree.kill();
    assert_eq!(now(&tree), "h[1 2*]", "i3 focuses the sibling");
}

#[test]
fn a_floating_focus_on_another_workspace_is_kept() {
    let mut tree = opened(2);
    tree.goto_workspace(2);
    open(&mut tree);
    let float = tree.new_pane();
    tree.add_float(float, (10, 10, 30, 30));
    assert_eq!(tree.focused(), Some(float));
    tree.goto_workspace(1);
    tree.focus_direction(Direction::Left);
    tree.goto_workspace(2);
    assert_eq!(
        tree.focused(),
        Some(float),
        "workspace 2's floating focus was forgotten: {}",
        now(&tree)
    );
}

#[test]
fn floating_a_fullscreen_pane_keeps_it_fullscreen() {
    let mut tree = opened(2);
    tree.fullscreen_toggle();
    tree.toggle_floating();
    let full = tree.current_workspace().and_then(|ws| ws.fullscreen);
    assert_eq!(full, tree.focused(), "shape now {}", now(&tree));
}

#[test]
fn a_fullscreen_float_sent_to_a_workspace_is_shown_fullscreen_there() {
    // i3 keeps a window's fullscreen when it moves to a workspace, the
    // one there shown fullscreen before it ending: a floating pane sent
    // lost it, where a tiled one kept it.
    let mut tree = opened(1);
    tree.goto_workspace(2);
    open(&mut tree);
    tree.fullscreen_toggle();
    let theirs = tree.focused();
    tree.goto_workspace(1);
    open(&mut tree);
    tree.toggle_floating();
    tree.fullscreen_toggle();
    let float = some(tree.focused(), "the float");
    assert_eq!(
        tree.move_to_workspace(2),
        Some(Note::Sent(ctm::What::Pane, 2))
    );
    assert_eq!(tree.check(), Ok(()), "{}", now(&tree));
    let full = |tree: &Tree, n| tree.workspace(n).and_then(|ws| ws.fullscreen);
    assert_eq!(full(&tree, 1), None);
    assert_eq!(full(&tree, 2), Some(float), "{}", now(&tree));
    assert_ne!(theirs, Some(float));
    tree.goto_workspace(2);
    assert_eq!(tree.focused(), Some(float));
}

#[test]
fn resize_node_by_a_nan_step_keeps_the_weight_in_bounds() {
    let mut tree = opened(2);
    let leaf = some(tree.scope_node(), "a focused leaf");
    tree.resize_node(leaf, f32::NAN);
    assert_eq!(tree.check(), Ok(()));
}

#[test]
fn closing_a_popup_over_a_fullscreen_float_gives_it_the_focus_back() {
    // The popup took the floats' focus from the fullscreen float and
    // closing it left the focus on a tiled pane hidden behind it.
    let mut tree = opened(2);
    tree.toggle_floating();
    tree.fullscreen_toggle();
    let shown = tree.focused();
    let popup = tree.new_pane();
    tree.add_float(popup, (10, 10, 50, 50));
    assert_eq!(tree.focused(), Some(popup));
    tree.kill();
    assert_eq!(tree.focused(), shown, "{}", now(&tree));
    assert_eq!(tree.check(), Ok(()));
}

#[test]
fn a_pane_opened_behind_leaves_a_popup_over_fullscreen_the_focus() {
    // A pane an agent opened behind the fullscreen pane took the focus
    // from the popup over it: the popup vanished while still open.
    let mut tree = opened(1);
    tree.fullscreen_toggle();
    let shown = tree.focused();
    let popup = tree.new_pane();
    tree.add_float(popup, (10, 10, 50, 50));
    open(&mut tree);
    assert_eq!(tree.focused(), Some(popup), "{}", now(&tree));
    assert_eq!(tree.check(), Ok(()));
    tree.kill();
    assert_eq!(tree.focused(), shown, "{}", now(&tree));
}

#[test]
fn a_floating_pane_given_the_focus_is_raised_over_the_others() {
    let mut tree = opened(1);
    let under = tree.new_pane();
    tree.add_float(under, (10, 10, 30, 30));
    let over = tree.new_pane();
    tree.add_float(over, (10, 10, 30, 30));
    assert!(tree.set_focus(under));
    let order: Vec<_> = some(tree.workspace(1), "workspace 1")
        .floating
        .iter()
        .map(|float| float.pane)
        .collect();
    assert_eq!(order, [over, under], "the focused one drawn last, on top");
}

// Pass 33: the focus and fullscreen kept by node, not by index.

/// `open_saved_beside`) shifts it, and fullscreen is put back on a pane
/// the focus is no longer on.
#[test]
fn map_escape_after_a_pane_opened_before_the_fullscreen_one() {
    let mut tree = Tree::new();
    let a = open(&mut tree);
    let b = open(&mut tree);
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "h[1 2*!]");
    let origin = tree.focus_state();
    let leaf_a = tree.leaf(a).unwrap_or_else(|| panic!("a"));
    let c = tree.new_pane();
    assert!(tree.insert_pane_beside(leaf_a, c));
    assert_eq!(now(&tree), "h[1 3 2*!]");
    tree.restore_focus(&origin);
    let _ = b;
    assert_eq!(tree.check(), Ok(()), "{}", now(&tree));
}

#[test]
fn map_escape_through_the_manager() {
    let mut m = crate::support::manager();
    let first = m
        .open_saved("table", &serde_json::Value::Null)
        .unwrap_or_else(|| panic!("a"));
    let _second = m
        .open_saved("table", &serde_json::Value::Null)
        .unwrap_or_else(|| panic!("b"));
    let _ = m.command("fullscreen toggle");
    let before = now(m.tree());
    let _ = m.command("map");
    assert!(m.overlay_open(), "the map is open");
    let _ = m.open_saved_beside("table", &serde_json::Value::Null, first);
    let during = now(m.tree());
    crate::support::press(&mut m, "Escape");
    assert!(!m.overlay_open());
    assert_eq!(
        m.tree().check(),
        Ok(()),
        "{before} / {during} / {}",
        now(m.tree())
    );
}

/// The same with a pane before it ending (its program exited) while the
/// map is open.
#[test]
fn map_escape_after_a_pane_before_the_fullscreen_one_ended() {
    let mut m = crate::support::manager();
    let first = m
        .open_saved("table", &serde_json::Value::Null)
        .unwrap_or_else(|| panic!("a"));
    let _b = m
        .open_saved("table", &serde_json::Value::Null)
        .unwrap_or_else(|| panic!("b"));
    let _c = m
        .open_saved("table", &serde_json::Value::Null)
        .unwrap_or_else(|| panic!("c"));
    let _ = m.command("focus left");
    let _ = m.command("fullscreen toggle");
    let before = now(m.tree());
    let _ = m.command("map");
    assert!(m.overlay_open(), "the map is open");
    assert!(m.kill_pane(first));
    let during = now(m.tree());
    crate::support::press(&mut m, "Escape");
    let mut again = crate::support::manager();
    let restored = again
        .restore(m.state())
        .map(drop)
        .map_err(|e| e.to_string());
    assert_eq!(restored, Ok(()), "the session saved now reads back");
    assert_eq!(
        m.tree().check(),
        Ok(()),
        "{before} / {during} / {}",
        now(m.tree())
    );
}

/// Open refuses a fifth pane in eight columns; tiling a float again puts
/// A pane closed out of a one-pane tabbed container before the focused
/// child: tidy drops the emptied container and the root's focus index
/// is left as it was, now on the next child.
#[test]
fn an_emptied_container_before_the_focus_moves_the_focus() {
    let mut tree = Tree::new();
    let [a, b, c] = [tree.new_pane(), tree.new_pane(), tree.new_pane()];
    let shape = Shape::Container {
        layout: Layout::SplitV,
        parts: vec![
            (
                1.0,
                Shape::Container {
                    layout: Layout::TabbedH,
                    parts: vec![(1.0, Shape::pane(a))],
                    locked: false,
                    owns: ctm::ops::Owns::default(),
                },
            ),
            (1.0, Shape::pane(b)),
            (1.0, Shape::pane(c)),
        ],
        locked: false,
        owns: ctm::ops::Owns::default(),
    };
    tree.graft_workspace(1, Some(&shape), &[], "", None);
    assert!(tree.set_focus(b));
    assert_eq!(now(&tree), "v[t[1] 2* 3]");
    // Without fullscreen: the focus jumps to 3.
    let mut plain = tree.clone();
    plain.close_pane(a);
    assert_eq!(now(&plain), "v[2* 3]", "the focus stays on 2");
}

#[test]
fn an_emptied_container_before_the_fullscreen_pane_breaks_the_tree() {
    let mut tree = Tree::new();
    let [a, b, c] = [tree.new_pane(), tree.new_pane(), tree.new_pane()];
    let shape = Shape::Container {
        layout: Layout::SplitV,
        parts: vec![
            (
                1.0,
                Shape::Container {
                    layout: Layout::TabbedH,
                    parts: vec![(1.0, Shape::pane(a))],
                    locked: false,
                    owns: ctm::ops::Owns::default(),
                },
            ),
            (1.0, Shape::pane(b)),
            (1.0, Shape::pane(c)),
        ],
        locked: false,
        owns: ctm::ops::Owns::default(),
    };
    tree.graft_workspace(1, Some(&shape), &[], "", None);
    assert!(tree.set_focus(b));
    tree.fullscreen_toggle();
    assert_eq!(now(&tree), "v[t[1] 2*! 3]");
    tree.forget_pane(a);
    assert_eq!(tree.check(), Ok(()), "{}", now(&tree));
}

mod hiding {
    use std::borrow::Cow;
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::rc::Rc;

    use ctm::{Component, Components, Manager, PaneView};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use crate::shape::{now, shape};

    struct Hider(Rc<RefCell<BTreeSet<usize>>>, usize);

    impl Component for Hider {
        fn title(&self) -> Cow<'_, str> {
            Cow::Borrowed("Hider")
        }
        fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}
        fn hidden(&self) -> bool {
            self.0.borrow().contains(&self.1)
        }
    }

    struct Parts(Rc<RefCell<BTreeSet<usize>>>, usize);

    impl Components for Parts {
        fn names(&self) -> Vec<String> {
            vec!["hider".to_owned()]
        }
        fn default_name(&self) -> String {
            "hider".to_owned()
        }
        fn title(&self, _: &str) -> Option<String> {
            Some("Hider".to_owned())
        }
        fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
            self.1 += 1;
            Some(Box::new(Hider(Rc::clone(&self.0), self.1)))
        }
    }

    /// A tab stepping aside on a workspace not showing: the tab line's
    /// focus moves off its pane shown fullscreen.
    #[test]
    fn a_tab_stepping_aside_off_screen_leaves_fullscreen_without_focus() {
        let hidden = Rc::new(RefCell::new(BTreeSet::new()));
        let mut m = Manager::new(
            crate::support::i3_config(),
            Box::new(Parts(Rc::clone(&hidden), 0)),
        );
        crate::support::press(&mut m, "Return Return");
        let _ = m.command("layout tabbed");
        let _ = m.command("focus left");
        let _ = m.command("fullscreen toggle");
        assert_eq!(shape(m.tree(), 1), "h[t[1*! 2]]");
        crate::support::press(&mut m, "$mod+2 Return");
        // Pane 1 has nothing to show now; the screen is drawn.
        hidden.borrow_mut().insert(1);
        let _ = crate::support::terminal(&mut m, 40, 12);
        assert_eq!(
            m.tree().check(),
            Ok(()),
            "ws1 {} / ws2 {}",
            shape(m.tree(), 1),
            now(m.tree())
        );
    }
}

/// A program ending in a one-pane tab group left of the focused pane:
/// reap promises the focus stays, and it moves to the next pane.
#[test]
fn a_pane_ending_in_a_lone_tab_moves_the_focus() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "Return Return Return");
    let first = m.tree().panes()[0];
    assert!(m.focus_pane(first));
    let _ = m.command("split v");
    let _ = m.command("layout tabbed");
    let _ = m.command("focus right");
    assert_eq!(now(m.tree()), "h[t[1] 2* 3]");
    m.close_pane(first);
    assert_eq!(now(m.tree()), "h[2* 3]", "the focus kept on 2");
}
