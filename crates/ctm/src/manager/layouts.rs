//! Saved layouts: a session the person wrote to a file of their own
//! (`state()` gives it), added beside what is open. Each of its
//! workspaces goes to the next free workspace, its panes made again from
//! what they saved, in its splits, tabs and floating layer; what was open
//! stays as it was.

use super::Manager;
use crate::app::App;
use crate::state::{State, StateError};
use crate::tree::PaneId;

impl<A: App> Manager<A> {
    /// Adds `state`'s workspaces to the free ones and shows the first:
    /// the workspaces made. Refused when it does not read as a session,
    /// or needs more workspaces than are free.
    pub fn add_layout(&mut self, state: &State) -> Result<Vec<u16>, StateError> {
        state.check()?;
        // Each to a free number of the ten (one with no pane, named or
        // not), or none made.
        let taken: Vec<u16> = self
            .tree
            .workspaces()
            .filter(|(n, ws)| !self.tree.tiled(*n).is_empty() || !ws.floating.is_empty())
            .map(|(n, _)| n)
            .collect();
        let mut free = (1..=crate::tree::Tree::WORKSPACES).filter(|n| !taken.contains(n));
        let needs = state
            .tree
            .workspaces()
            .filter(|(n, ws)| !state.tree.tiled(*n).is_empty() || !ws.floating.is_empty())
            .count();
        if needs > free.clone().count() {
            return Err(StateError::Workspaces(needs, free.count()));
        }
        let mut made = Vec::new();
        for (_, ws) in state.tree.workspaces() {
            // Each pane made again, and which saved pane it was.
            let mut ids = std::collections::BTreeMap::new();
            let mut make_again = |pane: PaneId| {
                let made = self.pane_of(state, pane)?;
                ids.insert(pane, made);
                Some(made)
            };
            let shape = state
                .tree
                .shape_of(ws.root)
                .and_then(|shape| shape.map(&mut make_again));
            let floats: Vec<_> = ws
                .floating
                .iter()
                .filter_map(|float| {
                    Some((
                        make_again(float.pane)?,
                        (float.x, float.y, float.w, float.h),
                    ))
                })
                .collect();
            if shape.is_none() && floats.is_empty() {
                continue;
            }
            let Some(next) = free.next() else { break };
            let fullscreen = ws.fullscreen.and_then(|pane| ids.get(&pane).copied());
            self.tree
                .graft_workspace(next, shape.as_ref(), &floats, &ws.name, fullscreen);
            made.push(next);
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
