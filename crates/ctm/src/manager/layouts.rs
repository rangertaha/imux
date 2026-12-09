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
        // Each saved pane made again once, however many places show it.
        let mut again = std::collections::BTreeMap::new();
        for (_, ws) in state.tree.workspaces() {
            // Each pane (or place) made again, and which saved one it was.
            let mut ids = std::collections::BTreeMap::new();
            let mut make_again = |pane: PaneId| {
                let made = self.again(state, pane, &mut again)?;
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
        // Built whole, then started: a pane its places alone show runs
        // with no place of its own; one nothing shows (its workspace
        // left out, a pane beside it not made) is let go, its place too,
        // never left running unseen; the rest run their startup scripts.
        let shown = self.tree.panes();
        for place in self.panes.places().keys().copied().collect::<Vec<_>>() {
            if again
                .values()
                .any(|pane| self.panes.pane_of(place) == *pane)
                && !shown.contains(&place)
            {
                self.panes.remove(&place);
            }
        }
        for pane in again.into_values() {
            let placed = shown.contains(&pane);
            let by_places = shown
                .iter()
                .any(|id| *id != pane && self.panes.pane_of(*id) == pane);
            if !placed && !by_places {
                self.panes.remove(&pane);
                continue;
            }
            if !placed {
                self.panes.set_placeless(pane);
            }
            if let Some(pane) = self.panes.get_mut(&pane) {
                // Loaded: its startup script runs.
                pane.start();
            }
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

    /// The session as a layout to share (`export-layout`): its
    /// workspaces and floating panes, each pane's component and what it
    /// saved, its name, description and startup script; none of what
    /// using it learned (the model, the histories, the usage), nor what
    /// is open unshown or deleted. [`Self::add_layout`] reads it back.
    #[must_use]
    pub fn layout(&self) -> State {
        let mut state = self.state();
        let placed: std::collections::BTreeSet<PaneId> = state.tree.panes().into_iter().collect();
        // The places this view shows, and every pane shown (by a place
        // too): the rest is left out.
        state.places.retain(|place, _| placed.contains(place));
        let shown: std::collections::BTreeSet<PaneId> = placed
            .iter()
            .map(|id| state.places.get(id).copied().unwrap_or(*id))
            .collect();
        state.panes.retain(|id, _| shown.contains(id));
        for pane in state.panes.values_mut() {
            pane.model = crate::model::Table::default();
            pane.usage = ctm_core::usage::Usage::default();
        }
        state.model = crate::model::Model::default();
        state.histories.clear();
        state.unshown.clear();
        state.deleted.clear();
        state
    }

    /// `id` of `state` made again: a place, a new place showing its pane
    /// (made again once, `again` keeping which); a pane, made again
    /// unless a place already made it.
    fn again(
        &mut self,
        state: &State,
        id: PaneId,
        again: &mut std::collections::BTreeMap<PaneId, PaneId>,
    ) -> Option<PaneId> {
        let of = state.places.get(&id).copied().unwrap_or(id);
        let pane = if let Some(pane) = again.get(&of) {
            *pane
        } else {
            let pane = self.pane_of(state, of)?;
            again.insert(of, pane);
            pane
        };
        if of == id {
            return Some(pane);
        }
        let place = self.tree.new_pane();
        self.panes.place(place, pane).then_some(place)
    }

    /// Pane `pane` of `state` made again: its component from what it
    /// saved, its label and settings kept.
    fn pane_of(&mut self, state: &State, pane: PaneId) -> Option<PaneId> {
        let saved = state.panes.get(&pane)?;
        let instance = self.make(&saved.component, Some(&saved.state))?;
        let made = self.tree.new_pane();
        // Started once the layout is built and it is placed.
        let pane = super::Pane::restored(saved, instance);
        self.panes.insert(made, pane);
        self.lint_pane(made);
        Some(made)
    }
}
