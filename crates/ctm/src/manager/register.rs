//! The register: what VISUAL's `y` (`yank`) and `d` (`delete`) keep of
//! a node, and `p` (`put`) places after the focused node, on any
//! workspace. A yank keeps how to make each pane again (its component
//! and saved state): every put makes new panes. A delete takes the node
//! out of the tree with its panes running on: the first put places those
//! very panes, a move, and leaves them yanked for the next. Panes deleted
//! and never put run on out of the view, as hidden panes do.

use std::collections::BTreeMap;

use super::Manager;
use crate::app::App;
use crate::command::ScrollBy;
use crate::ops::Shape;
use crate::scope::Focus;
use crate::tree::PaneId;

/// What the register holds.
#[derive(Debug, Clone)]
pub(crate) enum Register {
    /// Panes copied, in their shape: what makes each again.
    Yanked {
        shape: Shape,
        panes: BTreeMap<PaneId, Copied>,
    },
    /// Panes taken out of the tree, running on, in their shape.
    Deleted(Shape),
}

/// What makes a yanked pane again.
#[derive(Debug, Clone)]
pub(crate) struct Copied {
    component: String,
    label: Option<String>,
    saved: serde_json::Value,
    /// Its status bar and line numbers, as the pane it copies has them.
    bar: Option<bool>,
    numbers: Option<bool>,
}

impl<A: App> Manager<A> {
    /// The focused node as a shape: a floating pane alone, or the tiled
    /// node the scope is on with what is under it.
    fn focused_shape(&self) -> Option<Shape> {
        match self.tree.scope()? {
            Focus::Floating(pane) => Some(self.tree.pane_shape(pane)),
            Focus::Node(id) => self.tree.shape_of(id),
        }
    }

    /// What makes each of `shape`'s panes again, as they are now.
    fn copied(&self, shape: &Shape) -> BTreeMap<PaneId, Copied> {
        shape
            .panes()
            .into_iter()
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                Some((
                    id,
                    Copied {
                        component: pane.component.clone(),
                        label: pane.label.clone(),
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
        let Some(shape) = self.focused_shape() else {
            self.message = Some("Nothing to yank".to_owned());
            return;
        };
        let panes = self.copied(&shape);
        self.message = Some(format!(
            "Yanked {}: p puts a copy after the focused node, P before",
            count(panes.len())
        ));
        self.register = Some(Register::Yanked { shape, panes });
    }

    /// `delete`: the focused node taken out of the tree into the register,
    /// its panes running on.
    pub(crate) fn delete(&mut self) {
        let Some(shape) = self.focused_shape() else {
            self.message = Some("Nothing to delete".to_owned());
            return;
        };
        if self.tree.kill().is_none() {
            self.message = Some("Nothing to delete".to_owned());
            return;
        }
        for pane in shape.panes() {
            self.kept.remove(&pane);
            self.beside.remove(&pane);
        }
        let n = shape.panes().len();
        let before = match self.register.replace(Register::Deleted(shape)) {
            Some(Register::Deleted(was)) => was
                .panes()
                .into_iter()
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
            "Deleted {}: p puts it after the focused node, P before{hidden}",
            count(n)
        ));
    }

    /// `put`: what the register holds placed after the focused node
    /// (before it when `before`).
    pub(crate) fn put(&mut self, before: bool) {
        let Some(register) = self.register.clone() else {
            self.message = Some("The register is empty: y yanks a node, d deletes one".to_owned());
            return;
        };
        let (shape, made) = match &register {
            Register::Deleted(shape) => {
                let placed = shape.map(&mut |pane| {
                    (self.panes.contains_key(&pane) && !self.shows(pane)).then_some(pane)
                });
                (placed, Vec::new())
            }
            Register::Yanked { shape, panes } => {
                let mut made = Vec::new();
                let placed = shape.map(&mut |pane| {
                    let copied = panes.get(&pane)?;
                    let id = self.add_pane_from(&copied.component, Some(&copied.saved))?;
                    self.set_pane_label(id, copied.label.clone());
                    if let Some(pane) = self.panes.get_mut(&id) {
                        pane.bar = copied.bar;
                        pane.numbers = copied.numbers;
                    }
                    made.push(id);
                    Some(id)
                });
                (placed, made)
            }
        };
        let Some(shape) = shape else {
            self.message = Some("Nothing left to put: the panes have closed".to_owned());
            return;
        };
        // Kept once the copies are made: put back, the ids they took are
        // never given again.
        let tree = self.tree.clone();
        self.tree.insert_shape_beside(&shape, before);
        if !self.fits() {
            self.tree = tree;
            for id in made {
                self.panes.remove(&id);
            }
            self.message = Some("refused: no room".to_owned());
            return;
        }
        let n = shape.panes().len();
        if let Register::Deleted(_) = register {
            // Put once: the next put is a copy of what is placed now.
            let panes = self.copied(&shape);
            self.register = Some(Register::Yanked { shape, panes });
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
