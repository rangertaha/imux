//! The register: what the map's `y` (`yank`) and `d` (`delete`) keep of
//! the nodes selected, and `p` (`put`) places after the focused node, on
//! any workspace. A yank keeps which panes, never a copy: every put shows
//! those very panes again in places of their own, as pointers do (one
//! terminal seen from several places, typed into from any). A delete
//! takes the nodes out of the tree with their panes running on: the first
//! put places those very panes, a move, and leaves them yanked for the
//! next. Panes deleted and never put run on out of the view, as hidden
//! panes do.

use super::Manager;
use crate::app::App;
use crate::command::ScrollBy;
use crate::ops::Shape;
use crate::scope::Focus;
use crate::tree::PaneId;

/// What the register holds: one node or more, each in its shape.
#[derive(Debug, Clone)]
pub(crate) enum Register {
    /// Panes yanked, in their shapes: a put shows them again.
    Yanked(Vec<Shape>),
    /// Panes taken out of the tree, running on, in their shapes.
    Deleted(Vec<Shape>),
}

impl<A: App> Manager<A> {
    /// Whether pane `pane` is held deleted: out of the tree, never
    /// placeless (a put shows it in its own place again), and run on
    /// when its places close.
    pub(crate) fn held_deleted(&self, pane: PaneId) -> bool {
        matches!(&self.register, Some(Register::Deleted(shapes))
            if shapes.iter().any(|shape| shape.panes().contains(&pane)))
    }

    /// Node `focus` as a shape: a floating pane alone, or a tiled node
    /// with what is under it.
    fn shape_of_focus(&self, focus: Focus) -> Option<Shape> {
        match focus {
            Focus::Floating(pane) => self
                .tree
                .float(pane)
                .is_some()
                .then(|| self.tree.pane_shape(pane)),
            Focus::Node(id) => self.tree.shape_of(id),
        }
    }

    /// `nodes` with none under another of them (a container selected
    /// with a pane inside it is the container), in their order.
    fn outermost(&self, nodes: &[Focus]) -> Vec<Focus> {
        let tiled: Vec<_> = nodes
            .iter()
            .filter_map(|focus| match focus {
                Focus::Node(id) => Some(*id),
                Focus::Floating(_) => None,
            })
            .collect();
        let mut out: Vec<Focus> = Vec::new();
        for focus in nodes {
            let inside = match focus {
                Focus::Node(id) => self
                    .tree
                    .ancestors(*id)
                    .iter()
                    .any(|above| tiled.contains(above)),
                Focus::Floating(_) => false,
            };
            if !inside && !out.contains(focus) {
                out.push(*focus);
            }
        }
        out
    }

    /// `yank`: the focused node copied into the register.
    pub(crate) fn yank(&mut self) {
        let nodes: Vec<Focus> = self.tree.scope().into_iter().collect();
        self.yank_nodes(&nodes);
    }

    /// The nodes `nodes` copied into the register, in their order.
    pub(crate) fn yank_nodes(&mut self, nodes: &[Focus]) {
        // The panes the nodes show, never their places: a place closed
        // since, its pane running on, is put again.
        let shapes: Vec<Shape> = self
            .outermost(nodes)
            .into_iter()
            .filter_map(|focus| self.shape_of_focus(focus))
            .filter_map(|shape| shape.map(&mut |id| Some(self.panes.pane_of(id))))
            .collect();
        if shapes.is_empty() {
            self.message = Some("Nothing to yank".to_owned());
            return;
        }
        let n: usize = shapes.iter().map(|shape| shape.panes().len()).sum();
        self.message = Some(format!(
            "Yanked {}: p shows it again after the selected node, P before",
            count(n)
        ));
        let _ = self.hold(Register::Yanked(shapes));
    }

    /// `register` held in the register, over what it held: how many
    /// panes deleted before and never put run on, hidden. A place among
    /// them is nowhere now: forgotten, its pane running on hidden, as a
    /// pane deleted does.
    fn hold(&mut self, register: Register) -> usize {
        let Some(Register::Deleted(was)) = self.register.replace(register) else {
            return 0;
        };
        let hidden: Vec<PaneId> = was
            .iter()
            .flat_map(Shape::panes)
            .filter(|pane| self.panes.contains_key(pane) && !self.shows(*pane))
            .collect();
        for place in &hidden {
            if self.panes.places().contains_key(place) {
                self.panes.forget_place(*place);
            }
        }
        hidden.len()
    }

    /// `delete`: the focused node taken out of the tree into the register,
    /// its panes running on.
    pub(crate) fn delete(&mut self) {
        let nodes: Vec<Focus> = self.tree.scope().into_iter().collect();
        self.delete_nodes(&nodes);
    }

    /// The nodes `nodes` taken out of the tree into the register, in
    /// their order, their panes running on. Every caller (COMMAND's d and
    /// x, the map's) gets the same gates here: a node in a locked group
    /// is the group, taken whole; a pane locked in its place stays.
    pub(crate) fn delete_nodes(&mut self, nodes: &[Focus]) {
        let mut refused = 0;
        let widened: Vec<Focus> = nodes
            .iter()
            .filter_map(|focus| match *focus {
                Focus::Node(id) => {
                    let id = self.tree.outside_lock(id);
                    if self.tree.stays(id).is_some() {
                        refused += 1;
                        None
                    } else {
                        Some(Focus::Node(id))
                    }
                }
                floating @ Focus::Floating(_) => Some(floating),
            })
            .collect();
        // Each target read whole before any is taken: a kill's tidying
        // frees containers (ids held would go stale), so each is found
        // again by its panes as its turn comes.
        let targets: Vec<(Focus, Shape)> = self
            .outermost(&widened)
            .into_iter()
            .filter_map(|focus| self.shape_of_focus(focus).map(|shape| (focus, shape)))
            .collect();
        let mut shapes = Vec::new();
        for (focus, shape) in targets {
            let focus = match focus {
                Focus::Node(id) if self.tree.parent(id).is_some() => {
                    match self.tree.node_of(&shape.panes()) {
                        Some(id) => Focus::Node(id),
                        None => continue,
                    }
                }
                other => other,
            };
            let focused = match focus {
                Focus::Node(id) => self.tree.focus_node(id),
                Focus::Floating(pane) => self.tree.set_focus(pane),
            };
            if !focused {
                continue;
            }
            // What the kill took, as it says: a workspace takes its
            // floating panes too, which its shape does not hold; each
            // kept, never left running out of reach.
            let killed = match focus {
                Focus::Node(id) => self.tree.kill_node(id),
                Focus::Floating(_) => self.tree.kill(),
            };
            let Some(crate::note::Note::Killed(taken, _)) = killed else {
                continue;
            };
            for pane in &taken {
                self.kept.remove(pane);
                self.beside.remove(pane);
            }
            let held = shape.panes();
            shapes.push(shape);
            shapes.extend(
                taken
                    .into_iter()
                    .filter(|pane| !held.contains(pane))
                    .map(|pane| self.tree.pane_shape(pane)),
            );
        }
        if shapes.is_empty() {
            self.message = Some(if refused > 0 {
                "Locked in its place: nothing deleted".to_owned()
            } else {
                "Nothing to delete".to_owned()
            });
            return;
        }
        let n: usize = shapes.iter().map(|shape| shape.panes().len()).sum();
        let before = self.hold(Register::Deleted(shapes));
        let hidden = if before > 0 {
            format!(" · the {} deleted before run on, hidden", count(before))
        } else {
            String::new()
        };
        self.message = Some(format!(
            "Deleted {}: p puts it after the selected node, P before{hidden}",
            count(n)
        ));
    }

    /// `put`: what the register holds placed after the focused node
    /// (before it when `before`), each node after the one put before it.
    pub(crate) fn put(&mut self, before: bool) {
        let Some(register) = self.register.clone() else {
            self.message =
                Some("The register is empty: in the map, y yanks a node, d deletes one".to_owned());
            return;
        };
        let mut made = Vec::new();
        let shapes: Vec<Shape> = match &register {
            Register::Deleted(shapes) => shapes
                .iter()
                .filter_map(|shape| {
                    shape.map(&mut |pane| {
                        (self.panes.contains_key(&pane) && !self.shows(pane)).then_some(pane)
                    })
                })
                .collect(),
            // A place of its own for each pane still running: the pane
            // itself shown there, never a copy.
            Register::Yanked(shapes) => shapes
                .iter()
                .filter_map(|shape| {
                    shape.map(&mut |pane| {
                        if !self.panes.contains_key(&pane) {
                            return None;
                        }
                        let place = self.tree.new_pane();
                        self.panes.place(place, pane).then_some(())?;
                        made.push(place);
                        Some(place)
                    })
                })
                .collect(),
        };
        if shapes.is_empty() {
            self.message = Some("Nothing left to put: the panes have closed".to_owned());
            return;
        }
        // Kept once the places are made: put back, the ids they took are
        // never given again.
        let tree = self.tree.clone();
        let mut first = true;
        for shape in &shapes {
            let top = self.tree.insert_shape_beside(shape, before && first);
            // The next after this one, as `p` pressed again would put it.
            let _ = self.tree.focus_node(top);
            first = false;
        }
        if let Some(pane) = shapes.first().and_then(Shape::first) {
            self.tree.set_focus(pane);
        }
        if !self.fits() {
            self.tree = tree;
            for id in made {
                self.panes.remove(&id);
            }
            self.fail(Self::NO_ROOM);
            return;
        }
        let n: usize = shapes.iter().map(|shape| shape.panes().len()).sum();
        if let Register::Deleted(_) = register {
            // Put once: the next put shows what is placed now again.
            self.register = Some(Register::Yanked(shapes));
        }
        self.message = Some(format!("Put {}", count(n)));
    }

    /// Whether pane `id` is in this view: tiled or floating.
    pub(crate) fn shows(&self, id: PaneId) -> bool {
        self.tree.leaf(id).is_some() || self.tree.float(id).is_some()
    }

    /// `scroll up|down`: the focused pane's history, as the wheel
    /// scrolls it, by `by`.
    pub(crate) fn scroll_focused(&mut self, down: bool, by: ScrollBy) {
        let Some(id) = self.tree.focused() else {
            return;
        };
        let height = self
            .hits
            .inside_of(id)
            .map_or(24, |inside| usize::from(inside.height.max(1)));
        let lines = match by {
            ScrollBy::Lines(n) => usize::from(n),
            ScrollBy::Half => (height / 2).max(1),
            ScrollBy::Page => height,
        };
        self.scroll_lines(id, down, lines);
    }
}

/// `n` panes, in words.
fn count(n: usize) -> String {
    if n == 1 {
        "the pane".to_owned()
    } else {
        format!("{n} panes")
    }
}
