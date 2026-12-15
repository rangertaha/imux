//! What the command line says: a [`Note`] in words, and the names of
//! nodes.

use super::Manager;
use crate::app::App;
use crate::command::Command;
use crate::note::{Note, Resized, What};
use crate::tree::{Axis, Layout, NodeId};

fn what(what: What) -> &'static str {
    match what {
        What::Pane => "pane",
        What::Container => "container",
    }
}

fn container_kind(layout: Layout) -> &'static str {
    match layout {
        Layout::SplitH => "hsplit",
        Layout::SplitV => "vsplit",
        Layout::TabbedH => "tabbed container",
        Layout::TabbedV => "tabs at the left",
        Layout::TabbedB => "tabs at the bottom",
        Layout::TabbedR => "tabs at the right",
        Layout::Stacking => "stacking container",
        Layout::Cards => "stack of cards",
        Layout::Carousel => "carousel",
    }
}

impl<A: App> Manager<A> {
    /// A container's name in a message: its label, its layout, and how
    /// many panes it holds.
    #[must_use]
    pub fn container_name(&self, id: NodeId) -> String {
        let Some(con) = self.tree.container(id) else {
            return String::new();
        };
        let label = con
            .label
            .as_deref()
            .map(|label| format!("{label} "))
            .unwrap_or_default();
        // A workspace's layout is that of the tabs its children are in.
        let layout = self
            .tree
            .container(self.tree.laid_out_by(id))
            .map_or(con.layout, |by| by.layout);
        format!(
            "{label}{} ({})",
            layout.long_name(),
            self.tree.panes_under(id).len()
        )
    }

    /// The name of one of the model's node states, as `stats` shows it:
    /// a pane's name, `workspace N` for a root, or a container's label
    /// or layout with its number.
    pub(super) fn state_name(&self, state: &str) -> String {
        if let Some(pane) = self
            .tree
            .panes()
            .into_iter()
            .find(|pane| format!("p{pane}") == state)
        {
            return self.pane_name(pane);
        }
        let found = self
            .tree
            .containers()
            .into_iter()
            .find(|id| super::container_state(*id) == state);
        let Some((id, con)) = found.and_then(|id| Some((id, self.tree.container(id)?))) else {
            return state.to_owned();
        };
        match (self.tree.parent(id), self.tree.workspace_of_node(id)) {
            (None, Some(n)) => format!("workspace {n}"),
            _ => format!(
                "{} {}",
                con.label.as_deref().unwrap_or(con.layout.name()),
                id.index()
            ),
        }
    }

    /// The key that runs `command`, as bound, else the command itself.
    pub(crate) fn key_or_command(&self, command: &Command) -> String {
        self.mod_key_of(command)
            .unwrap_or_else(|| format!(":{command}"))
    }

    /// `note` in words.
    // One arm a note: a table, which reads best in one piece.
    #[allow(clippy::too_many_lines)]
    pub(super) fn describe(&self, note: &Note) -> String {
        match note {
            Note::FloatingHasFocus => {
                let key =
                    self.key_or_command(&Command::Focus(crate::command::FocusArg::ModeToggle));
                format!("A floating pane: {key} goes back to the tiling")
            }
            Note::FullscreenHasFocus => {
                format!(
                    "A fullscreen pane: {} shows the others",
                    self.key_or_command(&Command::FullscreenToggle)
                )
            }
            Note::NoPane(dir) => format!("No pane {}", dir.word()),
            Note::NoNode => "No node that way".to_owned(),
            Note::TopOfTree => "The workspace: the top of the tree".to_owned(),
            Note::ScopeContainer(id) => format!(
                "Focus: container {} · {} goes back down",
                self.container_name(*id),
                self.key_or_command(&Command::Focus(crate::command::FocusArg::Child))
            ),
            Note::ScopePane(pane) => format!("Focus: {}", self.pane_name(*pane)),
            Note::RootDoesNotMove => "The workspace does not move".to_owned(),
            Note::PaneLocked => format!("locked: it stays where it is · {}", self.unlocks()),
            Note::InLockedGroup => format!("locked: its group moves as one · {}", self.unlocks()),
            Note::Swapped(kind, dir) => {
                format!("Moved the {} {}: swapped", what(*kind), dir.word())
            }
            Note::MovedInto(kind, dir, layout) => format!(
                "Moved the {} {} into the {} (down the tree)",
                what(*kind),
                dir.word(),
                container_kind(*layout)
            ),
            Note::MovedOut(kind, dir) => {
                format!(
                    "Moved the {} {} out of its container (up the tree)",
                    what(*kind),
                    dir.word()
                )
            }
            Note::AtEdge(dir) => format!("Already at the {} edge of the workspace", dir.word()),
            Note::Wrapped(kind, dir, axis) => format!(
                "Moved the {} {}: the workspace now splits {} around it",
                what(*kind),
                dir.word(),
                if *axis == Axis::Horizontal {
                    "horizontally"
                } else {
                    "vertically"
                }
            ),
            Note::CannotSend => "Move a pane or a container to a workspace".to_owned(),
            Note::AlreadyOn(n) => format!("Already on workspace {n}"),
            Note::Sent(kind, n) => format!("Sent the {} to workspace {n}", what(*kind)),
            Note::FloatAt(x, y) => format!("Floating at {x}%, {y}%"),
            Note::FloatSize(w, h) => format!("Floating size {w}% × {h}%"),
            Note::LayoutSet(container, layout) => format!(
                "Layout of {}: {}",
                if *container {
                    "the container"
                } else {
                    "the pane's container"
                },
                layout.name()
            ),
            Note::FloatingNoLayout => "A floating pane has no layout".to_owned(),
            Note::Resized(who, weight) => format!(
                "Resized {}: weight {weight:.2}",
                match who {
                    Resized::Pane => "the pane",
                    Resized::Container => "the container",
                    Resized::Ancestor => "its container",
                }
            ),
            Note::NothingToResize => "Nothing to resize that way".to_owned(),
            Note::Even => "Even sizes".to_owned(),
            Note::Split(layout, container) => format!(
                "{}{}",
                if *layout == Layout::SplitV {
                    "Split vertical: the next pane opens below"
                } else {
                    "Split horizontal: the next pane opens to the right"
                },
                if *container { " of the container" } else { "" }
            ),
            Note::Tiled => "Tiled".to_owned(),
            Note::Floated => format!(
                "Floating: {} moves it · resize mode sizes it · {} back to the tiling",
                self.move_keys(),
                self.key_or_command(&Command::FloatingToggle)
            ),
            Note::FocusTiling => "Focus: tiling".to_owned(),
            Note::NoTiled => "No tiled pane".to_owned(),
            Note::NoFloating => "No floating pane".to_owned(),
            Note::FocusFloating => "Focus: floating".to_owned(),
            Note::NothingToFold => {
                "Nothing to fold: this pane is alone in its container".to_owned()
            }
            Note::AlreadyFolded => "Already folded".to_owned(),
            Note::Folded(count) => format!("Folded {count} nodes into tabs"),
            Note::NotFolded => "Not inside a folded container".to_owned(),
            Note::Unfolded(layout) => format!("Unfolded to {}", layout.long_name()),
            Note::FoldedAll(0) => "Nothing to fold".to_owned(),
            Note::FoldedAll(count) => format!("Folded {count} containers into tabs"),
            Note::UnfoldedAll(0) => "Nothing folded".to_owned(),
            Note::UnfoldedAll(count) => format!("Unfolded {count} containers"),
            Note::Killed(panes, true) => {
                format!(
                    "Closed the container: {} pane(s) (undo brings them back)",
                    panes.len()
                )
            }
            Note::Killed(..) => "Killed the pane (undo brings it back)".to_owned(),
        }
    }
}
