//! Saved layouts: a session the person wrote to a file of their own
//! (`state()` gives it), added beside what is open. Each of its
//! workspaces goes to the next free workspace, its panes made again from
//! what they saved, in its splits, tabs and floating layer; what was open
//! stays as it was.

use super::Manager;
use crate::app::App;
use crate::ops::Shape;
use crate::state::{State, StateError};
use crate::tree::{Kind, NodeId, PaneId};

impl<A: App> Manager<A> {
    /// Adds `state`'s workspaces after the open ones and shows the first:
    /// the workspaces made. Refused when it does not read as a session.
    pub fn add_layout(&mut self, state: &State) -> Result<Vec<u16>, StateError> {
        state.check()?;
        let mut next = self.tree.workspaces().map(|(n, _)| n).max().unwrap_or(0) + 1;
        let mut made = Vec::new();
        let saved: Vec<_> = state
            .tree
            .workspaces()
            .map(|(_, ws)| (ws.root, ws.name.clone(), ws.floating.clone()))
            .collect();
        for (root, name, floating) in saved {
            let shape = self.shape_of(state, root);
            let floats: Vec<_> = floating
                .iter()
                .filter_map(|float| {
                    let pane = self.pane_of(state, float.pane)?;
                    Some((pane, (float.x, float.y, float.w, float.h)))
                })
                .collect();
            if shape.is_none() && floats.is_empty() {
                continue;
            }
            self.tree.goto_workspace(next);
            if let Some(shape) = &shape {
                self.tree
                    .insert_shape_toward(shape, crate::tree::Direction::Right);
            }
            for (pane, at) in floats {
                self.tree.add_float(pane, at);
            }
            if !name.is_empty() {
                self.tree.name_workspace(next, &name);
            }
            made.push(next);
            next += 1;
        }
        // Shows the first (going to the one showing would go back).
        if let Some(first) = made.first()
            && self.tree.current() != *first
        {
            self.tree.goto_workspace(*first);
        }
        self.effects.push(super::Effect::Save);
        Ok(made)
    }

    /// Node `node` of `state`'s tree as a shape of panes made again; none
    /// when nothing under it can be made.
    fn shape_of(&mut self, state: &State, node: NodeId) -> Option<Shape> {
        match &state.tree.node(node)?.kind {
            Kind::Pane(pane) => self.pane_of(state, *pane).map(|made| Shape::Pane {
                pane: made,
                locked: state.tree.pane_locked(*pane),
            }),
            Kind::Container(con) => {
                let parts: Vec<(f32, Shape)> = con
                    .children
                    .clone()
                    .into_iter()
                    .filter_map(|child| {
                        let weight = state.tree.node(child).map_or(1.0, |found| found.weight);
                        Some((weight, self.shape_of(state, child)?))
                    })
                    .collect();
                (!parts.is_empty()).then_some(Shape::Container {
                    layout: con.layout,
                    parts,
                    locked: con.locked,
                })
            }
        }
    }

    /// Pane `pane` of `state` made again: its component from what it
    /// saved, its label and settings kept.
    fn pane_of(&mut self, state: &State, pane: PaneId) -> Option<PaneId> {
        let saved = state.panes.get(&pane)?;
        let instance = self.make(&saved.component, Some(&saved.state))?;
        let made = self.tree.new_pane();
        self.panes
            .insert(made, super::Pane::restored(saved, instance));
        self.lint_pane(made);
        Some(made)
    }
}
