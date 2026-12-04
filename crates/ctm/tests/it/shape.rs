//! A tree written on one line, for a test to compare.
//!
//! `h[1 v[2 3*]]` is a horizontal split of pane 1 and a vertical split of
//! panes 2 and 3. The letter is the layout (`h`, `v`, `t` tabbed, `T` tabbed v, `s`
//! stacking); `*` follows the pane that has the focus; `^` precedes the
//! container that is the focused node; `~4` is pane 4, floating; `!`
//! follows the fullscreen pane.

use ctm::{Kind, Layout, NodeId, PaneId, Tree};

/// Workspace `n` of `tree`, on one line.
pub(crate) fn shape(tree: &Tree, n: u16) -> String {
    let Some(ws) = tree.workspace(n) else {
        return "(none)".to_owned();
    };
    let focused = (n == tree.current()).then(|| tree.focused()).flatten();
    let mut out = String::new();
    node(tree, ws.root, focused, ws.scope, ws.fullscreen, &mut out);
    for float in &ws.floating {
        out.push_str(" ~");
        out.push_str(&float.pane.to_string());
        if focused == Some(float.pane) {
            out.push('*');
        }
    }
    out
}

/// The workspace showing, on one line.
pub(crate) fn now(tree: &Tree) -> String {
    shape(tree, tree.current())
}

fn node(
    tree: &Tree,
    id: NodeId,
    focused: Option<PaneId>,
    scope: Option<NodeId>,
    full: Option<PaneId>,
    out: &mut String,
) {
    let Some(found) = tree.node(id) else {
        out.push('?');
        return;
    };
    match &found.kind {
        Kind::Pane(pane) => {
            out.push_str(&pane.to_string());
            if focused == Some(*pane) {
                out.push('*');
            }
            if full == Some(*pane) {
                out.push('!');
            }
        }
        Kind::Container(con) => {
            if scope == Some(id) {
                out.push('^');
            }
            out.push(match con.layout {
                Layout::SplitH => 'h',
                Layout::SplitV => 'v',
                Layout::TabbedH => 't',
                Layout::TabbedV => 'T',
                Layout::TabbedB => 'b',
                Layout::TabbedR => 'R',
                Layout::Stacking => 's',
                Layout::Cards => 'c',
                Layout::Carousel => 'r',
            });
            out.push('[');
            for (index, child) in con.children.iter().enumerate() {
                if index > 0 {
                    out.push(' ');
                }
                node(tree, *child, focused, scope, full, out);
            }
            out.push(']');
        }
    }
}

/// A tree with `count` panes opened one after the other on workspace 1.
pub(crate) fn opened(count: usize) -> Tree {
    let mut tree = Tree::new();
    for _ in 0..count {
        open(&mut tree);
    }
    tree
}

/// Opens one more pane, as `open` does.
pub(crate) fn open(tree: &mut Tree) -> PaneId {
    let pane = tree.new_pane();
    tree.insert_pane(pane);
    pane
}
