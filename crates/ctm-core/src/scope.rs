//! Scope: the focused node.
//!
//! Focus sits on one node of the tree: a pane, or one of the containers
//! above the focused tiled pane, up to the workspace's root. Every
//! command acts on that node: move, kill, layout, split, resize, send to
//! a workspace. `focus parent` takes it up a level, `focus child` down.

use crate::note::Note;
use crate::tree::{Layout, NodeId, PaneId, Tree};

/// The focused node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// A floating pane, which is in no container.
    Floating(PaneId),
    /// A node of the workspace's tree: a pane's leaf, or a container.
    Node(NodeId),
}

/// One step of the path from the workspace to the focused pane, as the
/// bar's scope line shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopePart {
    /// What the step is.
    pub step: ScopeStep,
    /// Whether it is the focused node.
    pub on: bool,
}

/// A step of the scope line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeStep {
    /// The workspace's root: its number, label and layout.
    Workspace(u16, Option<String>, Layout),
    /// A container below the root: its label and layout.
    Container(Option<String>, Layout),
    /// The focused pane, and whether it floats.
    Pane(PaneId, bool),
}

impl Tree {
    /// The focused node, when a pane has the focus.
    #[must_use]
    pub fn scope(&self) -> Option<Focus> {
        let pane = self.focused()?;
        if self.float(pane).is_some() {
            return Some(Focus::Floating(pane));
        }
        self.scoped_container()
            .or_else(|| self.leaf(pane))
            .map(Focus::Node)
    }

    /// The focused node when it is in the tiling: a container, or the
    /// focused pane's leaf.
    #[must_use]
    pub fn scope_node(&self) -> Option<NodeId> {
        match self.scope()? {
            Focus::Node(id) => Some(id),
            Focus::Floating(_) => None,
        }
    }

    /// The focused container, when the focused node is one.
    #[must_use]
    pub fn scoped_container(&self) -> Option<NodeId> {
        let pane = self.focused()?;
        if self.float(pane).is_some() {
            return None;
        }
        self.current_workspace()?.scope
    }

    /// `focus parent`: the container above the focused node becomes the
    /// focused node.
    pub fn focus_parent(&mut self) -> Option<Note> {
        let node = self.scope_node()?;
        // Never out of what is shown fullscreen (i3's
        // `con_fullscreen_permits_focusing`).
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let Some(parent) = self.parent(node) else {
            return Some(Note::TopOfTree);
        };
        self.ws_mut(self.current)?.scope = Some(parent);
        Some(Note::ScopeContainer(parent))
    }

    /// `focus child`: the focused node goes one level down, towards the
    /// focused pane.
    pub fn focus_child(&mut self) -> Option<Note> {
        let pane = self.focused()?;
        let Some(scope) = self.scoped_container() else {
            return Some(Note::ScopePane(pane));
        };
        let leaf = self.leaf(pane)?;
        let below = std::iter::once(leaf)
            .chain(self.ancestors(leaf))
            .find(|node| self.parent(*node) == Some(scope))?;
        let next = (below != leaf).then_some(below);
        self.ws_mut(self.current)?.scope = next;
        Some(next.map_or(Note::ScopePane(pane), Note::ScopeContainer))
    }

    /// Gives `pane` the focus and, when `node` is a container still above
    /// it, keeps that container the focused node: what a command that
    /// rearranged the tree around the focused node ends with.
    pub(crate) fn keep_scope(&mut self, node: NodeId, pane: PaneId) {
        self.set_focus(pane);
        let above = self
            .leaf(pane)
            .is_some_and(|leaf| self.ancestors(leaf).contains(&node));
        if above
            && self.container(node).is_some()
            && let Some(ws) = self.ws_mut(self.current)
        {
            ws.scope = Some(node);
        }
    }

    /// `focus child N`: the child numbered `n` (from 1) of the focused
    /// container, or of the focused pane's container, focused as a unit.
    pub fn focus_child_numbered(&mut self, n: u16) -> Option<Note> {
        let node = self.scoped_container().or_else(|| {
            self.focused()
                .and_then(|pane| self.leaf(pane))
                .and_then(|leaf| self.parent(leaf))
        })?;
        self.focus_child_of(node, n)
    }

    /// Child `n` (from 1) of container `node`, focused as a unit: false
    /// when it has no such child.
    pub fn focus_child_of(&mut self, node: NodeId, n: u16) -> Option<Note> {
        // Refused while a pane is fullscreen, as every focus key is.
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let child = *self
            .container(node)?
            .children
            .get(usize::from(n.checked_sub(1)?))?;
        self.focus_node(child);
        None
    }

    /// `focus sibling …` (i3's `focus next|prev sibling`): the focused
    /// node's sibling that way, focused as a unit; past the first or the
    /// last, none.
    pub fn focus_sibling(&mut self, which: crate::command::Sibling) -> Option<Note> {
        use crate::command::Sibling;
        if self.workspace(self.current)?.fullscreen.is_some() {
            return Some(Note::FullscreenHasFocus);
        }
        let node = self.scope_node()?;
        let parent = self.parent(node)?;
        let children = self.container(parent)?.children.clone();
        let at = children.iter().position(|child| *child == node)?;
        let len = children.len();
        let to = match which {
            Sibling::Next if at + 1 < len => at + 1,
            Sibling::Prev if at > 0 => at - 1,
            Sibling::Next | Sibling::Prev => return Some(Note::NoNode),
            Sibling::First => 0,
            Sibling::Last => len - 1,
        };
        self.focus_node(children[to]);
        None
    }

    /// Focuses node `id` as a unit, showing its workspace: a pane gets
    /// the focus; a container becomes the focused node, with the pane
    /// last focused inside it; an empty root only shows its workspace.
    /// False when no such node is in the tree.
    pub fn focus_node(&mut self, id: NodeId) -> bool {
        let Some(n) = self.workspace_of_node(id) else {
            return false;
        };
        if let Some(pane) = self.pane_at(id) {
            return self.set_focus(pane);
        }
        self.show(n);
        let Some(pane) = self
            .focused_leaf_under(id)
            .and_then(|leaf| self.pane_at(leaf))
        else {
            return true;
        };
        self.set_focus(pane);
        if let Some(ws) = self.ws_mut(n) {
            ws.scope = Some(id);
        }
        true
    }

    /// The path from the workspace to the focused pane, the focused node
    /// marked: what the bar shows.
    #[must_use]
    pub fn scope_line(&self) -> Vec<ScopePart> {
        let Some(pane) = self.focused() else {
            return Vec::new();
        };
        let floating = self.float(pane).is_some();
        let scope = self.scope_node();
        let leaf = self.leaf(pane);
        let mut parts: Vec<ScopePart> = leaf
            .map(|leaf| self.ancestors(leaf))
            .unwrap_or_default()
            .into_iter()
            .rev()
            .filter_map(|id| {
                let con = self.container(id)?;
                let step = if self.parent(id).is_none() {
                    ScopeStep::Workspace(self.current, con.label.clone(), con.layout)
                } else {
                    ScopeStep::Container(con.label.clone(), con.layout)
                };
                Some(ScopePart {
                    step,
                    on: scope == Some(id),
                })
            })
            .collect();
        parts.push(ScopePart {
            step: ScopeStep::Pane(pane, floating),
            on: floating || scope == leaf,
        });
        parts
    }
}
