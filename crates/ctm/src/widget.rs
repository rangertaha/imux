//! Widgets: the parts a pane is made of.
//!
//! A [`Widget`] draws into an area, has its keys and does its actions,
//! and may have a cursor; it says the height it wants at a width, or
//! takes what it is given. A [`Component`] is a whole pane; a widget is a
//! part of one, so a widget written once is a pane ([`WidgetPane`], with
//! a title) or a part of another's ([`Stack`], [`Tabs`]).
//!
//! The composites hold widgets and move between them: Tab and Shift+Tab
//! go to the next part and the one before; every other key goes to the
//! part with the focus. Their keymaps are their own and every part's,
//! mode by mode, so help, the leader's panel and menus list them all.
//!
//! ```
//! use ctm::widget::{Axis, Stack, Text, WidgetPane};
//! use ctm::Component;
//!
//! // Two parts one above the other, as one pane titled "notes".
//! let stack: Stack = Stack::new(Axis::Down)
//!     .part(Text::new("a line"))
//!     .part(Text::new("another line"));
//! let pane = WidgetPane::new("notes", stack);
//! assert_eq!(pane.title(), "notes");
//! ```

use std::borrow::Cow;

mod timer;
pub use timer::Timer;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;

use crate::app::{App, NoApp};
use crate::arranged::Arranged;
use crate::component::{Component, Outcome, PaneCtx, PaneView};
use crate::keymap::{Act, Bind, Keymaps, ModeMap};
use crate::theme::Theme;
use crate::tree::Direction;

/// A part of a pane: it draws, has keys and does actions.
pub trait Widget<A: App = NoApp> {
    /// Draws into `area`, as the pane `view` is drawn (`view.focused`:
    /// whether this part has the focus).
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>);

    /// The height it wants at `width`; none: it takes what it is given.
    fn height(&self, width: u16) -> Option<u16> {
        let _ = width;
        None
    }

    /// Its keys, mode by mode. None by default.
    fn keymaps(&self) -> Keymaps {
        Keymaps::default()
    }

    /// Does `act`, an action its keys named.
    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (act, pane);
        Outcome::Ignored
    }

    /// Takes a left click at `at`, in its own cells (its top-left 0, 0,
    /// as last drawn), its pane focused: a button pressed, a field gone
    /// to, a part or a tab given the focus. Ignored by default.
    fn click(&mut self, at: Position, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let _ = (at, pane);
        Outcome::Ignored
    }

    /// Where the terminal's cursor goes while it has the focus.
    fn cursor(&self) -> Option<Position> {
        None
    }

    /// Whether it changed by itself since it was drawn.
    fn stale(&self) -> bool {
        false
    }

    /// Whether it is moving (an animation): drawn again soon.
    fn animating(&self) -> bool {
        false
    }

    /// What it says on its pane's status bar, if anything.
    fn status(&self) -> Option<String> {
        None
    }

    /// Whether it has items the scope can be on ([`Component::has_items`]).
    fn has_items(&self) -> bool {
        false
    }

    /// Its cursor to the item that way: whether there was one.
    fn focus_item(&mut self, direction: Direction) -> bool {
        let _ = direction;
        false
    }

    /// Its cursor to the first item seen coming in from `from`.
    fn enter_items(&mut self, from: Direction) {
        let _ = from;
    }

    /// The item under its cursor moved that way: whether it moved.
    fn move_item(&mut self, direction: Direction) -> bool {
        let _ = direction;
        false
    }

    /// The item under its cursor locked or unlocked: whether it is now.
    fn lock_item(&mut self) -> Option<bool> {
        None
    }

    /// The item under its cursor, named for the scope line.
    fn item_name(&self) -> Option<String> {
        None
    }

    /// How a person arranged its items (their order, their locks), to
    /// save with the session; none when it keeps nothing.
    fn arrangement(&self) -> Option<serde_json::Value> {
        None
    }

    /// The arrangement saved, given back.
    fn arrange(&mut self, saved: &serde_json::Value) {
        let _ = saved;
    }

    /// A key of everything it draws ([`Component::drawn_key`]).
    fn drawn_key(&self) -> Option<u64> {
        None
    }

    /// A word for the bar while its pane has the focus
    /// ([`Component::bar_word`]): tasks running.
    fn bar_word(&self) -> Option<String> {
        None
    }
}

impl<A: App> Widget<A> for Box<dyn Widget<A>> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        (**self).render(area, buf, view);
    }
    fn height(&self, width: u16) -> Option<u16> {
        (**self).height(width)
    }
    fn keymaps(&self) -> Keymaps {
        (**self).keymaps()
    }
    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        (**self).act(act, pane)
    }
    fn click(&mut self, at: Position, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        (**self).click(at, pane)
    }
    fn cursor(&self) -> Option<Position> {
        (**self).cursor()
    }
    fn stale(&self) -> bool {
        (**self).stale()
    }
    fn animating(&self) -> bool {
        (**self).animating()
    }
    fn status(&self) -> Option<String> {
        (**self).status()
    }
    fn has_items(&self) -> bool {
        (**self).has_items()
    }
    fn focus_item(&mut self, direction: Direction) -> bool {
        (**self).focus_item(direction)
    }
    fn enter_items(&mut self, from: Direction) {
        (**self).enter_items(from);
    }
    fn move_item(&mut self, direction: Direction) -> bool {
        (**self).move_item(direction)
    }
    fn lock_item(&mut self) -> Option<bool> {
        (**self).lock_item()
    }
    fn item_name(&self) -> Option<String> {
        (**self).item_name()
    }
    fn arrangement(&self) -> Option<serde_json::Value> {
        (**self).arrangement()
    }
    fn arrange(&mut self, saved: &serde_json::Value) {
        (**self).arrange(saved);
    }
    fn drawn_key(&self) -> Option<u64> {
        (**self).drawn_key()
    }
    fn bar_word(&self) -> Option<String> {
        (**self).bar_word()
    }
}

/// A widget as a whole pane: its title, and the widget.
pub struct WidgetPane<W> {
    title: String,
    widget: W,
}

impl<W> WidgetPane<W> {
    /// `widget` as a pane titled `title`.
    #[must_use]
    pub fn new(title: impl Into<String>, widget: W) -> Self {
        Self {
            title: title.into(),
            widget,
        }
    }

    /// Its widget.
    #[must_use]
    pub const fn widget(&self) -> &W {
        &self.widget
    }

    /// Its widget, to change.
    pub const fn widget_mut(&mut self) -> &mut W {
        &mut self.widget
    }

    /// With the arrangement its pane saved (what [`Components::create`]
    /// is handed) given back to its widget: its parts' order and locks.
    ///
    /// [`Components::create`]: crate::Components::create
    #[must_use]
    pub fn restored<A: App>(mut self, saved: Option<&serde_json::Value>) -> Self
    where
        W: Widget<A>,
    {
        if let Some(saved) = saved {
            self.widget.arrange(saved);
        }
        self
    }
}

impl<A: App, W: Widget<A>> Component<A> for WidgetPane<W> {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }
    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        self.widget.render(area, buf, pane);
    }
    fn keymaps(&self) -> Keymaps {
        self.widget.keymaps()
    }
    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        self.widget.act(act, pane)
    }
    fn click(&mut self, at: Position, _double: bool, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        self.widget.click(at, pane)
    }
    fn cursor(&self) -> Option<Position> {
        self.widget.cursor()
    }
    fn stale(&self) -> bool {
        self.widget.stale()
    }
    fn animating(&self) -> bool {
        self.widget.animating()
    }
    fn status(&self) -> Option<String> {
        self.widget.status()
    }
    fn has_items(&self) -> bool {
        self.widget.has_items()
    }
    fn focus_item(&mut self, direction: Direction) -> bool {
        self.widget.focus_item(direction)
    }
    fn enter_items(&mut self, from: Direction) {
        self.widget.enter_items(from);
    }
    fn move_item(&mut self, direction: Direction) -> bool {
        self.widget.move_item(direction)
    }
    fn lock_item(&mut self) -> Option<bool> {
        self.widget.lock_item()
    }
    fn item_name(&self) -> Option<String> {
        self.widget.item_name()
    }
    /// Its widget's arrangement: the order and locks of its parts.
    fn save(&self) -> serde_json::Value {
        self.widget.arrangement().unwrap_or_default()
    }
    fn drawn_key(&self) -> Option<u64> {
        self.widget.drawn_key()
    }
    fn bar_word(&self) -> Option<String> {
        self.widget.bar_word()
    }
}

/// Which way a [`Stack`] lays its parts out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// One above another.
    Down,
    /// Side by side.
    Across,
}

/// The keys a composite moves between its parts with.
fn part_keys() -> [Bind; 2] {
    [
        Bind::act("Tab", "part-next", "the next part of the pane"),
        Bind::act("Shift+Tab", "part-previous", "the part before"),
    ]
}

/// `own` keys and every one of `parts`' keys, mode by mode: a key
/// already bound in a mode keeps its first binding.
fn merged<'a, A: App + 'a>(
    own: Vec<Bind>,
    parts: impl Iterator<Item = &'a Box<dyn Widget<A>>>,
) -> Keymaps {
    let mut modes: Vec<ModeMap> = vec![ModeMap::new("normal", "NORMAL").binds(own)];
    for part in parts {
        for mode in part.keymaps().modes {
            let at = modes.iter().position(|kept| kept.name == mode.name);
            let kept = if let Some(at) = at {
                &mut modes[at]
            } else {
                modes.push(ModeMap {
                    binds: Vec::new(),
                    ..mode.clone()
                });
                let last = modes.len() - 1;
                &mut modes[last]
            };
            kept.counts |= mode.counts;
            kept.text |= mode.text;
            for bind in mode.binds {
                if !kept.binds.iter().any(|have| have.keys == bind.keys) {
                    kept.binds.push(bind);
                }
            }
        }
    }
    Keymaps {
        component: "parts".to_owned(),
        modes,
    }
}

/// The view of a part: the pane's, focused when the pane is and the part
/// is the one with the focus.
fn part_view<'a>(view: &PaneView<'a>, focused: bool) -> PaneView<'a> {
    PaneView {
        id: view.id,
        name: view.name,
        focused: view.focused && focused,
        model: view.model,
        stats: view.stats,
        metrics: view.metrics,
        sizes: view.sizes,
        numbers: view.numbers,
    }
}

/// Moves `focus` among `count` parts for a composite's own `act`:
/// whether it was one of its own.
fn move_focus(focus: &mut usize, count: usize, act: &Act) -> bool {
    if count == 0 {
        return false;
    }
    match act.action.as_str() {
        "part-next" => *focus = (*focus + 1) % count,
        "part-previous" => *focus = (*focus + count - 1) % count,
        _ => return false,
    }
    true
}

/// Parts laid out one above another or side by side, one with the focus.
pub struct Stack<A: App = NoApp> {
    axis: Axis,
    parts: Arranged<Box<dyn Widget<A>>>,
    /// Where each part was last drawn: the focused part's cursor is its,
    /// and a click goes to the part under it.
    areas: Vec<Rect>,
    /// Its own top-left as last drawn: a click's cells are from it.
    origin: Position,
}

impl<A: App> Stack<A> {
    /// An empty stack laid out along `axis`.
    #[must_use]
    pub fn new(axis: Axis) -> Self {
        Self {
            axis,
            parts: Arranged::new(),
            areas: Vec::new(),
            origin: Position::new(0, 0),
        }
    }

    /// `part` added after the others.
    #[must_use]
    pub fn part(mut self, part: impl Widget<A> + 'static) -> Self {
        self.parts.push(Box::new(part));
        self
    }

    /// Which part has the focus.
    #[must_use]
    pub const fn focus(&self) -> usize {
        self.parts.focus
    }

    /// Whether `direction` runs along its parts: up and down for parts
    /// one above another, left and right for parts side by side.
    const fn along(&self, direction: Direction) -> bool {
        matches!(
            (self.axis, direction),
            (Axis::Down, Direction::Up | Direction::Down)
                | (Axis::Across, Direction::Left | Direction::Right)
        )
    }

    /// How many cells each part takes along the axis, of `room`, across
    /// `breadth`: a part that says its height (down) gets it, the others
    /// share what is left alike.
    fn shares(&self, room: u16, breadth: u16) -> Vec<u16> {
        let wanted: Vec<Option<u16>> = self
            .parts
            .iter()
            .map(|part| match self.axis {
                Axis::Down => part.height(breadth),
                Axis::Across => None,
            })
            .collect();
        // Saturating: a part may ask for up to every row there is.
        let fixed: u16 = wanted
            .iter()
            .flatten()
            .fold(0, |sum, h| sum.saturating_add(*h));
        let free = wanted.iter().filter(|want| want.is_none()).count();
        let left = room.saturating_sub(fixed);
        let mut given = 0u16;
        let mut seen = 0usize;
        wanted
            .iter()
            .map(|want| {
                if let Some(height) = want {
                    return *height;
                }
                seen += 1;
                // The last free part takes what division left.
                if seen == free {
                    left.saturating_sub(given)
                } else {
                    let each = u16::try_from(free).map_or(0, |free| left / free);
                    given += each;
                    each
                }
            })
            .collect()
    }
}

impl<A: App> Widget<A> for Stack<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        let (room, breadth) = match self.axis {
            Axis::Down => (area.height, area.width),
            Axis::Across => (area.width, area.height),
        };
        let shares = self.shares(room, breadth);
        self.origin = Position::new(area.x, area.y);
        self.areas.clear();
        let mut at = 0u16;
        let focus = self.parts.focus;
        for (index, (part, share)) in self.parts.iter_mut().zip(shares).enumerate() {
            let share = share.min(room.saturating_sub(at));
            let rect = match self.axis {
                Axis::Down => Rect::new(area.x, area.y + at, area.width, share),
                Axis::Across => Rect::new(area.x + at, area.y, share, area.height),
            };
            self.areas.push(rect);
            if !rect.is_empty() {
                part.render(rect, buf, &part_view(view, index == focus));
            }
            at = at.saturating_add(share);
        }
    }

    fn height(&self, width: u16) -> Option<u16> {
        match self.axis {
            Axis::Down => self
                .parts
                .iter()
                .map(|part| part.height(width))
                .try_fold(0u16, |sum, height| Some(sum.saturating_add(height?))),
            Axis::Across => None,
        }
    }

    fn keymaps(&self) -> Keymaps {
        merged(part_keys().to_vec(), self.parts.iter())
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let count = self.parts.len();
        if move_focus(&mut self.parts.focus, count, act) {
            return Outcome::Handled;
        }
        self.parts
            .focused_mut()
            .map_or(Outcome::Ignored, |part| part.act(act, pane))
    }

    /// The part under the click takes the focus, and the click, in its
    /// own cells.
    fn click(&mut self, at: Position, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let on = Position::new(self.origin.x + at.x, self.origin.y + at.y);
        let Some((index, rect)) = self
            .areas
            .iter()
            .enumerate()
            .find(|(_, rect)| rect.contains(on))
            .map(|(index, rect)| (index, *rect))
        else {
            return Outcome::Ignored;
        };
        self.parts.focus = index;
        let inside = Position::new(on.x - rect.x, on.y - rect.y);
        match self
            .parts
            .focused_mut()
            .map(|part| part.click(inside, pane))
        {
            Some(Outcome::Ignored) | None => Outcome::Handled,
            Some(done) => done,
        }
    }

    fn cursor(&self) -> Option<Position> {
        self.parts.focused()?.cursor()
    }

    fn stale(&self) -> bool {
        self.parts.iter().any(Widget::stale)
    }

    fn animating(&self) -> bool {
        self.parts.iter().any(Widget::animating)
    }

    fn status(&self) -> Option<String> {
        self.parts.focused()?.status()
    }

    /// Its parts are items: along them `$mod+h j k l` goes part to part and
    /// `$mod+Shift+h j k l` moves one; across, the pane that way.
    fn has_items(&self) -> bool {
        self.parts.len() > 0
    }

    fn focus_item(&mut self, direction: Direction) -> bool {
        self.along(direction) && self.parts.step(direction.forward())
    }

    fn enter_items(&mut self, from: Direction) {
        if self.along(from) {
            self.parts.enter(!from.forward());
        }
    }

    fn move_item(&mut self, direction: Direction) -> bool {
        self.along(direction) && self.parts.shift(direction.forward())
    }

    fn lock_item(&mut self) -> Option<bool> {
        self.parts.toggle_lock()
    }

    /// `part 2` (as it was added), `· locked` after a locked one.
    fn item_name(&self) -> Option<String> {
        let added = self.parts.focused_added()?;
        let lock = if self.parts.locked(self.parts.focus) {
            " · locked"
        } else {
            ""
        };
        Some(format!("part {}{lock}", added + 1))
    }

    fn arrangement(&self) -> Option<serde_json::Value> {
        Some(self.parts.arrangement())
    }

    fn arrange(&mut self, saved: &serde_json::Value) {
        self.parts.arrange(saved);
    }
}

/// Titled parts, one shown at a time under a tab line, or beside a
/// column of tabs ([`Tabs::vertical`]).
pub struct Tabs<A: App = NoApp> {
    parts: Arranged<(String, Box<dyn Widget<A>>)>,
    theme: Theme,
    /// Its tabs in a column at the left, not a line on top.
    vertical: bool,
    /// Where each tab was last drawn, and the shown part: what a click
    /// is read in.
    tab_areas: Vec<Rect>,
    part_area: Rect,
    origin: Position,
}

impl<A: App> Tabs<A> {
    /// No tabs yet, drawn in `theme`.
    #[must_use]
    pub fn new(theme: Theme) -> Self {
        Self {
            parts: Arranged::new(),
            theme,
            vertical: false,
            tab_areas: Vec::new(),
            part_area: Rect::default(),
            origin: Position::new(0, 0),
        }
    }

    /// No tabs yet, in a column at the left, drawn in `theme`: up and
    /// down go along them.
    #[must_use]
    pub fn vertical(theme: Theme) -> Self {
        Self {
            vertical: true,
            ..Self::new(theme)
        }
    }

    /// The axis its tabs run along.
    const fn tabs_axis(&self) -> crate::tree::Axis {
        if self.vertical {
            crate::tree::Axis::Vertical
        } else {
            crate::tree::Axis::Horizontal
        }
    }

    /// A tab's text: its title in capitals, a locked one after the mark.
    fn label(&self, index: usize, title: &str) -> String {
        if self.parts.locked(index) {
            format!(" {} {} ", self.theme.glyphs.locked, title.to_uppercase())
        } else {
            format!(" {} ", title.to_uppercase())
        }
    }

    /// The width of its column of tabs in `area`: its longest tab, at
    /// most [`crate::layout`]'s widest column and half the area.
    fn column_width(&self, area: Rect) -> u16 {
        self.parts
            .iter()
            .enumerate()
            .map(|(index, (title, _))| crate::text::width(&self.label(index, title)))
            .max()
            .map_or(0, |widest| u16::try_from(widest).unwrap_or(u16::MAX))
            .min(crate::layout::TAB_COLUMN_MAX)
            .min(area.width / 2)
    }

    /// Draws its tabs in a column at the left of `area`, a tab a row on
    /// the tab band's colour, and the shown part beside it.
    fn render_column(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        let width = self.column_width(area);
        let column = Rect::new(area.x, area.y, width, area.height);
        buf.set_style(column, self.theme.dim());
        for (index, (title, _)) in self.parts.iter().enumerate() {
            let Some(row) = u16::try_from(index).ok().filter(|row| *row < area.height) else {
                break;
            };
            self.tab_areas
                .push(Rect::new(area.x, area.y + row, width, 1));
            let text = crate::text::fit(&self.label(index, title), usize::from(width));
            let style = if index == self.parts.focus {
                Theme::coloured(self.theme.focused).add_modifier(Modifier::BOLD)
            } else {
                self.theme.dim()
            };
            buf.set_stringn(area.x, area.y + row, text, usize::from(width), style);
        }
        let beside = Rect::new(area.x + width, area.y, area.width - width, area.height);
        self.part_area = beside;
        if let Some((_, part)) = self.parts.focused_mut()
            && !beside.is_empty()
        {
            part.render(beside, buf, view);
        }
    }

    /// `part`, titled `title`, added after the others.
    #[must_use]
    pub fn tab(mut self, title: impl Into<String>, part: impl Widget<A> + 'static) -> Self {
        self.parts.push((title.into(), Box::new(part)));
        self
    }

    /// Which tab is shown.
    #[must_use]
    pub const fn shown(&self) -> usize {
        self.parts.focus
    }
}

impl<A: App> Widget<A> for Tabs<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.tab_areas.clear();
        self.part_area = Rect::default();
        self.origin = Position::new(area.x, area.y);
        if area.is_empty() {
            return;
        }
        if self.vertical {
            self.render_column(area, buf, view);
            return;
        }
        // The tab line: each title, the shown one in the accent and bold,
        // a locked one after the lock's mark.
        let mut x = area.x;
        for (index, (title, _)) in self.parts.iter().enumerate() {
            let text = self.label(index, title);
            let style = if index == self.parts.focus {
                Theme::coloured(self.theme.focused).add_modifier(Modifier::BOLD)
            } else {
                self.theme.dim()
            };
            let room = usize::from(area.right().saturating_sub(x));
            let (end, _) = buf.set_stringn(x, area.y, &text, room, style);
            self.tab_areas
                .push(Rect::new(x, area.y, end.saturating_sub(x), 1));
            x = end;
        }
        let below = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
        self.part_area = below;
        if let Some((_, part)) = self.parts.focused_mut()
            && !below.is_empty()
        {
            part.render(below, buf, view);
        }
    }

    fn height(&self, width: u16) -> Option<u16> {
        let (_, part) = self.parts.focused()?;
        if self.vertical {
            // The column beside: as tall as its tabs, or its part.
            let tabs = u16::try_from(self.parts.len()).unwrap_or(u16::MAX);
            let beside = width.saturating_sub(self.column_width(Rect::new(0, 0, width, 1)));
            return part.height(beside).map(|height| height.max(tabs));
        }
        part.height(width).map(|height| height.saturating_add(1))
    }

    fn keymaps(&self) -> Keymaps {
        merged(
            part_keys().to_vec(),
            self.parts.iter().map(|(_, part)| part),
        )
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let count = self.parts.len();
        if move_focus(&mut self.parts.focus, count, act) {
            return Outcome::Handled;
        }
        self.parts
            .focused_mut()
            .map_or(Outcome::Ignored, |(_, part)| part.act(act, pane))
    }

    /// A click on a tab shows it; one on the part shown is the part's,
    /// in its own cells.
    fn click(&mut self, at: Position, pane: &mut PaneCtx<'_>) -> Outcome<A> {
        let on = Position::new(self.origin.x + at.x, self.origin.y + at.y);
        if let Some(index) = self.tab_areas.iter().position(|rect| rect.contains(on)) {
            self.parts.focus = index;
            return Outcome::Handled;
        }
        let rect = self.part_area;
        if !rect.contains(on) {
            return Outcome::Ignored;
        }
        let inside = Position::new(on.x - rect.x, on.y - rect.y);
        self.parts
            .focused_mut()
            .map_or(Outcome::Ignored, |(_, part)| part.click(inside, pane))
    }

    fn cursor(&self) -> Option<Position> {
        self.parts.focused()?.1.cursor()
    }

    fn stale(&self) -> bool {
        self.parts.iter().any(|(_, part)| part.stale())
    }

    fn animating(&self) -> bool {
        self.parts
            .focused()
            .is_some_and(|(_, part)| part.animating())
    }

    fn status(&self) -> Option<String> {
        self.parts.focused()?.1.status()
    }

    /// Its tabs are items, along the way they run (across for a tab line,
    /// up and down for a column): `$mod+h j k l` that way goes tab to tab,
    /// `$mod+Shift+h j k l` moves one; the other way, the pane there.
    fn has_items(&self) -> bool {
        self.parts.len() > 0
    }

    fn focus_item(&mut self, direction: Direction) -> bool {
        direction.axis() == self.tabs_axis() && self.parts.step(direction.forward())
    }

    fn enter_items(&mut self, from: Direction) {
        if from.axis() == self.tabs_axis() {
            self.parts.enter(!from.forward());
        }
    }

    fn move_item(&mut self, direction: Direction) -> bool {
        direction.axis() == self.tabs_axis() && self.parts.shift(direction.forward())
    }

    fn lock_item(&mut self) -> Option<bool> {
        self.parts.toggle_lock()
    }

    fn item_name(&self) -> Option<String> {
        self.parts.focused().map(|(title, _)| title.to_uppercase())
    }

    fn arrangement(&self) -> Option<serde_json::Value> {
        Some(self.parts.arrangement())
    }

    fn arrange(&mut self, saved: &serde_json::Value) {
        self.parts.arrange(saved);
    }
}

/// A line of text: the simplest widget, one line high.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    text: String,
}

impl Text {
    /// A line of `text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

impl<A: App> Widget<A> for Text {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &PaneView<'_>) {
        buf.set_stringn(
            area.x,
            area.y,
            crate::text::fit(&self.text, usize::from(area.width)),
            usize::from(area.width),
            ratatui::style::Style::default(),
        );
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Actions;
    use std::rc::Rc;

    /// A widget that counts the acts it was given, with one key.
    struct Counter {
        n: usize,
        actions: Rc<Actions<Self>>,
    }

    fn up(counter: &mut Counter, _act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        counter.n += 1;
        Outcome::Handled
    }

    impl Counter {
        fn new(key: &str) -> Self {
            Self {
                n: 0,
                actions: Rc::new(
                    Actions::new("counter")
                        .mode(ModeMap::new("normal", "NORMAL"))
                        .bind(Bind::act(key, "up", "count up"), up),
                ),
            }
        }
    }

    impl Widget for Counter {
        fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
            let mark = if view.focused { "*" } else { " " };
            buf.set_string(
                area.x,
                area.y,
                format!("{mark}{}", self.n),
                ratatui::style::Style::default(),
            );
        }
        fn height(&self, _width: u16) -> Option<u16> {
            Some(1)
        }
        fn keymaps(&self) -> Keymaps {
            self.actions.keymaps()
        }
        fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
            let actions = Rc::clone(&self.actions);
            actions.run(self, act, pane)
        }
    }

    /// Runs `f` with a pane's context and a pane's view.
    fn with_pane(f: impl FnOnce(&mut PaneCtx<'_>, &PaneView<'_>)) {
        let id = crate::tree::Tree::new().new_pane();
        let mut model = crate::model::Table::default();
        let book = crate::metrics::Book::default();
        let view = PaneView {
            id,
            name: "parts 1",
            focused: true,
            model: &model.clone(),
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        let (mut message, mut mode) = (None, "normal".to_owned());
        let mut ctx = PaneCtx {
            id,
            name: "parts 1",
            model: &mut model,
            message: &mut message,
            mode: &mut mode,
            failed: None,
        };
        f(&mut ctx, &view);
    }

    fn screen(
        widget: &mut impl Widget,
        width: u16,
        height: u16,
        view: &PaneView<'_>,
    ) -> Vec<String> {
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        widget.render(buf.area, &mut buf, view);
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_stack_lays_out_its_parts_and_keys_go_to_the_focused_one() {
        let mut stack: Stack = Stack::new(Axis::Down)
            .part(Counter::new("k"))
            .part(Counter::new("k"));
        with_pane(|pane, view| {
            assert_eq!(screen(&mut stack, 4, 3, view), ["*0", " 0", ""]);
            stack.act(&Act::named("up"), pane);
            stack.act(&Act::named("part-next"), pane);
            stack.act(&Act::named("up"), pane);
            stack.act(&Act::named("up"), pane);
            assert_eq!(screen(&mut stack, 4, 3, view), [" 1", "*2", ""]);
            // Past the last part, the first again.
            stack.act(&Act::named("part-next"), pane);
            assert_eq!(stack.focus(), 0);
        });
        assert_eq!(stack.height(10), Some(2), "each part a line");
    }

    #[test]
    fn a_click_gives_the_part_or_tab_under_it_the_focus() {
        let mut stack: Stack = Stack::new(Axis::Down)
            .part(Counter::new("k"))
            .part(Counter::new("k"));
        with_pane(|pane, view| {
            let _ = screen(&mut stack, 4, 3, view);
            assert_eq!(stack.focus(), 0);
            assert!(matches!(
                stack.click(Position::new(1, 1), pane),
                Outcome::Handled
            ));
            assert_eq!(stack.focus(), 1, "the second part, clicked");
            assert!(matches!(
                stack.click(Position::new(1, 2), pane),
                Outcome::Ignored
            ));
        });
        let mut tabs: Tabs = Tabs::new(Theme::default())
            .tab("one", Counter::new("k"))
            .tab("two", Counter::new("k"));
        with_pane(|pane, view| {
            let lines = screen(&mut tabs, 20, 3, view);
            let x = lines[0].find("TWO").unwrap_or(0);
            let x = u16::try_from(x).unwrap_or(0);
            assert!(matches!(
                tabs.click(Position::new(x, 0), pane),
                Outcome::Handled
            ));
            assert_eq!(tabs.shown(), 1);
        });
    }

    #[test]
    fn a_composite_s_keys_are_its_own_and_its_parts_merged() {
        let stack: Stack = Stack::new(Axis::Down)
            .part(Counter::new("k"))
            .part(Counter::new("k"))
            .part(Counter::new("j"));
        let keymaps = stack.keymaps();
        let keys: Vec<String> = keymaps.modes[0].binds.iter().map(Bind::keys_text).collect();
        assert_eq!(
            keys,
            ["Tab", "Shift+Tab", "k", "j"],
            "a key bound twice is listed once"
        );
    }

    #[test]
    fn free_parts_share_what_fixed_ones_leave() {
        let stack: Stack = Stack::new(Axis::Down)
            .part(Text::new("one line"))
            .part(Tabs::new(Theme::default()))
            .part(Tabs::new(Theme::default()));
        // Tabs with no tab take what they are given: 9 rows less 1, shared.
        assert_eq!(stack.shares(9, 20), [1, 4, 4]);
        assert_eq!(
            stack.shares(10, 20),
            [1, 4, 5],
            "the last free part takes the rest"
        );
    }

    #[test]
    fn tabs_show_one_part_under_their_titles() {
        let mut tabs: Tabs = Tabs::new(Theme::default())
            .tab("one", Counter::new("k"))
            .tab("two", Counter::new("k"));
        with_pane(|pane, view| {
            assert_eq!(screen(&mut tabs, 14, 2, view), [" ONE  TWO", "*0"]);
            tabs.act(&Act::named("part-next"), pane);
            tabs.act(&Act::named("up"), pane);
            assert_eq!(screen(&mut tabs, 14, 2, view), [" ONE  TWO", "*1"]);
            assert_eq!(tabs.shown(), 1);
        });
    }
}
