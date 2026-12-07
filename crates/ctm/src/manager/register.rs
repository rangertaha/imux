//! The register: what the map's `y` (`yank`) and `d` (`delete`) keep of
//! the nodes selected, and `p` (`put`) places after the focused node, on
//! any workspace. A yank keeps how to make each pane again (its
//! component and saved state): every put makes new panes. A delete takes
//! the nodes out of the tree with their panes running on: the first put
//! places those very panes, a move, and leaves them yanked for the next.
//! Panes deleted and never put run on out of the view, as hidden panes
//! do.

use std::collections::BTreeMap;

use super::Manager;
use crate::app::App;
use crate::command::ScrollBy;
use crate::ops::Shape;
use crate::scope::Focus;
use crate::tree::PaneId;

/// What the register holds: one node or more, each in its shape.
#[derive(Debug, Clone)]
pub(crate) enum Register {
    /// Panes copied, in their shapes: what makes each again.
    Yanked {
        shapes: Vec<Shape>,
        panes: BTreeMap<PaneId, Copied>,
    },
    /// Panes taken out of the tree, running on, in their shapes.
    Deleted(Vec<Shape>),
}

/// What makes a yanked pane again.
#[derive(Debug, Clone)]
pub(crate) struct Copied {
    component: String,
    label: Option<String>,
    description: Option<String>,
    saved: serde_json::Value,
    /// Its status bar and line numbers, as the pane it copies has them.
    bar: Option<bool>,
    numbers: Option<bool>,
}

impl<A: App> Manager<A> {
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

    /// What makes each of `shapes`' panes again, as they are now.
    fn copied(&self, shapes: &[Shape]) -> BTreeMap<PaneId, Copied> {
        shapes
            .iter()
            .flat_map(Shape::panes)
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                Some((
                    id,
                    Copied {
                        component: pane.component.clone(),
                        label: pane.label.clone(),
                        description: pane.description.clone(),
                        saved: pane.instance.save(),
                        bar: pane.bar,
                        numbers: pane.numbers,
                    },
                ))
            })
            .collect()
    }

    /// `yank`: the focused node copied into the register.
    pub(crate) fn yank(&mut self) {
        let nodes: Vec<Focus> = self.tree.scope().into_iter().collect();
        self.yank_nodes(&nodes);
    }

    /// The nodes `nodes` copied into the register, in their order.
    pub(crate) fn yank_nodes(&mut self, nodes: &[Focus]) {
        let shapes: Vec<Shape> = self
            .outermost(nodes)
            .into_iter()
            .filter_map(|focus| self.shape_of_focus(focus))
            .collect();
        if shapes.is_empty() {
            self.message = Some("Nothing to yank".to_owned());
            return;
        }
        let panes = self.copied(&shapes);
        self.message = Some(format!(
            "Yanked {}: p puts a copy after the selected node, P before",
            count(panes.len())
        ));
        self.register = Some(Register::Yanked { shapes, panes });
    }

    /// `delete`: the focused node taken out of the tree into the register,
    /// its panes running on.
    pub(crate) fn delete(&mut self) {
        let nodes: Vec<Focus> = self.tree.scope().into_iter().collect();
        self.delete_nodes(&nodes);
    }

    /// The nodes `nodes` taken out of the tree into the register, in
    /// their order, their panes running on.
    pub(crate) fn delete_nodes(&mut self, nodes: &[Focus]) {
        let mut shapes = Vec::new();
        for focus in self.outermost(nodes) {
            let Some(shape) = self.shape_of_focus(focus) else {
                continue;
            };
            let focused = match focus {
                Focus::Node(id) => self.tree.focus_node(id),
                Focus::Floating(pane) => self.tree.set_focus(pane),
            };
            if !focused || self.tree.kill().is_none() {
                continue;
            }
            for pane in shape.panes() {
                self.kept.remove(&pane);
                self.beside.remove(&pane);
            }
            shapes.push(shape);
        }
        if shapes.is_empty() {
            self.message = Some("Nothing to delete".to_owned());
            return;
        }
        let n: usize = shapes.iter().map(|shape| shape.panes().len()).sum();
        let before = match self.register.replace(Register::Deleted(shapes)) {
            Some(Register::Deleted(was)) => was
                .iter()
                .flat_map(Shape::panes)
                .filter(|pane| self.panes.contains_key(pane) && !self.shows(*pane))
                .count(),
            _ => 0,
        };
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
            Register::Yanked { shapes, panes } => shapes
                .iter()
                .filter_map(|shape| {
                    shape.map(&mut |pane| {
                        let copied = panes.get(&pane)?;
                        let id = self.made(&copied.component, Some(&copied.saved))?;
                        self.set_pane_label(id, copied.label.clone());
                        if let Some(pane) = self.panes.get_mut(&id) {
                            pane.description.clone_from(&copied.description);
                            pane.bar = copied.bar;
                            pane.numbers = copied.numbers;
                        }
                        made.push(id);
                        Some(id)
                    })
                })
                .collect(),
        };
        if shapes.is_empty() {
            self.message = Some("Nothing left to put: the panes have closed".to_owned());
            return;
        }
        // Kept once the copies are made: put back, the ids they took are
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
            // Put once: the next put is a copy of what is placed now.
            let panes = self.copied(&shapes);
            self.register = Some(Register::Yanked { shapes, panes });
        }
        self.message = Some(format!("Put {}", count(n)));
    }

    /// Whether pane `id` is in this view: tiled or floating.
    fn shows(&self, id: PaneId) -> bool {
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
