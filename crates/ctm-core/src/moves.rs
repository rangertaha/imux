//! Focus and moves by direction, as i3 does them.
//!
//! **Focus** goes up from the focused node to the nearest container that
//! runs along the direction and has a child that way, then down into that
//! child through each container's last focused child.
//!
//! **Move** acts on the focused node, a pane or a whole container:
//!
//! * a pane beside it in that direction swaps places with it;
//! * a container beside it takes it in: at the near end if the container
//!   runs the same way, after its focused child if it runs across;
//! * at the edge of its container it leaves it, landing beside it in the
//!   nearest ancestor that runs that way;
//! * with no such ancestor the workspace's root is wrapped in a new split
//!   around it, unless the root runs that way already, where it is at
//!   the edge of the workspace and stays.
//!
//! So a node goes down the tree by moving into a neighbour, and up by
//! moving past its container's edge.

use crate::note::{Note, What};
use crate::tree::{Direction, Layout, NodeId, Tree};

impl Tree {
    /// `focus left|right|up|down`: with a pane focused, the pane that
    /// way; with a container focused, its sibling that way, as a unit.
    pub fn focus_direction(&mut self, dir: Direction) -> Option<Note> {
        let pane = self.focused()?;
        if self.float(pane).is_some() {
            return Some(Note::FloatingHasFocus);
        }
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let scoped = self.scoped_container();
        let from = scoped.or_else(|| self.leaf(pane))?;
        let Some(target) = self.neighbour(from, dir) else {
            return Some(if scoped.is_some() {
                Note::NoNode
            } else {
                Note::NoPane(dir)
            });
        };
        if scoped.is_some() {
            self.focus_node(target);
            return Some(match self.pane_at(target) {
                Some(pane) => Note::ScopePane(pane),
                None => Note::ScopeContainer(target),
            });
        }
        let leaf = self.focused_leaf_under(target)?;
        self.set_focus(self.pane_at(leaf)?);
        None
    }

    /// The node beside `from` in direction `dir`: the sibling that way of
    /// `from` itself or, failing that, of the nearest container above it
    /// that runs along `dir` and has one.
    fn neighbour(&self, from: NodeId, dir: Direction) -> Option<NodeId> {
        let mut child = from;
        loop {
            let (parent, index) = self.place(child)?;
            let con = self.container(parent)?;
            if con.layout.axis() == dir.axis()
                && let Some(next) = step(index, dir)
                && let Some(target) = con.children.get(next)
            {
                return Some(*target);
            }
            child = parent;
        }
    }

    /// `focus next|prev`: the next tiled pane of the workspace in tree
    /// order, around the end.
    pub fn focus_cycle(&mut self, forward: bool) -> Option<Note> {
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let panes = self.tiled(self.current);
        let at = panes
            .iter()
            .position(|pane| Some(*pane) == self.focused())?;
        let len = panes.len();
        let next = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        self.set_focus(*panes.get(next)?);
        None
    }

    /// `move left|right|up|down`: moves the focused node, by the rules
    /// at the top of this file. A floating pane moves over the tiling
    /// instead.
    pub fn move_direction(&mut self, dir: Direction) -> Option<Note> {
        let pane = self.focused()?;
        if let Some(note) = self.float_move(dir) {
            return Some(note);
        }
        let node = self.scope_node()?;
        if let Some(note) = self.stays(node) {
            return Some(note);
        }
        let Some((parent, index)) = self.place(node) else {
            return Some(Note::RootDoesNotMove);
        };
        let what = if self.container(node).is_some() {
            What::Container
        } else {
            What::Pane
        };
        let done = self
            .move_beside(node, parent, index, dir, what)
            .or_else(|| self.move_out(node, parent, dir, what))
            .or_else(|| self.move_wrapping(node, parent, dir, what))?;
        if !matches!(done, Note::AtEdge(_)) {
            self.tidy();
            self.keep_scope(node, pane);
        }
        Some(done)
    }

    /// The node has a sibling that way: swap with a pane, or go into a
    /// container.
    fn move_beside(
        &mut self,
        node: NodeId,
        parent: NodeId,
        index: usize,
        dir: Direction,
        what: What,
    ) -> Option<Note> {
        let con = self.container(parent)?;
        if con.layout.axis() != dir.axis() {
            return None;
        }
        // The next sibling that way that keeps no place of its own: a
        // locked one is jumped over.
        let mut next = step(index, dir)?;
        while self.fixed(*con.children.get(next)?) {
            next = step(next, dir)?;
        }
        let beside = *con.children.get(next)?;
        let Some(into) = self.container(beside) else {
            self.con_mut(parent)?.children.swap(index, next);
            return Some(Note::Swapped(what, dir));
        };
        let layout = into.layout;
        let at = if layout.axis() == dir.axis() {
            if dir.forward() {
                0
            } else {
                into.children.len()
            }
        } else {
            into.focus.min(into.children.len().saturating_sub(1)) + 1
        };
        self.detach(node);
        self.set_weight(node, 1.0);
        self.attach(beside, at, node);
        Some(Note::MovedInto(what, dir, layout))
    }

    /// The node is at the edge of its container: it lands beside the
    /// branch it was in, in the nearest ancestor that runs that way.
    fn move_out(
        &mut self,
        node: NodeId,
        parent: NodeId,
        dir: Direction,
        what: What,
    ) -> Option<Note> {
        let mut branch = parent;
        loop {
            let (above, index) = self.place(branch)?;
            if self.container(above)?.layout.axis() == dir.axis() {
                self.detach(node);
                self.set_weight(node, 1.0);
                // Detaching may have shifted nothing: `node` was under
                // `branch`, not beside it.
                self.attach(above, if dir.forward() { index + 1 } else { index }, node);
                return Some(Note::MovedOut(what, dir));
            }
            branch = above;
        }
    }

    /// No container above the node runs that way: the node is at the edge
    /// of the workspace if the root does, else the root is wrapped in a
    /// new split around it.
    fn move_wrapping(
        &mut self,
        node: NodeId,
        parent: NodeId,
        dir: Direction,
        what: What,
    ) -> Option<Note> {
        let n = self.current;
        let root = self.workspace(n)?.root;
        // At the workspace's edge with nowhere to go: the root already
        // runs that way, or the node is its only child (i3: already
        // topmost), so nothing moves and the root keeps its layout.
        if parent == root
            && (self.container(root)?.layout.axis() == dir.axis()
                || self.container(root)?.children.len() == 1)
        {
            return Some(Note::AtEdge(dir));
        }
        self.detach(node);
        self.set_weight(node, 1.0);
        let wrap = self.new_container(Layout::split(dir.axis()), None);
        let order = if dir.forward() {
            [root, node]
        } else {
            [node, root]
        };
        for (index, child) in order.into_iter().enumerate() {
            self.attach(wrap, index, child);
        }
        self.ws_mut(n)?.root = wrap;
        Some(Note::Wrapped(what, dir, dir.axis()))
    }

    /// Gathers `panes` to the focused tiled pane as a deck of cards: its
    /// container when that is a deck, else a new deck in its place, each
    /// pane brought from wherever it is (a floating one tiled) to the
    /// deck's end, the focus staying. Whether it was done: not with the
    /// focus on a floating pane, nor with nothing to bring.
    pub fn gather(&mut self, panes: &[crate::tree::PaneId]) -> bool {
        let Some(focused) = self.focused() else {
            return false;
        };
        let Some(leaf) = self.leaf(focused) else {
            return false;
        };
        let Some((parent, index)) = self.place(leaf) else {
            return false;
        };
        // Nor made a deck inside a locked group: laid out as it is.
        if self.lock_of(leaf).is_some() {
            return false;
        }
        // A pane locked in its place is not brought: it stays.
        let bring: Vec<crate::tree::PaneId> = panes
            .iter()
            .copied()
            .filter(|pane| *pane != focused)
            .filter(|pane| {
                self.leaf(*pane)
                    .is_none_or(|node| self.stays(node).is_none())
            })
            .collect();
        if bring.is_empty() {
            return false;
        }
        let deck = if self
            .container(parent)
            .is_some_and(|con| con.layout == crate::tree::Layout::Cards)
        {
            parent
        } else {
            let weight = self.node(leaf).map_or(1.0, |node| node.weight);
            let deck = self.new_container(crate::tree::Layout::Cards, None);
            self.detach(leaf);
            self.attach(parent, index, deck);
            self.set_weight(deck, weight);
            self.set_weight(leaf, 1.0);
            self.attach(deck, 0, leaf);
            deck
        };
        for pane in bring {
            let node = if let Some(node) = self.leaf(pane) {
                self.detach(node);
                node
            } else if let Some((n, _)) = self.float(pane) {
                if let Some(ws) = self.ws_mut(n) {
                    ws.floating.retain(|float| float.pane != pane);
                    if ws.float_focus == Some(pane) {
                        ws.float_focus = None;
                    }
                }
                self.new_leaf(pane)
            } else {
                continue;
            };
            self.set_weight(node, 1.0);
            self.attach(deck, usize::MAX, node);
        }
        self.tidy();
        self.set_focus(focused);
        true
    }

    /// Why node `node` may not be taken from its place by anything (a
    /// move in a direction or to a workspace, floating it, a gather): a
    /// pane locked in its place stays there, and so does what is inside a
    /// locked group (the group itself moves, as one). The one gate they
    /// all ask.
    pub(crate) fn stays(&self, node: NodeId) -> Option<Note> {
        if self
            .pane_at(node)
            .is_some_and(|pane| self.pane_locked(pane))
        {
            return Some(Note::PaneLocked);
        }
        self.lock_of(node)
            .is_some_and(|lock| lock != node)
            .then_some(Note::InLockedGroup)
    }

    /// `move container to workspace N`: sends the focused node, a tiled
    /// pane or a container, to the end of workspace `n`'s root, a
    /// floating pane to float there where it floats here. Focus stays on
    /// this workspace.
    pub fn move_to_workspace(&mut self, n: u16) -> Option<Note> {
        let pane = self.focused()?;
        if let Some((from, float)) = self.float(pane).map(|(from, float)| (from, *float)) {
            if n == from {
                return Some(Note::AlreadyOn(n));
            }
            if let Some(ws) = self.ws_mut(from) {
                ws.floating.retain(|float| float.pane != pane);
                if ws.float_focus == Some(pane) {
                    ws.float_focus = None;
                }
            }
            self.ensure_workspace(n);
            if let Some(ws) = self.ws_mut(n) {
                ws.floating.push(float);
                // Focused there, unless a pane there is shown fullscreen.
                if ws.fullscreen.is_none() {
                    ws.float_focus = Some(pane);
                }
            }
            self.tidy();
            return Some(Note::Sent(What::Pane, n));
        }
        let Some(node) = self
            .scope_node()
            .filter(|node| self.parent(*node).is_some())
        else {
            return Some(Note::CannotSend);
        };
        if n == self.current {
            return Some(Note::AlreadyOn(n));
        }
        if let Some(note) = self.stays(node) {
            return Some(note);
        }
        let what = if self.container(node).is_some() {
            What::Container
        } else {
            What::Pane
        };
        let root = self.ensure_workspace(n);
        self.detach(node);
        self.set_weight(node, 1.0);
        self.attach(root, usize::MAX, node);
        // Focused there, unless a pane there is shown fullscreen: that
        // one keeps the focus, what came put behind it.
        let shown = self.workspace(n).is_some_and(|ws| ws.fullscreen.is_some());
        if !shown && let Some(con) = self.con_mut(root) {
            con.focus = con.children.len().saturating_sub(1);
        }
        if let Some(ws) = self.ws_mut(self.current) {
            ws.scope = None;
        }
        self.tidy();
        Some(Note::Sent(what, n))
    }
}

/// The index one step from `index` in direction `dir`, when there can be
/// one.
const fn step(index: usize, dir: Direction) -> Option<usize> {
    if dir.forward() {
        index.checked_add(1)
    } else {
        index.checked_sub(1)
    }
}
