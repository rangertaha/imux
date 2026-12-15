//! The tree's other commands: opening and closing, split, layout,
//! resize, fullscreen, folding, and going to a workspace.

use crate::note::{Note, Resized};
use crate::tree::{Axis, Direction, Float, Kind, Layout, NodeId, PaneId, Tree};

/// What `layout` is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayoutArg {
    /// `layout default`: a tabbed or stacking container goes back to the
    /// split it had; a split stays.
    Default,
    /// `layout toggle split`: a split flips between horizontal and
    /// vertical; a tabbed or stacking container goes back to its split.
    ToggleSplit,
    /// `layout splith`, `splitv`, `tabbed`, `stacking`: that layout.
    Set(Layout),
}

/// The dimension a resize changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dimension {
    /// The width.
    Width,
    /// The height.
    Height,
}

/// A subtree to place: panes, made already, in splits and tabs.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    /// A pane, and whether it is locked in its place (`lock`): its lock
    /// goes where it goes (undone, cut and put, saved).
    Pane {
        /// The pane.
        pane: PaneId,
        /// Whether it is locked.
        locked: bool,
    },
    /// A container of `layout`, its parts with their shares.
    Container {
        /// Its layout.
        layout: Layout,
        /// Its parts, each with its share.
        parts: Vec<(f32, Shape)>,
        /// Whether it is locked: it moves and closes as one.
        locked: bool,
        /// The rest a container owns (its label, its split before tabs,
        /// the child it shows): carried wherever the shape goes.
        owns: Owns,
    },
}

/// Where a floating pane sits: x, y, width, height.
pub type FloatAt = (u16, u16, u16, u16);

/// What a container owns beside its layout, parts and lock: kept by a
/// [`Shape`] so a container undone, put or added comes back whole.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Owns {
    /// Its label.
    pub label: Option<String>,
    /// The split it had before it became tabbed or stacking.
    pub last_split: Option<Layout>,
    /// The child it last focused (the one its tabs show).
    pub focus: usize,
}

impl Owns {
    /// What container `con` owns.
    #[must_use]
    pub fn of(con: &crate::tree::Container) -> Self {
        Self {
            label: con.label.clone(),
            last_split: con.last_split,
            focus: con.focus,
        }
    }
}

impl Shape {
    /// Pane `pane`, not locked.
    #[must_use]
    pub const fn pane(pane: PaneId) -> Self {
        Self::Pane {
            pane,
            locked: false,
        }
    }

    /// Its first pane.
    #[must_use]
    pub fn first(&self) -> Option<PaneId> {
        match self {
            Self::Pane { pane, .. } => Some(*pane),
            Self::Container { parts, .. } => parts.first().and_then(|(_, part)| part.first()),
        }
    }

    /// Its panes, in order.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            Self::Pane { pane, .. } => vec![*pane],
            Self::Container { parts, .. } => {
                parts.iter().flat_map(|(_, part)| part.panes()).collect()
            }
        }
    }

    /// The same shape with each pane `to` gives in place of the pane, a
    /// pane `to` gives none for left out, and a container left with no
    /// part with it: none when no pane is left.
    #[must_use]
    pub fn map(&self, to: &mut impl FnMut(PaneId) -> Option<PaneId>) -> Option<Self> {
        match self {
            Self::Pane { pane, locked } => to(*pane).map(|pane| Self::Pane {
                pane,
                locked: *locked,
            }),
            Self::Container {
                layout,
                parts,
                locked,
                owns,
            } => {
                // The child shown stays the one shown: counted among the
                // parts kept (the next kept when it went).
                let mut focus = 0;
                let mut kept = Vec::new();
                for (at, (share, part)) in parts.iter().enumerate() {
                    if at == owns.focus {
                        focus = kept.len();
                    }
                    if let Some(part) = part.map(to) {
                        kept.push((*share, part));
                    }
                }
                (!kept.is_empty()).then(|| Self::Container {
                    layout: *layout,
                    owns: Owns {
                        focus: focus.min(kept.len() - 1),
                        ..owns.clone()
                    },
                    parts: kept,
                    locked: *locked,
                })
            }
        }
    }
}

/// Where a node sat, to put one like it back there (`undo`): its shape,
/// its workspace, its place by the panes beside it (each [`Beside`], the
/// one before it first), its weight, whether it sat inside a locked
/// group, or where it floated.
#[derive(Debug, Clone, PartialEq)]
pub struct Spot {
    /// What was there.
    pub shape: Shape,
    /// On which workspace.
    pub workspace: u16,
    beside: Vec<Beside>,
    weight: f32,
    locked: bool,
    float: Option<Float>,
}

/// A sibling of a node: a pane under it, how far that pane's node is
/// below the sibling, whether the node came before the sibling, and the
/// layout they shared when it was the sibling's only other (made again
/// beside it should that container have gone in a flatten since).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Beside {
    pane: PaneId,
    up: usize,
    before: bool,
    pair: Option<Layout>,
    /// The container they shared: still theirs, the node goes back into
    /// it as it was.
    shared: NodeId,
    /// Whether that container was its workspace's root: one that was not,
    /// flattened into the root since, is made again inside it, the
    /// root's own split kept.
    shared_root: bool,
}

impl Spot {
    /// The spot with its shape kept to the panes `keep` lets through
    /// (none when no pane is left).
    #[must_use]
    pub fn keeping(&self, keep: &mut impl FnMut(PaneId) -> bool) -> Option<Self> {
        let shape = self.shape.map(&mut |pane| keep(pane).then_some(pane))?;
        Some(Self {
            shape,
            ..self.clone()
        })
    }
}

impl Tree {
    /// How much of its container one `resize` gives a node: i3's
    /// default `10 ppt`.
    const RESIZE_STEP: f32 = 0.1;
    /// The least share of its container a resize leaves a node.
    const LEAST_SHARE: f32 = 0.02;

    /// Puts a new pane in the tiling of the workspace showing and gives
    /// it the focus, where i3's `tree_open_con` opens a window: in the
    /// focused node's container, after its focused child (beside a
    /// focused container, not inside it; with the workspace focused,
    /// after its focused child; with a floating pane focused, after the
    /// focused tiled pane), alone in a container of the workspace's
    /// layout when it opens on the workspace and that has one. Never into
    /// a locked group: beside it (every caller, a float tiled again too,
    /// gets this one rule).
    pub fn insert_pane(&mut self, pane: PaneId) {
        let n = self.current;
        let leaf = self.new_leaf(pane);
        let root = self.ensure_workspace(n);
        let node = self
            .scope_node()
            .or_else(|| self.focused_tiled(n).and_then(|focused| self.leaf(focused)));
        let mut parent = node.map_or(root, |node| self.parent(node).unwrap_or(node));
        if let Some(lock) = self.lock_of(parent) {
            parent = self.parent(lock).unwrap_or(root);
        }
        let index = self
            .container(parent)
            .filter(|con| !con.children.is_empty())
            .map_or(usize::MAX, |con| con.focus.min(con.children.len() - 1) + 1);
        if parent == root {
            self.attach_to_root(n, root, index, leaf);
        } else {
            self.attach(parent, index, leaf);
        }
        self.focus_new(pane);
    }

    /// Gives new pane `pane` the focus, unless a pane of the workspace
    /// showing is fullscreen: that one keeps it, the new pane behind it,
    /// beside it once fullscreen ends.
    fn focus_new(&mut self, pane: PaneId) {
        let shown = self
            .workspace(self.current)
            .and_then(|ws| ws.fullscreen)
            .filter(|shown| *shown != pane);
        // A float over the fullscreen pane (a popup) keeps the focus too.
        let over = self
            .workspace(self.current)
            .and_then(|ws| ws.float_focus)
            .filter(|_| shown.is_some());
        self.set_focus(pane);
        if let Some(shown) = shown {
            self.set_focus(shown);
            if let Some(over) = over {
                self.set_focus(over);
            }
            if let Some(ws) = self.ws_mut(self.current) {
                ws.fullscreen = Some(shown);
            }
        }
    }

    /// Puts a new pane toward `toward` of the focused pane and gives it
    /// the focus: a pop-out. Before or after it in a split that runs that
    /// way, else the focused pane wrapped in a split that does, the new
    /// pane on that side.
    pub fn insert_pane_toward(&mut self, pane: PaneId, toward: Direction) {
        let leaf = self.new_leaf(pane);
        self.insert_node_toward(leaf, toward);
        self.focus_new(pane);
    }

    /// Builds `shape` and puts it beside the focused pane toward
    /// `toward`, as a pane is put; its first pane takes the focus. Gives
    /// its top node.
    pub fn insert_shape_toward(&mut self, shape: &Shape, toward: Direction) -> NodeId {
        let top = self.build(shape);
        self.insert_node_toward(top, toward);
        if let Some(first) = shape.first() {
            self.focus_new(first);
        }
        top
    }

    /// Pane `pane` of the tree as a shape: its lock with it. Every shape
    /// of a pane there is (tiled or floating) is made here.
    #[must_use]
    pub fn pane_shape(&self, pane: PaneId) -> Shape {
        Shape::Pane {
            pane,
            locked: self.pane_locked(pane),
        }
    }

    /// Node `id` as a shape: its panes in its splits and tabs, as they
    /// are. None for a node there is not.
    #[must_use]
    pub fn shape_of(&self, id: NodeId) -> Option<Shape> {
        match &self.node(id)?.kind {
            Kind::Pane(pane) => Some(self.pane_shape(*pane)),
            Kind::Container(con) => Some(Shape::Container {
                layout: con.layout,
                parts: con
                    .children
                    .iter()
                    .filter_map(|child| Some((self.node(*child)?.weight, self.shape_of(*child)?)))
                    .collect(),
                locked: con.locked,
                owns: Owns::of(con),
            }),
        }
    }

    /// Builds `shape` and puts it after the focused node among its
    /// siblings (before it when `before`), on the workspace showing: a
    /// floating pane's place is after the focused tiled pane, and an
    /// empty workspace takes it as its root's. Its first pane takes the
    /// focus; gives its top node.
    pub fn insert_shape_beside(&mut self, shape: &Shape, before: bool) -> NodeId {
        let n = self.current;
        let top = self.build(shape);
        let beside = self
            .scope_node()
            .or_else(|| self.focused_tiled(n).and_then(|pane| self.leaf(pane)))
            .map(|node| self.outside_lock(node));
        if let Some((parent, index)) = beside.and_then(|node| self.place(node)) {
            self.attach(parent, if before { index } else { index + 1 }, top);
        } else {
            let root = self.ensure_workspace(n);
            self.attach(root, if before { 0 } else { usize::MAX }, top);
        }
        if let Some(ws) = self.ws_mut(n) {
            ws.scope = None;
        }
        if let Some(first) = shape.first() {
            self.set_focus(first);
        }
        top
    }

    /// A saved workspace made again as workspace `n`, which shows: its
    /// tiling `shape` as its root (a container's layout, lock and all it
    /// owns), its floating panes at their places, its name, its pane
    /// shown fullscreen. The first pane has the focus; tidied, so what
    /// it leaves is as minimal as any tree.
    pub fn graft_workspace(
        &mut self,
        n: u16,
        shape: Option<&Shape>,
        floats: &[(PaneId, FloatAt)],
        name: &str,
        fullscreen: Option<PaneId>,
    ) {
        // Shown as it is, never gone back and forth from (`goto_workspace`
        // with workspace_auto_back_and_forth leaves a workspace asked for
        // when it is the one showing): the floats below go where
        // `current` is, so it must be `n`.
        let root = self.ensure_workspace(n);
        self.show(n);
        match shape {
            Some(container @ Shape::Container { .. }) => self.fill(root, container),
            Some(pane) => {
                let top = self.build(pane);
                self.attach(root, usize::MAX, top);
            }
            None => {}
        }
        if let Some(first) = shape.and_then(Shape::first) {
            self.set_focus(first);
        }
        for (pane, at) in floats {
            self.add_float(*pane, *at);
        }
        if !name.is_empty() {
            self.name_workspace(n, name);
        }
        // Shown fullscreen, it has the focus (as `fullscreen` gives it).
        if let Some(pane) = fullscreen.filter(|pane| self.workspace_of(*pane) == Some(n)) {
            self.set_focus(pane);
            if let Some(ws) = self.ws_mut(n) {
                ws.fullscreen = Some(pane);
            }
        }
        self.tidy();
    }

    /// `shape`'s nodes, built and not yet placed: its top node.
    fn build(&mut self, shape: &Shape) -> NodeId {
        match shape {
            Shape::Pane { pane, locked } => {
                let leaf = self.new_leaf(*pane);
                self.set_pane_locked(*pane, *locked);
                leaf
            }
            Shape::Container { .. } => {
                let con = self.new_container(Layout::SplitH, None);
                self.fill(con, shape);
                con
            }
        }
    }

    /// Container `con`, empty, made what container shape `shape` is: its
    /// layout, lock and all it owns, its parts built into it. The one way
    /// a container shape is made (built new, or a workspace's root).
    fn fill(&mut self, con: NodeId, shape: &Shape) {
        let Shape::Container {
            layout,
            parts,
            locked,
            owns,
        } = shape
        else {
            return;
        };
        for (share, part) in parts {
            let child = self.build(part);
            self.attach(con, usize::MAX, child);
            self.set_weight(child, *share);
        }
        if let Some(made) = self.con_mut(con) {
            made.layout = *layout;
            made.label.clone_from(&owns.label);
            made.last_split = owns.last_split;
            made.focus = owns.focus.min(made.children.len().saturating_sub(1));
        }
        self.set_locked(con, *locked);
    }

    /// Puts node `node`, built and not yet placed, beside the focused
    /// pane toward `toward`: in its split of that axis, or one made
    /// around it.
    fn insert_node_toward(&mut self, leaf: NodeId, toward: Direction) {
        let n = self.current;
        let layout = match toward.axis() {
            Axis::Horizontal => Layout::SplitH,
            Axis::Vertical => Layout::SplitV,
        };
        let after = matches!(toward, Direction::Right | Direction::Down);
        let beside = self
            .focused_tiled(n)
            .and_then(|focused| self.leaf(focused))
            .map(|leaf| self.outside_lock(leaf));
        let placed = beside.and_then(|beside| {
            let (parent, index) = self.place(beside)?;
            if self
                .container(parent)
                .is_some_and(|con| con.layout == layout)
            {
                return Some((parent, if after { index + 1 } else { index }));
            }
            let into = self.wrap(beside, layout)?;
            Some((into, if after { usize::MAX } else { 0 }))
        });
        if let Some((parent, index)) = placed {
            self.attach(parent, index, leaf);
        } else {
            let root = self.ensure_workspace(n);
            self.attach(root, usize::MAX, leaf);
        }
    }

    /// `shape`'s nodes, built and put below node `above`: after it in its
    /// parent when that is one above another, else in such a container
    /// made around it. The first pane has the focus; gives the top node.
    pub fn insert_shape_below(&mut self, shape: &Shape, above: NodeId) -> NodeId {
        let top = self.build(shape);
        let above = self.outside_lock(above);
        let placed = self.place(above).and_then(|(parent, index)| {
            if self
                .container(parent)
                .is_some_and(|con| con.layout == Layout::SplitV)
            {
                return Some((parent, index + 1));
            }
            let into = self.wrap(above, Layout::SplitV)?;
            Some((into, usize::MAX))
        });
        match placed {
            Some((parent, index)) => self.attach(parent, index, top),
            None => self.insert_node_toward(top, Direction::Down),
        }
        if let Some(first) = shape.first() {
            self.set_focus(first);
        }
        top
    }

    /// Puts a new pane right after node `beside` among its siblings and
    /// gives it the focus: a host opening something next to a container
    /// of its own. False when `beside` is not a tiled node with a parent.
    pub fn insert_pane_beside(&mut self, beside: NodeId, pane: PaneId) -> bool {
        let beside = self.outside_lock(beside);
        let Some((parent, index)) = self.place(beside) else {
            return false;
        };
        let leaf = self.new_leaf(pane);
        self.attach(parent, index + 1, leaf);
        self.focus_new(pane);
        true
    }

    /// Puts new pane `pane` beside tiled pane `beside` as a tab, for room
    /// where a pane beside it had none: `beside`'s container laid out as
    /// tabs (which hold any number) when `share` and it is a container of
    /// its own (never the workspace, whose every pane it would tab), else
    /// `beside` alone put in tabs made for room ([`Container::room`]),
    /// the new pane after it (the same tabs again, when `beside` is in
    /// some already). Nothing else of the tree changes: the focus goes to
    /// the new pane as any opening's does ([`Self::focus_new`], a pane
    /// shown fullscreen kept). False when `beside` is not tiled.
    pub fn insert_pane_as_tabs(&mut self, beside: PaneId, pane: PaneId, share: bool) -> bool {
        let Some(leaf) = self.leaf(beside) else {
            return false;
        };
        let node = self.outside_lock(leaf);
        let Some((parent, index)) = self.place(node) else {
            return false;
        };
        let Some(con) = self.container(parent) else {
            return false;
        };
        let (into, at) = if con.room {
            (parent, index + 1)
        } else if share && self.parent(parent).is_some() {
            self.set_container_layout(parent, Layout::TabbedH);
            (parent, index + 1)
        } else {
            let Some(wrap) = self.wrap_alone(node, Layout::TabbedH) else {
                return false;
            };
            if let Some(held) = self.con_mut(wrap) {
                held.room = true;
            }
            (wrap, 1)
        };
        let leaf = self.new_leaf(pane);
        self.attach(into, at, leaf);
        self.focus_new(pane);
        true
    }

    /// Lays tiled pane `pane` out in a container of its own of `layout`,
    /// as `split v` and `layout …` do the focused pane, the focus and a
    /// pane shown fullscreen left as they are: the container it is alone
    /// in already (never the workspace's), else a new one in its place.
    /// None when `pane` is not tiled, or is inside a locked group (whose
    /// inside is never laid out again); else the container.
    pub fn lay_out_pane(&mut self, pane: PaneId, layout: Layout) -> Option<NodeId> {
        let leaf = self.leaf(pane)?;
        if self.lock_of(leaf).is_some() || self.pane_locked(pane) {
            return None;
        }
        let (parent, _) = self.place(leaf)?;
        let con = self.container(parent)?;
        if con.children.len() == 1 && self.parent(parent).is_some() && !con.locked {
            self.set_container_layout(parent, layout);
            return Some(parent);
        }
        self.wrap_alone(leaf, layout)
    }

    /// Puts node `id` alone in a new container of `layout`, in its place
    /// and with its share: the container. None for a root.
    fn wrap_alone(&mut self, id: NodeId, layout: Layout) -> Option<NodeId> {
        let (parent, index) = self.place(id)?;
        let weight = self.node(id)?.weight;
        let wrap = self.new_container(layout, Some(parent));
        self.set_weight(wrap, weight);
        *self.con_mut(parent)?.children.get_mut(index)? = wrap;
        self.con_mut(wrap)?.children.push(id);
        let inner = self.nodes.get_mut(id)?;
        inner.parent = Some(wrap);
        inner.weight = 1.0;
        Some(wrap)
    }

    /// `kill`: closes the focused node, a pane or a container with every
    /// pane in it. The note names the panes that went, for the caller to
    /// drop what it keeps of them.
    pub fn kill(&mut self) -> Option<Note> {
        let pane = self.focused()?;
        if let Some(node) = self.scoped_container() {
            return Some(self.kill_container(node));
        }
        self.close_pane(pane)
    }

    /// Closes node `node` of the workspace showing: a pane alone, or a
    /// container with every pane in it (a workspace's own, its floating
    /// panes too, as `kill` on a workspace does). None for a node of
    /// another workspace: the caller shows it first.
    pub fn kill_node(&mut self, node: NodeId) -> Option<Note> {
        if let Some(pane) = self.pane_at(node) {
            return self.close_pane(pane);
        }
        (self.workspace_of_node(node)? == self.current).then(|| self.kill_container(node))
    }

    /// Closes pane `pane`, tiled or floating, wherever it is: the focus,
    /// the fullscreen pane, the scope and the workspace gone back to stay
    /// as they are unless they were on it. The note names it.
    pub fn close_pane(&mut self, pane: PaneId) -> Option<Note> {
        if let Some((n, _)) = self.float(pane) {
            let ws = self.ws_mut(n)?;
            ws.floating.retain(|float| float.pane != pane);
        } else {
            let leaf = self.leaf(pane)?;
            self.detach(leaf);
            self.free(leaf);
        }
        self.tidy();
        Some(Note::Killed(vec![pane], false))
    }

    fn kill_container(&mut self, node: NodeId) -> Note {
        let mut panes = self.panes_under(node);
        // The workspace closes its floating panes too (i3's `con_close`
        // on a workspace).
        if self.parent(node).is_none()
            && let Some(ws) = self.ws_mut(self.current)
        {
            panes.extend(ws.floating.drain(..).map(|float| float.pane));
            ws.float_focus = None;
        }
        // The focus goes where i3's focus stack sends it (`detach`).
        if self.parent(node).is_some() {
            self.detach(node);
            self.free(node);
        } else if let Some(children) = self
            .con_mut(node)
            .map(|con| std::mem::take(&mut con.children))
        {
            for child in children {
                self.free(child);
            }
        }
        if let Some(ws) = self.ws_mut(self.current) {
            ws.scope = None;
        }
        self.tidy();
        if let Some(pane) = self.focused() {
            self.set_focus(pane);
        }
        Note::Killed(panes, true)
    }

    /// `split h|v`: the next pane opens beside the focused node, along
    /// `layout` (i3's `tree_split`). A node alone in a split, or a root of
    /// fewer than two children, gives the layout to that container; the
    /// root of more holds them in a container of its old layout first
    /// (`workspace_encapsulate`); any other node is wrapped in a new
    /// container, where the pane opens. On an empty workspace it sets
    /// how the next panes open, and ends `layout tabbed`'s hold on it.
    pub fn split(&mut self, layout: Layout) -> Option<Note> {
        let Some(pane) = self.focused() else {
            let n = self.current;
            let root = self.ensure_workspace(n);
            self.con_mut(root)?.layout = layout;
            self.ws_mut(n)?.layout = None;
            return Some(Note::Split(layout, true));
        };
        let node = self.scope_node()?;
        let is_container = self.container(node).is_some();
        self.wrap(node, layout)?;
        self.keep_scope(node, pane);
        Some(Note::Split(layout, is_container))
    }

    /// Root `id`'s children moved into one container of its layout under
    /// it, the next node to open beside it.
    pub(crate) fn encapsulate(&mut self, id: NodeId) -> Option<()> {
        let con = self.container(id)?;
        let (old, focus, children) = (con.layout, con.focus, con.children.clone());
        let inner = self.new_container(old, Some(id));
        for child in &children {
            if let Some(node) = self.nodes.get_mut(*child) {
                node.parent = Some(inner);
            }
        }
        let held = self.con_mut(inner)?;
        held.children = children;
        held.focus = focus;
        let root = self.con_mut(id)?;
        root.children = vec![inner];
        root.focus = 0;
        Some(())
    }

    /// Puts node `id` under a container of `layout`, and gives that
    /// container: what `split` does to the
    /// focused node. A node alone in a split container, or a root, has
    /// its container's layout set instead, and that container is given
    /// (as i3's `tree_split` does; a node alone in tabs or a stack is
    /// wrapped). None when
    /// there is no such node.
    pub fn wrap(&mut self, id: NodeId, layout: Layout) -> Option<NodeId> {
        match self.place(id) {
            None => {
                // A root of two or more children keeps them as they were,
                // in a container of the old layout, and waits for the
                // next pane beside it, whatever way it is split (i3's
                // `workspace_encapsulate`).
                let con = self.container(id)?;
                if con.children.len() >= 2 {
                    self.encapsulate(id)?;
                }
                self.con_mut(id)?.layout = layout;
                Some(id)
            }
            Some((parent, _))
                if self.container(parent)?.children.len() == 1
                    && self.container(parent)?.layout.is_split() =>
            {
                self.con_mut(parent)?.layout = layout;
                Some(parent)
            }
            Some((parent, index)) => {
                let weight = self.node(id)?.weight;
                let wrap = self.new_container(layout, Some(parent));
                self.set_weight(wrap, weight);
                *self.con_mut(parent)?.children.get_mut(index)? = wrap;
                self.con_mut(wrap)?.children.push(id);
                let inner = self.nodes.get_mut(id)?;
                inner.parent = Some(wrap);
                inner.weight = 1.0;
                Some(wrap)
            }
        }
    }

    /// `layout …`: sets the layout of the focused node's container, as
    /// i3's `con_set_layout` does: the workspace itself focused (or a
    /// node of its own) lays out the workspace, its children put in a
    /// new container of that layout (the root stays a split); empty, it
    /// sets how the next pane opens there (`layout tabbed`: in tabs).
    pub fn set_layout(&mut self, arg: LayoutArg) -> Option<Note> {
        let n = self.current;
        let root = self.ensure_workspace(n);
        let Some(node) = self.scope_node() else {
            if self.focused().is_some() {
                return Some(Note::FloatingNoLayout);
            }
            let con = self.container(root)?;
            let layout = Self::next_layout(arg, con.layout, con.last_split);
            if layout.is_split() {
                self.con_mut(root)?.layout = layout;
            }
            self.ws_mut(n)?.layout = (!layout.is_split()).then_some(layout);
            return Some(Note::LayoutSet(true, layout));
        };
        let is_container = self.container(node).is_some();
        let mut target = self.parent(node).unwrap_or(node);
        if target == root {
            let con = self.container(root)?;
            let layout = Self::next_layout(arg, con.layout, con.last_split);
            // i3's `con_set_layout` on a workspace: a split is the
            // workspace's own layout; only tabbed or stacked put its
            // children in a container of their own.
            if matches!(arg, LayoutArg::Default) || layout.is_split() {
                self.con_mut(root)?.layout = layout;
                return Some(Note::LayoutSet(is_container, layout));
            }
            let (old, last) = (con.layout, con.last_split);
            self.encapsulate(root)?;
            let inner = *self.container(root)?.children.first()?;
            let held = self.con_mut(inner)?;
            held.layout = layout;
            held.last_split = last;
            self.con_mut(root)?.last_split = Some(old);
            let pane = self.focused()?;
            self.tidy();
            self.keep_scope(node, pane);
            return Some(Note::LayoutSet(is_container, layout));
        }
        // i3 #3001: a container of one inside a container of one gives
        // way to its child, never a column of single containers.
        if let Some(above) = self.parent(target)
            && above != root
            && self.container(target)?.children.len() == 1
            && self.container(above)?.children.len() == 1
            && !self.fixed(target)
            // Never one with a name of its own, nor room's tabs: `tidy`
            // keeps those (`redundant`), and so does this.
            && self.container(target).is_some_and(|con| con.label.is_none() && !con.room)
        {
            let child = *self.container(target)?.children.first()?;
            let last = self.container(target)?.last_split;
            let weight = self.node(target)?.weight;
            let held = self.con_mut(above)?;
            held.children = vec![child];
            held.focus = 0;
            held.last_split = last;
            self.nodes.remove(target);
            if let Some(moved) = self.nodes.get_mut(child) {
                moved.parent = Some(above);
                moved.weight = weight;
            }
            if let Some(ws) = self.ws_mut(n)
                && ws.scope == Some(target)
            {
                ws.scope = Some(above);
            }
            target = above;
        }
        let con = self.con_mut(target)?;
        let layout = Self::next_layout(arg, con.layout, con.last_split);
        if con.layout.is_split() {
            con.last_split = Some(con.layout);
        }
        con.layout = layout;
        Some(Note::LayoutSet(is_container, layout))
    }

    /// The layout `layout …` gives a container laid out `now`, its split
    /// before tabs `last`.
    fn next_layout(arg: LayoutArg, now: Layout, last: Option<Layout>) -> Layout {
        let back = last.unwrap_or(Layout::SplitH);
        match (arg, now) {
            (LayoutArg::Default, now) if now.is_split() => now,
            (LayoutArg::ToggleSplit, Layout::SplitH) => Layout::SplitV,
            (LayoutArg::ToggleSplit, Layout::SplitV) => Layout::SplitH,
            (LayoutArg::Default | LayoutArg::ToggleSplit, _) => back,
            (LayoutArg::Set(layout), _) => layout,
        }
    }

    /// `resize grow|shrink width|height`: changes the weight of the
    /// focused node, or of the nearest branch above it whose container
    /// splits along that dimension. A floating pane changes its size
    /// instead.
    pub fn resize(&mut self, dimension: Dimension, grow: bool) -> Option<Note> {
        self.focused()?;
        if let Some(note) = self.float_resize(dimension, grow) {
            return Some(note);
        }
        let node = self.scope_node()?;
        let axis = match dimension {
            Dimension::Width => Layout::SplitH,
            Dimension::Height => Layout::SplitV,
        };
        let mut branch = node;
        while let Some((parent, _)) = self.place(branch) {
            let con = self.container(parent)?;
            if con.layout == axis && con.children.len() > 1 {
                if !self.resize_share(parent, branch, grow) {
                    return Some(Note::NothingToResize);
                }
                let who = match (branch == node, &self.node(node)?.kind) {
                    (false, _) => Resized::Ancestor,
                    (true, Kind::Container(_)) => Resized::Container,
                    (true, Kind::Pane(_)) => Resized::Pane,
                };
                return Some(Note::Resized(who, self.node(branch)?.weight));
            }
            branch = parent;
        }
        Some(Note::NothingToResize)
    }

    /// Child `branch` of container `parent` takes ten points of the
    /// container (i3's `10 ppt`) from its siblings, shared evenly, or
    /// gives them back: false when a share would go past what a weight
    /// allows.
    fn resize_share(&mut self, parent: NodeId, branch: NodeId, grow: bool) -> bool {
        let Some(children) = self.container(parent).map(|con| con.children.clone()) else {
            return false;
        };
        let weights: Vec<f32> = children
            .iter()
            .map(|child| self.node(*child).map_or(1.0, |node| node.weight))
            .collect();
        let total: f32 = weights.iter().sum();
        // A container's children are few: no precision is lost.
        let count = f32::from(u16::try_from(children.len()).unwrap_or(u16::MAX));
        let step = if grow {
            Self::RESIZE_STEP
        } else {
            -Self::RESIZE_STEP
        };
        let others = step / (count - 1.0);
        let shares: Vec<f32> = children
            .iter()
            .zip(&weights)
            .map(|(child, weight)| weight / total + if *child == branch { step } else { -others })
            .collect();
        // As i3 refuses a sibling going under its least size: here a
        // share the weights' bounds hold (the largest at most
        // `MAX_WEIGHT / MIN_WEIGHT` times the smallest) and a few cells.
        let least = shares.iter().copied().fold(f32::INFINITY, f32::min);
        let most = shares.iter().copied().fold(0.0, f32::max);
        if least < Self::LEAST_SHARE || most / least > Self::MAX_WEIGHT / Self::MIN_WEIGHT {
            return false;
        }
        // Weights of a mean of one, raised so the smallest is in bounds.
        let scale = count.max(Self::MIN_WEIGHT / least);
        for (child, share) in children.iter().zip(shares) {
            self.set_weight(*child, share * scale);
        }
        true
    }

    /// `resize even`: gives the focused pane and its siblings the same
    /// weight.
    pub fn resize_even(&mut self) -> Option<Note> {
        let leaf = self.leaf(self.focused()?)?;
        let parent = self.parent(leaf)?;
        for child in self.container(parent)?.children.clone() {
            self.set_weight(child, 1.0);
        }
        Some(Note::Even)
    }

    /// `fullscreen toggle`: shows the focused pane alone, or everything
    /// again.
    pub fn fullscreen_toggle(&mut self) {
        let pane = self.focused();
        if let Some(ws) = self.ws_mut(self.current) {
            ws.fullscreen = if ws.fullscreen.is_some() { None } else { pane };
        }
    }

    /// `collapse`: folds the focused pane's split into tabs.
    pub fn collapse(&mut self) -> Option<Note> {
        let leaf = self.leaf(self.focused()?)?;
        let parent = self.parent(leaf)?;
        let con = self.con_mut(parent)?;
        if con.children.len() < 2 {
            return Some(Note::NothingToFold);
        }
        if !con.layout.is_split() {
            return Some(Note::AlreadyFolded);
        }
        con.last_split = Some(con.layout);
        con.layout = Layout::TabbedH;
        Some(Note::Folded(con.children.len()))
    }

    /// `fold toggle` (vim's `za`): the focused pane's container folded
    /// into tabs when it is a split of more than one, else the nearest
    /// folded one above it unfolded.
    pub fn fold_toggle(&mut self) -> Option<Note> {
        let leaf = self.leaf(self.focused()?)?;
        let parent = self.parent(leaf)?;
        let splits = self
            .container(parent)
            .is_some_and(|con| con.children.len() >= 2 && con.layout.is_split());
        if splits {
            self.collapse()
        } else {
            self.expand()
        }
    }

    /// `collapse all` and `expand all` (vim's `zM`, `zR`): every
    /// container of the workspace showing that holds more than one node,
    /// its split folded into tabs (`fold`), or its tabs unfolded to the
    /// split it was. Not the workspace's own container (i3 never tabs a
    /// workspace's root, and `zR` could not take back the container
    /// tidying wraps around it), and never a locked group or anything in
    /// it, as `collapse` and `expand` refuse there. How many changed.
    pub fn fold_all(&mut self, fold: bool) -> Option<Note> {
        let root = self.workspace(self.current)?.root;
        let mut todo = vec![root];
        let mut changed = 0;
        while let Some(id) = todo.pop() {
            let Some(con) = self.con_mut(id) else {
                continue;
            };
            if con.locked {
                continue;
            }
            todo.extend(con.children.iter().copied());
            if id == root || con.children.len() < 2 || con.layout.is_split() != fold {
                continue;
            }
            if fold {
                con.last_split = Some(con.layout);
                con.layout = Layout::TabbedH;
            } else {
                con.layout = con.last_split.unwrap_or(Layout::SplitH);
            }
            changed += 1;
        }
        Some(if fold {
            Note::FoldedAll(changed)
        } else {
            Note::UnfoldedAll(changed)
        })
    }

    /// `expand`: unfolds the nearest tabbed or stacking container above
    /// the focused pane into the split it had.
    pub fn expand(&mut self) -> Option<Note> {
        let leaf = self.leaf(self.focused()?)?;
        let folded = self.ancestors(leaf).into_iter().find(|id| {
            self.container(*id)
                .is_some_and(|con| !con.layout.is_split())
        });
        let Some((id, con)) = folded.and_then(|id| Some((id, self.con_mut(id)?))) else {
            return Some(Note::NotFolded);
        };
        con.layout = con.last_split.unwrap_or(Layout::SplitH);
        let layout = con.layout;
        // The workspace's panes folded (`zc` on them: the workspace's own
        // container is never tabs, so they were put in one): given back to
        // it, no level left over.
        self.give_way_to_root(id);
        Some(Note::Unfolded(layout))
    }

    /// `workspace back_and_forth`: shows the workspace shown before this
    /// one, made again if it went (i3 keeps its name).
    pub fn back_and_forth(&mut self) {
        if let Some(n) = self.previous {
            self.goto_workspace(n);
        }
    }

    /// `workspace N`: shows workspace `n`, making it if it does not
    /// exist. Asked for the workspace already showing it stays, unless
    /// `workspace_auto_back_and_forth` is on: then it goes back to the
    /// one shown before, as `workspace back_and_forth` does.
    pub fn goto_workspace(&mut self, n: u16) {
        let target = if n == self.current && self.auto_back_and_forth {
            self.previous.unwrap_or(n)
        } else {
            n
        };
        self.ensure_workspace(target);
        self.show(target);
        self.tidy();
    }
}

impl Tree {
    /// Where the nodes holding `panes` sit: each pane's own, or (`whole`:
    /// containers were closed) the largest node all of whose panes are
    /// among them (a container, a workspace's whole tiling); each
    /// floating pane among them where it floated.
    #[must_use]
    pub fn spots_of(&self, panes: &[PaneId], whole: bool) -> Vec<Spot> {
        let mut spots = Vec::new();
        let mut taken: Vec<NodeId> = Vec::new();
        for &pane in panes {
            if let Some((workspace, float)) = self.float(pane) {
                spots.push(Spot {
                    shape: self.pane_shape(pane),
                    workspace,
                    beside: Vec::new(),
                    weight: 1.0,
                    locked: false,
                    float: Some(*float),
                });
                continue;
            }
            let Some(mut node) = self.leaf(pane) else {
                continue;
            };
            while whole
                && let Some(parent) = self.parent(node)
                && self.panes_under(parent).iter().all(|p| panes.contains(p))
            {
                node = parent;
            }
            if taken.contains(&node) {
                continue;
            }
            taken.push(node);
            let (Some(workspace), Some(shape)) =
                (self.workspace_of_node(node), self.shape_of(node))
            else {
                continue;
            };
            spots.push(Spot {
                shape,
                workspace,
                beside: self.beside_of(node),
                weight: self.node(node).map_or(1.0, |it| it.weight),
                locked: self
                    .parent(node)
                    .is_some_and(|parent| self.lock_of(parent).is_some()),
                float: None,
            });
        }
        spots
    }

    /// The node holding exactly `panes` (all of its panes among them,
    /// its parent's not): where a spot put back is now.
    #[must_use]
    pub fn node_of(&self, panes: &[PaneId]) -> Option<NodeId> {
        let mut node = self.leaf(*panes.first()?)?;
        while let Some(parent) = self.parent(node)
            && self.panes_under(parent).iter().all(|p| panes.contains(p))
        {
            node = parent;
        }
        Some(node)
    }

    /// The siblings beside node `id`: the one before it, then the one
    /// after.
    fn beside_of(&self, id: NodeId) -> Vec<Beside> {
        let Some((parent, index)) = self.place(id) else {
            return Vec::new();
        };
        let Some(con) = self.container(parent) else {
            return Vec::new();
        };
        // A root too: its other child takes its place when it goes.
        let pair = (con.children.len() == 2).then_some(con.layout);
        let near = [
            index.checked_sub(1).map(|prev| (prev, false)),
            Some((index + 1, true)),
        ];
        near.into_iter()
            .flatten()
            .filter_map(|(at, before)| {
                let sibling = *con.children.get(at)?;
                let pane = *self.panes_under(sibling).first()?;
                let leaf = self.leaf(pane)?;
                let up = self
                    .ancestors(leaf)
                    .iter()
                    .position(|a| *a == sibling)
                    .map_or(0, |at| at + 1);
                Some(Beside {
                    pane,
                    up,
                    before,
                    pair,
                    shared: parent,
                    shared_root: self.parent(parent).is_none(),
                })
            })
            .collect()
    }

    /// Where a node goes beside `beside` now: the parent and index, the
    /// split they shared made again when it went with the node; beside a
    /// locked group, never into it, unless it sat in one (`locked`).
    fn place_beside(&mut self, beside: Beside, locked: bool) -> Option<(NodeId, usize)> {
        let mut sibling = self.leaf(beside.pane)?;
        // The container they shared still holds the sibling (a split of
        // one stays, as in i3): back into it, where it was. Unless it was
        // locked since (it held this pane unlocked): nothing goes into a
        // locked group, so beside the group, as below.
        let locked_since = !locked && self.lock_of(beside.shared).is_some();
        if !locked_since
            && let Some(at) = self
                .ancestors(sibling)
                .iter()
                .position(|a| *a == beside.shared)
        {
            let child = if at == 0 {
                sibling
            } else {
                self.ancestors(sibling)[at - 1]
            };
            let (parent, index) = self.place(child)?;
            return Some((parent, if beside.before { index } else { index + 1 }));
        }
        for _ in 0..beside.up {
            // Not as deep now: beside what it is in.
            match self.parent(sibling) {
                Some(parent) if self.parent(parent).is_some() => sibling = parent,
                // The sibling took the root's place (the pair of a root
                // dissolved): beside the whole root, split as it was.
                Some(root) if beside.pair.is_some() => {
                    sibling = root;
                    break;
                }
                _ => break,
            }
        }
        if self.place(sibling).is_none()
            && let Some(layout) = beside.pair
        {
            // The container that took the root's place is one again.
            if self.container(sibling)?.children.len() >= 2 {
                self.encapsulate(sibling)?;
            }
            // One that sat inside the root, flattened into it: made again
            // inside the root, the root's own split as it was.
            if !beside.shared_root {
                let inner = *self.container(sibling)?.children.first()?;
                let wrap = self.wrap_alone(inner, layout)?;
                return Some((wrap, usize::from(!beside.before)));
            }
            self.con_mut(sibling)?.layout = layout;
            let at = if beside.before {
                0
            } else {
                self.container(sibling)?.children.len()
            };
            return Some((sibling, at));
        }
        if !locked && let Some(lock) = self.parent(sibling).and_then(|parent| self.lock_of(parent))
        {
            sibling = lock;
        }
        // The sibling itself in the group locked since: the group is the
        // one to go beside.
        if locked_since && let Some(lock) = self.lock_of(sibling) {
            sibling = lock;
        }
        let (parent, index) = self.place(sibling)?;
        // The pair it made dissolved as it went: made again, whatever
        // layout took it in since. Not when its container is there still,
        // locked since: beside the group, in what holds it.
        if !locked_since && let Some(layout) = beside.pair {
            let wrap = self.wrap(sibling, layout)?;
            return Some((wrap, usize::from(!beside.before)));
        }
        Some((parent, if beside.before { index } else { index + 1 }))
    }

    /// Puts `spot`'s shape back where it was: beside the pane it sat
    /// beside, wherever that pane is now; else on its workspace's
    /// tiling, at the end; floating where it floated. Its panes must be
    /// in no tree; its first takes the focus.
    pub fn put_back(&mut self, spot: &Spot) {
        if let Some(float) = spot.float
            && let Shape::Pane { pane, .. } = spot.shape
        {
            let showing = self.current;
            self.current = spot.workspace;
            self.add_float(pane, (float.x, float.y, float.w, float.h));
            self.current = showing;
            self.set_focus(pane);
            return;
        }
        // A workspace's whole tiling, on one empty now: its root again.
        let root = self.ensure_workspace(spot.workspace);
        if spot.beside.is_empty()
            && matches!(spot.shape, Shape::Container { .. })
            && self
                .container(root)
                .is_some_and(|con| con.children.is_empty())
        {
            self.fill(root, &spot.shape);
            if let Some(first) = spot.shape.first() {
                self.set_focus(first);
            }
            return;
        }
        let top = self.build(&spot.shape);
        let placed = spot
            .beside
            .iter()
            .find_map(|beside| self.place_beside(*beside, spot.locked));
        if let Some((parent, index)) = placed {
            self.attach(parent, index, top);
            self.set_weight(top, spot.weight);
        } else {
            self.attach(root, usize::MAX, top);
        }
        if let Some(first) = spot.shape.first() {
            self.set_focus(first);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_mapped_keeps_the_child_it_shows_when_one_before_goes() {
        let mut tree = Tree::new();
        let [a, b, c] = [tree.new_pane(), tree.new_pane(), tree.new_pane()];
        let shape = Shape::Container {
            layout: Layout::TabbedH,
            parts: vec![
                (1.0, Shape::pane(a)),
                (1.0, Shape::pane(b)),
                (1.0, Shape::pane(c)),
            ],
            locked: false,
            owns: Owns {
                focus: 1,
                ..Owns::default()
            },
        };
        let mapped = shape.map(&mut |pane| (pane != a).then_some(pane));
        let Some(Shape::Container { parts, owns, .. }) = mapped else {
            panic!("a container still");
        };
        assert_eq!(parts[owns.focus].1.first(), Some(b), "b still shown");
    }
}
