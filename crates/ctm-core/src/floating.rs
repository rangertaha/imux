//! The floating layer: panes that sit over their workspace's tiling.
//!
//! A floating pane is in no container. It has a place and a size, in
//! hundredths of the tiling area, and is moved and resized by the same
//! commands that move and resize a tiled node.

use crate::note::Note;
use crate::ops::Dimension;
use crate::tree::{Back, Direction, Float, PaneId, Tree};

impl Tree {
    /// How far one `move` takes a floating pane, and how much one
    /// `resize` changes it.
    const FLOAT_STEP: u16 = 4;
    /// The narrowest a floating pane gets.
    pub const FLOAT_MIN_W: u16 = 20;
    /// The shortest a floating pane gets.
    pub const FLOAT_MIN_H: u16 = 15;
    /// Where a pane lands when it starts to float.
    pub const FLOAT_DEFAULT: (u16, u16, u16, u16) = (22, 14, 56, 62);

    /// Floats pane `pane` over the workspace showing, at `at` (left, top,
    /// width, height, clamped to the workspace), and gives it the focus:
    /// how a pane that was never tiled starts.
    pub fn add_float(&mut self, pane: PaneId, at: (u16, u16, u16, u16)) {
        let w = at.2.clamp(1, 100);
        let h = at.3.clamp(1, 100);
        let float = Float {
            pane,
            x: at.0.min(100 - w),
            y: at.1.min(100 - h),
            w,
            h,
            back: None,
        };
        self.ensure_workspace(self.current);
        let Some(ws) = self.ws_mut(self.current) else {
            return;
        };
        ws.floating.push(float);
        // Over a pane shown fullscreen: it stays, the new one floats on
        // top of it with the focus, and closing it gives the focus back.
        if ws.fullscreen.is_some_and(|shown| shown != pane) {
            ws.float_focus = Some(pane);
            ws.scope = None;
            return;
        }
        self.set_focus(pane);
    }

    /// `floating toggle`: floats the focused tiled pane, or tiles the
    /// focused floating one after the focused tiled pane.
    pub fn toggle_floating(&mut self) -> Option<Note> {
        let pane = self.focused()?;
        let n = self.current;
        if self.float(pane).is_some() {
            let ws = self.ws_mut(n)?;
            ws.floating.retain(|float| float.pane != pane);
            ws.float_focus = None;
            ws.scope = None;
            self.insert_pane(pane);
            self.tidy();
            self.set_focus(pane);
            return Some(Note::Tiled);
        }
        let leaf = self.leaf(pane)?;
        if let Some(note) = self.stays(leaf) {
            return Some(note);
        }
        let fullscreen = self.ws_mut(n).is_some_and(|ws| ws.fullscreen == Some(pane));
        // The node beside it, before it if any, else after: where it goes
        // back to ([`Self::tile_back`]).
        let back = self.place(leaf).and_then(|(parent, index)| {
            let children = &self.container(parent)?.children;
            match index.checked_sub(1) {
                Some(before) => children.get(before).map(|beside| Back {
                    beside: *beside,
                    after: true,
                }),
                None => children.get(index + 1).map(|beside| Back {
                    beside: *beside,
                    after: false,
                }),
            }
        });
        self.detach(leaf);
        self.free(leaf);
        if let Some(ws) = self.ws_mut(n) {
            ws.scope = None;
        }
        self.tidy();
        self.add_float(pane, Self::FLOAT_DEFAULT);
        if let Some(float) = self
            .ws_mut(n)
            .and_then(|ws| ws.floating.iter_mut().find(|float| float.pane == pane))
        {
            float.back = back;
        }
        // `tidy` ran while the pane was neither tiled nor floating, and
        // cleared its fullscreen: it is still the same pane, shown whole.
        if fullscreen && let Some(ws) = self.ws_mut(n) {
            ws.fullscreen = Some(pane);
        }
        Some(Note::Floated)
    }

    /// Floating pane `pane` tiled again where it floated from: beside the
    /// node it was next to, on the same side, when that node is still in
    /// this workspace's tiling; else as `floating toggle` tiles it.
    /// Focused either way.
    pub fn tile_back(&mut self, pane: PaneId) -> Option<Note> {
        let n = self.current;
        let float = self.float_of(pane)?;
        // Beside that node, as every insert anchors: outside a locked
        // group it is in (after the group), never into one.
        let place = float.back.and_then(|back| {
            let anchor = self.outside_lock(back.beside);
            let after = back.after || anchor != back.beside;
            (self.workspace_of_node(anchor) == Some(n))
                .then(|| self.place(anchor))
                .flatten()
                .map(|(parent, index)| (parent, index + usize::from(after)))
        });
        let Some((parent, index)) = place else {
            self.set_focus(pane);
            return self.toggle_floating();
        };
        let ws = self.ws_mut(n)?;
        ws.floating.retain(|float| float.pane != pane);
        ws.float_focus = None;
        ws.scope = None;
        let leaf = self.new_leaf(pane);
        // Into the workspace's own container as every insert there goes
        // (its `workspace_layout`).
        let root = self.ensure_workspace(n);
        if parent == root {
            self.attach_to_root(n, root, index, leaf);
        } else {
            self.attach(parent, index, leaf);
        }
        self.tidy();
        self.set_focus(pane);
        Some(Note::Tiled)
    }

    /// `focus mode_toggle`: moves focus between the tiling and the
    /// floating layer.
    pub fn focus_mode_toggle(&mut self) -> Option<Note> {
        let tiled = self.focused_tiled(self.current).is_some();
        let ws = self.ws_mut(self.current)?;
        if ws.float_focus.is_some() {
            // Nothing tiled to go to: the float keeps the focus.
            if !tiled {
                return Some(Note::NoTiled);
            }
            ws.float_focus = None;
            // A float shown fullscreen loses it to the tiled pane
            // focused (i3's `con_activate_unblock`).
            self.settle_fullscreen();
            return Some(Note::FocusTiling);
        }
        let Some(top) = ws.floating.last() else {
            return Some(Note::NoFloating);
        };
        // A tiled pane shown fullscreen over the float shows it no
        // more (i3's `con_activate_unblock`).
        ws.fullscreen = None;
        ws.float_focus = Some(top.pane);
        ws.scope = None;
        Some(Note::FocusFloating)
    }

    /// Moves the focused pane over the tiling, when it floats.
    pub(crate) fn float_move(&mut self, dir: Direction) -> Option<Note> {
        let float = self.focused_float()?;
        let step = Self::FLOAT_STEP;
        match dir {
            Direction::Left => float.x = float.x.saturating_sub(step),
            Direction::Right => float.x = (float.x + step).min(100 - float.w),
            Direction::Up => float.y = float.y.saturating_sub(step),
            Direction::Down => float.y = (float.y + step).min(100 - float.h),
        }
        Some(Note::FloatAt(float.x, float.y))
    }

    /// Resizes the focused pane, when it floats.
    pub(crate) fn float_resize(&mut self, dimension: Dimension, grow: bool) -> Option<Note> {
        let float = self.focused_float()?;
        let step = Self::FLOAT_STEP;
        // Shrinking never makes a pane bigger: one already under the
        // minimum keeps its size rather than being raised to it.
        let change = |size: u16, min: u16, max: u16| {
            let (next, floor) = if grow {
                (size.saturating_add(step), min)
            } else {
                (size.saturating_sub(step), min.min(size))
            };
            next.clamp(floor.min(max), max)
        };
        match dimension {
            Dimension::Width => float.w = change(float.w, Self::FLOAT_MIN_W, 100 - float.x),
            Dimension::Height => float.h = change(float.h, Self::FLOAT_MIN_H, 100 - float.y),
        }
        Some(Note::FloatSize(float.w, float.h))
    }

    /// Floating pane `pane` placed at `x`, `y`, `w` wide and `h` high (in
    /// hundredths of the tiling): where a drag by its edges takes it, its
    /// size kept at least the narrowest and shortest one gets, and on the
    /// tiling. Whether it floats here.
    pub fn float_set(&mut self, pane: PaneId, x: u16, y: u16, w: u16, h: u16) -> bool {
        let Some(float) = self
            .ws_mut(self.current)
            .and_then(|ws| ws.floating.iter_mut().find(|float| float.pane == pane))
        else {
            return false;
        };
        float.w = w.clamp(Self::FLOAT_MIN_W, 100);
        float.h = h.clamp(Self::FLOAT_MIN_H, 100);
        float.x = x.min(100 - float.w);
        float.y = y.min(100 - float.h);
        true
    }

    /// Pane `pane`'s place over the workspace showing, when it floats
    /// there.
    #[must_use]
    pub fn float_of(&self, pane: PaneId) -> Option<Float> {
        self.workspace(self.current)?
            .floating
            .iter()
            .find(|float| float.pane == pane)
            .copied()
    }

    /// Puts floating pane `pane`'s top left corner at `x`, `y` (kept on
    /// the tiling): where a drag by its top border takes it. Whether it
    /// floats here.
    pub fn float_to(&mut self, pane: PaneId, x: u16, y: u16) -> bool {
        let Some(float) = self
            .ws_mut(self.current)
            .and_then(|ws| ws.floating.iter_mut().find(|float| float.pane == pane))
        else {
            return false;
        };
        float.x = x.min(100 - float.w);
        float.y = y.min(100 - float.h);
        true
    }

    fn focused_float(&mut self) -> Option<&mut Float> {
        let pane = self.focused()?;
        self.ws_mut(self.current)?
            .floating
            .iter_mut()
            .find(|float| float.pane == pane)
    }
}
