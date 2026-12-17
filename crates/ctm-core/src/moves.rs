//! Focus and moves by direction, as i3 does them (i3's `tree.c` and
//! `move.c`, the workspace's root standing for i3's workspace).
//!
//! **Focus** (`get_tree_next`) goes up from the focused node to the
//! nearest container that runs along the direction and has a child that
//! way, then down into that child through each container's last focused
//! child, to a pane. Past the edge it wraps (i3's `focus_wrapping yes`):
//! to the far end of the innermost container running that way; with
//! `focus_wrapping no` (imux's default) it stays. On a
//! floating pane left and right go round the floating panes.
//!
//! **Move** (`tree_move`) acts on the focused node, a pane or a whole
//! container:
//!
//! * a pane beside it in that direction swaps places with it;
//! * a container beside it takes it in, down to its deepest edge
//!   (`con_descend_direction`): the near end of what runs that way, the
//!   focused child of what runs across;
//! * at the edge of its container it leaves it, landing beside the
//!   branch it was in, in the nearest ancestor that runs that way (or in
//!   the branch beside that one, as above);
//! * with no such ancestor the workspace's children go into a container
//!   of their own and the workspace runs that way
//!   (`ws_force_orientation`);
//! * the workspace's only child, or the only child of one, stays.

use crate::note::{Note, What};
use crate::tree::{Axis, Direction, NodeId, PaneId, Tree};

impl Tree {
    /// `focus left|right|up|down`: the pane that way, from the focused
    /// node (a container focused lands on a pane too).
    pub fn focus_direction(&mut self, dir: Direction) -> Option<Note> {
        self.focus_toward(dir, true)
    }

    /// `focus left|right|up|down`, wrapping past the edge (`wrap`, i3's
    /// `focus_wrapping yes`) or staying there, the way said.
    pub fn focus_toward(&mut self, dir: Direction, wrap: bool) -> Option<Note> {
        let pane = self.focused()?;
        if let Some((n, _)) = self.float(pane) {
            return self.focus_float_beside(n, pane, dir);
        }
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let from = self.scope_node()?;
        let Some(target) = self
            .tree_next(from, dir)
            .filter(|_| wrap || !self.at_edge(dir))
        else {
            return Some(Note::NoPane(dir));
        };
        let leaf = self.focused_leaf_under(target)?;
        self.set_focus(self.pane_at(leaf)?);
        None
    }

    /// Whether the focused node is at the workspace's edge toward `dir`:
    /// tiled, and no container above it runs that way with a child past
    /// it, so `focus dir` finds no pane there (it wraps, or stays).
    #[must_use]
    pub fn at_edge(&self, dir: Direction) -> bool {
        let Some(pane) = self.focused() else {
            return false;
        };
        if self.float(pane).is_some()
            || self
                .workspace(self.current)
                .is_none_or(|ws| ws.fullscreen.is_some())
        {
            return false;
        }
        let Some(mut child) = self.scope_node() else {
            return false;
        };
        while let Some((parent, index)) = self.place(child) {
            if let Some(con) = self.container(parent)
                && con.children.len() > 1
                && con.layout.axis() == dir.axis()
                && step(index, dir).is_some_and(|at| at < con.children.len())
            {
                return false;
            }
            child = parent;
        }
        true
    }

    /// i3's `get_tree_next`: the node beside `from` in direction `dir`,
    /// the sibling that way of `from` or of the nearest container above
    /// it that runs along `dir`; past the edge, the far end of the
    /// innermost container running that way.
    fn tree_next(&self, from: NodeId, dir: Direction) -> Option<NodeId> {
        let mut wrap = None;
        let mut child = from;
        while let Some((parent, index)) = self.place(child) {
            let con = self.container(parent)?;
            if con.children.len() > 1 && con.layout.axis() == dir.axis() {
                if let Some(next) = step(index, dir).and_then(|at| con.children.get(at)) {
                    return Some(*next);
                }
                if wrap.is_none() {
                    wrap = if dir.forward() {
                        con.children.first().copied()
                    } else {
                        con.children.last().copied()
                    };
                }
            }
            child = parent;
        }
        wrap
    }

    /// Focus left or right from floating pane `pane` on workspace `n`:
    /// the floating pane before or after it, around the end (up and down
    /// change nothing, as in i3). Floating panes go in the order they
    /// were made, not the order they are drawn in (focus raises one).
    fn focus_float_beside(&mut self, n: u16, pane: PaneId, dir: Direction) -> Option<Note> {
        if dir.axis() != Axis::Horizontal {
            return Some(Note::FloatingHasFocus);
        }
        let mut order: Vec<PaneId> = self
            .workspace(n)?
            .floating
            .iter()
            .map(|float| float.pane)
            .collect();
        order.sort_unstable();
        let at = order.iter().position(|p| *p == pane)?;
        let len = order.len();
        let next = if dir.forward() {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        // The only one: it keeps the focus, the way back to the tiling
        // named.
        if next == at {
            return Some(Note::FloatingHasFocus);
        }
        self.set_focus(order[next]);
        None
    }

    /// `focus next|prev`: `focus right|down` (`left|up`) as the focused
    /// node's container runs, as i3 does, wrapping past the edge only
    /// with `wrap` (`focus_wrapping`), as the directions do.
    pub fn focus_cycle(&mut self, forward: bool, wrap: bool) -> Option<Note> {
        let axis = self
            .scope_node()
            .and_then(|node| self.parent(node))
            .and_then(|parent| self.container(parent))
            .map_or(Axis::Horizontal, |con| con.layout.axis());
        let dir = match (axis, forward) {
            (Axis::Horizontal, true) => Direction::Right,
            (Axis::Horizontal, false) => Direction::Left,
            (Axis::Vertical, true) => Direction::Down,
            (Axis::Vertical, false) => Direction::Up,
        };
        self.focus_toward(dir, wrap)
    }

    /// `focus pane next|prev`: the next tiled pane of the workspace in
    /// tree order, around the end (imux's own, beside i3's).
    pub fn focus_pane_cycle(&mut self, forward: bool) -> Option<Note> {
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
    /// instead; the pane shown fullscreen stays.
    pub fn move_direction(&mut self, dir: Direction) -> Option<Note> {
        let pane = self.focused()?;
        if let Some(note) = self.float_move(dir) {
            return Some(note);
        }
        let node = self.scope_node()?;
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        if let Some(note) = self.stays(node) {
            return Some(note);
        }
        let Some(parent) = self.parent(node) else {
            return Some(Note::RootDoesNotMove);
        };
        let what = if self.container(node).is_some() {
            What::Container
        } else {
            What::Pane
        };
        let done = self.tree_move(node, parent, dir, what)?;
        if !matches!(done, Note::AtEdge(_)) {
            self.tidy();
            self.keep_scope(node, pane);
        }
        Some(done)
    }

    /// i3's `tree_move` of node `node`, a child of `parent`.
    fn tree_move(
        &mut self,
        node: NodeId,
        parent: NodeId,
        dir: Direction,
        what: What,
    ) -> Option<Note> {
        let root = self.workspace(self.current)?.root;
        let axis = dir.axis();
        if parent == root && self.container(root)?.children.len() == 1 {
            return Some(Note::AtEdge(dir));
        }
        let mut forced = false;
        let mut same = self.parent_along(node, axis);
        let same = loop {
            let found = if let Some(found) = same {
                found
            } else {
                self.force_axis(root, axis)?;
                forced = true;
                self.parent_along(node, axis)?
            };
            let (at_parent, index) = self.place(node)?;
            if found != at_parent {
                break found;
            }
            // The move is within its container: a sibling that way (one
            // locked in its place jumped over) is swapped with, or gone
            // into.
            let con = self.container(at_parent)?;
            let mut next = step(index, dir);
            while let Some(at) = next
                && con.children.get(at).is_some_and(|child| self.fixed(*child))
            {
                next = step(at, dir);
            }
            if let Some(beside) = next.and_then(|at| con.children.get(at).copied()) {
                if self.container(beside).is_some() && !self.fixed(beside) {
                    return self.move_into(node, beside, dir, what);
                }
                self.con_mut(at_parent)?.children.swap(index, next?);
                return Some(Note::Swapped(what, dir));
            }
            if at_parent == root {
                return Some(Note::AtEdge(dir));
            }
            same = self.parent_along(at_parent, axis);
            if let Some(found) = same {
                break found;
            }
        };
        // Out of its container: beside the branch it was in, in `same`.
        let mut above = node;
        while self.parent(above) != Some(same) {
            above = self.parent(above)?;
        }
        let (_, index) = self.place(above)?;
        let next = step(index, dir).and_then(|at| self.container(same)?.children.get(at).copied());
        if let Some(next) = next
            && self.container(next).is_some()
            && !self.fixed(next)
        {
            return self.move_into(node, next, dir, what);
        }
        let parent = self.parent(node)?;
        if next.is_none()
            && self.parent(parent) == Some(root)
            && self.container(parent)?.children.len() == 1
        {
            return Some(Note::AtEdge(dir));
        }
        self.insert_beside(node, above, !dir.forward());
        Some(if forced {
            Note::Wrapped(what, dir, axis)
        } else {
            Note::MovedOut(what, dir)
        })
    }

    /// Node `node` moved into branch `branch`, beside its deepest node
    /// that way (i3's `con_descend_direction`): before it when its
    /// container runs that way and the move goes right or down, else
    /// after it.
    fn move_into(
        &mut self,
        node: NodeId,
        branch: NodeId,
        dir: Direction,
        what: What,
    ) -> Option<Note> {
        let target = self.descend_direction(branch, dir);
        let layout = self.container(self.parent(target)?)?.layout;
        let before = layout.axis() == dir.axis() && dir.forward();
        self.insert_beside(node, target, before);
        Some(Note::MovedInto(what, dir, layout))
    }

    /// i3's `con_descend_direction`: from node `id` down to the node at
    /// its edge facing a move coming in going `dir`: the first or last
    /// child of what runs that way, the focused child of what runs
    /// across. A locked group is not gone into.
    fn descend_direction(&self, id: NodeId, dir: Direction) -> NodeId {
        let mut at = id;
        loop {
            let Some(con) = self.container(at) else {
                return at;
            };
            if con.children.is_empty() || (at != id && con.locked) {
                return at;
            }
            let next = if con.layout.axis() == dir.axis() {
                if dir.forward() {
                    con.children.first()
                } else {
                    con.children.last()
                }
            } else {
                con.children.get(con.focus)
            };
            match next {
                Some(next) => at = *next,
                None => return at,
            }
        }
    }

    /// i3's `insert_con_into`: node `node` taken from its place and put
    /// beside node `target`, before it when `before`.
    fn insert_beside(&mut self, node: NodeId, target: NodeId, before: bool) {
        self.detach(node);
        self.set_weight(node, 1.0);
        if let Some((parent, index)) = self.place(target) {
            self.attach(parent, if before { index } else { index + 1 }, node);
        }
    }

    /// i3's `con_parent_with_orientation`: the nearest container above
    /// node `id` that runs along `axis`.
    fn parent_along(&self, id: NodeId, axis: Axis) -> Option<NodeId> {
        self.ancestors(id).into_iter().find(|above| {
            self.container(*above)
                .is_some_and(|con| con.layout.axis() == axis)
        })
    }

    /// i3's `ws_force_orientation`: root `root`'s children go into a
    /// container of its layout, and the root runs along `axis`.
    fn force_axis(&mut self, root: NodeId, axis: Axis) -> Option<()> {
        self.encapsulate(root)?;
        self.con_mut(root)?.layout = crate::tree::Layout::split(axis);
        Some(())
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
    #[must_use]
    pub fn stays(&self, node: NodeId) -> Option<Note> {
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
    /// pane or a container, to workspace `n`, after the pane focused
    /// there (i3's `con_move_to_workspace`: into its container, after it;
    /// into the root of an empty one), a floating pane to float there
    /// where it floats here. The workspace itself focused sends its whole
    /// tiling, in a container, and its floating panes. The node keeps
    /// being shown fullscreen there; the focus stays on this workspace.
    pub fn move_to_workspace(&mut self, n: u16) -> Option<Note> {
        let pane = self.focused()?;
        if let Some((from, _)) = self.float(pane) {
            if n == from {
                return Some(Note::AlreadyOn(n));
            }
            self.send_float(pane, n);
            self.tidy();
            return Some(Note::Sent(What::Pane, n));
        }
        let Some(mut node) = self.scope_node() else {
            return Some(Note::CannotSend);
        };
        if n == self.current {
            return Some(Note::AlreadyOn(n));
        }
        if let Some(note) = self.stays(node) {
            return Some(note);
        }
        let from = self.current;
        if self.parent(node).is_none() {
            // The workspace: its floats go, and its tiling in one
            // container (none: nothing more).
            let floats: Vec<PaneId> = self
                .workspace(from)?
                .floating
                .iter()
                .map(|float| float.pane)
                .collect();
            for float in floats {
                self.send_float(float, n);
            }
            if self.container(node)?.children.is_empty() {
                self.tidy();
                return Some(Note::Sent(What::Container, n));
            }
            self.encapsulate(node)?;
            node = *self.container(node)?.children.first()?;
        }
        let what = if self.container(node).is_some() {
            What::Container
        } else {
            What::Pane
        };
        let fullscreen = self
            .workspace(from)
            .and_then(|ws| ws.fullscreen)
            .filter(|shown| self.panes_under(node).contains(shown));
        let root = self.ensure_workspace(n);
        let beside = self
            .focused_tiled(n)
            .and_then(|there| self.leaf(there))
            .map(|leaf| self.outside_lock(leaf))
            .and_then(|leaf| self.place(leaf));
        self.detach(node);
        self.set_weight(node, 1.0);
        match beside {
            Some((parent, index)) => self.attach(parent, index + 1, node),
            None => self.attach_to_root(n, root, usize::MAX, node),
        }
        // Focused there, unless a pane there is shown fullscreen: that
        // one keeps the focus, what came put behind it. A node shown
        // fullscreen here is shown so there, in its place.
        let shown = self.workspace(n).is_some_and(|ws| ws.fullscreen.is_some());
        if (fullscreen.is_some() || !shown)
            && let Some(leaf) = self.focused_leaf_under(node)
        {
            self.point_at(leaf);
            if let Some(ws) = self.ws_mut(n) {
                ws.float_focus = None;
                ws.scope = None;
                if fullscreen.is_some() {
                    ws.fullscreen = fullscreen;
                }
            }
        }
        if let Some(ws) = self.ws_mut(from) {
            ws.scope = None;
            if fullscreen.is_some() {
                ws.fullscreen = None;
            }
        }
        self.tidy();
        Some(Note::Sent(what, n))
    }

    /// Floating pane `pane` sent to float over workspace `n`, where it
    /// floats now: focused there, unless a pane there is shown
    /// fullscreen. Shown fullscreen here, it is shown so there, focused,
    /// over what was (i3's `con_move_to_workspace` keeps a window's
    /// fullscreen, the target's own fullscreen ended), as a tiled node
    /// sent is.
    fn send_float(&mut self, pane: PaneId, n: u16) {
        let Some((from, float)) = self.float(pane).map(|(from, float)| (from, *float)) else {
            return;
        };
        let mut fullscreen = false;
        if let Some(ws) = self.ws_mut(from) {
            ws.floating.retain(|float| float.pane != pane);
            if ws.fullscreen == Some(pane) {
                ws.fullscreen = None;
                fullscreen = true;
            }
        }
        self.ensure_workspace(n);
        if let Some(ws) = self.ws_mut(n) {
            ws.floating.push(float);
            if fullscreen {
                ws.fullscreen = Some(pane);
                ws.scope = None;
            }
            if ws.fullscreen.is_none() || fullscreen {
                ws.float_focus = Some(pane);
            }
        }
    }

    /// Puts node `node` in root `root` of workspace `n` at `index`: a
    /// pane alone in a container of the workspace's layout when it has
    /// one (i3's `workspace_attach_to`: `layout tabbed` on it empty).
    pub(crate) fn attach_to_root(&mut self, n: u16, root: NodeId, index: usize, node: NodeId) {
        let layout = self.workspace(n).and_then(|ws| ws.layout);
        match layout {
            Some(layout) if self.pane_at(node).is_some() => {
                let con = self.new_container(layout, None);
                self.attach(root, index, con);
                self.attach(con, 0, node);
            }
            _ => self.attach(root, index, node),
        }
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
