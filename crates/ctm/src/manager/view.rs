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
use crate::config::DEFAULT_MODE;
use crate::keymap::Reader;
use crate::tree::{PaneId, Tree};

/// One arrangement of a manager's panes.
pub struct View<A: App = crate::NoApp> {
    pub(super) tree: Tree,
    pub(super) mode: String,
    pub(super) prefix_pending: bool,
    pub(super) message: Option<String>,
    pub(super) mouse_held: Option<PaneId>,
    pub(super) undo: Vec<Undo>,
    pub(super) overlay: Option<Box<dyn crate::chrome::Overlay<A>>>,
    pub(super) last_click: Option<(std::time::Instant, ratatui::layout::Position)>,
    pub(super) dragging: Option<PaneId>,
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
    pub(super) float_grab: Option<(PaneId, ratatui::layout::Position, crate::tree::Float)>,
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
        self.tree.clone()
    }
}

impl<A: App> Manager<A> {
    /// A view arranged as `tree` (a saved view's), its other state fresh.
    #[must_use]
    pub fn view_of(&self, tree: Tree) -> View<A> {
        let mut view = self.new_view();
        view.tree = tree;
        view
    }

    /// A new view of this manager's panes: nothing in it, the config's
    /// workspace names.
    #[must_use]
    pub fn new_view(&self) -> View<A> {
        let mut tree = Tree::new();
        for (n, name) in &self.config.workspaces {
            tree.name_workspace(*n, name);
        }
        View {
            tree,
            mode: DEFAULT_MODE.to_owned(),
            prefix_pending: false,
            message: None,
            mouse_held: None,
            undo: Vec::new(),
            overlay: None,
            last_click: None,
            dragging: None,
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
            float_grab: None,
        }
    }

    /// Puts `view` in place of the manager's view, and the manager's in
    /// `view`. The view coming in loses the panes closed meanwhile, and
    /// gives new panes numbers no pane has.
    pub fn swap_view(&mut self, view: &mut View<A>) {
        std::mem::swap(&mut self.tree, &mut view.tree);
        std::mem::swap(&mut self.mode, &mut view.mode);
        std::mem::swap(&mut self.prefix_pending, &mut view.prefix_pending);
        std::mem::swap(&mut self.message, &mut view.message);
        std::mem::swap(&mut self.mouse_held, &mut view.mouse_held);
        std::mem::swap(&mut self.undo, &mut view.undo);
        std::mem::swap(&mut self.overlay, &mut view.overlay);
        std::mem::swap(&mut self.last_click, &mut view.last_click);
        std::mem::swap(&mut self.dragging, &mut view.dragging);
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
        std::mem::swap(&mut self.float_grab, &mut view.float_grab);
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
        // New panes numbered past every pane there is, in any view.
        if let Some(last) = self.panes.keys().next_back() {
            self.tree.number_past(last.get());
        }
        self.tree.give_ids_past(&view.tree);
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
        self.tree.clone()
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
        if let Some(last) = self.panes.keys().next_back() {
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

    /// Shows pane `id` here if it is not already, then focuses it: a pane
    /// from the pool brought into this view.
    ///
    /// # Errors
    ///
    /// It could not be shown here (no room), said as every caller says it.
    pub fn bring_into_view(&mut self, id: PaneId) -> Result<(), String> {
        let here = self.tree.leaf(id).is_some() || self.tree.float(id).is_some();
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
                self.tree.leaf(*id).is_none()
                    && self.tree.float(*id).is_none()
                    && views.iter().all(|view| !view.shows(*id))
            })
            .collect()
    }

    /// Closes pane `id` for good: its component dropped (its program
    /// ended), whichever views showed it (they lose it when swapped in).
    pub fn kill_pane(&mut self, id: PaneId) -> bool {
        self.tree.forget_pane(id);
        self.kept.remove(&id);
        self.beside.remove(&id);
        self.panes.remove(&id).is_some()
    }
}
