//! The tree of nodes: workspaces, containers and panes, and the floating
//! layer beside it.
//!
//! A composite over an arena (a [`SlotMap`]), as i3 keeps its windows. A
//! workspace has a root container; a container lays its children out as a
//! split (side by side or one above another), as tabs or as a stack, and
//! remembers which child was last focused; a leaf holds one pane. A pane
//! can instead float over its workspace's tiling ([`Float`]).
//!
//! Every operation is a method of [`Tree`] and keeps the invariants
//! [`Tree::check`] states, which a property test holds over random
//! sequences of commands and which a stored tree must meet to be read
//! back. The methods live beside what they are about: this file has the
//! arena, the queries, focus, [`Tree::tidy`] and [`Tree::check`];
//! `scope.rs` the focused node; `moves.rs` focus and moves by direction;
//! `ops.rs` the remaining commands; `floating.rs` the floating layer.
//!
//! Nothing here knows what a pane shows, or how big the screen is:
//! direction needs no geometry, only the tree.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use slotmap::SlotMap;

slotmap::new_key_type! {
    /// A node of the tree: a container, or the leaf holding a tiled pane.
    pub struct NodeId;
}

/// A node's place in the tree, by number: its workspace, then its place
/// (from 1) among its parent's children at each level down. Written out,
/// `1234` (workspace 1, its child 2, that one's 3, that one's 4), it is
/// the node's id, the digits typed in COMMAND to go to it; its label, on
/// its title or its outline, is its last step, `4`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NodePath(Vec<u16>);

impl NodePath {
    /// Its steps: the workspace first.
    #[must_use]
    pub fn steps(&self) -> &[u16] {
        &self.0
    }

    /// What the node shows: its place among its parent's children (a
    /// workspace's root, its number).
    #[must_use]
    pub fn label(&self) -> u16 {
        self.0.last().copied().unwrap_or_default()
    }
}

impl std::fmt::Display for NodePath {
    /// Its digits run together (`1234`); split by `/` when a step has two
    /// digits or more, so none is read as two.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let wide = self.0.iter().any(|step| *step > 9);
        let parts: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&parts.join(if wide { "/" } else { "" }))
    }
}

impl NodeId {
    /// The node's number: what the model's tables and a stored session
    /// name it by. A node keeps it for as long as it lives, and no later
    /// node is given it again.
    #[must_use]
    pub fn number(self) -> u64 {
        slotmap::Key::data(&self).as_ffi()
    }

    /// A short number to tell containers apart by in a list: its slot in
    /// the arena, which a later node may be given again.
    #[must_use]
    pub fn index(self) -> u32 {
        u32::try_from(self.number() & 0xffff_ffff).unwrap_or(0)
    }
}

/// A pane: what a component is shown in. Its number is the one in its
/// default name ("Table 3"), given once and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneId(u32);

impl PaneId {
    /// Its number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for PaneId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The axis a container runs along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
}

/// A way focus, or a node, can move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Towards the left edge.
    Left,
    /// Towards the right edge.
    Right,
    /// Towards the top.
    Up,
    /// Towards the bottom.
    Down,
}

impl Direction {
    /// Every direction, in the order `h j k l` names them.
    pub const ALL: [Self; 4] = [Self::Left, Self::Down, Self::Up, Self::Right];

    /// The axis it moves along.
    #[must_use]
    pub const fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Up | Self::Down => Axis::Vertical,
        }
    }

    /// Whether it moves to later children (right, down).
    #[must_use]
    pub const fn forward(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }

    /// Its name in a command: `left`, `right`, `up`, `down`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// How a container lays out its children: i3's layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// Side by side, left to right.
    SplitH,
    /// One above another, top to bottom.
    SplitV,
    /// One child at a time, under a row of tabs.
    TabbedH,
    /// One child at a time, beside a column of tabs on its left.
    TabbedV,
    /// One child at a time, over a row of tabs.
    TabbedB,
    /// One child at a time, beside a column of tabs on its right.
    TabbedR,
    /// One child at a time, under a stack of titles.
    Stacking,
    /// A deck of cards: one child open, the titles of those before it
    /// stacked above it and of those after it below, in their order.
    Cards,
    /// A carousel: one child open in the middle, the titles of those
    /// before it in a column at its left and of those after it at its
    /// right; moving the focus left or right turns it.
    Carousel,
}

impl Layout {
    /// Every layout, in the order the settings cycle through them.
    pub const ALL: [Self; 9] = [
        Self::SplitH,
        Self::SplitV,
        Self::TabbedH,
        Self::TabbedV,
        Self::TabbedB,
        Self::TabbedR,
        Self::Stacking,
        Self::Cards,
        Self::Carousel,
    ];

    /// The axis its children run along: tabs run left to right as a
    /// horizontal split does, a column of tabs and a stack top to bottom.
    #[must_use]
    pub const fn axis(self) -> Axis {
        match self {
            Self::SplitH | Self::TabbedH | Self::TabbedB | Self::Carousel => Axis::Horizontal,
            Self::SplitV | Self::TabbedV | Self::TabbedR | Self::Stacking | Self::Cards => {
                Axis::Vertical
            }
        }
    }

    /// Whether it shows every child at once.
    #[must_use]
    pub const fn is_split(self) -> bool {
        matches!(self, Self::SplitH | Self::SplitV)
    }

    /// The split along `axis`.
    #[must_use]
    pub const fn split(axis: Axis) -> Self {
        match axis {
            Axis::Horizontal => Self::SplitH,
            Axis::Vertical => Self::SplitV,
        }
    }

    /// Its short name, as the scope line shows it: `split h`, `tabbed`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SplitH => "split h",
            Self::SplitV => "split v",
            Self::TabbedH => "tabbed",
            Self::TabbedV => "tabbed v",
            Self::TabbedB => "tabbed bottom",
            Self::TabbedR => "tabbed right",
            Self::Stacking => "stacking",
            Self::Cards => "cards",
            Self::Carousel => "carousel",
        }
    }

    /// The word its own keys' block starts with in a config:
    /// `tabbed bindsym Left tab previous`.
    #[must_use]
    pub const fn keys_word(self) -> Option<&'static str> {
        match self {
            Self::TabbedH => Some("tabbed"),
            Self::TabbedV => Some("tabbed-v"),
            Self::TabbedB => Some("tabbed-bottom"),
            Self::TabbedR => Some("tabbed-right"),
            Self::Stacking => Some("stacking"),
            Self::Cards => Some("cards"),
            Self::Carousel => Some("carousel"),
            Self::SplitH | Self::SplitV => None,
        }
    }

    /// Its name in full, as lists show it: `hsplit`, as i3's `splith`.
    #[must_use]
    pub const fn long_name(self) -> &'static str {
        match self {
            Self::SplitH => "hsplit",
            Self::SplitV => "vsplit",
            Self::TabbedH => "tabbed",
            Self::TabbedV => "tabbed left",
            Self::TabbedB => "tabbed bottom",
            Self::TabbedR => "tabbed right",
            Self::Stacking => "stacking",
            Self::Cards => "stacked cards",
            Self::Carousel => "carousel",
        }
    }
}

/// A container: children under one layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    /// How the children are laid out.
    pub layout: Layout,
    /// The children, in order: left to right, or top to bottom.
    pub children: Vec<NodeId>,
    /// The child last focused: the one tabs and stacks show, and where
    /// focus goes on entering the container across its axis.
    pub focus: usize,
    /// A name the person gave it.
    pub label: Option<String>,
    /// The split it had before it became tabbed or stacking, to go back
    /// to.
    pub last_split: Option<Layout>,
    /// Whether it is locked: it moves and closes as one, its inside not
    /// split, laid out again or opened into (`lock` toggles it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Whether it was made to give a pane room beside another
    /// ([`Tree::insert_pane_as_tabs`]): left with one child, it gives way
    /// to that child ([`Tree::tidy`]), never a container of one left
    /// behind once the panes made room for are gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub room: bool,
}

/// What a node is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A leaf: one tiled pane.
    Pane(PaneId),
    /// A container of nodes.
    Container(Container),
}

/// A node of the tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// The container it is a child of; none for a workspace's root.
    pub parent: Option<NodeId>,
    /// Its share of its container, relative to its siblings': between
    /// [`Tree::MIN_WEIGHT`] and [`Tree::MAX_WEIGHT`].
    pub weight: f32,
    /// A pane or a container.
    pub kind: Kind,
}

/// A floating pane: where it sits over its workspace's tiling, in
/// hundredths of the tiling area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Float {
    /// The pane.
    pub pane: PaneId,
    /// Its left edge.
    pub x: u16,
    /// Its top edge.
    pub y: u16,
    /// Its width.
    pub w: u16,
    /// Its height.
    pub h: u16,
    /// Where it was tiled before it floated: the pane beside it, to go
    /// back next to ([`Tree::tile_back`]). None for one never tiled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
}

/// Where a floating pane was tiled: next to node `beside`, after it (or
/// before it, when it was its container's first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Back {
    /// The node it was beside.
    pub beside: NodeId,
    /// Whether it came after that node.
    pub after: bool,
}

/// A workspace: one tree of tiled nodes and the panes floating over it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// The root container.
    pub root: NodeId,
    /// A name, shown beside its number.
    pub name: String,
    /// The pane shown alone, over everything else.
    pub fullscreen: Option<PaneId>,
    /// The floating panes, the one drawn last on top.
    pub floating: Vec<Float>,
    /// The floating pane that has the focus, when focus is on the
    /// floating layer.
    pub float_focus: Option<PaneId>,
    /// The focused container: an ancestor of the focused tiled pane that
    /// commands act on instead of the pane. None when the pane itself is
    /// the focused node.
    pub scope: Option<NodeId>,
    /// The layout a window opening on it while it is empty is put in
    /// (i3's `workspace_layout`: `layout tabbed` on an empty workspace):
    /// tabs or a stack, the root itself staying a split.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Layout>,
}

/// Where the focus is, everywhere: the workspace showing, each
/// container's last focused child, and each workspace's focused node and
/// floating focus. The map keeps one to put the focus back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusState {
    current: u16,
    previous: Option<u16>,
    /// Each container's focused child, by the child: put back where it
    /// is then, never by a place that panes opened or closed since moved.
    containers: Vec<(NodeId, NodeId)>,
    workspaces: Vec<(u16, Option<NodeId>, Option<PaneId>)>,
    /// Each workspace's focused tiled pane, by the pane: put back
    /// whatever containers gave way around it since.
    panes: Vec<(u16, PaneId)>,
    /// Each workspace's pane shown fullscreen: back with the focus.
    fullscreen: Vec<(u16, PaneId)>,
}

impl FocusState {
    /// The workspace that was showing.
    #[must_use]
    pub const fn current(&self) -> u16 {
        self.current
    }

    /// The workspace that had been shown before it.
    #[must_use]
    pub const fn previous(&self) -> Option<u16> {
        self.previous
    }
}

/// Why a tree is not one [`Tree`]'s own methods could have made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the tree is not valid: {}", self.0)
    }
}

impl std::error::Error for Invalid {}

/// How deep containers may go in containers below a workspace's root
/// ([`Tree::nesting`]).
pub const MAX_NESTING: usize = 10;

/// How deep a stored tree may go, each container in the one above it
/// a level: past [`MAX_NESTING`] by far (a file an older build wrote, or
/// one written by hand, still reads), short of what would make every
/// command slow, or a walk down it overflow ([`Tree::check`]).
pub const MAX_DEPTH: usize = 64;

/// How many nodes a stored tree may hold, its floating panes counted
/// too: far more panes than a screen shows, short of what would starve
/// the session ([`Tree::check`]).
pub const MAX_NODES: usize = 4096;

/// The tree: every workspace's nodes in one arena, and which workspace is
/// showing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tree {
    pub(crate) nodes: SlotMap<NodeId, Node>,
    pub(crate) workspaces: BTreeMap<u16, Workspace>,
    pub(crate) current: u16,
    pub(crate) previous: Option<u16>,
    next_pane: u32,
    /// The tiled panes locked in their place (`lock`): they do not move,
    /// and a node moving past one jumps over it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) locked_panes: BTreeSet<PaneId>,
    /// A workspace [`Tree::tidy`] keeps although it is empty: the one the
    /// map was opened on, while the map is open.
    #[serde(skip)]
    pub(crate) pinned: Option<u16>,
    /// The panes that had the focus, the most recent last: what i3 keeps
    /// as a focus stack in every container, to say where the focus goes
    /// when what has it goes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) history: Vec<PaneId>,
    /// The names the config gives workspaces: one made is named so.
    #[serde(skip)]
    pub(crate) names: BTreeMap<u16, String>,
    /// i3's `workspace_auto_back_and_forth`: `workspace N` on N goes
    /// back to the one shown before. Off, as in i3.
    #[serde(skip)]
    pub auto_back_and_forth: bool,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

impl Tree {
    /// The smallest weight a resize leaves.
    pub const MIN_WEIGHT: f32 = 0.25;
    /// The largest weight a resize leaves.
    pub const MAX_WEIGHT: f32 = 6.0;

    /// One empty workspace, numbered 1.
    #[must_use]
    pub fn new() -> Self {
        let mut tree = Self {
            nodes: SlotMap::with_key(),
            workspaces: BTreeMap::new(),
            current: 1,
            previous: None,
            next_pane: 1,
            locked_panes: BTreeSet::new(),
            pinned: None,
            history: Vec::new(),
            names: BTreeMap::new(),
            auto_back_and_forth: false,
        };
        tree.ensure_workspace(1);
        tree
    }

    /// The workspace showing.
    #[must_use]
    pub const fn current(&self) -> u16 {
        self.current
    }

    /// The workspace shown before this one.
    #[must_use]
    pub const fn previous(&self) -> Option<u16> {
        self.previous
    }

    /// The outermost locked container at or above node `id`, if any.
    #[must_use]
    pub fn lock_of(&self, id: NodeId) -> Option<NodeId> {
        std::iter::once(id)
            .chain(self.ancestors(id))
            .rfind(|node| self.container(*node).is_some_and(|con| con.locked))
    }

    /// Where something put beside node `id` goes beside: the outermost
    /// locked group it is in, else itself. Every insert anchors here, so
    /// nothing is put into a locked group.
    #[must_use]
    pub fn outside_lock(&self, id: NodeId) -> NodeId {
        self.lock_of(id).unwrap_or(id)
    }

    /// The locked container the focused tiled pane is in, if any.
    #[must_use]
    pub fn focused_lock(&self) -> Option<NodeId> {
        let pane = self.focused()?;
        if self.float(pane).is_some() {
            return None;
        }
        self.lock_of(self.leaf(pane)?)
    }

    /// Whether pane `pane` is the first of the locked group it is in: the
    /// one whose title carries the lock's mark.
    #[must_use]
    pub fn heads_a_lock(&self, pane: PaneId) -> bool {
        self.leaf(pane)
            .and_then(|leaf| self.lock_of(leaf))
            .is_some_and(|lock| self.panes_under(lock).first() == Some(&pane))
    }

    /// Whether tiled pane `pane` is locked in its place.
    #[must_use]
    pub fn pane_locked(&self, pane: PaneId) -> bool {
        self.locked_panes.contains(&pane)
    }

    /// Locks tiled pane `pane` in its place, or unlocks it.
    pub fn set_pane_locked(&mut self, pane: PaneId, locked: bool) {
        if locked {
            self.locked_panes.insert(pane);
        } else {
            self.locked_panes.remove(&pane);
        }
    }

    /// Whether node `id` keeps its place as others move: a locked pane,
    /// or a locked container (a group moves only as one, from inside).
    #[must_use]
    pub fn fixed(&self, id: NodeId) -> bool {
        match self.pane_at(id) {
            Some(pane) => self.pane_locked(pane),
            None => self.container(id).is_some_and(|con| con.locked),
        }
    }

    /// Locks container `id`, or unlocks it. A workspace's root never
    /// locks (the one place that rule lives): a group is inside one.
    pub fn set_locked(&mut self, id: NodeId, locked: bool) {
        let root = self.workspaces.values().any(|ws| ws.root == id);
        if let Some(con) = self.con_mut(id) {
            con.locked = locked && !root;
        }
    }

    /// Every workspace, by number.
    pub fn workspaces(&self) -> impl Iterator<Item = (u16, &Workspace)> {
        self.workspaces.iter().map(|(n, ws)| (*n, ws))
    }

    /// Workspace `n`, if it exists.
    #[must_use]
    pub fn workspace(&self, n: u16) -> Option<&Workspace> {
        self.workspaces.get(&n)
    }

    /// The workspace showing.
    #[must_use]
    pub fn current_workspace(&self) -> Option<&Workspace> {
        self.workspaces.get(&self.current)
    }

    pub(crate) fn ws_mut(&mut self, n: u16) -> Option<&mut Workspace> {
        self.workspaces.get_mut(&n)
    }

    /// Workspace `n`, made empty if it does not exist.
    pub(crate) fn ensure_workspace(&mut self, n: u16) -> NodeId {
        if let Some(ws) = self.workspaces.get(&n) {
            return ws.root;
        }
        let root = self.new_container(Layout::SplitH, None);
        let name = self.names.get(&n).cloned().unwrap_or_default();
        self.workspaces.insert(
            n,
            Workspace {
                root,
                name,
                fullscreen: None,
                floating: Vec::new(),
                float_focus: None,
                scope: None,
                layout: None,
            },
        );
        root
    }

    /// The names the config gives workspaces, each named so when it is
    /// made: one there now named as the config named it before (or not
    /// at all) takes its new name, one renamed since keeps its own.
    pub fn set_names(&mut self, names: &BTreeMap<u16, String>) {
        let before = std::mem::replace(&mut self.names, names.clone());
        for (n, ws) in &mut self.workspaces {
            let was = before.get(n).map_or("", String::as_str);
            if ws.name == was {
                ws.name = names.get(n).cloned().unwrap_or_default();
            }
        }
    }

    /// Names workspace `n`, making it if it does not exist.
    pub fn name_workspace(&mut self, n: u16, name: &str) {
        self.ensure_workspace(n);
        if let Some(ws) = self.ws_mut(n) {
            name.clone_into(&mut ws.name);
        }
    }

    /// Never gives again an id `other` has given: the next id is past both
    /// this tree's and `other`'s (a tree restored in place of a live one).
    pub fn give_ids_past(&mut self, other: &Self) {
        self.next_pane = self.next_pane.max(other.next_pane);
    }

    /// Takes pane `pane` out of the tree, wherever it is (tiled or
    /// floating), and tidies: what a pane closed elsewhere leaves. Whether
    /// it was there.
    pub fn forget_pane(&mut self, pane: PaneId) -> bool {
        let mut found = false;
        if let Some(leaf) = self.leaf(pane) {
            self.remove_node(leaf);
            found = true;
        }
        for ws in self.workspaces.values_mut() {
            let before = ws.floating.len();
            ws.floating.retain(|float| float.pane != pane);
            found |= ws.floating.len() != before;
        }
        if found {
            self.tidy();
        }
        found
    }

    /// Gives out pane numbers past `n`: when panes come from elsewhere.
    pub fn number_past(&mut self, n: u32) {
        self.next_pane = self.next_pane.max(n.saturating_add(1));
    }

    /// How many workspaces there are: numbered 1 to this.
    pub const WORKSPACES: u16 = 10;

    /// A pane id never given before. `check` keeps the next one below
    /// `u32::MAX`, so the step never wraps onto an id given before.
    pub fn new_pane(&mut self) -> PaneId {
        let id = PaneId(self.next_pane);
        self.next_pane = self.next_pane.saturating_add(1);
        id
    }

    /// Node `id`.
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    /// Node `id` as a container.
    #[must_use]
    pub fn container(&self, id: NodeId) -> Option<&Container> {
        match &self.nodes.get(id)?.kind {
            Kind::Container(con) => Some(con),
            Kind::Pane(_) => None,
        }
    }

    pub(crate) fn con_mut(&mut self, id: NodeId) -> Option<&mut Container> {
        match &mut self.nodes.get_mut(id)?.kind {
            Kind::Container(con) => Some(con),
            Kind::Pane(_) => None,
        }
    }

    /// The pane leaf `id` holds.
    #[must_use]
    pub fn pane_at(&self, id: NodeId) -> Option<PaneId> {
        match self.nodes.get(id)?.kind {
            Kind::Pane(pane) => Some(pane),
            Kind::Container(_) => None,
        }
    }

    /// The container `id` is a child of.
    #[must_use]
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(id)?.parent
    }

    /// The container `id` is a child of, and its place among the children.
    #[must_use]
    pub fn place(&self, id: NodeId) -> Option<(NodeId, usize)> {
        let parent = self.parent(id)?;
        let index = self
            .container(parent)?
            .children
            .iter()
            .position(|c| *c == id)?;
        Some((parent, index))
    }

    /// The leaf holding tiled pane `pane`.
    #[must_use]
    pub fn leaf(&self, pane: PaneId) -> Option<NodeId> {
        self.nodes
            .iter()
            .find_map(|(id, node)| (node.kind == Kind::Pane(pane)).then_some(id))
    }

    /// The containers above `id`, the nearest first, the root last.
    #[must_use]
    pub fn ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut at = self.parent(id);
        while let Some(node) = at {
            out.push(node);
            at = self.parent(node);
        }
        out
    }

    /// The workspace whose tree holds node `id`.
    #[must_use]
    pub fn workspace_of_node(&self, id: NodeId) -> Option<u16> {
        self.nodes.get(id)?;
        let root = self.ancestors(id).last().copied().unwrap_or(id);
        self.workspaces
            .iter()
            .find_map(|(n, ws)| (ws.root == root).then_some(*n))
    }

    /// The workspace pane `pane` is on, tiled or floating.
    #[must_use]
    pub fn workspace_of(&self, pane: PaneId) -> Option<u16> {
        if let Some((n, _)) = self.float(pane) {
            return Some(n);
        }
        self.workspace_of_node(self.leaf(pane)?)
    }

    /// The panes under node `id`, in order.
    #[must_use]
    pub fn panes_under(&self, id: NodeId) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect_panes(id, &mut out);
        out
    }

    fn collect_panes(&self, id: NodeId, out: &mut Vec<PaneId>) {
        match self.nodes.get(id).map(|node| &node.kind) {
            Some(Kind::Pane(pane)) => out.push(*pane),
            Some(Kind::Container(con)) => {
                for child in &con.children {
                    self.collect_panes(*child, out);
                }
            }
            None => {}
        }
    }

    /// Node `id`'s path: its workspace, then its place among its
    /// parent's children at each level down. None for a node in no
    /// workspace's tree (a floating pane has no leaf).
    #[must_use]
    pub fn path_of(&self, id: NodeId) -> Option<NodePath> {
        let workspace = self.workspace_of_node(id)?;
        let mut steps = Vec::new();
        let mut at = id;
        while let Some((parent, index)) = self.place(at) {
            steps.push(u16::try_from(index + 1).unwrap_or(u16::MAX));
            at = parent;
        }
        steps.push(workspace);
        steps.reverse();
        Some(NodePath(steps))
    }

    /// The node at `path`: a workspace's root, then child `n` (from 1) at
    /// each level down. None where a step names no child.
    #[must_use]
    pub fn node_at(&self, path: &[u16]) -> Option<NodeId> {
        let (workspace, down) = path.split_first()?;
        let mut at = self.workspace(*workspace)?.root;
        for step in down {
            let index = usize::from(step.checked_sub(1)?);
            at = *self.container(at)?.children.get(index)?;
        }
        Some(at)
    }

    /// How deep containers go in containers below a workspace's root,
    /// the deepest of every workspace: 0 for panes straight in the root,
    /// 1 for a container in it, and so on. At most [`MAX_NESTING`]: a
    /// command that would go deeper is refused.
    #[must_use]
    pub fn nesting(&self) -> usize {
        self.containers()
            .into_iter()
            .map(|id| self.ancestors(id).len())
            .max()
            .unwrap_or(0)
    }

    /// Every container, a workspace after the other, each before what it
    /// holds.
    #[must_use]
    pub fn containers(&self) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.workspaces.values().rev().map(|ws| ws.root).collect();
        while let Some(id) = stack.pop() {
            if let Some(con) = self.container(id) {
                out.push(id);
                stack.extend(con.children.iter().rev());
            }
        }
        out
    }

    /// The container that lays out node `id`'s children: a root's only
    /// child when that is a container (the tabs `layout tabbed` put the
    /// workspace's children in), else `id` itself.
    #[must_use]
    pub fn laid_out_by(&self, id: NodeId) -> NodeId {
        if self.parent(id).is_none()
            && let Some(con) = self.container(id)
            && let [only] = con.children[..]
            && self.container(only).is_some_and(|inner| !inner.locked)
        {
            return only;
        }
        id
    }

    /// Sets the layout of the container that lays out container `id`'s
    /// children ([`Self::laid_out_by`]), whatever it was: what the
    /// settings cycle through. A root stays a split: tabs or a stack go
    /// in a container under it.
    pub fn set_container_layout(&mut self, id: NodeId, layout: Layout) {
        let id = self.laid_out_by(id);
        if let Some(con) = self.con_mut(id) {
            if con.layout.is_split() {
                con.last_split = Some(con.layout);
            }
            con.layout = layout;
        }
        if self.parent(id).is_none() {
            self.split_root(id);
        }
    }

    /// Changes node `id`'s share of its container by `step`, within the
    /// bounds.
    pub fn resize_node(&mut self, id: NodeId, step: f32) {
        if let Some(weight) = self.nodes.get(id).map(|node| node.weight) {
            self.set_weight(id, weight + step);
        }
    }

    /// Names container `id`, or takes its name away.
    pub fn label_container(&mut self, id: NodeId, label: Option<String>) {
        if let Some(con) = self.con_mut(id) {
            con.label = label;
        }
    }

    /// The tiled panes of workspace `n`, in order.
    #[must_use]
    pub fn tiled(&self, n: u16) -> Vec<PaneId> {
        self.workspace(n)
            .map(|ws| self.panes_under(ws.root))
            .unwrap_or_default()
    }

    /// Every pane, a workspace after the other, its tiled panes before
    /// its floating ones.
    #[must_use]
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        for ws in self.workspaces.values() {
            self.collect_panes(ws.root, &mut out);
            out.extend(ws.floating.iter().map(|float| float.pane));
        }
        out
    }

    /// The floating pane `pane`, and the workspace it floats over.
    #[must_use]
    pub fn float(&self, pane: PaneId) -> Option<(u16, &Float)> {
        self.workspaces.iter().find_map(|(n, ws)| {
            ws.floating
                .iter()
                .find(|float| float.pane == pane)
                .map(|float| (*n, float))
        })
    }

    /// The leaf focus comes down to from node `id`: through each
    /// container's last focused child.
    #[must_use]
    pub fn focused_leaf_under(&self, id: NodeId) -> Option<NodeId> {
        let mut at = id;
        loop {
            match &self.nodes.get(at)?.kind {
                Kind::Pane(_) => return Some(at),
                Kind::Container(con) => {
                    let last = con.children.len().checked_sub(1)?;
                    at = *con.children.get(con.focus.min(last))?;
                }
            }
        }
    }

    /// The focused tiled pane of workspace `n`.
    #[must_use]
    pub fn focused_tiled(&self, n: u16) -> Option<PaneId> {
        let leaf = self.focused_leaf_under(self.workspace(n)?.root)?;
        self.pane_at(leaf)
    }

    /// The pane that has the focus: the floating one when focus is on the
    /// floating layer, else the focused tiled pane of the workspace
    /// showing.
    #[must_use]
    pub fn focused(&self) -> Option<PaneId> {
        let ws = self.current_workspace()?;
        if let Some(pane) = ws.float_focus
            && ws.floating.iter().any(|float| float.pane == pane)
        {
            return Some(pane);
        }
        self.focused_tiled(self.current)
    }

    /// Gives pane `pane` the focus, showing its workspace. The focused
    /// node is then the pane itself, on every workspace; a floating one
    /// is raised over the others. False when no
    /// such pane is in the tree. Another pane of its workspace shown
    /// fullscreen leaves fullscreen: the focus is never on a pane hidden
    /// behind one (a pane opened behind it, by what is not the person,
    /// goes through [`Self::insert_pane`], which leaves it).
    pub fn set_focus(&mut self, pane: PaneId) -> bool {
        let floating = self.float(pane).map(|(n, _)| n);
        let leaf = self.leaf(pane);
        if floating.is_none() && leaf.is_none() {
            return false;
        }
        if let Some(n) = self.workspace_of(pane)
            && let Some(ws) = self.ws_mut(n)
            && ws.fullscreen.is_some_and(|shown| shown != pane)
        {
            ws.fullscreen = None;
        }
        for ws in self.workspaces.values_mut() {
            ws.scope = None;
        }
        if let Some(n) = floating {
            self.show(n);
            if let Some(ws) = self.ws_mut(n) {
                ws.float_focus = Some(pane);
                // On top: the focus is on what is seen, never on a float
                // another covers (floats are drawn in their order).
                if let Some(at) = ws.floating.iter().position(|float| float.pane == pane) {
                    let float = ws.floating.remove(at);
                    ws.floating.push(float);
                }
            }
            self.note_focus();
            return true;
        }
        let Some(leaf) = leaf else { return false };
        if let Some(n) = self.workspace_of_node(leaf)
            && let Some(ws) = self.ws_mut(n)
        {
            ws.float_focus = None;
        }
        let mut child = leaf;
        for ancestor in self.ancestors(leaf) {
            if let Some(con) = self.con_mut(ancestor)
                && let Some(index) = con.children.iter().position(|c| *c == child)
            {
                con.focus = index;
            }
            child = ancestor;
        }
        if let Some(n) = self.workspace_of_node(leaf) {
            self.show(n);
        }
        self.note_focus();
        true
    }

    /// Where the focus is, everywhere, to put it back later.
    #[must_use]
    pub fn focus_state(&self) -> FocusState {
        FocusState {
            current: self.current,
            previous: self.previous,
            containers: self
                .containers()
                .into_iter()
                .filter_map(|id| {
                    let con = self.container(id)?;
                    Some((id, *con.children.get(con.focus)?))
                })
                .collect(),
            workspaces: self
                .workspaces
                .iter()
                .map(|(n, ws)| (*n, ws.scope, ws.float_focus))
                .collect(),
            panes: self
                .workspaces
                .keys()
                .filter_map(|n| Some((*n, self.focused_tiled(*n)?)))
                .collect(),
            fullscreen: self
                .workspaces
                .iter()
                .filter_map(|(n, ws)| Some((*n, ws.fullscreen?)))
                .collect(),
        }
    }

    /// Puts the focus back where `state` has it, as far as the tree
    /// still has those nodes: a container that went, or lost children,
    /// keeps what focus it has.
    pub fn restore_focus(&mut self, state: &FocusState) {
        self.ensure_workspace(state.current);
        self.current = state.current;
        self.previous = state.previous.filter(|n| *n != state.current);
        for (id, child) in &state.containers {
            if let Some(con) = self.con_mut(*id)
                && let Some(at) = con.children.iter().position(|node| node == child)
            {
                con.focus = at;
            }
        }
        // The focused pane by the pane: a container it was in may have
        // given way since, and the path to it is walked again.
        for (n, pane) in &state.panes {
            if self.workspace_of(*pane) == Some(*n)
                && let Some(leaf) = self.leaf(*pane)
            {
                self.point_at(leaf);
            }
        }
        for (n, scope, float_focus) in &state.workspaces {
            if let Some(ws) = self.ws_mut(*n) {
                ws.scope = *scope;
                ws.float_focus = *float_focus;
            }
        }
        // Fullscreen as it was, on or off (a look round the map ended it,
        // or one was turned on since), where its pane is still on that
        // workspace.
        let numbers: Vec<u16> = self.workspaces.keys().copied().collect();
        for n in numbers {
            let was = state
                .fullscreen
                .iter()
                .find(|(of, _)| *of == n)
                .map(|(_, pane)| *pane)
                .filter(|pane| self.workspace_of(*pane) == Some(n));
            if let Some(ws) = self.ws_mut(n) {
                ws.fullscreen = was;
            }
        }
        self.tidy();
        self.settle_fullscreen();
    }

    /// Shows `pane` fullscreen on its workspace, the focus put on it (a
    /// fullscreen pane has the focus): an undo putting it back as it
    /// was.
    pub fn put_fullscreen(&mut self, pane: PaneId) -> bool {
        if !self.set_focus(pane) {
            return false;
        }
        let Some(n) = self.workspace_of(pane) else {
            return false;
        };
        let Some(ws) = self.ws_mut(n) else {
            return false;
        };
        ws.fullscreen = Some(pane);
        true
    }

    /// Points every container from `leaf` up at it, nothing else
    /// changed (the workspace showing, a float's focus).
    pub(crate) fn point_at(&mut self, leaf: NodeId) {
        let mut child = leaf;
        for ancestor in self.ancestors(leaf) {
            if let Some(con) = self.con_mut(ancestor)
                && let Some(index) = con.children.iter().position(|c| *c == child)
            {
                con.focus = index;
            }
            child = ancestor;
        }
    }

    /// The rule kept where the focus moves by place (a tab stepping
    /// aside, a focus put back, the focus moved between the layers): a
    /// pane shown fullscreen, tiled or floating, that has not the focus
    /// is shown fullscreen no more, unless a float has the focus over it
    /// ([`Self::fullscreen_unfocused`], the rule [`Self::check`] holds).
    /// Never in `tidy`, which runs halfway through an operation that puts
    /// the focus back after it.
    pub fn settle_fullscreen(&mut self) {
        let numbers: Vec<u16> = self.workspaces.keys().copied().collect();
        for n in numbers {
            if self.fullscreen_unfocused(n)
                && let Some(ws) = self.ws_mut(n)
            {
                ws.fullscreen = None;
            }
        }
    }

    /// Whether workspace `n` shows a pane fullscreen that has not the
    /// focus, no float having it over it: the one statement of the rule.
    fn fullscreen_unfocused(&self, n: u16) -> bool {
        let Some(ws) = self.workspace(n) else {
            return false;
        };
        let floats = |pane: PaneId| ws.floating.iter().any(|float| float.pane == pane);
        let focused = ws
            .float_focus
            .filter(|pane| floats(*pane))
            .or_else(|| self.focused_tiled(n));
        let over = ws.float_focus.is_some_and(floats);
        ws.fullscreen
            .is_some_and(|pane| Some(pane) != focused && !over)
    }

    /// A tree an older build stored made one this build would store, as
    /// it is read: each rule [`Tree::check`] gained is met here, so no
    /// file written before it is refused. A workspace whose root is
    /// locked (a lone locked group took its root's place) gets a root of
    /// its own again, the group under it.
    pub fn upgrade(&mut self) {
        let locked: Vec<u16> = self
            .workspaces
            .iter()
            .filter(|(_, ws)| self.container(ws.root).is_some_and(|root| root.locked))
            .map(|(n, _)| *n)
            .collect();
        for n in locked {
            let Some(old) = self.workspace(n).map(|ws| ws.root) else {
                continue;
            };
            let root = self.new_container(Layout::SplitH, None);
            self.attach(root, 0, old);
            if let Some(ws) = self.ws_mut(n) {
                ws.root = root;
            }
        }
        // A workspace past the ten (a layout added by an older build
        // numbered on past them): to a free number, else into the last.
        let past: Vec<u16> = self
            .workspaces
            .keys()
            .copied()
            .filter(|n| !(1..=Self::WORKSPACES).contains(n))
            .collect();
        for n in past {
            let Some(ws) = self.workspaces.remove(&n) else {
                continue;
            };
            let free = (1..=Self::WORKSPACES).find(|free| !self.workspaces.contains_key(free));
            let to = if let Some(free) = free {
                self.workspaces.insert(free, ws);
                free
            } else {
                let last = Self::WORKSPACES;
                let Some(root) = self.workspace(last).map(|into| into.root) else {
                    continue;
                };
                if self
                    .container(ws.root)
                    .is_some_and(|con| !con.children.is_empty())
                {
                    self.attach(root, usize::MAX, ws.root);
                } else {
                    self.free(ws.root);
                }
                if let Some(into) = self.ws_mut(last) {
                    into.floating.extend(ws.floating);
                    into.fullscreen = None;
                    into.scope = None;
                }
                self.tidy();
                last
            };
            if self.current == n {
                self.current = to;
            }
            if self.previous == Some(n) {
                self.previous = Some(to);
            }
            if self.pinned == Some(n) {
                self.pinned = Some(to);
            }
        }
        // Renumbered onto the one gone back to: none to go back to.
        if self.previous == Some(self.current) {
            self.previous = None;
        }
        // A workspace of floats alone stored with no focus: the top one.
        for ws in self.workspaces.values_mut() {
            if ws.float_focus.is_none()
                && let Some(top) = ws.floating.last()
                && self.nodes.get(ws.root).is_some_and(
                    |node| matches!(&node.kind, Kind::Container(con) if con.children.is_empty()),
                )
            {
                ws.float_focus = Some(top.pane);
            }
        }
    }

    /// This tree's arrangement, for another view to take: what is the
    /// open map's alone (the workspace it pins) left behind.
    #[must_use]
    pub fn arrangement(&self) -> Self {
        let mut tree = self.clone();
        tree.pinned = None;
        tree
    }

    /// Keeps workspace `n` through [`Tree::tidy`] although it is empty,
    /// or with none keeps no workspace so.
    pub fn pin(&mut self, n: Option<u16>) {
        self.pinned = n;
    }

    /// Says which workspace was shown before the one showing: what
    /// `workspace back_and_forth` goes to.
    pub fn set_previous(&mut self, n: Option<u16>) {
        self.previous = n.filter(|n| *n != self.current && self.workspaces.contains_key(n));
    }

    /// Shows workspace `n`, remembering the one it replaces.
    pub(crate) fn show(&mut self, n: u16) {
        if n != self.current {
            self.previous = Some(self.current);
            self.current = n;
        }
    }

    // ----- the arena -----

    pub(crate) fn new_container(&mut self, layout: Layout, parent: Option<NodeId>) -> NodeId {
        self.nodes.insert(Node {
            parent,
            weight: 1.0,
            kind: Kind::Container(Container {
                layout,
                children: Vec::new(),
                focus: 0,
                label: None,
                last_split: None,
                locked: false,
                room: false,
            }),
        })
    }

    pub(crate) fn new_leaf(&mut self, pane: PaneId) -> NodeId {
        self.nodes.insert(Node {
            parent: None,
            weight: 1.0,
            kind: Kind::Pane(pane),
        })
    }

    /// Puts node `id` among `parent`'s children at `index` (clamped to
    /// the end).
    pub(crate) fn attach(&mut self, parent: NodeId, index: usize, id: NodeId) {
        if let Some(con) = self.con_mut(parent) {
            let index = index.min(con.children.len());
            con.children.insert(index, id);
        }
        if let Some(node) = self.nodes.get_mut(id) {
            node.parent = Some(parent);
        }
    }

    /// Takes node `id` out of its container, leaving it in the arena with
    /// no parent. The container's focus stays on the child it was on; if
    /// that was `id`, it goes where i3's focus stack sends it: to the
    /// child focused most recently ([`Self::refocus`]).
    pub(crate) fn detach(&mut self, id: NodeId) {
        self.note_focus();
        let mut lost = None;
        if let Some((parent, index)) = self.place(id)
            && let Some(con) = self.con_mut(parent)
        {
            con.children.remove(index);
            if index < con.focus {
                con.focus -= 1;
            } else if index == con.focus {
                lost = Some(parent);
            }
            con.focus = con.focus.min(con.children.len().saturating_sub(1));
        }
        if let Some(node) = self.nodes.get_mut(id) {
            node.parent = None;
        }
        if let Some(parent) = lost {
            self.refocus(parent);
        }
    }

    /// Puts the pane that has the focus last in the focus history, the
    /// one i3 keeps as a focus stack in every container.
    pub(crate) fn note_focus(&mut self) {
        let Some(pane) = self.focused() else { return };
        if self.history.last() == Some(&pane) {
            return;
        }
        self.history.retain(|seen| *seen != pane);
        self.history.push(pane);
    }

    /// How recently a pane under node `id` had the focus: its place in
    /// the history, the later the more recent; none for a node none of
    /// whose panes ever had it.
    fn recency(&self, id: NodeId) -> Option<usize> {
        self.panes_under(id)
            .into_iter()
            .filter_map(|pane| self.history.iter().rposition(|seen| *seen == pane))
            .max()
    }

    /// How recently pane `pane` had the focus.
    fn pane_recency(&self, pane: PaneId) -> Option<usize> {
        self.history.iter().rposition(|seen| *seen == pane)
    }

    /// Container `id` lost its focused child: the focus goes to the
    /// child focused most recently, as i3's `con_next_focused` takes the
    /// next of the container's focus stack (one never focused leaves it
    /// where it is). A workspace's root that had the tiled focus gives it
    /// to a float instead when that was focused more recently: i3 keeps
    /// the floating windows in the workspace's focus stack too.
    fn refocus(&mut self, id: NodeId) {
        let Some(con) = self.container(id) else {
            return;
        };
        let best = con
            .children
            .iter()
            .enumerate()
            .filter_map(|(at, child)| Some((self.recency(*child)?, at)))
            .max();
        if let Some((_, at)) = best
            && let Some(con) = self.con_mut(id)
        {
            con.focus = at;
        }
        if self.parent(id).is_some() {
            return;
        }
        let Some(n) = self.workspace_of_node(id) else {
            return;
        };
        let Some(ws) = self.workspace(n) else { return };
        if ws.float_focus.is_some() {
            return;
        }
        let float = ws
            .floating
            .iter()
            .filter_map(|float| Some((self.pane_recency(float.pane)?, float.pane)))
            .max();
        if let Some((seen, pane)) = float
            && best.is_none_or(|(tiled, _)| seen > tiled)
            && let Some(ws) = self.ws_mut(n)
        {
            ws.float_focus = Some(pane);
        }
    }

    /// The pane that takes the focus on workspace `n` when its focused
    /// float went: the float focused most recently, unless a tiled pane
    /// was focused more recently still (none then: the tiled focus).
    /// One never focused: the top float when nothing is tiled.
    fn next_float_focus(&self, n: u16) -> Option<PaneId> {
        let ws = self.workspace(n)?;
        let float = ws
            .floating
            .iter()
            .filter_map(|float| Some((self.pane_recency(float.pane)?, float.pane)))
            .max();
        let tiled = self.recency(ws.root);
        match float {
            Some((seen, pane)) if tiled.is_none_or(|tiled| seen > tiled) => Some(pane),
            None if self.panes_under(ws.root).is_empty() => ws.floating.last().map(|f| f.pane),
            _ => None,
        }
    }

    /// Takes node `id` out of the tree and frees it, with everything
    /// under it: its container is left as it is, for the caller to tidy
    /// (a group of panes closed together).
    pub fn remove_node(&mut self, id: NodeId) {
        self.detach(id);
        self.free(id);
    }

    /// Puts container `id`'s focus on its child `at`, its children as they
    /// are. Nothing for a node that is no container.
    pub fn focus_child_at(&mut self, id: NodeId, at: usize) {
        if let Some(con) = self.con_mut(id) {
            con.focus = at;
        }
        self.settle_fullscreen();
        self.note_focus();
    }

    /// Sets workspace `n`'s scope: the node `focus` commands keep inside
    /// (a locked group, as a command runs on it), or none.
    pub fn set_workspace_scope(&mut self, n: u16, scope: Option<NodeId>) {
        if let Some(ws) = self.ws_mut(n) {
            ws.scope = scope;
        }
    }

    /// Frees node `id` and everything under it, which must already be out
    /// of its container.
    pub(crate) fn free(&mut self, id: NodeId) {
        if let Some(node) = self.nodes.remove(id)
            && let Kind::Container(con) = node.kind
        {
            for child in con.children {
                self.free(child);
            }
        }
    }

    pub(crate) fn set_weight(&mut self, id: NodeId, weight: f32) {
        if !weight.is_finite() {
            return;
        }
        if let Some(node) = self.nodes.get_mut(id) {
            node.weight = weight.clamp(Self::MIN_WEIGHT, Self::MAX_WEIGHT);
        }
    }

    // ----- keeping the tree minimal -----

    /// Keeps the tree as i3 keeps it: an empty container goes
    /// (`con_on_remove_child`), and a split holding one split across it
    /// that runs along its own container gives way to that one's
    /// children (`tree_flatten`); a container of one is left as it is,
    /// unless it was made for room ([`Container::room`]).
    /// The focus that was on a float gone goes where i3's focus stack
    /// sends it. An empty workspace goes too, unless it is showing or
    /// pinned; a root laid out as tabs or a stack hands that layout to a
    /// container of its children ([`Self::split_root`]).
    pub fn tidy(&mut self) {
        let numbers: Vec<u16> = self.workspaces.keys().copied().collect();
        for n in numbers {
            let Some(root) = self.workspace(n).map(|ws| ws.root) else {
                continue;
            };
            let root = self.normalize(root, true).unwrap_or(root);
            self.split_root(root);
            if let Some(ws) = self.workspace(n)
                && let Some(pane) = ws.float_focus
                && !ws.floating.iter().any(|f| f.pane == pane)
                && self.leaf(pane).is_none()
            {
                let next = self.next_float_focus(n);
                if let Some(ws) = self.ws_mut(n) {
                    ws.float_focus = next;
                }
            }
            let tiled = self.panes_under(root);
            let leaf = self.focused_leaf_under(root);
            let scope = self
                .workspace(n)
                .and_then(|ws| ws.scope)
                .filter(|scope| self.is_scope_of(*scope, leaf));
            let Some(ws) = self.ws_mut(n) else { continue };
            ws.root = root;
            ws.scope = scope;
            ws.fullscreen = ws
                .fullscreen
                .filter(|pane| tiled.contains(pane) || ws.floating.iter().any(|f| f.pane == *pane));
            ws.float_focus = ws
                .float_focus
                .filter(|pane| ws.floating.iter().any(|f| f.pane == *pane));
            // A floating pane shown fullscreen takes the focus back when
            // the float over it (a popup) is gone: never a pane behind it.
            if ws.float_focus.is_none()
                && let Some(shown) = ws.fullscreen
                && ws.floating.iter().any(|f| f.pane == shown)
            {
                ws.float_focus = Some(shown);
            }
            // A workspace left with floats alone: the top one has the
            // focus, never nothing.
            if tiled.is_empty()
                && ws.float_focus.is_none()
                && let Some(top) = ws.floating.last()
            {
                ws.float_focus = Some(top.pane);
            }
            // Named or not (i3's `workspace_show`): the workspace i3
            // goes back to is still named, made again when gone to.
            let empty = tiled.is_empty() && ws.floating.is_empty();
            if empty && n != self.current && self.pinned != Some(n) {
                self.workspaces.remove(&n);
                self.free(root);
            }
        }
        // A closed pane's lock goes with it.
        if !self.locked_panes.is_empty() {
            let locked = std::mem::take(&mut self.locked_panes);
            self.locked_panes = locked
                .into_iter()
                .filter(|pane| self.leaf(*pane).is_some())
                .collect();
        }
        // And its place in the focus history.
        if !self.history.is_empty() {
            let history = std::mem::take(&mut self.history);
            self.history = history
                .into_iter()
                .filter(|pane| self.leaf(*pane).is_some() || self.float(*pane).is_some())
                .collect();
        }
        self.note_focus();
    }

    /// i3's workspace is always a split: root `root` laid out as tabs or
    /// a stack (a tree an older build stored, a shape grafted) holds its
    /// children in a new container of that layout and goes back to the
    /// split it had, as i3's `con_set_layout` on a workspace does.
    fn split_root(&mut self, root: NodeId) {
        let Some(con) = self.container(root) else {
            return;
        };
        if con.layout.is_split() {
            return;
        }
        let (layout, back) = (con.layout, con.last_split.unwrap_or(Layout::SplitH));
        if !con.children.is_empty()
            && self.encapsulate(root).is_some()
            && let Some(inner) = self
                .container(root)
                .and_then(|con| con.children.first().copied())
            && let Some(held) = self.con_mut(inner)
        {
            held.layout = layout;
            held.last_split = Some(back);
        }
        if let Some(con) = self.con_mut(root) {
            con.layout = back;
        }
    }

    /// Container `id`, the root's only child, a plain split (no name, no
    /// lock, not room's tabs), given way to: its children the root's, laid
    /// out as it was. `split_root`'s way back.
    pub(crate) fn give_way_to_root(&mut self, id: NodeId) {
        let Some(root) = self.parent(id) else {
            return;
        };
        let plain = self.container(id).is_some_and(|con| {
            con.layout.is_split() && con.label.is_none() && !con.locked && !con.room
        });
        let only = self.container(root).is_some_and(|con| con.children == [id]);
        if self.parent(root).is_some() || !plain || !only {
            return;
        }
        let Some(con) = self.container(id) else {
            return;
        };
        let (children, focus, layout) = (con.children.clone(), con.focus, con.layout);
        for child in &children {
            if let Some(node) = self.nodes.get_mut(*child) {
                node.parent = Some(root);
            }
        }
        if let Some(held) = self.con_mut(root) {
            held.children = children;
            held.focus = focus;
            held.layout = layout;
        }
        self.nodes.remove(id);
        self.rescope(id, root);
    }

    /// Whether container `scope` is above `leaf`.
    fn is_scope_of(&self, scope: NodeId, leaf: Option<NodeId>) -> bool {
        self.container(scope).is_some()
            && leaf.is_some_and(|leaf| self.ancestors(leaf).contains(&scope))
    }

    /// Normalises the subtree at `id`, and gives the node that takes its
    /// place: itself, or none when it went (an empty container below a
    /// root). A child that is a redundant pair ([`Self::redundant`]) gives
    /// way to its inner container's children, as i3's `tree_flatten`
    /// does.
    fn normalize(&mut self, id: NodeId, is_root: bool) -> Option<NodeId> {
        let (children, focus) = {
            let con = self.container(id)?;
            (con.children.clone(), con.focus)
        };
        let had = !children.is_empty();
        let axis = self.container(id)?.layout.axis();
        let mut kept = Vec::with_capacity(children.len());
        // The focused child followed by what it is now (the one it gave
        // way to), never by its place: a container emptied before it
        // going leaves the focus on it.
        let mut focused = None;
        for (at, child) in children.into_iter().enumerate() {
            let node = if self.container(child).is_none() {
                Some(child)
            } else {
                self.normalize(child, false)
            };
            let Some(node) = node else { continue };
            let node = self.room_given_way(node);
            if let Some(inner) = self.redundant(node, axis) {
                let (grand, inner_focus) = {
                    let con = self.container(inner)?;
                    (con.children.clone(), con.children.get(con.focus).copied())
                };
                let weight = self.nodes.get(node).map_or(1.0, |n| n.weight);
                for child in &grand {
                    if let Some(moved) = self.nodes.get_mut(*child) {
                        moved.weight = weight;
                    }
                }
                if at == focus {
                    focused = inner_focus;
                }
                kept.extend(grand);
                self.nodes.remove(inner);
                self.nodes.remove(node);
                let now = inner_focus.unwrap_or(id);
                self.rescope(inner, now);
                self.rescope(node, now);
                continue;
            }
            if at == focus {
                focused = Some(node);
            }
            kept.push(node);
        }
        for child in &kept {
            if let Some(node) = self.nodes.get_mut(*child) {
                node.parent = Some(id);
            }
        }
        if kept.is_empty() && !is_root {
            self.nodes.remove(id);
            return None;
        }
        let con = self.con_mut(id)?;
        con.children.clone_from(&kept);
        con.focus = focused
            .and_then(|node| kept.iter().position(|child| *child == node))
            .unwrap_or_else(|| con.focus.min(kept.len().saturating_sub(1)));
        if focused.is_none() && had && !kept.is_empty() {
            self.refocus(id);
        }
        Some(id)
    }

    /// The node that takes container `id`'s place: its one child when it
    /// is a container made for room ([`Container::room`]) and the panes
    /// made room for are gone, the child given its share; else itself.
    fn room_given_way(&mut self, id: NodeId) -> NodeId {
        let Some(con) = self.container(id) else {
            return id;
        };
        let [only] = con.children[..] else {
            return id;
        };
        if !con.room || con.locked {
            return id;
        }
        let weight = self.nodes.get(id).map_or(1.0, |node| node.weight);
        if let Some(child) = self.nodes.get_mut(only) {
            child.weight = weight;
        }
        self.nodes.remove(id);
        self.rescope(id, only);
        only
    }

    /// The inner container when node `id`, a child of a container along
    /// `axis`, is a redundant pair i3's `tree_flatten` takes away: a split
    /// holding one split only, the inner one across it and along `axis`.
    /// A named or locked container is never taken away.
    fn redundant(&self, id: NodeId, axis: Axis) -> Option<NodeId> {
        let con = self.container(id)?;
        let [inner] = con.children[..] else {
            return None;
        };
        let held = self.container(inner)?;
        let plain = |c: &Container| c.layout.is_split() && c.label.is_none() && !c.locked;
        (plain(con)
            && plain(held)
            && con.layout.axis() != held.layout.axis()
            && held.layout.axis() == axis)
            .then_some(inner)
    }

    /// Moves a scope that named `gone` to `now`, the node that took its
    /// place, when that is a container.
    fn rescope(&mut self, gone: NodeId, now: NodeId) {
        let now = self.container(now).is_some().then_some(now);
        for ws in self.workspaces.values_mut() {
            if ws.scope == Some(gone) {
                ws.scope = now;
            }
        }
    }

    // ----- the invariants -----

    /// Whether the tree is one its own methods could have made:
    ///
    /// * it is within [`MAX_NODES`] and [`MAX_DEPTH`] ([`Self::check_size`]);
    /// * the workspace showing exists, and every root is a split container with
    ///   no parent;
    /// * every node of the arena is in exactly one workspace's tree, and
    ///   each child names its container as its parent;
    /// * only a root is an empty container, and each container's `focus`
    ///   indexes one of its children;
    /// * every weight is finite and within the bounds;
    /// * every pane is in the tree once, tiled or floating, and no pane
    ///   id is at or past the next one to give;
    /// * a floating pane lies within its workspace;
    /// * a workspace's floating focus floats over it, its fullscreen pane
    ///   is on it, and its scope is a container above its focused tiled
    ///   pane.
    ///
    /// # Errors
    ///
    /// The first of these that does not hold.
    pub fn check(&self) -> Result<(), Invalid> {
        let bad = |why: String| Err(Invalid(why));
        self.check_size()?;
        if !self.workspaces.contains_key(&self.current) {
            return bad(format!(
                "workspace {} is showing but does not exist",
                self.current
            ));
        }
        let mut seen = BTreeSet::new();
        let mut panes = BTreeSet::new();
        for (n, ws) in &self.workspaces {
            if !(1..=Self::WORKSPACES).contains(n) {
                return bad(format!("workspace {n} is past 1 to {}", Self::WORKSPACES));
            }
            if self.container(ws.root).is_none() || self.parent(ws.root).is_some() {
                return bad(format!("workspace {n}'s root is not a top container"));
            }
            if self.container(ws.root).is_some_and(|root| root.locked) {
                return bad(format!("workspace {n}'s root is locked"));
            }
            if self
                .container(ws.root)
                .is_some_and(|root| !root.layout.is_split())
            {
                return bad(format!("workspace {n}'s root is not a split"));
            }
            self.check_node(ws.root, &mut seen, &mut panes)?;
            self.check_workspace(*n, ws, &mut panes)?;
        }
        if seen.len() != self.nodes.len() {
            return bad("a node is in no workspace's tree".to_owned());
        }
        if let Some(pane) = panes
            .iter()
            .find(|pane| pane.0 >= self.next_pane || pane.0 == 0)
        {
            return bad(format!("pane {pane} is past the next pane id"));
        }
        if self.next_pane == u32::MAX {
            return bad("the next pane id is at its last value".to_owned());
        }
        if let Some(n) = self.previous
            && (n == self.current || !(1..=Self::WORKSPACES).contains(&n))
        {
            return bad(format!("the previous workspace {n} is not another one"));
        }
        Ok(())
    }

    /// Whether the tree is small enough to walk: at most [`MAX_NODES`]
    /// nodes and floating panes, and no node more than [`MAX_DEPTH`]
    /// containers below its workspace's root. Walked with a stack of its
    /// own, never down the call stack, and each node once (a node two
    /// containers name, or a loop, stops it), so a tree read from a file
    /// can be checked before anything else walks it, however it was
    /// written.
    ///
    /// # Errors
    ///
    /// The tree is too big or too deep.
    pub fn check_size(&self) -> Result<(), Invalid> {
        let floats: usize = self.workspaces.values().map(|ws| ws.floating.len()).sum();
        if self.nodes.len().saturating_add(floats) > MAX_NODES {
            return Err(Invalid(format!(
                "it holds more than {MAX_NODES} nodes and floating panes"
            )));
        }
        let mut seen = BTreeSet::new();
        let mut stack: Vec<(NodeId, usize)> =
            self.workspaces.values().map(|ws| (ws.root, 0)).collect();
        while let Some((id, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Err(Invalid(format!(
                    "it goes more than {MAX_DEPTH} containers deep"
                )));
            }
            if !seen.insert(id) {
                return Err(Invalid("a node is in the tree twice".to_owned()));
            }
            if let Some(con) = self.container(id) {
                stack.extend(con.children.iter().map(|child| (*child, depth + 1)));
            }
        }
        Ok(())
    }

    /// The tree under `root` meets [`Self::check`]'s rules, walked with a
    /// stack of its own (a stored tree is not trusted to be shallow).
    fn check_node(
        &self,
        root: NodeId,
        seen: &mut BTreeSet<NodeId>,
        panes: &mut BTreeSet<PaneId>,
    ) -> Result<(), Invalid> {
        let bad = |why: &str| Err(Invalid(why.to_owned()));
        let mut stack = vec![(root, true)];
        while let Some((id, is_root)) = stack.pop() {
            let Some(node) = self.nodes.get(id) else {
                return bad("a child is not in the arena");
            };
            if !seen.insert(id) {
                return bad("a node is in the tree twice");
            }
            if !node.weight.is_finite()
                || !(Self::MIN_WEIGHT..=Self::MAX_WEIGHT).contains(&node.weight)
            {
                return bad("a weight is out of bounds");
            }
            match &node.kind {
                Kind::Pane(pane) => {
                    if !panes.insert(*pane) {
                        return bad("a pane is in the tree twice");
                    }
                }
                Kind::Container(con) => {
                    if con.children.is_empty() && !is_root {
                        return bad("a container below the root is empty");
                    }
                    if con.focus >= con.children.len().max(1) {
                        return bad("a container's focus is past its children");
                    }
                    for child in con.children.iter().rev() {
                        if self.parent(*child) != Some(id) {
                            return bad("a child does not name its container as its parent");
                        }
                        stack.push((*child, false));
                    }
                }
            }
        }
        Ok(())
    }

    fn check_workspace(
        &self,
        n: u16,
        ws: &Workspace,
        panes: &mut BTreeSet<PaneId>,
    ) -> Result<(), Invalid> {
        let bad = |why: &str| Err(Invalid(format!("workspace {n}: {why}")));
        for float in &ws.floating {
            if !panes.insert(float.pane) {
                return bad("a floating pane is in the tree twice");
            }
            let past = |at: u16, size: u16| u32::from(at) + u32::from(size) > 100;
            if float.w == 0 || float.h == 0 || past(float.x, float.w) || past(float.y, float.h) {
                return bad("a floating pane lies outside the workspace");
            }
        }
        let floats = |pane: PaneId| ws.floating.iter().any(|float| float.pane == pane);
        if ws.float_focus.is_some_and(|pane| !floats(pane)) {
            return bad("the floating focus does not float over it");
        }
        let tiled = self.panes_under(ws.root);
        if ws
            .fullscreen
            .is_some_and(|pane| !floats(pane) && !tiled.contains(&pane))
        {
            return bad("the fullscreen pane is not on it");
        }
        let focused = ws
            .float_focus
            .filter(|pane| floats(*pane))
            .or_else(|| self.focused_tiled(n));
        // A workspace with a pane has a focused pane.
        if focused.is_none() && !ws.floating.is_empty() {
            return bad("floating panes and none has the focus");
        }
        // The focus is where it can be seen: on the pane shown
        // fullscreen, or on a pane floating over it.
        if self.fullscreen_unfocused(n) {
            return bad("the fullscreen pane does not have the focus");
        }
        let leaf = self.focused_leaf_under(ws.root);
        if ws.scope.is_some_and(|scope| !self.is_scope_of(scope, leaf)) {
            return bad("the scope is not a container above the focused pane");
        }
        Ok(())
    }

    /// Whether [`Tree::tidy`] would change nothing of the tree's shape: no
    /// container below a root is empty, and no pair is redundant.
    #[must_use]
    pub fn is_minimal(&self) -> bool {
        self.nodes.values().all(|node| {
            let Kind::Container(con) = &node.kind else {
                return true;
            };
            if node.parent.is_none() && !con.layout.is_split() {
                return false;
            }
            if con.children.is_empty() {
                return node.parent.is_none();
            }
            if con.room && !con.locked && con.children.len() == 1 {
                return false;
            }
            let axis = con.layout.axis();
            con.children
                .iter()
                .all(|child| self.redundant(*child, axis).is_none())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree whose first workspace holds `depth` containers, each in the
    /// one above it, and one pane at the bottom.
    fn chain(depth: usize) -> Tree {
        let mut tree = Tree::new();
        let pane = tree.new_pane();
        let root = tree.ensure_workspace(1);
        let mut at = root;
        for level in 0..depth {
            let layout = if level % 2 == 0 {
                Layout::SplitV
            } else {
                Layout::SplitH
            };
            let con = tree.new_container(layout, None);
            tree.attach(at, 0, con);
            at = con;
        }
        let leaf = tree.new_leaf(pane);
        tree.attach(at, 0, leaf);
        tree
    }

    #[test]
    fn a_tree_too_deep_or_too_big_is_refused_and_the_check_itself_holds() {
        assert_eq!(chain(MAX_DEPTH - 1).check(), Ok(()), "deep, but within");
        let deep = chain(1000).check();
        assert!(
            deep.as_ref()
                .is_err_and(|why| why.0.contains("containers deep")),
            "{deep:?}"
        );
        // Far past what a walk down the call stack would survive.
        assert!(chain(200_000).check().is_err());
        let mut wide = Tree::new();
        let root = wide.ensure_workspace(1);
        for _ in 0..MAX_NODES {
            let pane = wide.new_pane();
            let leaf = wide.new_leaf(pane);
            wide.attach(root, usize::MAX, leaf);
        }
        let big = wide.check();
        assert!(
            big.as_ref().is_err_and(|why| why.0.contains("nodes")),
            "{big:?}"
        );
    }

    #[test]
    fn an_arrangement_taken_leaves_the_maps_pin_behind() {
        let mut tree = Tree::new();
        tree.pin(Some(2));
        assert_eq!(
            tree.arrangement().pinned,
            None,
            "another view never opened the map"
        );
    }

    #[test]
    fn removing_a_child_before_the_focus_keeps_the_focus_on_its_pane() {
        let mut tree = Tree::new();
        let panes: Vec<PaneId> = (0..4)
            .map(|_| {
                let pane = tree.new_pane();
                tree.insert_pane(pane);
                pane
            })
            .collect();
        assert!(tree.set_focus(panes[2]));
        let Some(first) = tree.leaf(panes[0]) else {
            panic!("no leaf for {:?}", panes[0]);
        };
        tree.remove_node(first);
        tree.forget_pane(panes[0]);
        assert_eq!(tree.focused(), Some(panes[2]));
        assert!(tree.check().is_ok(), "{:?}", tree.check());
    }

    #[test]
    fn a_node_s_path_is_its_place_at_each_level_and_leads_back_to_it() {
        let mut tree = Tree::new();
        let panes: Vec<PaneId> = (0..3)
            .map(|_| {
                let pane = tree.new_pane();
                tree.insert_pane(pane);
                pane
            })
            .collect();
        for (at, pane) in panes.iter().enumerate() {
            let Some(leaf) = tree.leaf(*pane) else {
                panic!("a leaf for {pane:?}");
            };
            let Some(path) = tree.path_of(leaf) else {
                panic!("a path for {pane:?}");
            };
            let place = u16::try_from(at + 1).unwrap_or_default();
            assert_eq!(path.steps(), [1, place]);
            assert_eq!(path.label(), place);
            assert_eq!(path.to_string(), format!("1{place}"));
            assert_eq!(tree.node_at(path.steps()), Some(leaf));
        }
        assert_eq!(tree.node_at(&[1, 4]), None, "no fourth child");
        assert_eq!(tree.node_at(&[2]), None, "no workspace 2");
        assert_eq!(NodePath(vec![1, 12, 3]).to_string(), "1/12/3");
    }
}
