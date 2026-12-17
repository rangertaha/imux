//! Every command keeps the tree's invariants, over random sequences.

use std::collections::BTreeSet;

use ctm::{Dimension, Direction, Layout, LayoutArg, Note, PaneId, Tree};
use proptest::prelude::*;

use crate::shape::{now, open};
use crate::support::{manager, press, terminal};

/// One command, as the manager would run it.
#[derive(Debug, Clone, Copy)]
enum Op {
    Open,
    Focus(Direction),
    Cycle(bool),
    Move(Direction),
    Parent,
    Child,
    Split(Layout),
    Layout(LayoutArg),
    Kill,
    Resize(Dimension, bool),
    Even,
    Float,
    ModeToggle,
    Fullscreen,
    Collapse,
    Expand,
    Workspace(u16),
    Send(u16),
    Lock,
}

fn direction() -> impl Strategy<Value = Direction> {
    prop::sample::select(Direction::ALL.to_vec())
}

fn layout() -> impl Strategy<Value = Layout> {
    prop::sample::select(Layout::ALL.to_vec())
}

fn op() -> impl Strategy<Value = Op> {
    let dimension = prop::sample::select(vec![Dimension::Width, Dimension::Height]);
    let layouts = prop_oneof![
        Just(LayoutArg::Default),
        Just(LayoutArg::ToggleSplit),
        layout().prop_map(LayoutArg::Set),
    ];
    prop_oneof![
        4 => Just(Op::Open),
        4 => direction().prop_map(Op::Focus),
        1 => any::<bool>().prop_map(Op::Cycle),
        6 => direction().prop_map(Op::Move),
        2 => Just(Op::Parent),
        1 => Just(Op::Child),
        2 => prop::sample::select(vec![Layout::SplitH, Layout::SplitV]).prop_map(Op::Split),
        2 => layouts.prop_map(Op::Layout),
        2 => Just(Op::Kill),
        1 => (dimension, any::<bool>()).prop_map(|(dimension, grow)| Op::Resize(dimension, grow)),
        1 => Just(Op::Even),
        1 => Just(Op::Float),
        1 => Just(Op::ModeToggle),
        1 => Just(Op::Fullscreen),
        1 => Just(Op::Collapse),
        1 => Just(Op::Expand),
        2 => (1..4u16).prop_map(Op::Workspace),
        2 => (1..4u16).prop_map(Op::Send),
        1 => Just(Op::Lock),
    ]
}

/// Runs `op`, keeping `panes` the set of panes that should exist.
fn run(tree: &mut Tree, panes: &mut BTreeSet<PaneId>, op: Op) {
    match op {
        Op::Open => {
            panes.insert(open(tree));
        }
        Op::Focus(dir) => drop(tree.focus_direction(dir)),
        Op::Cycle(forward) => drop(tree.focus_cycle(forward, true)),
        Op::Move(dir) => drop(tree.move_direction(dir)),
        Op::Parent => drop(tree.focus_parent()),
        Op::Child => drop(tree.focus_child()),
        Op::Split(layout) => drop(tree.split(layout)),
        Op::Layout(arg) => drop(tree.set_layout(arg)),
        Op::Kill => {
            if let Some(Note::Killed(gone, _)) = tree.kill() {
                for pane in gone {
                    panes.remove(&pane);
                }
            }
        }
        Op::Resize(dimension, grow) => drop(tree.resize(dimension, grow)),
        Op::Even => drop(tree.resize_even()),
        Op::Float => drop(tree.toggle_floating()),
        Op::ModeToggle => drop(tree.focus_mode_toggle()),
        Op::Fullscreen => tree.fullscreen_toggle(),
        Op::Collapse => drop(tree.collapse()),
        Op::Expand => drop(tree.expand()),
        Op::Workspace(n) => tree.goto_workspace(n),
        Op::Send(n) => drop(tree.move_to_workspace(n)),
        Op::Lock => lock(tree),
    }
    tree.tidy();
}

/// `lock` as the manager runs it: the group the focus is in freed, else
/// the container holding the focused tiled pane locked (never the root).
fn lock(tree: &mut Tree) {
    if let Some(lock) = tree.focused_lock() {
        tree.set_locked(lock, false);
        return;
    }
    let root = tree.workspace(tree.current()).map(|ws| ws.root);
    let parent = tree
        .focused()
        .filter(|pane| tree.float(*pane).is_none())
        .and_then(|pane| tree.leaf(pane))
        .and_then(|leaf| tree.parent(leaf));
    if let Some(parent) = parent.filter(|parent| Some(*parent) != root) {
        tree.set_locked(parent, true);
    }
}

proptest! {
    #[test]
    fn every_command_keeps_the_invariants(ops in prop::collection::vec(op(), 1..80)) {
        let mut tree = Tree::new();
        let mut panes = BTreeSet::new();
        for op in ops {
            run(&mut tree, &mut panes, op);
            prop_assert_eq!(tree.check(), Ok(()), "after {:?}: {}", op, now(&tree));
            prop_assert!(tree.is_minimal(), "after {:?}: {}", op, now(&tree));
            let found: BTreeSet<PaneId> = tree.panes().into_iter().collect();
            prop_assert_eq!(&found, &panes, "after {:?}", op);
            prop_assert_eq!(found.len(), tree.panes().len(), "a pane is listed twice");
        }
    }

    #[test]
    fn a_move_never_loses_the_focus(ops in prop::collection::vec(op(), 1..60), dir in direction()) {
        let mut tree = Tree::new();
        let mut panes = BTreeSet::new();
        for op in ops {
            run(&mut tree, &mut panes, op);
        }
        let before = (tree.focused(), tree.scope());
        tree.move_direction(dir);
        prop_assert_eq!(tree.focused(), before.0);
        // A container that went in a flatten (i3's tree_flatten) is
        // the scope no more; any other is still the one moved.
        let kept = match before.1 {
            Some(ctm::Focus::Node(node)) => tree.node(node).is_some(),
            _ => true,
        };
        if kept {
            prop_assert_eq!(tree.scope(), before.1, "the focused node is still the one moved");
        }
    }

    #[test]
    fn a_stored_tree_reads_back_valid(ops in prop::collection::vec(op(), 1..60)) {
        let mut tree = Tree::new();
        let mut panes = BTreeSet::new();
        for op in ops {
            run(&mut tree, &mut panes, op);
        }
        let text = serde_json::to_string(&tree).map_err(|err| TestCaseError::fail(err.to_string()))?;
        let back: Tree = serde_json::from_str(&text).map_err(|err| TestCaseError::fail(err.to_string()))?;
        prop_assert_eq!(back.check(), Ok(()));
        prop_assert_eq!(now(&back), now(&tree));
    }
}

/// Keys a person might press: every key the default config binds in its
/// default mode, and the plain keys the modes, the overlays and a
/// component read.
fn keys() -> Vec<String> {
    let config = crate::support::i3_config();
    let mut keys: Vec<String> = config
        .modes
        .get(ctm::DEFAULT_MODE)
        .into_iter()
        .flatten()
        .map(|(chord, _)| chord.to_string())
        .collect();
    let plain = [
        "h",
        "j",
        "k",
        "l",
        "a",
        "f",
        "g",
        "i",
        "o",
        "q",
        "s",
        "x",
        "y",
        "z",
        "1",
        "2",
        "3",
        "+",
        "-",
        "=",
        "Return",
        "Escape",
        "Tab",
        "Shift+Tab",
        "BackSpace",
        "Up",
        "Down",
        "Left",
        "Right",
        "Ctrl+u",
        "Ctrl+n",
        "Ctrl+p",
        "Shift+z",
        "$mod+o",
        "$mod+n",
        "$mod+Shift+Escape",
    ];
    keys.extend(plain.iter().map(|key| (*key).to_owned()));
    keys
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn no_run_of_keys_breaks_the_session_or_the_screen(
        pressed in prop::collection::vec(prop::sample::select(keys()), 1..120),
        size in prop::sample::select(vec![(80u16, 24u16), (40, 10), (12, 4), (3, 2)]),
    ) {
        let mut m = manager();
        m.start();
        for key in &pressed {
            press(&mut m, key);
            prop_assert_eq!(m.tree().check(), Ok(()), "after {}: {}", key, now(m.tree()));
            prop_assert!(m.state().check().is_ok(), "after {}: the panes are not the tree's", key);
            let _ = terminal(&mut m, size.0, size.1);
            // Every tiled pane at least its minimum (a cell inside, and
            // its top and right lines), or the focused pane alone; one
            // without the focus may be compact (`compact on`, the
            // default): a row, or a tile, never nothing.
            let area = ratatui::layout::Rect::new(0, 0, size.0, size.1);
            let shown = m.shown(area);
            let floating = m.tree().workspace(m.tree().current()).map_or(0, |ws| ws.floating.len());
            let tiled = &shown[..shown.len() - floating.min(shown.len())];
            let tiling_height = size.1.saturating_sub(2);
            if tiled.len() > 1 {
                let focused = m.tree().focused();
                for (pane, placed) in tiled {
                    let compact = focused != Some(*pane) && placed.width >= 1 && placed.height >= 1;
                    prop_assert!(
                        (placed.width >= 2 && placed.height >= 2) || tiling_height < 2 || compact,
                        "after {}: pane {} is {}x{}", key, pane, placed.width, placed.height
                    );
                }
            }
        }
        // A save reads the tree as the overlay open would leave it closed
        // (the map's browsing undone): compared closed.
        let state = m.state();
        while m.overlay_open() {
            press(&mut m, "Escape");
        }
        let mut again = manager();
        prop_assert!(again.restore(state).is_ok(), "the session reads back");
        prop_assert_eq!(now(again.tree()), now(m.tree()));
    }
}
