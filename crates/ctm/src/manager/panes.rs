//! The manager's panes, and the places that show one of them again.
//!
//! A pane is a running component (a terminal, its program). The map's
//! put shows a pane yanked in another place too: a *place* is a leaf of
//! the tree with an id of its own that points at the pane it shows, as
//! a pointer does, never a copy. Every lookup by a place's id is the
//! pane's: keys typed there go to it, its name and state are its.
//! Closing a place closes only that place; the pane ends with the last
//! place that shows it (its own included).

use std::collections::{BTreeMap, BTreeSet};

use super::Pane;
use crate::app::App;
use crate::tree::PaneId;

/// The panes, by id, and the places that point at them.
pub(crate) struct Panes<A: App> {
    /// The running panes, by the id each was made with.
    own: BTreeMap<PaneId, Pane<A>>,
    /// Each place's pane: a place's id, the pane it shows.
    places: BTreeMap<PaneId, PaneId>,
    /// Panes whose own place closed while another place shows them:
    /// they run on, shown by their places alone.
    placeless: BTreeSet<PaneId>,
    /// The panes and places the other views show, as the host last
    /// said ([`Panes::set_elsewhere`]): a close here never ends what
    /// one of them still shows.
    elsewhere: BTreeSet<PaneId>,
    /// The size the person resized a pane or a place to (RESIZE, a
    /// border dragged), where that is under its minimum: its minimum
    /// then, so a layout keeps what they chose. By the place's own id,
    /// not its pane's: the same pane shown in two places has a size in
    /// each. None there: its own minimum.
    sized: BTreeMap<PaneId, (u16, u16)>,
}

/// Which panes ran and where each place pointed, kept before a command
/// to put back should it be refused ([`Panes::put_back`]).
#[derive(Debug, Clone)]
pub(crate) struct Kept {
    own: BTreeSet<PaneId>,
    places: BTreeMap<PaneId, PaneId>,
    placeless: BTreeSet<PaneId>,
}

impl<A: App> Default for Panes<A> {
    fn default() -> Self {
        Self {
            own: BTreeMap::new(),
            places: BTreeMap::new(),
            placeless: BTreeSet::new(),
            elsewhere: BTreeSet::new(),
            sized: BTreeMap::new(),
        }
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the map's own signatures kept: every lookup reads as it did on the BTreeMap"
)]
impl<A: App> Panes<A> {
    /// The pane `id` shows: its own id, or a place's pane.
    pub(crate) fn pane_of(&self, id: PaneId) -> PaneId {
        self.places.get(&id).copied().unwrap_or(id)
    }

    /// The places showing pane `id`, besides its own.
    pub(crate) fn places_of(&self, id: PaneId) -> Vec<PaneId> {
        let id = self.pane_of(id);
        self.places
            .iter()
            .filter(|(_, pane)| **pane == id)
            .map(|(place, _)| *place)
            .collect()
    }

    /// Every place and the pane it shows.
    pub(crate) const fn places(&self) -> &BTreeMap<PaneId, PaneId> {
        &self.places
    }

    /// Place `place` shows pane `pane` (a place's pane, when `pane` is
    /// a place itself): whether that pane runs.
    pub(crate) fn place(&mut self, place: PaneId, pane: PaneId) -> bool {
        let pane = self.pane_of(pane);
        if !self.own.contains_key(&pane) || place == pane {
            return false;
        }
        self.places.insert(place, pane);
        self.sized.remove(&place);
        true
    }

    /// The size the person chose for place `id` under its minimum, if
    /// they did: its own, never another place's of the same pane.
    pub(crate) fn sized(&self, id: PaneId) -> Option<(u16, u16)> {
        self.sized.get(&id).copied()
    }

    /// Place `id` keeps `size` as its minimum; none: its own again.
    pub(crate) fn set_sized(&mut self, id: PaneId, size: Option<(u16, u16)>) {
        match size {
            Some(size) => self.sized.insert(id, size),
            None => self.sized.remove(&id),
        };
    }

    /// Pane `id` runs with no place of its own: its places show it, and
    /// it ends with the last of them.
    pub(crate) fn set_placeless(&mut self, id: PaneId) {
        if self.own.contains_key(&id) {
            self.placeless.insert(id);
        }
    }

    /// Pane `id` has a place of its own again.
    pub(crate) fn set_placed(&mut self, id: PaneId) {
        self.placeless.remove(&id);
    }

    /// The pane `id` shows.
    pub(crate) fn get(&self, id: &PaneId) -> Option<&Pane<A>> {
        self.own.get(&self.pane_of(*id))
    }

    /// The pane `id` shows, to change.
    pub(crate) fn get_mut(&mut self, id: &PaneId) -> Option<&mut Pane<A>> {
        let id = self.pane_of(*id);
        self.own.get_mut(&id)
    }

    /// Whether `id` shows a running pane.
    pub(crate) fn contains_key(&self, id: &PaneId) -> bool {
        self.own.contains_key(&self.pane_of(*id))
    }

    /// Pane `id` running, by its own id.
    pub(crate) fn insert(&mut self, id: PaneId, pane: Pane<A>) -> Option<Pane<A>> {
        self.places.remove(&id);
        self.placeless.remove(&id);
        self.sized.remove(&id);
        self.own.insert(id, pane)
    }

    /// Place `id` gone: a place's pane runs on while another place shows
    /// it, as a pane does whose own place goes while places show it.
    /// The pane given back (to end, dropped) only when no place is left.
    pub(crate) fn remove(&mut self, id: &PaneId) -> Option<Pane<A>> {
        self.sized.remove(id);
        if let Some(pane) = self.places.remove(id) {
            if self.placeless.contains(&pane) && self.places_of(pane).is_empty() {
                self.placeless.remove(&pane);
                return self.own.remove(&pane);
            }
            return None;
        }
        if self.own.contains_key(id) && !self.places_of(*id).is_empty() {
            self.placeless.insert(*id);
            return None;
        }
        self.placeless.remove(id);
        self.own.remove(id)
    }

    /// The panes and places the other views show, besides this one.
    pub(crate) fn set_elsewhere(&mut self, shown: BTreeSet<PaneId>) {
        self.elsewhere = shown;
    }

    /// Place `id` closed in this view, as `kill` closes it: as
    /// [`Panes::remove`], but what another view still shows lives on
    /// there. A place another view shows stays; a pane another view
    /// shows by its own id keeps that place, never placeless nor ended
    /// with the last place here. The pane given back (to end, dropped)
    /// only when nothing shows it anywhere.
    pub(crate) fn close(&mut self, id: &PaneId) -> Option<Pane<A>> {
        // Shown elsewhere by this id (a place, or a pane with places or
        // none): it lives on there.
        if self.elsewhere.contains(id) {
            return None;
        }
        if let Some(pane) = self.places.get(id).copied()
            && self.elsewhere.contains(&pane)
        {
            self.places.remove(id);
            self.placeless.remove(&pane);
            return None;
        }
        self.remove(id)
    }

    /// Pane `id` (or the pane place `id` shows) ended for good: every
    /// place showing it gone with it. The pane given back, to drop.
    pub(crate) fn end(&mut self, id: PaneId) -> Option<Pane<A>> {
        let id = self.pane_of(id);
        let sized = &mut self.sized;
        self.places.retain(|place, pane| {
            let kept = *pane != id;
            if !kept {
                sized.remove(place);
            }
            kept
        });
        sized.remove(&id);
        self.placeless.remove(&id);
        self.own.remove(&id)
    }

    /// Which panes run and where each place points, to put back.
    pub(crate) fn keep(&self) -> Kept {
        Kept {
            own: self.own.keys().copied().collect(),
            places: self.places.clone(),
            placeless: self.placeless.clone(),
        }
    }

    /// The panes as `kept` holds them: a pane made since ends, a place
    /// made since goes and one gone since is back, as is whether a pane
    /// has a place of its own. A pane that ended since stays ended, and
    /// no place points at it.
    pub(crate) fn put_back(&mut self, kept: Kept) {
        self.own.retain(|id, _| kept.own.contains(id));
        let own = &self.own;
        self.places = kept
            .places
            .into_iter()
            .filter(|(_, pane)| own.contains_key(pane))
            .collect();
        self.placeless = kept
            .placeless
            .into_iter()
            .filter(|pane| own.contains_key(pane))
            .collect();
    }

    /// Place `id` forgotten, its pane running on: one no other place
    /// shows has a place of its own again, unshown (a pane deleted and
    /// never put), never ended with it.
    pub(crate) fn forget_place(&mut self, id: PaneId) {
        // Another view shows it: it is somewhere, kept.
        if self.elsewhere.contains(&id) {
            return;
        }
        if let Some(pane) = self.places.remove(&id)
            && self.places_of(pane).is_empty()
        {
            self.placeless.remove(&pane);
        }
    }

    /// The panes made anew (a session restored), no place yet.
    pub(crate) fn from_map(own: BTreeMap<PaneId, Pane<A>>) -> Self {
        Self {
            own,
            ..Self::default()
        }
    }

    /// The highest id a pane or a place holds: new ones are numbered
    /// past it.
    pub(crate) fn last_id(&self) -> Option<PaneId> {
        self.own.keys().chain(self.places.keys()).copied().max()
    }

    /// The running panes' ids.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &PaneId> {
        self.own.keys()
    }

    /// The running panes, by id.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&PaneId, &Pane<A>)> {
        self.own.iter()
    }

    /// The running panes.
    pub(crate) fn values(&self) -> impl Iterator<Item = &Pane<A>> {
        self.own.values()
    }

    /// The running panes, to change.
    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut Pane<A>> {
        self.own.values_mut()
    }

    /// Whether no pane runs.
    pub(crate) fn is_empty(&self) -> bool {
        self.own.is_empty()
    }

    /// The places as stored (`State::places`) read back: those whose
    /// pane runs; a pane no place of its own shows, placeless.
    pub(crate) fn restore_places(
        &mut self,
        places: &BTreeMap<PaneId, PaneId>,
        shown: &dyn Fn(PaneId) -> bool,
    ) {
        for (place, pane) in places {
            self.place(*place, *pane);
        }
        let placeless: Vec<PaneId> = self
            .places
            .values()
            .copied()
            .filter(|pane| !shown(*pane))
            .collect();
        self.placeless.extend(placeless);
    }
}
