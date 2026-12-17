//! Views: several arrangements of one set of panes.
//!
//! A manager's panes (their components, models and modes) are shared; a
//! [`View`] is everything about how they are arranged and looked at: the
//! tree (workspaces, containers, floating panes, focus), the binding mode,
//! the overlay, the command line's message, undo, the keys read so far,
//! and what the last draw put where. A host with several clients, each
//! arranging the panes its own way, keeps a view for each and swaps it in
//! ([`Manager::swap_view`]) before handing the manager that client's input
//! or drawing for it.

use std::collections::{BTreeMap, HashMap};

use super::{HintsKey, Hits, Jumps, Manager, Shown, Undo};
use crate::App;
use crate::keymap::Reader;
use crate::tree::{PaneId, Tree};

/// One arrangement of a manager's panes.
pub struct View<A: App = crate::NoApp> {
    pub(super) tree: Tree,
    pub(super) mode: String,
    pub(super) prefix_pending: bool,
    pub(super) message: Option<String>,
    pub(super) mouse_held: Option<super::Gesture>,
    pub(super) undo: Vec<Undo>,
    pub(super) overlay: Option<Box<dyn crate::chrome::Overlay<A>>>,
    pub(super) last_click: Option<(std::time::Instant, PaneId, ratatui::layout::Position)>,
    pub(super) jumps: Jumps,
    pub(super) hits: Hits,
    pub(super) kept: HashMap<PaneId, crate::render::Kept>,
    pub(super) reader: Reader,
    pub(super) last_focused: Option<PaneId>,
    pub(super) items: bool,
    pub(super) pending_since: Option<std::time::Instant>,
    pub(super) beside: BTreeMap<PaneId, Vec<Shown>>,
    pub(super) panel_since: Option<std::time::Instant>,
    pub(super) tiling: Option<ratatui::layout::Rect>,
    pub(super) hints: HashMap<PaneId, (HintsKey, Vec<(String, String)>)>,
    // The mode's own state, the view's as the mode is: another client's
    // keys must not end this one's INPUT or finish its sequence.
    pub(super) mode_pane: Option<PaneId>,
    pub(super) visual_from: Option<String>,
    pub(super) mode_since: std::time::Instant,
    pub(super) input_ended: Option<std::time::Instant>,
    pub(super) sequence: Option<(Vec<crate::keys::Chord>, std::time::Instant)>,
    pub(super) path: Option<(std::time::Instant, crate::tree::NodeId)>,
    pub(super) walk: Option<(bool, Vec<PaneId>, std::time::Instant)>,
    pub(super) once: Option<super::Once>,
    pub(super) pass_next: bool,
    // Where its places are panned and their cursors, as its tiling is
    // drawn: another view's draw never takes them away.
    pub(super) pans: HashMap<PaneId, u16>,
    pub(super) sized: HashMap<PaneId, (u16, u16)>,
    pub(super) cursors: HashMap<PaneId, Option<ratatui::layout::Position>>,
    pub(super) shown: std::collections::HashSet<PaneId>,
}

impl<A: App> View<A> {
    /// The view's tree: its workspaces, containers and focus.
    #[must_use]
    pub const fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Whether pane `id` is in this view.
    #[must_use]
    pub fn shows(&self, id: PaneId) -> bool {
        self.tree.leaf(id).is_some() || self.tree.float(id).is_some()
    }

    /// A copy of the view's arrangement, with nothing else of its state:
    /// another view's layout taken as one's own.
    #[must_use]
    pub fn arrangement(&self) -> Tree {
        settled(&self.tree, self.overlay.as_deref())
    }
}

impl<A: App> Manager<A> {
    /// A view arranged as `tree` (a saved view's), its other state fresh.
    #[must_use]
    pub fn view_of(&self, tree: Tree) -> View<A> {
        let mut view = self.new_view();
        view.tree = tree;
        // The config's workspace names, as a fresh tree has them: a tree
        // read back from a file holds none, so a workspace made after a
        // restore would be nameless.
        view.tree.set_names(&self.config.workspaces);
        // Its new panes numbered past every pane there is: an id a stored
        // pane holds (one kept unshown) is never given again.
        if let Some(last) = self.panes.last_id() {
            view.tree.number_past(last.get());
        }
        view
    }

    /// A new view of this manager's panes: nothing in it, the config's
    /// workspace names.
    #[must_use]
    pub fn new_view(&self) -> View<A> {
        let mut tree = Tree::new();
        tree.set_names(&self.config.workspaces);
        View {
            tree,
            mode: self.config.home.clone(),
            prefix_pending: false,
            message: None,
            mouse_held: None,
            undo: Vec::new(),
            overlay: None,
            last_click: None,
            jumps: Jumps::default(),
            hits: Hits::default(),
            kept: HashMap::new(),
            reader: Reader::default(),
            last_focused: None,
            items: true,
            pending_since: None,
            beside: BTreeMap::new(),
            panel_since: None,
            tiling: None,
            hints: HashMap::new(),
            mode_pane: None,
            visual_from: None,
            mode_since: std::time::Instant::now(),
            input_ended: None,
            sequence: None,
            path: None,
            walk: None,
            once: None,
            pass_next: false,
            pans: HashMap::new(),
            sized: HashMap::new(),
            cursors: HashMap::new(),
            shown: std::collections::HashSet::new(),
        }
    }

    /// Puts `view` in place of the manager's view, and the manager's in
    /// `view`. The view coming in loses the panes closed meanwhile, and
    /// gives new panes numbers no pane has.
    pub fn swap_view(&mut self, view: &mut View<A>) {
        self.swap_fields(view);
        // Panes closed in another view meanwhile: gone from this one.
        let gone = self.gone_from(&self.tree);
        // Where its last draw put things holds while its panes do: a view
        // swapped out and back with none gone (a timeout kept on the tick)
        // still takes clicks.
        if !gone.is_empty() {
            self.hits = Hits::default();
        }
        for pane in gone {
            self.tree.forget_pane(pane);
            self.kept.remove(&pane);
            self.beside.remove(&pane);
        }
        self.number_past_all(&view.tree);
    }

    /// Every field a view holds swapped with `view`'s, nothing else done:
    /// the one list of them, so no field is missed by a swap or a restore.
    fn swap_fields(&mut self, view: &mut View<A>) {
        std::mem::swap(&mut self.tree, &mut view.tree);
        std::mem::swap(&mut self.mode, &mut view.mode);
        std::mem::swap(&mut self.prefix_pending, &mut view.prefix_pending);
        std::mem::swap(&mut self.message, &mut view.message);
        std::mem::swap(&mut self.mouse_held, &mut view.mouse_held);
        std::mem::swap(&mut self.undo, &mut view.undo);
        std::mem::swap(&mut self.overlay, &mut view.overlay);
        std::mem::swap(&mut self.last_click, &mut view.last_click);
        std::mem::swap(&mut self.jumps, &mut view.jumps);
        std::mem::swap(&mut self.hits, &mut view.hits);
        std::mem::swap(&mut self.kept, &mut view.kept);
        std::mem::swap(&mut self.reader, &mut view.reader);
        std::mem::swap(&mut self.last_focused, &mut view.last_focused);
        std::mem::swap(&mut self.items, &mut view.items);
        std::mem::swap(&mut self.pending_since, &mut view.pending_since);
        std::mem::swap(&mut self.beside, &mut view.beside);
        std::mem::swap(&mut self.panel_since, &mut view.panel_since);
        std::mem::swap(&mut self.tiling, &mut view.tiling);
        std::mem::swap(&mut self.hints, &mut view.hints);
        std::mem::swap(&mut self.mode_pane, &mut view.mode_pane);
        std::mem::swap(&mut self.visual_from, &mut view.visual_from);
        std::mem::swap(&mut self.mode_since, &mut view.mode_since);
        std::mem::swap(&mut self.input_ended, &mut view.input_ended);
        std::mem::swap(&mut self.sequence, &mut view.sequence);
        std::mem::swap(&mut self.path, &mut view.path);
        std::mem::swap(&mut self.walk, &mut view.walk);
        std::mem::swap(&mut self.once, &mut view.once);
        std::mem::swap(&mut self.pass_next, &mut view.pass_next);
        std::mem::swap(&mut self.pans, &mut view.pans);
        std::mem::swap(&mut self.sized, &mut view.sized);
        std::mem::swap(&mut self.cursors, &mut view.cursors);
        std::mem::swap(&mut self.shown, &mut view.shown);
    }

    /// New panes numbered past every pane there is, in any view, and past
    /// every id `other` (the tree swapped out) gave.
    pub(super) fn number_past_all(&mut self, other: &Tree) {
        if let Some(last) = self.panes.last_id() {
            self.tree.number_past(last.get());
        }
        self.tree.give_ids_past(other);
    }

    /// The view state held now replaced by a fresh one arranged as
    /// `tree` (a session restored over this one): nothing of the old
    /// kept (its drawn cells, clicks, drags, walks keyed by its panes),
    /// but an overlay that stays (the timer).
    pub(super) fn fresh_view(&mut self, tree: Tree) {
        let mut fresh = self.view_of(tree);
        self.swap_fields(&mut fresh);
        if fresh.overlay.as_ref().is_some_and(|open| open.locks()) {
            self.overlay = fresh.overlay.take();
        }
        self.number_past_all(&fresh.tree);
    }

    /// The panes `tree` holds, tiled or floating, that are open no more.
    fn gone_from(&self, tree: &Tree) -> Vec<PaneId> {
        let mut shown = tree.panes();
        shown.retain(|pane| !self.panes.contains_key(pane));
        shown
    }

    /// Leaves the panes closed since out of `view`, one no client shows
    /// (swapped in, it would lose them then): what is saved of it and
    /// listed is what it would show. Whether it lost any.
    pub fn leave_out_gone(&self, view: &mut View<A>) -> bool {
        let gone = self.gone_from(&view.tree);
        for pane in &gone {
            view.tree.forget_pane(*pane);
            view.kept.remove(pane);
            view.beside.remove(pane);
        }
        !gone.is_empty()
    }

    /// Takes pane `id` out of this view only: its program goes on, and it
    /// stays in the other views that show it. Whether it was here.
    pub fn hide_pane(&mut self, id: PaneId) -> bool {
        let hidden = self.tree.forget_pane(id);
        if hidden {
            self.kept.remove(&id);
            self.beside.remove(&id);
        }
        hidden
    }

    /// Puts pane `id`, open but not in this view, in it beside the focused
    /// pane (floating when `floating`), focused. Whether it could.
    pub fn show_pane(&mut self, id: PaneId, floating: bool) -> bool {
        if !self.panes.contains_key(&id)
            || self.tree.leaf(id).is_some()
            || self.tree.float(id).is_some()
        {
            return false;
        }
        if !self.insert_or_refuse(id) {
            return false;
        }
        // Shown by its own id again: never placeless, so its last place
        // closing leaves it running here.
        self.panes.set_placed(id);
        if floating {
            self.tree.set_focus(id);
            self.run(&crate::command::Command::FloatingToggle);
        }
        self.tree.set_focus(id)
    }

    /// Which panes the next drawings size (their programs resized to
    /// fit); none: every pane drawn. Panes shown in several views are
    /// sized by one of them.
    pub fn set_sizing(&mut self, panes: Option<std::collections::HashSet<PaneId>>) {
        self.sizing = panes;
    }

    /// The manager's view's arrangement, copied: what another view takes
    /// to arrange its panes the same way.
    #[must_use]
    pub fn arrangement(&self) -> Tree {
        self.settled_tree()
    }

    /// The tree as it stands with nothing part-way: the open overlay's
    /// doing undone (its `settle`), the map's pin left behind.
    /// What a save stores and another view takes.
    #[must_use]
    pub fn settled_tree(&self) -> Tree {
        settled(&self.tree, self.overlay.as_deref())
    }

    /// Arranges this view as `tree` (another view's arrangement, copied):
    /// panes closed since are left out, new panes numbered past all.
    pub fn take_arrangement(&mut self, tree: Tree) {
        let numbered = std::mem::replace(&mut self.tree, tree);
        let gone = self.gone_from(&self.tree);
        for pane in gone {
            self.tree.forget_pane(pane);
        }
        self.tree.give_ids_past(&numbered);
        if let Some(last) = self.panes.last_id() {
            self.tree.number_past(last.get());
        }
        self.kept.clear();
        self.hits = Hits::default();
    }

    /// Every pane open, whichever views show it: the pool.
    #[must_use]
    pub fn all_panes(&self) -> Vec<PaneId> {
        self.panes.keys().copied().collect()
    }

    /// Whether `id` is open: a pane of the pool, or a place showing one
    /// ([`Self::all_panes`] has the panes only).
    #[must_use]
    pub fn is_open(&self, id: PaneId) -> bool {
        self.panes.is_open(id)
    }

    /// The pane in the pool that `id` shows: its own id, or a place's
    /// pane (a place points at a pane, never a copy).
    #[must_use]
    pub fn shown_pane(&self, id: PaneId) -> PaneId {
        self.panes.pane_of(id)
    }

    /// Shows pane `id` here if it is not already, then focuses it: a pane
    /// from the pool brought into this view.
    ///
    /// # Errors
    ///
    /// It could not be shown here (no room), said as every caller says it.
    pub fn bring_into_view(&mut self, id: PaneId) -> Result<(), String> {
        let shows = |id: PaneId| self.tree.leaf(id).is_some() || self.tree.float(id).is_some();
        // A pane its places alone show: the first of them here.
        let id = if shows(id) {
            id
        } else {
            self.panes
                .places_of(id)
                .into_iter()
                .find(|place| shows(*place))
                .unwrap_or(id)
        };
        let here = shows(id);
        if (here || self.show_pane(id, false)) && self.focus_pane(id) {
            Ok(())
        } else {
            Err(format!("pane {id} could not be shown here: no room"))
        }
    }

    /// The panes open that no view shows: neither this one nor `views`.
    #[must_use]
    pub fn unshown(&self, views: &[&View<A>]) -> Vec<PaneId> {
        self.panes
            .keys()
            .copied()
            .filter(|id| {
                // Shown by itself or by a place showing it, in any view.
                let shown = |id: PaneId| {
                    self.tree.leaf(id).is_some()
                        || self.tree.float(id).is_some()
                        || views.iter().any(|view| view.shows(id))
                };
                !shown(*id) && !self.panes.places_of(*id).into_iter().any(shown)
            })
            .collect()
    }

    /// Closes pane `id` for good: its component dropped (its program
    /// ended), whichever views showed it (they lose it when swapped in).
    /// Every place showing it goes too, here and (when swapped in) in
    /// the other views.
    pub fn kill_pane(&mut self, id: PaneId) -> bool {
        let id = self.panes.pane_of(id);
        let mut places = self.panes.places_of(id);
        places.push(id);
        for place in places {
            self.tree.forget_pane(place);
            self.kept.remove(&place);
            self.beside.remove(&place);
        }
        self.panes.end(id).is_some()
    }

    /// The host's word of what the other views show (`views`, every one
    /// but this): a `kill` here never ends a pane, nor drops a place,
    /// that one of them still shows. Said again whenever another view
    /// may have changed (one swapped in, one gone).
    pub fn shown_elsewhere(&mut self, views: &[&View<A>]) {
        let shown = views.iter().flat_map(|view| view.tree.panes()).collect();
        self.panes.set_elsewhere(shown);
    }
}

/// `tree` as a view holding it and `overlay` leaves it with nothing
/// part-way: the overlay's doing undone (its `settle`), the map's pin
/// left behind. The one way any view's tree is read to save or copy,
/// the active one's or one swapped out.
fn settled<A: App>(tree: &Tree, overlay: Option<&dyn crate::chrome::Overlay<A>>) -> Tree {
    let mut tree = tree.arrangement();
    if let Some(open) = overlay {
        open.settle(&mut tree);
    }
    tree
}
