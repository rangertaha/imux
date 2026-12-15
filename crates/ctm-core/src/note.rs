//! [`Note`]: what a command on the tree did, or why it did nothing.
//!
//! The tree's methods return one instead of text, so a test asserts on
//! what happened and the manager, which knows the panes' names and the
//! `$mod` key, words it for the command line.

use crate::tree::{Axis, Direction, Layout, NodeId, PaneId};

/// The kind of node a command acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// A pane.
    Pane,
    /// A container, with everything in it.
    Container,
}

/// Whose weight a resize changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resized {
    /// The focused pane's.
    Pane,
    /// The focused container's.
    Container,
    /// A container above the focused node: the nearest that runs the way
    /// of the resize.
    Ancestor,
}

/// What a command did, or why it did nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    /// Focus is on a floating pane, which has no neighbours.
    FloatingHasFocus,
    /// A pane is shown fullscreen: the others are hidden, so the focus
    /// stays on it, as i3 keeps it.
    FullscreenHasFocus,
    /// No pane lies that way.
    NoPane(Direction),
    /// With a container focused: no node lies that way.
    NoNode,
    /// The focused node is the workspace: there is nothing above it.
    TopOfTree,
    /// A container is the focused node now.
    ScopeContainer(NodeId),
    /// A pane is the focused node now.
    ScopePane(PaneId),
    /// A workspace does not move.
    RootDoesNotMove,
    /// The pane is locked in its place: it does not move.
    PaneLocked,
    /// The node is inside a locked group: the group moves as one.
    InLockedGroup,
    /// The node swapped places with the pane beside it.
    Swapped(What, Direction),
    /// The node went into the container beside it: down the tree.
    MovedInto(What, Direction, Layout),
    /// The node left its container: up the tree.
    MovedOut(What, Direction),
    /// The node is at that edge of the workspace already.
    AtEdge(Direction),
    /// The workspace was wrapped in a new split around the node.
    Wrapped(What, Direction, Axis),
    /// Only a tiled pane or a container goes to another workspace.
    CannotSend,
    /// The node is on that workspace already.
    AlreadyOn(u16),
    /// The node went to that workspace.
    Sent(What, u16),
    /// A floating pane moved: its new left and top.
    FloatAt(u16, u16),
    /// A floating pane was resized: its new width and height.
    FloatSize(u16, u16),
    /// A container's layout was set: whether the container itself is the
    /// focused node (else it is the focused pane's), and the layout.
    LayoutSet(bool, Layout),
    /// A floating pane is in no container, so there is no layout to set.
    FloatingNoLayout,
    /// A weight changed, to this.
    Resized(Resized, f32),
    /// No container above the focused node runs the way of the resize.
    NothingToResize,
    /// The focused pane's siblings all have the same weight now.
    Even,
    /// The next pane opens beside the focused node, along this split;
    /// whether the focused node is a container.
    Split(Layout, bool),
    /// The floating pane is tiled again.
    Tiled,
    /// The pane floats.
    Floated,
    /// Focus went to the tiling.
    FocusTiling,
    /// Focus left the floating layer, and there is no tiled pane.
    NoTiled,
    /// There is no floating pane to focus.
    NoFloating,
    /// Focus went to the floating layer.
    FocusFloating,
    /// The focused pane is alone in its container.
    NothingToFold,
    /// The container is tabbed or stacking already.
    AlreadyFolded,
    /// A split became tabs: how many nodes it holds.
    Folded(usize),
    /// No container above the focused pane is tabbed or stacking.
    NotFolded,
    /// A tabbed or stacking container became this split again.
    Unfolded(Layout),
    /// `collapse all`: how many splits became tabs.
    FoldedAll(usize),
    /// `expand all`: how many tabbed or stacking containers became splits.
    UnfoldedAll(usize),
    /// These panes were closed; whether as a container.
    Killed(Vec<PaneId>, bool),
}

impl Note {
    /// Whether it says a step was refused (a lock keeps the node where
    /// it is): what fails the call that asked, as every refusal does.
    #[must_use]
    pub const fn refused(&self) -> bool {
        matches!(self, Self::PaneLocked | Self::InLockedGroup)
    }
}
