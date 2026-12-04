//! Drawing the screen: the tiling, the floating layer, the bar, the
//! command line, and the overlay that is open.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Widget};

use crate::app::App;
use crate::chrome::bar;
use crate::component::{PaneView, STATS};
use crate::keymap::Border;
use crate::layout::{Placed, Screen, Tabs, place};
use crate::manager::{Manager, Target};
use crate::text::{cells, fit};
use crate::theme::Theme;
use crate::tree::{Axis, Layout, NodeId, PaneId};

/// What a pane's cells were drawn at: the same again, they are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptKey {
    drawn: u64,
    area: Rect,
    focused: bool,
    name: String,
    mode: String,
    theme: u64,
}

impl KeptKey {
    /// A pane drawn in `area`, focused or not, named, in its mode and a
    /// theme; its component's own key put in as it draws.
    fn at(area: Rect, focused: bool, name: &str, mode: &str, theme: u64) -> Self {
        Self {
            drawn: 0,
            area,
            focused,
            name: name.to_owned(),
            mode: mode.to_owned(),
            theme,
        }
    }
}

/// What a pane's drawing took: its name, the time, its counters.
type Took = (String, std::time::Duration, Vec<(String, u64)>);

/// A pane's cells as it drew them, and what they were drawn at.
#[derive(Debug, Clone)]
pub(crate) struct Kept {
    key: KeptKey,
    cells: Vec<ratatui::buffer::Cell>,
}

impl Kept {
    /// `area`'s cells in `buf`, drawn at `key`.
    fn take(key: KeptKey, buf: &Buffer) -> Self {
        let area = key.area;
        let cells = area
            .rows()
            .flat_map(Rect::columns)
            .map(|at| buf.cell(at).cloned().unwrap_or_default())
            .collect();
        Self { key, cells }
    }

    /// Puts the cells back where they were taken from.
    fn restore(&self, buf: &mut Buffer) {
        let places = self.key.area.rows().flat_map(Rect::columns);
        for (at, cell) in places.zip(&self.cells) {
            if let Some(into) = buf.cell_mut(at) {
                *into = cell.clone();
            }
        }
    }
}

/// Draws a pane's component in `key.area`, or puts back its cells as it
/// last drew them, while nothing they were drawn at changed: its own
/// [`crate::Component::drawn_key`] (none: drawn every frame, as is one
/// animating), the area, the focus, the name, the mode, the theme.
/// Whether they were kept.
fn draw_or_keep<A: App>(
    instance: &mut dyn crate::component::Component<A>,
    at: KeptKey,
    view: &PaneView<'_>,
    (kept, pane): (&mut std::collections::HashMap<PaneId, Kept>, PaneId),
    buf: &mut Buffer,
) -> bool {
    let area = at.area;
    let drawn = if instance.animating() {
        None
    } else {
        instance.drawn_key()
    };
    let key = drawn.map(|drawn| KeptKey { drawn, ..at });
    if let (Some(key), Some(was)) = (&key, kept.get(&pane))
        && was.key == *key
    {
        was.restore(buf);
        return true;
    }
    instance.render(area, buf, view);
    match key {
        Some(key) => {
            kept.insert(pane, Kept::take(key, buf));
        }
        None => {
            kept.remove(&pane);
        }
    }
    false
}

/// A key of the theme drawn in: a pane drawn in another is drawn again.
fn theme_key(theme: &Theme) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{theme:?}").hash(&mut hasher);
    hasher.finish()
}

impl<A: App> Manager<A> {
    /// Draws the whole screen into `frame`, and puts the terminal's
    /// cursor where a line of text is being typed.
    pub fn view(&mut self, frame: &mut Frame<'_>) {
        if let Some(cursor) = self.render(frame.area(), frame.buffer_mut()) {
            frame.set_cursor_position(cursor);
        }
    }

    /// Draws the whole screen into `area` of `buf`; gives where the text
    /// cursor is, when a line of text is being typed.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        let theme = *self.theme();
        let screen = Screen::of(area, self.config().bar);
        buf.set_style(area, theme.plain());
        self.hits = crate::manager::Hits::default();
        // A tab with nothing to show gives way before anything is placed.
        self.settle_tabs();
        self.draw_tiling(screen.tiling, &theme, buf);
        for (area, target) in bar::draw(self, screen.bar, &theme, buf) {
            self.hits.put(area, target);
        }
        self.draw_line(screen.line, &theme, buf);
        crate::chrome::status::draw(self, screen.status, &theme, buf);
        // A which-key panel, the leader's or a pane's: timed from when it
        // first shows, so it rises from the command line.
        let pending = if self.overlay.is_none() {
            self.pending_panel()
        } else {
            None
        };
        let rising =
            pending.is_some() || self.overlay.as_ref().is_some_and(|overlay| overlay.rises());
        match (rising, self.panel_since) {
            (true, None) => self.panel_since = Some(std::time::Instant::now()),
            (false, Some(_)) => self.panel_since = None,
            _ => {}
        }
        // A pane's keys pending past `timeoutlen`: what can follow.
        if let Some((title, rows)) = pending {
            crate::chrome::whichkey::panel(&title, &rows, self.panel_rise(), &screen, &theme, buf);
        }
        // The focused pane's text cursor, where it types (a cell being
        // edited), unless an overlay types instead.
        let Some(mut overlay) = self.overlay.take() else {
            return self
                .tree()
                .focused()
                .and_then(|id| self.panes.get(&id))
                .and_then(|pane| pane.instance.cursor());
        };
        let cursor = overlay.draw(self, &screen, &theme, buf);
        self.overlay = Some(overlay);
        cursor
    }

    fn draw_tiling(&mut self, area: Rect, theme: &Theme, buf: &mut Buffer) {
        self.tiling = Some(area);
        let recording = self.metrics.on();
        let began = std::time::Instant::now();
        let placement = place(self.tree(), self.tree().current(), area, &*self);
        if recording {
            self.metrics.time("frame.layout", began.elapsed(), began);
        }
        if placement.too_small {
            self.message.get_or_insert_with(|| {
                "the terminal is too small: the focused pane alone".to_owned()
            });
        }
        // Nothing open: an empty screen; the picker or `?` says what to do.
        if placement.panes.is_empty() {
            return;
        }
        self.draw_tab_lines(&placement, theme, buf);
        let stats = if placement
            .panes
            .iter()
            .any(|placed| self.pane_component(placed.pane) == Some(STATS))
        {
            self.stats()
        } else {
            Vec::new()
        };
        let focused = self.tree().focused();
        let themed = theme_key(theme);
        let mut took = Vec::new();
        let mut outlined = self.shows.outline == crate::chrome::frame::Outline::All;
        for placed in &placement.panes {
            // The tiled panes drawn: the selected node's outline over
            // their faint lines, under the floating panes.
            if placed.floating && !outlined {
                outlined = true;
                self.draw_outline(&placement, area, theme, buf);
            }
            let name = self.pane_name(placed.pane);
            let is_focused = focused == Some(placed.pane);
            let inner = self.draw_frame(placed, is_focused, theme, buf);
            self.hits.inside(placed.pane, inner);
            if !inner.is_empty() {
                self.draw_menu_mark(placed, is_focused, theme, buf);
            }
            // A pane too small to have an inside is its border alone: a
            // component is never handed an empty area to write past.
            if inner.is_empty() {
                continue;
            }
            // Its status bar, on its last line, when it shows: what it
            // says, the keys likely next, its menu's `MENU`.
            let shows = inner.height > 2
                && self
                    .panes
                    .get(&placed.pane)
                    .is_some_and(|pane| self.statusbars.shows(pane.bar, is_focused));
            let hints = if shows {
                self.hints_for(placed.pane)
            } else {
                Vec::new()
            };
            let Some(pane) = self.panes.get_mut(&placed.pane) else {
                continue;
            };
            let view = PaneView {
                id: placed.pane,
                name: &name,
                focused: is_focused,
                model: &pane.model,
                stats: &stats,
                metrics: &self.metrics,
                sizes: self
                    .sizing
                    .as_ref()
                    .is_none_or(|sized| sized.contains(&placed.pane)),
            };
            let rendering = std::time::Instant::now();
            let body = if shows {
                Rect::new(inner.x, inner.y, inner.width, inner.height - 1)
            } else {
                inner
            };
            let at = KeptKey::at(body, is_focused, &name, &pane.mode, themed);
            let kept = (&mut self.kept, placed.pane);
            self.kept_draws += u64::from(draw_or_keep(&mut *pane.instance, at, &view, kept, buf));
            let said = shows.then(|| pane.instance.status().unwrap_or_default());
            if recording {
                took.push((name, rendering.elapsed(), pane.instance.metrics()));
            }
            if let Some(said) = said {
                // Its status bar, on its last line: what it says, its keys.
                let line = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
                crate::chrome::frame::draw_status(buf, line, &said, &hints, theme);
            }
        }
        if !outlined {
            self.draw_outline(&placement, area, theme, buf);
        }
        // A pane not drawn this frame keeps nothing.
        self.kept
            .retain(|id, _| placement.panes.iter().any(|placed| placed.pane == *id));
        if recording {
            self.record_tiling(took, began);
        }
    }

    /// The metrics of a tiling drawn since `began`: each pane's time and
    /// counters.
    fn record_tiling(&mut self, took: Vec<Took>, began: std::time::Instant) {
        let now = std::time::Instant::now();
        let mut counters = Vec::new();
        for (name, spent, counted) in took {
            self.metrics.time(&format!("pane.{name}"), spent, now);
            if !counted.is_empty() {
                counters.push((name, counted));
            }
        }
        self.metrics.set_counters(counters);
        self.metrics.time("frame.tiling", began.elapsed(), now);
    }

    /// Draws a pane's border and title; gives its inside.
    fn draw_frame(&self, placed: &Placed, focused: bool, theme: &Theme, buf: &mut Buffer) -> Rect {
        if placed.floating {
            crate::text::clear(buf, placed.area);
        }
        // A floating pane stands out over the tiling: in the accent, focused
        // or not.
        let colour = match (placed.scoped, focused || placed.floating) {
            (true, _) => theme.scope,
            (false, true) => theme.focused,
            (false, false) => theme.unfocused,
        };
        // Only the selected node outlined (`:set borders focus`): every
        // tiled pane's lines faint here, the outline drawn over after.
        let faint = !placed.floating && self.shows.outline == crate::chrome::frame::Outline::Focus;
        // The mode is shown by the border's line and its word in the
        // title, never by a colour alone.
        let mode = self.pane_mode(placed.pane);
        let line = match mode
            .as_ref()
            .map_or(Border::Single, |(_, border, _)| *border)
        {
            Border::Single => BorderType::Plain,
            Border::Double => BorderType::Double,
            Border::Thick => BorderType::Thick,
            Border::Rounded => BorderType::Rounded,
        };
        // A top line (the title's) and a right line alone: the data runs
        // to the pane's left edge, and the next pane's top line closes it.
        // A floating pane has no neighbour to close it: all four sides.
        let sides = if placed.floating {
            Borders::ALL
        } else {
            Borders::TOP | Borders::RIGHT
        };
        let mut block = Block::new()
            .borders(sides)
            .border_type(line)
            .border_style(if faint {
                Theme::coloured(theme.unfocused).add_modifier(Modifier::DIM)
            } else {
                Theme::coloured(colour)
            })
            .style(theme.plain());
        if placed.titled {
            let word = mode
                .filter(|(_, _, default)| !default)
                .map(|(word, ..)| word);
            // Its number and the name it was given; its mode when not the
            // default.
            let title = format!(
                " {}{} ",
                self.pane_caption(placed.pane),
                word.map(|word| format!(" · {word}")).unwrap_or_default()
            );
            // A locked group's mark, on its first pane; a locked pane's.
            let title =
                if self.tree().heads_a_lock(placed.pane) || self.tree().pane_locked(placed.pane) {
                    format!(" {}{title}", theme.glyphs.locked)
                } else {
                    title
                };
            // An unfocused pane's badge counts what needs attention in it.
            let title = match self.pane_badge(placed.pane) {
                Some((badge, _)) => format!("{title}{badge} "),
                None => title,
            };
            // The menu's mark before it all, at the corner (the active
            // pane's only).
            let title = if self.shows.menu && focused {
                format!("{}{title}", " ".repeat(usize::from(MENU_WIDTH)))
            } else {
                title
            };
            let style = if focused {
                Theme::coloured(colour).add_modifier(Modifier::BOLD)
            } else {
                theme.dim()
            };
            block = block.title(Span::styled(title, style));
        }
        let inner = block.inner(placed.area);
        block.render(placed.area, buf);
        if focused && !placed.floating && !placed.scoped {
            self.draw_indicator(placed, theme, buf);
        }
        inner
    }

    /// Pane `placed`'s menu, a `MENU` on its top-left corner (`:set menu
    /// off` hides it): the focused pane's alone, in the accent.
    fn draw_menu_mark(&mut self, placed: &Placed, focused: bool, theme: &Theme, buf: &mut Buffer) {
        // On the active pane only: the others' corners stay quiet.
        if !self.shows.menu || !focused || placed.area.width <= 6 {
            return;
        }
        let at = Rect::new(placed.area.x, placed.area.y, MENU_WIDTH, 1);
        let style = if focused {
            Theme::chip(theme.focused)
        } else {
            theme.dim()
        };
        buf.set_string(at.x, at.y, MENU_MARK, style);
        self.hits.put(at, crate::manager::Target::Menu(placed.pane));
    }

    /// Draws the tabs' lines, and keeps what a click hits, in the order
    /// drawn: the tiled panes, their tabs' lines, and the floating panes
    /// over all of it.
    fn draw_tab_lines(
        &mut self,
        placement: &crate::layout::Placement,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        for placed in placement.panes.iter().filter(|placed| !placed.floating) {
            self.hits.put(placed.area, Target::Pane(placed.pane));
        }
        for tabs in &placement.tabs {
            for (area, node) in self.draw_tabs(tabs, theme, buf) {
                self.hits.put(area, Target::Tab(node));
            }
        }
        for placed in placement.panes.iter().filter(|placed| placed.floating) {
            self.hits.put(placed.area, Target::Pane(placed.pane));
        }
    }

    /// Outlines the selected node over the tiled panes' faint lines: the
    /// focused tiled pane, or the focused container (its panes' area as
    /// one). The outline takes the cells the lines take already: the
    /// node's top row and right column, and its neighbours' right column
    /// to its left and top row below it; each line there made heavy, in
    /// the accent (a container's, the scope's colour).
    fn draw_outline(
        &self,
        placement: &crate::layout::Placement,
        tiling: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let scoped: Vec<Rect> = placement
            .panes
            .iter()
            .filter(|placed| !placed.floating && placed.scoped)
            .map(|placed| placed.area)
            .collect();
        let pane = self.tree().focused().and_then(|focused| {
            placement
                .panes
                .iter()
                .find(|placed| placed.pane == focused && !placed.floating)
        });
        let (area, colour) = if scoped.is_empty() {
            let Some(placed) = pane else {
                return;
            };
            (placed.area, theme.focused)
        } else {
            let area = scoped
                .iter()
                .copied()
                .reduce(Rect::union)
                .unwrap_or_default();
            (area, theme.scope)
        };
        let style = Theme::coloured(colour).add_modifier(Modifier::BOLD);
        // The outline's path: its top row and right column, and where
        // there are neighbours, their right column to its left and top
        // row below it. Each step along it is a heavy arm each way.
        let right = area.right().saturating_sub(1);
        let left = area.x.checked_sub(1).filter(|x| *x >= tiling.x);
        let below = Some(area.bottom()).filter(|y| *y < tiling.bottom());
        let (x0, y1) = (
            left.unwrap_or(area.x),
            below.unwrap_or(area.bottom().saturating_sub(1)),
        );
        let mut arms: std::collections::BTreeMap<(u16, u16), crate::lines::Arms> =
            std::collections::BTreeMap::new();
        let mut step = |from: (u16, u16), to: (u16, u16), out: usize, back: usize| {
            arms.entry(from).or_default()[out] = crate::lines::HEAVY;
            arms.entry(to).or_default()[back] = crate::lines::HEAVY;
        };
        // Arms: 0 up, 1 right, 2 down, 3 left.
        for x in x0..right {
            step((x, area.y), (x + 1, area.y), 1, 3);
            if below.is_some() {
                step((x, y1), (x + 1, y1), 1, 3);
            }
        }
        for y in area.y..y1 {
            step((right, y), (right, y + 1), 2, 0);
            if left.is_some() {
                step((x0, y), (x0, y + 1), 2, 0);
            }
        }
        for ((x, y), heavy) in arms {
            let Some(cell) = buf.cell_mut((x, y)) else {
                continue;
            };
            match crate::lines::arms_of(cell.symbol()) {
                // A light or heavy line: its arms, the outline's made heavy.
                Some(mut have) => {
                    for (arm, weight) in have.iter_mut().zip(heavy) {
                        *arm = (*arm).max(weight);
                    }
                    if let Some(glyph) = crate::lines::glyph_of(have) {
                        cell.set_char(glyph);
                    }
                    cell.set_style(style);
                }
                // A mode's own line (double, rounded): recoloured, its
                // shape kept, so the mode still shows.
                None if is_line(cell.symbol()) => {
                    cell.set_style(style);
                }
                // A title's letter: as it is.
                None => {}
            }
        }
        // The edge the next pane opens at, over the outline.
        if let Some(placed) = pane.filter(|_| scoped.is_empty()) {
            self.draw_indicator(placed, theme, buf);
        }
    }

    /// Marks the edge of the focused pane the next pane opens at: its
    /// last row underlined in a vertical split or a stack (it has no
    /// bottom line), its right line otherwise.
    fn draw_indicator(&self, placed: &Placed, theme: &Theme, buf: &mut Buffer) {
        let tree = self.tree();
        let layout = tree
            .leaf(placed.pane)
            .and_then(|leaf| tree.parent(leaf))
            .and_then(|parent| tree.container(parent))
            .map_or(Layout::SplitH, |con| con.layout);
        let area = placed.area;
        if area.width < 2 || area.height < 2 {
            return;
        }
        if matches!(layout, Layout::SplitV | Layout::Stacking) {
            let edge = Rect::new(area.x, area.y + area.height - 1, area.width - 1, 1);
            buf.set_style(
                edge,
                ratatui::style::Style::default()
                    .underline_color(theme.indicator)
                    .add_modifier(Modifier::UNDERLINED),
            );
        } else {
            let edge = Rect::new(area.x + area.width - 1, area.y + 1, 1, area.height - 1);
            buf.set_style(edge, Theme::coloured(theme.indicator));
        }
    }

    /// Draws a tabbed container's tabs, or a stacking one's titles; gives
    /// where each is, and the node it shows.
    fn draw_tabs(&self, tabs: &Tabs, theme: &Theme, buf: &mut Buffer) -> Vec<(Rect, NodeId)> {
        let focused = self.tree().focused();
        let mut drawn = Vec::new();
        // The tab line: a band on its own colour, the labels packed from
        // the left, the selected one inverted (in the accent where the
        // focus is, else muted), the others muted on the band.
        let band = Style::default().fg(theme.muted).bg(theme.tabs);
        if tabs.axis == Axis::Horizontal {
            buf.set_style(
                Rect::new(tabs.area.x, tabs.area.y, tabs.area.width, 1),
                band,
            );
        } else if tabs.column {
            buf.set_style(tabs.area, band);
        }
        // A tab still settling: the band alone, its labels once known.
        if tabs.nodes.iter().any(|node| self.any_settling(*node)) {
            return Vec::new();
        }
        let mut x = tabs.area.x;
        let end = tabs.area.x + tabs.area.width;
        let mut row = 0;
        for (index, (panes, shown)) in tabs.children.iter().enumerate() {
            let node = tabs.nodes.get(index).copied();
            // A tab whose panes have nothing to show is left out.
            if node.is_some_and(|node| self.all_hidden(node)) {
                continue;
            }
            let index = row;
            row += 1;
            // Named by its first pane: a detail opened inside a tab
            // leaves the tab's name as it was.
            let name = panes
                .first()
                .map(|pane| self.pane_caption(*pane))
                .unwrap_or_default();
            // A tab locked in its place: the lock's mark before its name.
            let locked = panes.len() == 1
                && panes
                    .first()
                    .is_some_and(|pane| self.tree().pane_locked(*pane));
            let label = if locked {
                format!(" {} {name} ", theme.glyphs.locked)
            } else {
                format!(" {name} ")
            };
            // A carousel's side: the way it turns to this one.
            let label = match tabs.arrow {
                Some('‹') => format!(" ‹{label}"),
                Some(arrow) => format!("{label}{arrow} "),
                None => label,
            };
            let area = match tabs.axis {
                Axis::Horizontal => {
                    if x >= end {
                        break;
                    }
                    let wide = cells(crate::text::width(&label)).min(end - x);
                    let area = Rect::new(x, tabs.area.y, wide, 1);
                    x += wide;
                    area
                }
                Axis::Vertical => {
                    let row = tabs.area.y + cells(index);
                    if row >= tabs.area.y + tabs.area.height {
                        break;
                    }
                    Rect::new(tabs.area.x, row, tabs.area.width, 1)
                }
            };
            if let Some(node) = node {
                drawn.push((area, node));
            }
            let has_focus = panes.iter().any(|pane| focused == Some(*pane));
            let style = match (*shown, has_focus, tabs.scoped) {
                (true, _, true) => Theme::chip(theme.scope),
                (true, true, false) => Theme::chip(theme.focused),
                (true, false, false) => Theme::chip(theme.muted),
                (false, ..) => band,
            };
            if tabs.cards {
                card_edge(buf, area, &label, has_focus, theme);
            } else {
                buf.set_style(area, style);
                let label = fit(&label, usize::from(area.width));
                crate::text::put(buf, area.x, area.y, label, usize::from(area.width), style);
            }
        }
        // A column's rows below its tabs: the shown tab's, so the wheel
        // there steps the tabs and a click keeps the one shown.
        if tabs.column
            && let Some(shown) = tabs
                .children
                .iter()
                .position(|(_, shown)| *shown)
                .and_then(|at| tabs.nodes.get(at))
        {
            let below = cells(row).min(tabs.area.height);
            let rest = Rect::new(
                tabs.area.x,
                tabs.area.y + below,
                tabs.area.width,
                tabs.area.height - below,
            );
            if !rest.is_empty() {
                drawn.push((rest, *shown));
            }
        }
        drawn
    }

    /// Draws the command line, idle: the message, or what the keys do
    /// now.
    fn draw_line(&self, area: Rect, theme: &Theme, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        buf.set_style(area, theme.plain());
        // A message, else the keys typed so far in the pane (`5d…`), else
        // the input's `:`, waiting.
        let pending = self.pending_keys();
        let (text, style) = match self.message() {
            Some(message) => (message.to_owned(), Style::default().fg(theme.text)),
            None if !pending.is_empty() => (format!("{pending}…"), theme.plain()),
            None => (":".to_owned(), theme.dim()),
        };
        let line = Line::from(Span::styled(
            fit(&text, usize::from(area.width)),
            style,
        ));
        crate::text::put_line(buf, area.x, area.y, &line, area.width);
    }

    /// The status line's keys: unless `:set hints off`, the keys most
    /// used in what has the focus: an overlay its own, a binding mode
    /// its own, a mode that takes text its own (`Enter write · Esc
    /// cancel`), a terminal ctm's `$mod` keys, else the app's.
    pub(crate) fn status_keys(&self) -> String {
        if !self.shows.hints {
            return String::new();
        }
        if let Some(overlay) = &self.overlay {
            return overlay.line_keys().unwrap_or_default().to_owned();
        }
        // A binding mode (RESIZE, TREE): its first keys, and the way out.
        if self.mode() != crate::config::DEFAULT_MODE {
            let mut keys: Vec<String> = self
                .config()
                .modes
                .get(self.mode())
                .into_iter()
                .flatten()
                .filter(|(_, command)| !matches!(command, crate::command::Command::Mode(_)))
                .take(6)
                .map(|(chord, command)| format!("{} {command}", self.show_chord(*chord)))
                .collect();
            keys.push("Esc back".to_owned());
            return keys.join(" · ");
        }
        // Worked out when the focused pane or its mode changes, not at
        // every draw: a pane's keymaps are made whole to look.
        let focused = self.tree().focused();
        let mode = focused.and_then(|pane| self.panes.get(&pane).map(|found| found.mode.clone()));
        let key = (focused, mode.unwrap_or_default());
        if let Some(said) = self.line_said.get(&key) {
            return said;
        }
        // A pane that takes every key: only `$mod`'s reach ctm.
        if self.focused_takes_raw() {
            let said = self.raw_hint();
            self.line_said.keep(key, said.clone());
            return said;
        }
        let typing = self.focused_keymaps().and_then(|(_, mode, keymaps)| {
            let mode = keymaps.mode(&mode)?;
            mode.text.then(|| {
                mode.binds
                    .iter()
                    .take(5)
                    .map(|bind| {
                        format!(
                            "{} {}",
                            crate::chrome::frame::key_text(&bind.keys_text()),
                            bind.title().to_lowercase()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
        });
        let said = typing.unwrap_or_else(|| {
            let back = self
                .key_of(&crate::command::Command::Focus(
                    crate::command::FocusArg::Back,
                ))
                .map(|key| format!(" · {key} back"))
                .unwrap_or_default();
            format!("Space keys · Space : command · ? help{back}")
        });
        self.line_said.keep(key, said.clone());
        said
    }

    /// The hint while the focused pane takes every key: ctm's commands
    /// on `$mod` keys, the only keys that reach it.
    fn raw_hint(&self) -> String {
        use crate::command::{Command, FocusArg};
        let modded = |command: &Command| {
            self.config()
                .chords_of(command)
                .into_iter()
                .find(|chord| chord.modifier)
                .map(|chord| self.show_chord(chord))
        };
        [
            (Command::CommandLine(String::new()), "command"),
            (Command::Open(None), "new"),
            (Command::Help, "help"),
            (Command::Picker(crate::command::PickerTab::Launch), "open"),
            (Command::Focus(FocusArg::Back), "back"),
        ]
        .iter()
        .filter_map(|(command, word)| modded(command).map(|key| format!("{key} {word}")))
        .collect::<Vec<_>>()
        .join(" · ")
    }

    /// The panes shown on a screen of `area`, each with where it is, the
    /// floating ones last: what is drawn, for a host that needs to know
    /// what is where.
    #[must_use]
    pub fn shown(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        let screen = Screen::of(area, self.config().bar);
        place(self.tree(), self.tree().current(), screen.tiling, self)
            .panes
            .into_iter()
            .map(|placed| (placed.pane, placed.area))
            .collect()
    }
}

/// A card's top edge in `area`: its corners, its name `label`, its line;
/// in the accent when it holds the focus.
fn card_edge(buf: &mut Buffer, area: Rect, label: &str, focused: bool, theme: &Theme) {
    let edge = if focused {
        Theme::coloured(theme.focused)
    } else {
        theme.dim()
    };
    let inside = usize::from(area.width.saturating_sub(2));
    let line = format!("┌{}┐", "─".repeat(inside));
    crate::text::put(buf, area.x, area.y, &line, usize::from(area.width), edge);
    let room = usize::from(area.width.saturating_sub(4));
    crate::text::put(buf, area.x + 2, area.y, fit(label, room), room, edge);
}

/// The mark of a pane's menu, at its top-left corner, and its width.
const MENU_MARK: &str = "MENU";
pub(crate) const MENU_WIDTH: u16 = 4;

/// Whether `symbol` is a box-drawing line of any kind (double, rounded
/// too).
fn is_line(symbol: &str) -> bool {
    symbol
        .chars()
        .next()
        .is_some_and(|c| ('\u{2500}'..='\u{257f}').contains(&c))
}
