//! Drawing the screen: the tiling, the floating layer, the bar, the
//! command line, and the overlay that is open.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Widget};

use crate::app::App;
use crate::chrome::bar;
use crate::component::{PaneView, STATS};
use crate::layout::{Placed, Screen, Tabs, place};
use crate::manager::{Manager, Target};
use crate::text::{cells, fit};
use crate::theme::Theme;
use crate::tree::{Axis, NodeId, PaneId};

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
    /// When they were drawn.
    drawn_at: std::time::Instant,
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
        Self {
            key,
            cells,
            drawn_at: std::time::Instant::now(),
        }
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

/// The least time between two drawings of a little used pane out of
/// focus (`paced`): ten a second, where output pours in.
const PACED: std::time::Duration = std::time::Duration::from_millis(100);

/// How long a focus key's edge stays lit after its last press: past a
/// keyboard's repeat delay, so a held key keeps it lit.
pub const EDGE_FLASH: std::time::Duration = std::time::Duration::from_millis(600);

/// Draws a pane's component in `key.area`, or puts back its cells as it
/// last drew them, while nothing they were drawn at changed: its own
/// [`crate::Component::drawn_key`] (none: drawn every frame, as is one
/// animating), the area, the focus, the name, the mode, the theme. A
/// `paced` pane (little used, out of focus) whose content alone changed
/// keeps its cells for [`PACED`] after it last drew: it draws again
/// after, its component still stale. Whether they were kept.
fn draw_or_keep<A: App>(
    instance: &mut dyn crate::component::Component<A>,
    (at, paced): (KeptKey, bool),
    view: &PaneView<'_>,
    (kept, cursors, pane): (
        &mut std::collections::HashMap<PaneId, Kept>,
        &mut std::collections::HashMap<PaneId, Option<Position>>,
        PaneId,
    ),
    buf: &mut Buffer,
) -> bool {
    // Its cursor as this place drew it: one restored keeps the cursor of
    // the draw it restored, never another place's since.
    let area = at.area;
    cursors
        .entry(pane)
        .or_insert_with(|| instance.cursor().filter(|at| area.contains(*at)));
    let drawn = if instance.animating() {
        None
    } else {
        instance.drawn_key()
    };
    let key = drawn.map(|drawn| KeptKey {
        drawn,
        ..at.clone()
    });
    if let (Some(key), Some(was)) = (&key, kept.get(&pane))
        && was.key == *key
    {
        was.restore(buf);
        return true;
    }
    if let Some(was) = kept.get(&pane)
        && paced
        && was.drawn_at.elapsed() < PACED
        && (KeptKey {
            drawn: was.key.drawn,
            ..at
        }) == was.key
    {
        was.restore(buf);
        return true;
    }
    instance.render(area, buf, view);
    // A cursor outside the pane is none: never shown in another pane's
    // cells, whatever the component said.
    cursors.insert(pane, instance.cursor().filter(|at| area.contains(*at)));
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

/// The mode's letter in a pane's top left corner (`mode_chip`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Letter {
    /// None: no top line, or `mode_chip off`.
    None,
    /// A chip in the mode's colour, as the bar's: the focused pane's.
    Chip,
    /// In its lines' style.
    In(Style),
    /// A floating pane's grip with `mode_chip off`: a blank cell in this
    /// style's background, no letter, so there is something to drag it
    /// by without the mode said twice.
    Grip(Style),
}

/// How often a basic key is pressed before its hint goes.
const LEARNT: u64 = 3;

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
        self.running_drawn.set(ctm_core::usage::now_ms() / 1000);
        let _span = crate::trace::span("ctm.render");
        let theme = *self.theme();
        let screen = Screen::of(area, self.config().bar, self.statusbars.screen());
        buf.set_style(area, theme.plain());
        // What the focused pane matched of the watch is seen.
        self.see_matches();
        self.hits = crate::manager::Hits::default();
        // A tab with nothing to show gives way before anything is placed.
        self.settle_tabs();
        {
            let _span = crate::trace::span("ctm.tiling");
            self.draw_tiling(screen.tiling, &theme, buf);
        }
        self.draw_monitor(screen.tiling, &theme, buf);
        // The screen's status line, right above the command line; else
        // the command line is the focused pane's status line when it has
        // one: `:` types over it, a message shows on it, Esc gives it back.
        let screen = if screen.status.is_empty() {
            Screen {
                line: self.focus_bar.unwrap_or(screen.line),
                ..screen
            }
        } else {
            self.draw_screen_status(screen.status, &theme, buf);
            screen
        };
        let bar_span = crate::trace::span("ctm.bar");
        // The bar leaves the mode to the status line only when that line
        // is drawn and says it (a `statusline` of their own may not).
        let status_says_mode = !screen.status.is_empty() && {
            let line = &self.config().statusline;
            line.left
                .iter()
                .chain(&line.right)
                .any(|segment| *segment == crate::config::Segment::Mode)
        };
        let drawn = bar::draw(self, screen.bar, status_says_mode, &theme, buf);
        drop(bar_span);
        for (area, target) in drawn {
            self.hits.put(area, target);
        }
        // Over the bar: the progress of panes whose top line it is.
        for (cells, colour) in self.bar_progress.take() {
            buf.set_style(
                cells,
                Style::default()
                    .underline_color(colour)
                    .add_modifier(Modifier::UNDERLINED),
            );
        }
        let own_row = !screen.line.intersects(screen.tiling);
        self.draw_line(screen.line, own_row, &theme, buf);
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
        // As its place drew it, never as the component last drew (a
        // place of the same pane drawn after it, off the screen).
        let Some(mut overlay) = self.overlay.take() else {
            return self
                .tree()
                .focused()
                .and_then(|id| self.cursors.get(&id).copied().flatten());
        };
        // A node previewed as a tree (the map's), under the overlay.
        if let Some((node, area)) = overlay.preview_tree(self, &screen) {
            self.draw_tree_preview(node, area, &theme, buf);
        }
        let cursor = {
            let _span = crate::trace::span_with("ctm.overlay", || overlay.chip().to_owned());
            self.shot = overlay
                .preview_pane()
                .and_then(|number| self.pane_shot(number, screen.tiling));
            overlay.draw(self, &screen, &theme, buf)
        };
        self.overlay = Some(overlay);
        cursor
    }

    /// The edge a focus key ran into, lit in the accent along the side
    /// of the pane it was pressed on, for [`EDGE_FLASH`] after the last
    /// press: a held key's repeats keep it lit, its release lets it go
    /// (a terminal says no release; the repeats stopping is it).
    fn draw_edge_flash(
        &mut self,
        placement: &crate::layout::Placement,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let Some((pane, dir, at)) = self.edge_flash else {
            return;
        };
        if at.elapsed() > EDGE_FLASH {
            self.edge_flash = None;
            return;
        }
        let Some(placed) = placement
            .panes
            .iter()
            .find(|placed| placed.pane == pane && !placed.floating)
        else {
            return;
        };
        let area = placed.area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        // The side's cells, each with the eighth of a block that hugs it.
        let (cells, glyph) = match dir {
            crate::tree::Direction::Left => (Rect { width: 1, ..area }, "\u{258f}"),
            crate::tree::Direction::Right => (
                Rect {
                    x: area.right() - 1,
                    width: 1,
                    ..area
                },
                "\u{2595}",
            ),
            crate::tree::Direction::Up => (Rect { height: 1, ..area }, "\u{2594}"),
            crate::tree::Direction::Down => (
                Rect {
                    y: area.bottom() - 1,
                    height: 1,
                    ..area
                },
                "\u{2581}",
            ),
        };
        for y in cells.top()..cells.bottom() {
            for x in cells.left()..cells.right() {
                if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                    cell.set_symbol(glyph).set_fg(theme.focused);
                }
            }
        }
    }

    /// Each group's area a click selects it in, of `screen`: put first,
    /// so the panes inside it, and the floating ones over them, keep
    /// their own clicks; its outline and gap are its.
    fn put_group_hits(&mut self, placement: &crate::layout::Placement, screen: Rect) {
        for (node, area) in &placement.groups {
            self.hits
                .put(area.intersection(screen), Target::Group(*node));
        }
    }

    /// Exploded (`explode`), each container's outline, the outer first:
    /// its name on its top line, the selected one (the focused
    /// container) in the mode's colour and bold, the one the focus is in
    /// in the accent, the rest faint. (A click on its outline or the gap
    /// inside selects it: its click is put before the panes'.)
    fn draw_groups(
        &mut self,
        placement: &crate::layout::Placement,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let selected = self.tree().scoped_container();
        let focused = self.tree().focused();
        for (node, area) in &placement.groups {
            let area = area.intersection(buf.area);
            if area.is_empty() {
                continue;
            }
            let holds_focus =
                focused.is_some_and(|pane| self.tree().panes_under(*node).contains(&pane));
            let style = if selected == Some(*node) {
                Theme::coloured(self.mode_colour_for_lines(theme).unwrap_or(theme.focused))
                    .add_modifier(Modifier::BOLD)
            } else if holds_focus {
                Theme::coloured(theme.focused)
            } else {
                Theme::coloured(theme.unfocused)
            };
            let name = format!(" {} ", self.container_name(*node));
            let block = Block::new()
                .borders(Borders::ALL)
                .border_set(theme.lines())
                .border_style(style.bg(ratatui::style::Color::Reset))
                .title(Span::styled(name, style));
            ratatui::widgets::Widget::render(block, area, buf);
        }
    }

    /// Node `node` and what is under it over `area` (the workspace's
    /// area, the map open): laid out as `explode` draws it, each group
    /// outlined and named, each pane boxed with its name and drawn as it
    /// shows (at the size it was last drawn at, never resized: as much of
    /// its foot as fits), the focused pane's box in the accent.
    fn draw_tree_preview(
        &mut self,
        node: crate::chrome::map::MapNode,
        area: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        crate::text::clear(buf, area);
        buf.set_style(area, theme.plain());
        let (placement, panes) = match node {
            crate::chrome::map::MapNode::Float(pane) => {
                (crate::layout::Placement::default(), vec![(pane, area)])
            }
            crate::chrome::map::MapNode::Node(id) => {
                let placement = crate::layout::place_subtree(self.tree(), id, area, &*self);
                let panes = placement
                    .panes
                    .iter()
                    .map(|placed| (placed.pane, placed.area))
                    .collect();
                (placement, panes)
            }
        };
        self.draw_groups(&placement, theme, buf);
        let focused = self.tree().focused();
        for (pane, at) in panes {
            let style = if focused == Some(pane) {
                Theme::coloured(theme.focused).add_modifier(Modifier::BOLD)
            } else {
                Theme::coloured(theme.unfocused)
            };
            let block = Block::new()
                .borders(Borders::ALL)
                .border_set(theme.lines())
                .border_style(style.bg(ratatui::style::Color::Reset))
                .title(Span::styled(format!(" {} ", self.pane_name(pane)), style));
            let inner = block.inner(at);
            ratatui::widgets::Widget::render(block, at, buf);
            if inner.is_empty() {
                continue;
            }
            if let Some(shot) = self.pane_shot(pane.get(), inner) {
                crate::chrome::telescope::draw_shot(&shot, inner, buf);
            }
        }
    }

    /// Pane `number` drawn by its component into a buffer of its own, as
    /// an overlay's preview shows it: at the size it was last drawn at
    /// (else `room`'s), never sizing it (a terminal's program is not
    /// resized), unfocused, without numbers. Its kept cells are let go,
    /// so it draws again where it shows next.
    fn pane_shot(&mut self, number: u32, room: Rect) -> Option<Buffer> {
        // A place too: the map previews it as the pane it shows.
        let id = self
            .all_panes()
            .into_iter()
            .chain(self.panes.places().keys().copied())
            .find(|id| id.get() == number)?;
        let size = self.kept.remove(&id).map_or(room, |kept| kept.key.area);
        let area = Rect::new(0, 0, size.width.max(1), size.height.max(1));
        let name = self.pane_name(id);
        let pane = self.panes.get_mut(&id)?;
        let view = PaneView {
            id,
            name: &name,
            focused: false,
            model: &pane.model,
            stats: &[],
            metrics: &self.metrics,
            sizes: false,
            numbers: false,
        };
        let mut shot = Buffer::empty(area);
        let _span = crate::trace::span_with("ctm.shot", || format!("pane {id}"));
        pane.instance.render(area, &mut shot, &view);
        Some(shot)
    }

    /// The figures a stats pane shows, when one is placed.
    fn stats_shown(&self, placement: &crate::layout::Placement) -> Vec<crate::model::LevelStats> {
        if placement
            .panes
            .iter()
            .any(|placed| self.pane_component(placed.pane) == Some(STATS))
        {
            self.stats()
        } else {
            Vec::new()
        }
    }

    /// Each pane shown here, the biggest place showing it and that
    /// place's area: it sizes the pane, the others show it as it is,
    /// cropped (`Manager::pan` moves along).
    fn biggest_places(
        &self,
        placement: &crate::layout::Placement,
    ) -> std::collections::HashMap<PaneId, (PaneId, Rect)> {
        let cells = |area: Rect| u32::from(area.width) * u32::from(area.height);
        let mut biggest = std::collections::HashMap::new();
        // A compact place draws no program: it never sizes one.
        for placed in placement
            .panes
            .iter()
            .filter(|placed| placed.frame != crate::layout::Frame::Compact)
        {
            let of = self.panes.pane_of(placed.pane);
            let held = biggest.entry(of).or_insert((placed.pane, placed.area));
            if cells(placed.area) > cells(held.1) {
                *held = (placed.pane, placed.area);
            }
        }
        biggest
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
            self.say_unless_said("the terminal is too small: the focused pane alone");
        }
        // Set afresh each frame, before anything returns: an empty
        // workspace has no pane's line, never the last frame's (a row
        // past this size, in another view).
        self.focus_bar = None;
        self.bar_progress.borrow_mut().clear();
        // Nothing open: an empty screen; the picker or `?` says what to do.
        if placement.panes.is_empty() {
            self.cursors.clear();
            return;
        }
        self.draw_tab_lines(&placement, theme, buf);
        let stats = self.stats_shown(&placement);
        let focused = self.tree().focused();
        let themed = theme_key(theme);
        let paced = self.paced(&placement);
        self.draw_groups(&placement, theme, buf);
        let mut took = Vec::new();
        let mut outlined = false;
        let biggest = self.biggest_places(&placement);
        // Drawn this frame: only theirs is a cursor (compact: none).
        let mut drawn = std::collections::HashSet::new();
        for placed in &placement.panes {
            // The tiled panes drawn: the selected node's outline over
            // their faint lines, under the floating panes.
            if placed.floating && !outlined {
                outlined = true;
                self.draw_lines(&placement, area, theme, buf);
            }
            // Too small to use: compact, its program not drawn (kept at
            // its size); a click on it focuses it, and it opens.
            if placed.frame == crate::layout::Frame::Compact {
                self.draw_compact(placed.pane, placed.area, theme, buf);
                continue;
            }
            let name = self.pane_name(placed.pane);
            let is_focused = focused == Some(placed.pane);
            let inner = self.draw_frame_gripped(placed, is_focused, theme, buf);
            // A pane too small to have an inside is its border alone: a
            // component is never handed an empty area to write past.
            if inner.is_empty() {
                self.hits.inside(placed.pane, inner, 0);
                continue;
            }
            // Its status line, on its last line, when it holds the row:
            // whole when focused, else faint.
            let held = inner.height > 2 && self.bar_held(placed.pane);
            let numbers = self.numbers_shown(placed.pane);
            let of = self.panes.pane_of(placed.pane);
            let sizer = biggest.get(&of).copied();
            let cropped = sizer
                .filter(|(place, _)| *place != placed.pane)
                .map(|(_, big)| big);
            let pan = self.pans.get(&placed.pane).copied().unwrap_or(0);
            let Some(pane) = self.panes.get_mut(&placed.pane) else {
                continue;
            };
            drawn.insert(placed.pane);
            let view = PaneView {
                id: placed.pane,
                name: &name,
                focused: is_focused,
                model: &pane.model,
                stats: &stats,
                metrics: &self.metrics,
                sizes: cropped.is_none() && sized(self.sizing.as_ref(), placed.pane),
                numbers,
            };
            let rendering = std::time::Instant::now();
            let body = if held {
                Rect::new(inner.x, inner.y, inner.width, inner.height - 1)
            } else {
                inner
            };
            // What its program sees, its status line not: a click there is
            // ctm's, never a row past the program's screen.
            self.hits
                .inside(placed.pane, body, pane.instance.margin(body, &view));
            let _span = crate::trace::span_with("ctm.pane", || placed.pane.to_string());
            if let Some(big) = cropped {
                let (from, cursor) =
                    draw_cropped(&mut *pane.instance, &view, (big, body, pan), buf);
                self.pans.insert(placed.pane, from.x);
                self.hits.cropped(placed.pane, from);
                self.cursors.insert(placed.pane, cursor);
            } else {
                self.pans.remove(&placed.pane);
                let at = KeptKey::at(body, is_focused, &name, &pane.mode, themed);
                let kept = (&mut self.kept, &mut self.cursors, placed.pane);
                let paced = (at, !is_focused && paced.contains(&placed.pane));
                self.kept_draws +=
                    u64::from(draw_or_keep(&mut *pane.instance, paced, &view, kept, buf));
            }
            if recording {
                took.push((name, rendering.elapsed(), pane.instance.metrics()));
            }
            if held {
                let line = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
                self.draw_status_line(placed.pane, line, is_focused, theme, buf);
            }
        }
        if !outlined {
            self.draw_lines(&placement, area, theme, buf);
        }
        self.draw_edge_flash(&placement, theme, buf);
        self.tiling_drawn(&placement, &drawn, recording.then_some((took, began)));
    }

    /// `message` said, unless another is already.
    fn say_unless_said(&mut self, message: &str) {
        self.message.get_or_insert_with(|| message.to_owned());
    }

    /// After the tiling is drawn: a pane not drawn this frame keeps
    /// nothing; the metrics of the draw recorded, when they are.
    fn tiling_drawn(
        &mut self,
        placement: &crate::layout::Placement,
        drawn: &std::collections::HashSet<PaneId>,
        recorded: Option<(Vec<Took>, std::time::Instant)>,
    ) {
        self.shown = placement.panes.iter().map(|placed| placed.pane).collect();
        self.kept
            .retain(|id, _| placement.panes.iter().any(|placed| placed.pane == *id));
        self.pans
            .retain(|id, _| placement.panes.iter().any(|placed| placed.pane == *id));
        // A cursor only of a pane drawn: one compact, or of no inside,
        // has none, never the one of a bigger screen before.
        self.cursors.retain(|id, _| drawn.contains(id));
        // A pane's hints go with it.
        let panes = &self.panes;
        self.hints.retain(|id, _| panes.contains_key(id));
        if let Some((took, began)) = recorded {
            self.record_tiling(took, began);
        }
    }

    /// The little used panes of `placement`, drawn at most ten times a
    /// second while out of focus, unless a signal weighs on them.
    fn paced(&self, placement: &crate::layout::Placement) -> std::collections::BTreeSet<PaneId> {
        placement
            .panes
            .iter()
            .map(|placed| placed.pane)
            .filter(|id| self.pane_heat(*id) < crate::manager::LITTLE && !self.pane_weighed(*id))
            .collect()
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

    /// What is drawn over the tiled panes' lines, under the floating
    /// ones: the selected node's outline (or, with every pane's lines
    /// drawn, the containers' labels alone), then the weights.
    fn draw_lines(
        &mut self,
        placement: &crate::layout::Placement,
        tiling: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let _span = crate::trace::span("ctm.lines");
        self.join_lines(placement, theme, buf);
        // Before the focus's outline and the weights: they draw over.
        self.draw_channels(placement, tiling, buf);
        if self.shows.outline == crate::chrome::frame::Outline::All {
            self.draw_labels_alone(placement, theme, buf);
        } else if !self.exploded {
            // Exploded, each group's own outline says which is selected.
            self.draw_outline(placement, tiling, theme, buf);
        }
        self.draw_weights(placement, tiling, theme, buf);
        // Over the outline and the weights: how far each has got.
        for placed in placement.panes.iter().filter(|placed| !placed.floating) {
            self.draw_progress(placed, theme, buf);
        }
        self.draw_side_letters(placement, tiling, theme, buf);
    }

    /// Where the tiled panes' box-drawn lines meet, the glyph that joins
    /// them: a top line running into a side line makes `├`, `┤`, `┬`,
    /// `┴` or `┼`, never a gap or a corner pointing away. Only the
    /// panes' own lines are joined: a program's box drawing beside them
    /// stays as it drew it. `lines edge` has no joins (its corners are
    /// blank); exploded, every pane is boxed apart.
    fn join_lines(&self, placement: &crate::layout::Placement, theme: &Theme, buf: &mut Buffer) {
        if self.exploded || theme.line_style == crate::config::Lines::Edge {
            return;
        }
        // Each pane's lines, as segments (x0, y0, x1, y1), ends included:
        // a few per pane, where a set of every cell on them was hundreds.
        let mut segments: Vec<(u16, u16, u16, u16)> = Vec::new();
        for placed in &placement.panes {
            if placed.floating
                || matches!(
                    placed.frame,
                    crate::layout::Frame::Bare | crate::layout::Frame::Compact
                )
                || placed.area.is_empty()
            {
                continue;
            }
            let area = placed.area;
            let sides = self.sides(placed);
            let (right, bottom) = (area.right() - 1, area.bottom() - 1);
            if sides.contains(Borders::TOP) {
                segments.push((area.x, area.y, right, area.y));
            }
            if sides.contains(Borders::BOTTOM) {
                segments.push((area.x, bottom, right, bottom));
            }
            if sides.contains(Borders::LEFT) {
                segments.push((area.x, area.y, area.x, bottom));
            }
            if sides.contains(Borders::RIGHT) {
                segments.push((right, area.y, right, bottom));
            }
        }
        if segments.is_empty() {
            return;
        }
        let on_line = |x: u16, y: u16| {
            segments
                .iter()
                .any(|&(x0, y0, x1, y1)| (x0..=x1).contains(&x) && (y0..=y1).contains(&y))
        };
        let arms_at = |x: u16, y: u16| {
            on_line(x, y)
                .then(|| buf.cell((x, y)).map(|cell| arms(cell.symbol())))
                .flatten()
                .unwrap_or(0)
        };
        // Panes' areas never overlap, so lines meet only at a segment's
        // ends: a cell can take an arm only there or beside one.
        let mut cells: Vec<(u16, u16)> = Vec::with_capacity(segments.len() * 10);
        for &(x0, y0, x1, y1) in &segments {
            for (x, y) in [(x0, y0), (x1, y1)] {
                cells.push((x, y));
                cells.push((x, y.saturating_sub(1)));
                cells.push((x, y.saturating_add(1)));
                cells.push((x.saturating_sub(1), y));
                cells.push((x.saturating_add(1), y));
            }
        }
        cells.sort_unstable();
        cells.dedup();
        let rounded = theme.line_style == crate::config::Lines::Rounded;
        let mut joined = Vec::new();
        for &(x, y) in &cells {
            let own = arms_at(x, y);
            if own == 0 {
                continue;
            }
            let mut all = own;
            if y > 0 && arms_at(x, y - 1) & DOWN != 0 {
                all |= UP;
            }
            if arms_at(x, y + 1) & UP != 0 {
                all |= DOWN;
            }
            if x > 0 && arms_at(x - 1, y) & RIGHT != 0 {
                all |= LEFT;
            }
            if arms_at(x + 1, y) & LEFT != 0 {
                all |= RIGHT;
            }
            if all != own {
                joined.push((x, y, all));
            }
        }
        for (x, y, all) in joined {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_symbol(glyph(all, rounded));
            }
        }
    }

    /// Pane `placed`'s progress (OSC 9;4, `imux progress`) on its top
    /// line alone: as much of the line as it has got, in its state's
    /// colour (going in the success colour, stopped by an error in the
    /// danger's, paused in the warning's, busy with no end known the
    /// whole line in the info colour); the title's letters as they are.
    fn draw_progress(&self, placed: &Placed, theme: &Theme, buf: &mut Buffer) {
        use crate::component::Progress;
        // A compact pane's strip is its progress bar.
        if placed.frame == crate::layout::Frame::Compact {
            return;
        }
        let Some(progress) = self.pane_progress(placed.pane) else {
            return;
        };
        let (colour, percent) = match progress {
            Progress::Percent(p) => (theme.ok, p),
            Progress::Error(p) => (theme.danger, p),
            Progress::Paused(p) => (theme.warning, p),
            Progress::Busy => (theme.info, 100),
        };
        let area = placed.area;
        let filled = u32::from(area.width) * u32::from(percent.min(100)) / 100;
        let filled = u16::try_from(filled).unwrap_or(area.width);
        // No top line (at the tiling's top): on the bar's row above it,
        // drawn once the bar is; a bar at the foot has no row there.
        if !self.top_line(placed) {
            let bar_above = self.config().bar == crate::config::BarPosition::Top;
            if let Some(y) = area.y.checked_sub(1).filter(|_| bar_above) {
                self.bar_progress
                    .borrow_mut()
                    .push((Rect::new(area.x, y, filled, 1), colour));
            }
            return;
        }
        // A solid bar: the line's cells filled in its colour as far as it
        // has got, the name's letters over it as they are.
        let style = Style::default().fg(colour).bg(colour);
        for x in area.x..area.x + filled {
            recolour(buf, x, area.y, style);
        }
    }

    /// The tree's weights on its lines: each tiled pane weighed, and
    /// each container above it but the workspace's root (the bar's
    /// number is that), outlined in its weight's colour, the inner first
    /// so the heavier outer lines win where they meet: lines joined from
    /// the workspace's edge down to the pane. Matches of the watch in the
    /// info colour first, failures over them. The focused pane's own
    /// outline is left as the focus draws it.
    fn draw_weights(
        &self,
        placement: &crate::layout::Placement,
        tiling: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        use crate::manager::Signal;
        let tree = self.tree();
        let focused: std::collections::BTreeSet<(u16, u16)> = tree
            .focused()
            .and_then(|focused| {
                placement
                    .panes
                    .iter()
                    .find(|placed| placed.pane == focused && !placed.floating)
            })
            .map(|placed| outline_path(placed.area, tiling, self.boxed()))
            .unwrap_or_default();
        // Danger (failures and notices together) over matches.
        for signal in [Signal::Matches, Signal::Errors] {
            let pane_weight = |pane| match signal {
                Signal::Matches => self.pane_matches(pane),
                _ => self.pane_danger(pane),
            };
            let node_weight = |node| match signal {
                Signal::Matches => self.node_weight(node, Signal::Matches),
                _ => self.node_danger(node),
            };
            let mut weighed: Vec<(usize, u64, Rect)> = Vec::new();
            let mut containers = std::collections::BTreeSet::new();
            for placed in placement.panes.iter().filter(|placed| !placed.floating) {
                let weight = pane_weight(placed.pane);
                if weight == 0 {
                    continue;
                }
                let Some(leaf) = tree.leaf(placed.pane) else {
                    continue;
                };
                let mut ancestors = tree.ancestors(leaf);
                ancestors.pop();
                weighed.push((ancestors.len() + 1, weight, placed.area));
                containers.extend(
                    ancestors
                        .into_iter()
                        .map(|node| (tree.ancestors(node).len(), node)),
                );
            }
            for (depth, node) in containers {
                if let Some(area) = tiled_area(placement, &tree.panes_under(node)) {
                    weighed.push((depth, node_weight(node), area));
                }
            }
            // The deepest first; the outer, heavier, over them.
            weighed.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
            for (_, weight, area) in weighed {
                let style = Theme::coloured(signal_colour(theme, signal, weight))
                    .add_modifier(Modifier::BOLD);
                for (x, y) in outline_path(area, tiling, self.boxed()) {
                    if !focused.contains(&(x, y)) {
                        recolour(buf, x, y, style);
                    }
                }
            }
        }
    }

    /// Every idle tiled pane on a context channel: its whole outline (the
    /// lines its neighbours draw for it too) in the channel's colour.
    /// Costs one look while no pane is on a channel.
    fn draw_channels(&self, placement: &crate::layout::Placement, tiling: Rect, buf: &mut Buffer) {
        if !self.any_channel_drawn() {
            return;
        }
        let _span = crate::trace::span("ctm.channels");
        let focused = self.tree().focused();
        for placed in &placement.panes {
            if placed.floating || placed.scoped || Some(placed.pane) == focused {
                continue;
            }
            let Some(crate::config::Rgb(r, g, b)) = self.channel_colour(placed.pane) else {
                continue;
            };
            let style = Style::default()
                .fg(ratatui::style::Color::Rgb(r, g, b))
                .bg(ratatui::style::Color::Reset);
            for (x, y) in outline_path(placed.area, tiling, self.boxed()) {
                recolour(buf, x, y, style);
            }
        }
    }

    /// Draws a pane's border and title; gives its inside.
    /// [`Self::draw_frame`], its grip kept for the mouse: its inside.
    fn draw_frame_gripped(
        &mut self,
        placed: &Placed,
        focused: bool,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Rect {
        let (inner, grip) = self.draw_frame(placed, focused, theme, buf);
        self.hits.grip(placed.pane, grip);
        inner
    }

    /// Pane `placed`'s lines, mode's letter and name: its inside, and its
    /// grip (its mode's letter; empty, none).
    fn draw_frame(
        &self,
        placed: &Placed,
        focused: bool,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> (Rect, Rect) {
        let _span = crate::trace::span("ctm.frame");
        // Fullscreen: the pane alone, no lines, no number.
        if placed.frame == crate::layout::Frame::Bare {
            return (placed.area, Rect::default());
        }
        if placed.floating {
            crate::text::clear(buf, placed.area);
        }
        // A floating pane's lines as a tiled one's: the focus's colour
        // (its mode's), else the unfocused one's, the same chips on them.
        let errors = self.pane_errors(placed.pane);
        let danger = self.pane_danger(placed.pane);
        let colour = match (placed.scoped, focused) {
            (true, _) => theme.scope,
            (false, true) => theme.focused,
            (false, false) => theme.unfocused,
        };
        // Only the selected node outlined (`:set borders focus`): every
        // tiled pane's lines faint here, the outline drawn over after.
        let faint = !placed.floating && self.shows.outline == crate::chrome::frame::Outline::Focus;
        // An idle tiled pane on a context channel: its lines in the
        // channel's colour, never faint.
        let channel = (!focused && !placed.scoped)
            .then(|| self.channel_colour(placed.pane))
            .flatten()
            .map(|crate::config::Rgb(r, g, b)| ratatui::style::Color::Rgb(r, g, b));
        let faint = faint && channel.is_none();
        // The focused pane's lines in its mode's colour, as the bar's
        // letter is: every mode's line thin, the colour telling it.
        let colour = if focused && !placed.scoped {
            self.mode_colour_for_lines(theme).unwrap_or(colour)
        } else {
            channel.unwrap_or(colour)
        };
        let sides = self.sides(placed);
        let mut named: Option<(String, Style)> = None;
        let block = Block::new()
            .borders(sides)
            .border_set(theme.lines())
            // The lines on the terminal's own background, not the ground.
            .border_style(
                if faint {
                    Theme::coloured(theme.unfocused).add_modifier(Modifier::DIM)
                } else {
                    Theme::coloured(colour)
                }
                .bg(ratatui::style::Color::Reset),
            )
            .style(theme.plain());
        if placed.frame == crate::layout::Frame::Titled {
            // Each part followed by a space: a locked group's mark (on its
            // first pane) or a locked pane's, the name it was given (never
            // its program's, nor its mode: the line's weight shows that),
            // an unfocused pane's badge, then its marks.
            let mut title = " ".to_owned();
            if self.tree().heads_a_lock(placed.pane) || self.tree().pane_locked(placed.pane) {
                title.push_str(theme.glyphs.locked);
                title.push(' ');
            }
            if let Some(caption) = self.pane_frame_caption(placed.pane) {
                title.push_str(&caption);
                title.push(' ');
            }
            if let Some((badge, _)) = self.pane_badge(placed.pane) {
                title.push_str(&badge);
                title.push(' ');
            }
            // Its errors not cleared and matches not seen, the heavier
            // signal's colour.
            let matches = self.pane_matches(placed.pane);
            let notices = self.pane_notices(placed.pane);
            let title = self.title_marks(title, placed.pane, (errors, matches, notices));
            let signal = if danger > 0 {
                Some((crate::manager::Signal::Errors, danger))
            } else {
                (matches > 0).then_some((crate::manager::Signal::Matches, matches))
            };
            let style = if let Some((signal, weight)) = signal.filter(|_| !focused) {
                Theme::coloured(signal_colour(theme, signal, weight)).add_modifier(Modifier::BOLD)
            } else if focused {
                // The focused pane's title a chip in its lines' colour:
                // the focus's in COMMAND, INPUT's in INPUT.
                Theme::chip(colour)
            } else {
                // Brighter the more it is used, of its workspace's panes.
                match self.pane_heat(placed.pane) {
                    heat if heat > 0.0 => {
                        Theme::coloured(Theme::between(theme.unfocused, theme.text, heat))
                    }
                    _ => theme.dim(),
                }
            };
            // Nothing to say, or no top line to say it on: none.
            // `name_chip off`: none shown.
            if self.config().name_chip && !title.trim().is_empty() && sides.contains(Borders::TOP) {
                named = Some((title, style));
            }
        }
        let inner = block.inner(placed.area);
        block.render(placed.area, buf);
        // The focused floating pane's lines as the tiled focus's outline
        // is (`focus_lines`): it has no outline drawn over it.
        if focused && placed.floating {
            thicken_box(buf, placed.area, self.config().focus_lines);
        }
        // The mode's letter in the top left corner (`mode_chip`) of a pane
        // with a top line (titled, or under tabs or a stack), then the
        // name: the focused pane's a chip, the others' in their lines'
        // colour.
        let letter = self.corner_letter(placed.floating, focused, faint, colour, sides, theme);
        let grip = self.draw_top_left(placed.area, letter, named, theme, buf);
        let grip = grip_or_corner(grip, placed.area, sides);
        // A floating pane's progress as it is drawn; a tiled one's over
        // the outline ([`Self::draw_lines`]).
        if placed.floating {
            self.draw_progress(placed, theme, buf);
        }
        (inner, grip)
    }

    /// The mode's letter for each tiled pane with no top line to hold it
    /// (`mode_chip`): on the top cell of the line left of it, else, the
    /// leftmost, on its own first cell. Drawn after the panes, so their
    /// programs draw none over it.
    fn draw_side_letters(
        &mut self,
        placement: &crate::layout::Placement,
        tiling: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        if !self.config().mode_chip {
            return;
        }
        let focused = self.tree().focused();
        for placed in placement.panes.iter().filter(|placed| !placed.floating) {
            // One with a top line (titled, under tabs, exploded) has it in
            // its corner ([`Self::draw_frame`]).
            let topped = self.sides(placed).contains(Borders::TOP)
                && placed.frame != crate::layout::Frame::Bare;
            if topped || placed.frame == crate::layout::Frame::Compact || placed.area.is_empty() {
                continue;
            }
            let at = if placed.area.x > tiling.x {
                Rect::new(placed.area.x - 1, placed.area.y, 2, 1)
            } else {
                Rect::new(placed.area.x, placed.area.y, 2, 1)
            };
            let letter = if focused == Some(placed.pane) {
                Letter::Chip
            } else {
                Letter::In(Theme::coloured(theme.unfocused))
            };
            let grip = self.draw_top_left(at, letter, None, theme, buf);
            self.hits.grip(placed.pane, grip);
        }
    }

    /// What a pane's top left corner shows (`mode_chip`): the mode's
    /// letter, a floating pane's blank grip, or nothing.
    fn corner_letter(
        &self,
        floating: bool,
        focused: bool,
        faint: bool,
        colour: Color,
        sides: Borders,
        theme: &Theme,
    ) -> Letter {
        if !sides.contains(Borders::TOP) {
            Letter::None
        } else if !self.config().mode_chip {
            // The mode is on the status line; a floating pane still shows
            // where to drag it, the focused one's in the mode's colour.
            match (floating, focused) {
                (false, _) => Letter::None,
                (true, true) => {
                    Letter::Grip(crate::chrome::bar::mode_style(self, &self.chip(), theme))
                }
                (true, false) => Letter::Grip(Theme::chip(colour)),
            }
        } else if focused {
            Letter::Chip
        } else if faint {
            Letter::In(Theme::coloured(theme.unfocused).add_modifier(Modifier::DIM))
        } else {
            Letter::In(Theme::coloured(colour))
        }
    }

    /// A pane's top left: the mode's letter (`C`, `I`) in its corner as
    /// `letter` says, then its `named` name right of it, else over the
    /// corner. Where the letter was drawn: the pane's grip (none, when it
    /// has none).
    fn draw_top_left(
        &self,
        area: Rect,
        letter: Letter,
        named: Option<(String, Style)>,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Rect {
        let lettered = letter != Letter::None && area.width >= 2;
        if lettered {
            let word = self.chip();
            let shown: String = match letter {
                Letter::Grip(_) => " ".to_owned(),
                _ => word
                    .chars()
                    .next()
                    .into_iter()
                    .flat_map(char::to_uppercase)
                    .collect(),
            };
            let style = match letter {
                Letter::In(style) | Letter::Grip(style) => style,
                Letter::None | Letter::Chip => crate::chrome::bar::mode_style(self, &word, theme),
            };
            crate::text::put(buf, area.x, area.y, &shown, 1, style);
        }
        if let Some((title, style)) = named {
            let skip = u16::from(lettered);
            let room = area.width.saturating_sub(skip);
            crate::text::put(buf, area.x + skip, area.y, &title, usize::from(room), style);
        }
        let held = u16::from(lettered);
        Rect::new(area.x, area.y, held, held)
    }

    /// Draws the tabs' lines, and keeps what a click hits, in the order
    /// drawn: the groups exploded, the tiled panes, their tabs' lines,
    /// and the floating panes over all of it.
    fn draw_tab_lines(
        &mut self,
        placement: &crate::layout::Placement,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        self.put_group_hits(placement, buf.area);
        // A carousel's cards behind its open one, under everything: a
        // click on what shows of one turns the carousel to it.
        for behind in &placement.behind {
            self.draw_behind(behind, theme, buf);
            self.hits.put(behind.area, Target::Tab(behind.node));
        }
        // The open card over them, from a clear ground.
        if !placement.behind.is_empty() {
            for placed in placement.panes.iter().filter(|placed| !placed.floating) {
                crate::text::clear(buf, placed.area);
                buf.set_style(placed.area, theme.plain());
            }
        }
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

    /// A carousel's card behind the open one: faint, its pane's
    /// name on its top line and its last lines inside.
    fn draw_behind(&self, behind: &crate::layout::Behind, theme: &Theme, buf: &mut Buffer) {
        use ratatui::widgets::{Block, Widget as _};
        let area = behind.area;
        if area.is_empty() {
            return;
        }
        crate::text::clear(buf, area);
        let border = Theme::coloured(theme.unfocused);
        let title = behind
            .pane
            .map(|pane| format!(" {} ", self.pane_caption(pane)))
            .unwrap_or_default();
        let block = Block::bordered()
            .border_set(theme.lines())
            .border_style(border)
            .title(Span::styled(title, border))
            .style(theme.plain());
        let inner = block.inner(area);
        block.render(area, buf);
        let Some(text) = behind.pane.and_then(|pane| self.pane_text(pane, 0)) else {
            return;
        };
        let lines: Vec<&str> = text.lines().collect();
        // The screen's last lines with something on them, as many as fit.
        let used = lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map_or(0, |last| last + 1);
        let from = used.saturating_sub(usize::from(inner.height));
        for (row, line) in lines[from..used].iter().enumerate() {
            crate::text::put(
                buf,
                inner.x,
                inner.y + cells(row),
                line,
                usize::from(inner.width),
                theme.dim(),
            );
        }
    }

    /// Outlines what the focus is on: the focused pane in the accent, or
    /// the focused container round its whole area in the scope's colour.
    /// Every container round it is outlined too, each a shade fainter
    /// the farther out, so where the focus sits in the tree shows in the
    /// lines' colours. Drawn outermost first: where two outlines
    /// share a line it is one line, the inner one's colour.
    fn draw_outline(
        &self,
        placement: &crate::layout::Placement,
        tiling: Rect,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let tree = self.tree();
        let tiled = |panes: &[PaneId]| tiled_area(placement, panes);
        let pane = tree.focused().and_then(|focused| {
            placement
                .panes
                .iter()
                .find(|placed| placed.pane == focused && !placed.floating)
        });
        let scoped: Vec<Rect> = placement
            .panes
            .iter()
            .filter(|placed| !placed.floating && placed.scoped)
            .map(|placed| placed.area)
            .collect();
        let (area, colour) = if scoped.is_empty() {
            let Some(placed) = pane else {
                return;
            };
            // In the mode's colour, as its frame is drawn.
            (
                placed.area,
                self.mode_colour_for_lines(theme).unwrap_or(theme.focused),
            )
        } else {
            let area = scoped
                .iter()
                .copied()
                .reduce(Rect::union)
                .unwrap_or_default();
            (area, theme.scope)
        };
        // The containers round the focused node, the nearest first; the
        // workspace's root, round the whole tiling, left out.
        let mut around: Vec<(crate::tree::NodeId, Rect)> = Vec::new();
        if let Some(node) = tree.scope_node() {
            let mut ancestors = tree.ancestors(node);
            ancestors.pop();
            for ancestor in ancestors {
                if let Some(outer) = tiled(&tree.panes_under(ancestor))
                    && outer != area
                    && around.last().is_none_or(|(_, last)| *last != outer)
                {
                    around.push((ancestor, outer));
                }
            }
        }
        // An outline runs on lines alone: where a pane has none (at the
        // screen's edge), its path crosses what the program drew, which
        // keeps its own colour and shape (a chart's axis is not a line).
        let insides: Vec<Rect> = placement
            .panes
            .iter()
            .filter(|placed| !placed.floating)
            .filter_map(|placed| self.hits.inside_of(placed.pane))
            .collect();
        let on_line = |x: u16, y: u16| {
            !insides
                .iter()
                .any(|inside| inside.contains(ratatui::layout::Position::new(x, y)))
        };
        let levels = around.len();
        let mut colours = std::collections::HashMap::new();
        for (level, (id, outer)) in around.iter().enumerate().rev() {
            // Nearest the scope's colour, farther the faint lines'.
            let shade = shade(theme.scope, theme.unfocused, level + 1, levels + 1);
            colours.insert(*id, shade);
            for (x, y) in outline_path(*outer, tiling, self.boxed()) {
                if on_line(x, y) {
                    recolour(buf, x, y, Theme::coloured(shade));
                }
            }
        }
        if let Some(focused) = tree.scoped_container() {
            colours.insert(focused, colour);
        }
        let thick = self.config().focus_lines;
        for (x, y) in outline_path(area, tiling, self.boxed()) {
            if on_line(x, y) {
                recolour(buf, x, y, Theme::coloured(colour));
                thicken(buf, x, y, thick);
            }
        }
        self.draw_container_labels(&tiled, &colours, theme, buf);
    }

    /// With every pane's lines as its mode draws them (`:set borders
    /// all`), no outline: the containers' labels still on them, a focused
    /// one's in the scope's colour.
    fn draw_labels_alone(
        &self,
        placement: &crate::layout::Placement,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let tiled = |panes: &[PaneId]| tiled_area(placement, panes);
        let colours: std::collections::HashMap<_, _> = self
            .tree()
            .scoped_container()
            .map(|focused| (focused, theme.scope))
            .into_iter()
            .collect();
        self.draw_container_labels(&tiled, &colours, theme, buf);
    }

    /// Each container's label, its place among its parent's children
    /// (the last step of its path: `4` for `1234`, the digits COMMAND
    /// goes to it by), at the right end of its top line, in its outline's
    /// colour (`colours`; faint for one round nothing focused). Two that
    /// end at the same corner stand side by side, the outer to the left,
    /// so they read down the tree. The workspace's root is the bar's
    /// number.
    fn draw_container_labels(
        &self,
        tiled: &dyn Fn(&[PaneId]) -> Option<Rect>,
        colours: &std::collections::HashMap<crate::tree::NodeId, ratatui::style::Color>,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        // Shown with `node_numbers on` alone.
        if !self.config().node_numbers {
            return;
        }
        let tree = self.tree();
        let current = tree.current();
        let mut labelled: Vec<(usize, crate::tree::NodeId, Rect, u16)> = tree
            .containers()
            .into_iter()
            .filter(|id| tree.parent(*id).is_some() && tree.workspace_of_node(*id) == Some(current))
            .filter_map(|id| {
                let area = tiled(&tree.panes_under(id))?;
                let label = tree.path_of(id)?.label();
                Some((tree.ancestors(id).len(), id, area, label))
            })
            .collect();
        // The deepest first, next to the corner; the outer ones left of it.
        labelled.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
        let mut taken: std::collections::HashMap<(u16, u16), u16> =
            std::collections::HashMap::new();
        for (_, id, area, label) in labelled {
            let text = format!(" {label} ");
            let wide = cells(crate::text::width(&text));
            let corner = (area.right().saturating_sub(1), area.y);
            let used = taken.entry(corner).or_insert(0);
            let Some(x) = corner.0.checked_sub(*used + wide) else {
                continue;
            };
            // Room for the pane's own title at the line's left.
            if x < area.x.saturating_add(8) {
                continue;
            }
            *used += wide;
            let colour = colours.get(&id).copied().unwrap_or(theme.unfocused);
            crate::text::put(
                buf,
                x,
                area.y,
                &text,
                usize::from(wide),
                Theme::coloured(colour).add_modifier(Modifier::BOLD),
            );
        }
    }

    /// The sides of pane `placed` its own lines are drawn on. A floating
    /// pane has no neighbour to close it, nor has a pane exploded: all
    /// four. A tiled one parts from its neighbours with a top line (the
    /// title's) and a right line alone, the next pane's top line and its
    /// left neighbour's right line closing it; at the tiling's right
    /// edge it has nothing to part from, its program given the column.
    /// Boxed (`focus_border box`), the tiling's outer edges take a line
    /// too, on the panes along them: every pane closed all round, the
    /// focused one's box whole, and none resized as the focus moves.
    fn sides(&self, placed: &Placed) -> Borders {
        if placed.floating || self.exploded {
            return Borders::ALL;
        }
        let boxed = self.boxed();
        let tiling = self.tiling.unwrap_or(placed.area);
        let mut sides = Borders::NONE;
        if self.top_line(placed) {
            sides |= Borders::TOP;
        }
        if boxed || !self.at_right_edge(placed) {
            sides |= Borders::RIGHT;
        }
        if boxed && placed.area.x == tiling.x {
            sides |= Borders::LEFT;
        }
        if boxed && placed.area.bottom() == tiling.bottom() {
            sides |= Borders::BOTTOM;
        }
        sides
    }

    /// Whether the tiling is boxed (`focus_border box`): see [`Self::sides`].
    fn boxed(&self) -> bool {
        self.config().focus_box && !self.exploded
    }

    /// Whether tiled pane `placed` reaches the tiling's right edge:
    /// nothing right of it to part from, so no right line, its program
    /// given the column.
    fn at_right_edge(&self, placed: &Placed) -> bool {
        !placed.floating
            && self
                .tiling
                .is_some_and(|tiling| placed.area.right() == tiling.right())
    }

    /// Whether tiled pane `placed` has a top line: not at the tiling's
    /// top (the bar is the line above it there, its progress drawn on
    /// it) unless it has a name of its own to show.
    fn top_line(&self, placed: &Placed) -> bool {
        placed.floating
            || self.exploded
            || self.boxed()
            || self.tiling.is_none_or(|tiling| placed.area.y != tiling.y)
            || self.pane_frame_caption(placed.pane).is_some()
    }

    /// The colour the focused pane's lines take for the mode, as the
    /// bar's letter has it: none in COMMAND (the accent, as ever).
    fn mode_colour_for_lines(&self, theme: &Theme) -> Option<ratatui::style::Color> {
        let word = self.chip();
        if word == "COMMAND" {
            return None;
        }
        crate::chrome::bar::mode_style(self, &word, theme).bg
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
            // Numbered by its place among the tabs (a container's tab by
            // its own, not its first pane's); a pane's tab named as the
            // pane is, by its first pane: a detail opened inside a tab
            // leaves the tab's name as it was.
            let container = node.filter(|node| self.tree().container(*node).is_some());
            let name = match container
                .filter(|_| self.config().node_numbers)
                .and_then(|node| self.tree().path_of(node))
            {
                Some(path) => path.label().to_string(),
                None => panes
                    .first()
                    .map(|pane| self.pane_caption(*pane))
                    .unwrap_or_default(),
            };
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
        // The band where no label is (a line's right end, a column's rows
        // below its tabs): the shown tab's, so the wheel there steps the
        // tabs and a click keeps the one shown. Under the labels: a
        // label's own target is found first.
        let band = if tabs.axis == Axis::Horizontal {
            Some(Rect::new(tabs.area.x, tabs.area.y, tabs.area.width, 1))
        } else {
            tabs.column.then_some(tabs.area)
        };
        if let Some(band) = band.filter(|band| !band.is_empty())
            && let Some(shown) = tabs
                .children
                .iter()
                .position(|(_, shown)| *shown)
                .and_then(|at| tabs.nodes.get(at))
        {
            drawn.insert(0, (band, *shown));
        }
        drawn
    }

    /// Draws the command line, idle: the message, or what the keys do
    /// now. The simple keys' hints only on a row of its `own_row`: never
    /// over the tiling's last row (a shell's prompt), where they would
    /// stay until each key is learned.
    fn draw_line(&self, area: Rect, own_row: bool, theme: &Theme, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        // A message, else the keys typed so far in the pane (`5d…`); else
        // nothing: the tiling shows through.
        let pending = self.pending_keys();
        let (text, style) = match self.message() {
            Some(message) => (message.to_owned(), Style::default().fg(theme.text)),
            None if !pending.is_empty() => (format!("{pending}…"), theme.plain()),
            None => match self.tour_line() {
                Some(step) => (step, Style::default().fg(theme.focused)),
                None => match self.start_hint(own_row) {
                    Some(hint) => (hint, theme.dim()),
                    None => return,
                },
            },
        };
        crate::text::clear(buf, area);
        buf.set_style(area, theme.plain());
        let line = Line::from(Span::styled(fit(&text, usize::from(area.width)), style));
        crate::text::put_line(buf, area.x, area.y, &line, area.width);
    }

    /// Draws pane `id`'s status line on `line`: whole when it has the
    /// focus (or `statusbars all`), else hidden, its row kept; the
    /// focused one's kept for the command line to take over.
    fn draw_status_line(
        &mut self,
        id: PaneId,
        line: Rect,
        focused: bool,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        if self.statusbars.whole(focused) {
            let parts = self.status_parts(id, focused, theme);
            crate::chrome::statusline::draw(buf, line, &self.config().statusline, &parts, theme);
        } else {
            crate::chrome::statusline::draw_hidden(buf, line);
        }
        if focused {
            self.focus_bar = Some(line);
        }
    }

    /// Draws the screen's status line on `line`: the focused pane's, the
    /// mode alone when nothing has the focus.
    fn draw_screen_status(&mut self, line: Rect, theme: &Theme, buf: &mut Buffer) {
        let parts = if let Some(id) = self.tree().focused() {
            self.status_parts(id, true, theme)
        } else {
            let word = self.chip();
            let style = crate::chrome::bar::mode_style(self, &word, theme);
            crate::chrome::statusline::Parts {
                mode: Some((word, style)),
                ..crate::chrome::statusline::Parts::default()
            }
        };
        crate::chrome::statusline::draw_screen(buf, line, &self.config().statusline, &parts, theme);
    }

    /// Where pane `id` is in the tiling, as a status line says it: its
    /// workspace, then its place at each level down (`1>1>3`); a floating
    /// one, its workspace and its number (`2>f4`).
    fn pane_path(&self, id: PaneId) -> Option<String> {
        let tree = self.tree();
        if let Some(leaf) = tree.leaf(id) {
            let path = tree.path_of(leaf)?;
            let steps: Vec<String> = path.steps().iter().map(ToString::to_string).collect();
            return Some(steps.join(">"));
        }
        let workspace = tree.workspace_of(id)?;
        Some(format!("{workspace}>f{}", id.get()))
    }

    /// What pane `id`'s whole status line shows: each part as the pane
    /// and its directory give it, the mode when it has the focus, the
    /// host's own segments the config names.
    fn status_parts(
        &mut self,
        id: PaneId,
        focused: bool,
        theme: &Theme,
    ) -> crate::chrome::statusline::Parts {
        use crate::config::Segment;
        let shows = self.config().statusline.clone();
        let wants =
            |segment: &Segment| shows.left.contains(segment) || shows.right.contains(segment);
        let keys = if wants(&Segment::Keys) {
            self.hints_for(id)
        } else {
            Vec::new()
        };
        let mode = focused.then(|| {
            let word = self.chip();
            let style = crate::chrome::bar::mode_style(self, &word, theme);
            (word, style)
        });
        let Some(pane) = self.panes.get(&id) else {
            return crate::chrome::statusline::Parts::default();
        };
        let instance = &pane.instance;
        // Read once, for whatever on the line shows it: git, the path,
        // a script's segment (handed it as `pane.cwd`).
        let own_segment = shows
            .left
            .iter()
            .chain(&shows.right)
            .any(|segment| matches!(segment, Segment::Own(_)));
        let cwd = if wants(&Segment::Git) || wants(&Segment::Path) || own_segment {
            instance.cwd()
        } else {
            None
        };
        let title = instance.title().into_owned();
        let own = shows
            .left
            .iter()
            .chain(&shows.right)
            .filter_map(|segment| match segment {
                Segment::Own(name) => {
                    let asked = crate::component::SegmentPane {
                        id,
                        title: &title,
                        component: &pane.component,
                        cwd: cwd.as_deref(),
                        focused,
                    };
                    self.components
                        .segment(name, &asked)
                        .map(|text| (name.clone(), text))
                }
                _ => None,
            })
            .collect();
        crate::chrome::statusline::Parts {
            mode,
            git: cwd
                .as_deref()
                .filter(|_| wants(&Segment::Git))
                .and_then(crate::git::of),
            path: cwd.as_deref().map(crate::git::short_path),
            pane: wants(&Segment::Pane).then(|| self.pane_path(id)).flatten(),
            status: instance.status(),
            keys,
            program: Some(title),
            host: instance.host(),
            position: instance.position(),
            own,
        }
    }

    /// What the command line says to someone new, until a first `$mod`
    /// key or the menu: the keys to begin with, as they are bound. The
    /// simple keys' only on a row of the line's `own_row`, as they stay
    /// until each is learned.
    fn start_hint(&self, own_row: bool) -> Option<String> {
        if !self.config().hints {
            return None;
        }
        if self.config().home == crate::config::INPUT_MODE {
            return self.basic_hints().filter(|_| own_row);
        }
        if self.guide != crate::tour::Guide::Greeting {
            return None;
        }
        let mut said: Vec<String> = Vec::new();
        // In INPUT the keys go to the pane: the way back said, not the
        // way in.
        if self.mode() == crate::config::INPUT_MODE {
            said.push(format!("{} back to COMMAND", self.input_way_back()));
        } else {
            let input = crate::command::Command::Mode(crate::config::INPUT_MODE.to_owned());
            if let Some(key) = self.key_of(&input) {
                said.push(format!("{key} types into the pane"));
            }
        }
        if let Some(key) = self.key_of(&crate::command::Command::Help) {
            said.push(format!("{key} help"));
        }
        said.push(format!("click {} for the menu", self.menu_name()));
        Some(format!(" {}", said.join(" · ")))
    }

    /// With `keys simple` and `hints on`: the basic keys, each until it
    /// has been pressed [`LEARNT`] times (the count kept with the rest of
    /// what is learned of the person, so a key learned stays learned).
    /// Nothing once all are.
    fn basic_hints(&self) -> Option<String> {
        use crate::command::Command;
        use crate::tree::Direction;
        let pressed = |command: &Command| {
            self.config()
                .home_chord(command)
                .and_then(|chord| self.model().key_use.0.get(&chord.to_string()))
                .map_or(0, |usage| usage.uses)
        };
        let mut said: Vec<String> = Vec::new();
        let mut hint = |commands: &[Command], key: Option<String>, what: &str| {
            let times: u64 = commands.iter().map(pressed).sum();
            if let Some(key) = key.filter(|_| times < LEARNT) {
                said.push(format!("{key} {what}"));
            }
        };
        hint(
            &[Command::Leader],
            self.direct_key(&Command::Leader),
            "menu",
        );
        hint(
            &[Command::Open(None)],
            self.direct_key(&Command::Open(None)),
            "new pane",
        );
        let arrows = [
            Command::Focus(crate::command::FocusArg::Direction(Direction::Left)),
            Command::Focus(crate::command::FocusArg::Direction(Direction::Down)),
            Command::Focus(crate::command::FocusArg::Direction(Direction::Up)),
            Command::Focus(crate::command::FocusArg::Direction(Direction::Right)),
        ];
        let arrows_bound = arrows
            .iter()
            .all(|command| self.direct_key(command).is_some());
        hint(
            &arrows,
            arrows_bound.then(|| self.show_keys("$mod+arrows")),
            "to a pane",
        );
        hint(&[Command::Kill], self.direct_key(&Command::Kill), "close");
        let zoom = [Command::FullscreenToggle];
        hint(&zoom, self.direct_key(&zoom[0]), "zoom");
        (!said.is_empty()).then(|| format!(" {}", said.join(" · ")))
    }

    /// The panes shown on a screen of `area`, each with where it is, the
    /// floating ones last: what is drawn, for a host that needs to know
    /// what is where.
    #[must_use]
    pub fn shown(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        let screen = Screen::of(area, self.config().bar, self.statusbars.screen());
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
    let lines = theme.lines();
    let line = format!(
        "{}{}{}",
        lines.top_left,
        lines.horizontal_top.repeat(inside),
        lines.top_right
    );
    crate::text::put(buf, area.x, area.y, &line, usize::from(area.width), edge);
    let room = usize::from(area.width.saturating_sub(4));
    crate::text::put(buf, area.x + 2, area.y, fit(label, room), room, edge);
}

/// Whether this drawing sizes pane `id`: `sizing` holds it, or is none
/// (it sizes every pane it draws).
fn sized(sizing: Option<&std::collections::HashSet<PaneId>>, id: PaneId) -> bool {
    sizing.is_none_or(|sized| sized.contains(&id))
}

/// Draws a pane in `body`, a place smaller than `big`, the biggest place
/// showing it: drawn at that size, then the part this place has room
/// for, its last rows from the column panned to (`pan`); gives that
/// column.
fn draw_cropped<A: App>(
    instance: &mut dyn crate::component::Component<A>,
    view: &PaneView<'_>,
    (big, body, pan): (Rect, Rect, u16),
    buf: &mut Buffer,
) -> (Position, Option<Position>) {
    let mut shot = Buffer::empty(Rect::new(0, 0, big.width.max(1), big.height.max(1)));
    instance.render(shot.area, &mut shot, view);
    let from = draw_panned(&shot, body, pan, buf);
    // Its cursor where this place shows it, or none: drawn off the
    // screen, the component's own is of that draw.
    let cursor = instance.cursor().and_then(|at| {
        let at = Position::new(
            (at.x + body.x).checked_sub(from.x)?,
            (at.y + body.y).checked_sub(from.y)?,
        );
        body.contains(at).then_some(at)
    });
    (from, cursor)
}

/// Draws `shot` (a pane drawn at a bigger place's size) in `inner`, a
/// place with less room: its last rows that are not blank, from column
/// `pan` (as far as it goes); gives the cell of `shot` it started at.
fn draw_panned(shot: &Buffer, inner: Rect, pan: u16, buf: &mut Buffer) -> Position {
    let area = shot.area;
    let blank = |cell: Option<&ratatui::buffer::Cell>| {
        cell.is_none_or(|cell| {
            cell.symbol().trim().is_empty() && cell.bg == ratatui::style::Color::Reset
        })
    };
    let rows = (0..area.height)
        .rev()
        .find(|&y| (0..area.width).any(|x| !blank(shot.cell((x, y)))))
        .map_or(0, |y| y + 1);
    let columns = (0..area.width)
        .rev()
        .find(|&x| (0..area.height).any(|y| !blank(shot.cell((x, y)))))
        .map_or(0, |x| x + 1);
    let pan = pan.min(columns.saturating_sub(inner.width));
    let skip = rows.saturating_sub(inner.height);
    for dy in 0..rows.min(inner.height) {
        for dx in 0..inner.width.min(area.width.saturating_sub(pan)) {
            if let (Some(cell), Some(into)) = (
                shot.cell((pan + dx, skip + dy)),
                buf.cell_mut((inner.x + dx, inner.y + dy)),
            ) {
                *into = cell.clone();
            }
        }
    }
    Position::new(pan, skip)
}

/// A box-drawn line's arm upward, in [`arms`].
const UP: u8 = 1;
/// Its arm downward.
const DOWN: u8 = 2;
/// Its arm to the left.
const LEFT: u8 = 4;
/// Its arm to the right.
const RIGHT: u8 = 8;

/// The arms of a thin box-drawn `symbol` (square or rounded), none for
/// anything else.
fn arms(symbol: &str) -> u8 {
    match symbol {
        "─" => LEFT | RIGHT,
        "│" => UP | DOWN,
        "┌" | "╭" => DOWN | RIGHT,
        "┐" | "╮" => DOWN | LEFT,
        "└" | "╰" => UP | RIGHT,
        "┘" | "╯" => UP | LEFT,
        "├" => UP | DOWN | RIGHT,
        "┤" => UP | DOWN | LEFT,
        "┬" => DOWN | LEFT | RIGHT,
        "┴" => UP | LEFT | RIGHT,
        "┼" => UP | DOWN | LEFT | RIGHT,
        _ => 0,
    }
}

/// The thin box-drawn glyph with `arms`; its corners `rounded` or not.
fn glyph(arms: u8, rounded: bool) -> &'static str {
    match (arms, rounded) {
        (a, _) if a == LEFT | RIGHT || a == LEFT || a == RIGHT => "─",
        (a, true) if a == DOWN | RIGHT => "╭",
        (a, true) if a == DOWN | LEFT => "╮",
        (a, true) if a == UP | RIGHT => "╰",
        (a, true) if a == UP | LEFT => "╯",
        (a, false) if a == DOWN | RIGHT => "┌",
        (a, false) if a == DOWN | LEFT => "┐",
        (a, false) if a == UP | RIGHT => "└",
        (a, false) if a == UP | LEFT => "┘",
        (a, _) if a == UP | DOWN | RIGHT => "├",
        (a, _) if a == UP | DOWN | LEFT => "┤",
        (a, _) if a == DOWN | LEFT | RIGHT => "┬",
        (a, _) if a == UP | LEFT | RIGHT => "┴",
        (a, _) if a == UP | DOWN | LEFT | RIGHT => "┼",
        _ => "│",
    }
}

/// A thin line's cell drawn as `how` says the focus's lines are, its arms
/// kept (a join with the lines beside it still joins); a title's letter,
/// or any other line, as it is.
fn thicken(buf: &mut Buffer, x: u16, y: u16, how: crate::config::FocusLines) {
    use crate::config::FocusLines;
    let Some(cell) = buf.cell_mut((x, y)) else {
        return;
    };
    let all = arms(cell.symbol());
    if all == 0 {
        return;
    }
    let symbol = match how {
        FocusLines::Thin => return,
        FocusLines::Heavy => heavy(all),
        FocusLines::Double => double(all),
    };
    cell.set_symbol(symbol);
}

/// Every line cell round `area` drawn as `how` says ([`thicken`]).
fn thicken_box(buf: &mut Buffer, area: Rect, how: crate::config::FocusLines) {
    for x in area.left()..area.right() {
        thicken(buf, x, area.top(), how);
        thicken(buf, x, area.bottom().saturating_sub(1), how);
    }
    for y in area.top()..area.bottom() {
        thicken(buf, area.left(), y, how);
        thicken(buf, area.right().saturating_sub(1), y, how);
    }
}

/// The heavy box-drawn glyph with `arms`.
fn heavy(arms: u8) -> &'static str {
    match arms {
        a if a == LEFT | RIGHT || a == LEFT || a == RIGHT => "━",
        a if a == DOWN | RIGHT => "┏",
        a if a == DOWN | LEFT => "┓",
        a if a == UP | RIGHT => "┗",
        a if a == UP | LEFT => "┛",
        a if a == UP | DOWN | RIGHT => "┣",
        a if a == UP | DOWN | LEFT => "┫",
        a if a == DOWN | LEFT | RIGHT => "┳",
        a if a == UP | LEFT | RIGHT => "┻",
        a if a == UP | DOWN | LEFT | RIGHT => "╋",
        _ => "┃",
    }
}

/// The double box-drawn glyph with `arms`.
fn double(arms: u8) -> &'static str {
    match arms {
        a if a == LEFT | RIGHT || a == LEFT || a == RIGHT => "═",
        a if a == DOWN | RIGHT => "╔",
        a if a == DOWN | LEFT => "╗",
        a if a == UP | RIGHT => "╚",
        a if a == UP | LEFT => "╝",
        a if a == UP | DOWN | RIGHT => "╠",
        a if a == UP | DOWN | LEFT => "╣",
        a if a == DOWN | LEFT | RIGHT => "╦",
        a if a == UP | LEFT | RIGHT => "╩",
        a if a == UP | DOWN | LEFT | RIGHT => "╬",
        _ => "║",
    }
}

/// Whether `symbol` is a line of any kind: box drawing (double, rounded
/// too) or `lines edge`'s eighth blocks.
fn is_line(symbol: &str) -> bool {
    symbol.chars().next().is_some_and(|c| {
        ('\u{2500}'..='\u{257f}').contains(&c)
            || [
                crate::theme::LOW_TOP,
                crate::theme::LOW_BOTTOM,
                crate::theme::LOW_LEFT,
                crate::theme::LOW_RIGHT,
            ]
            .iter()
            .any(|low| low.starts_with(c))
    })
}

/// The cells of `area`'s outline within `tiling`: its top row and right
/// column, and where there are neighbours, their right column to its
/// left and top row below it (a pane draws only its top and right).
/// `boxed` (`focus_border box`): at the tiling's left edge and foot, the
/// panes' own left column and bottom row there.
fn outline_path(area: Rect, tiling: Rect, boxed: bool) -> std::collections::BTreeSet<(u16, u16)> {
    let right = area.right().saturating_sub(1);
    let left = area
        .x
        .checked_sub(1)
        .filter(|x| *x >= tiling.x)
        .or_else(|| boxed.then_some(area.x));
    let below = Some(area.bottom())
        .filter(|y| *y < tiling.bottom())
        .or_else(|| boxed.then(|| area.bottom().saturating_sub(1)));
    let (x0, y1) = (
        left.unwrap_or(area.x),
        below.unwrap_or(area.bottom().saturating_sub(1)),
    );
    let mut path = std::collections::BTreeSet::new();
    for x in x0..=right {
        path.insert((x, area.y));
        if below.is_some() {
            path.insert((x, y1));
        }
    }
    for y in area.y..=y1 {
        path.insert((right, y));
        if left.is_some() {
            path.insert((x0, y));
        }
    }
    path
}

/// The colour of `weight` of `signal`: failures from the warning's
/// colour toward the danger's, matches of the watch in the info colour.
pub(crate) fn signal_colour(
    theme: &Theme,
    signal: crate::manager::Signal,
    weight: u64,
) -> ratatui::style::Color {
    match signal {
        crate::manager::Signal::Errors | crate::manager::Signal::Notices => {
            theme.weighed(weight, crate::manager::FULL)
        }
        crate::manager::Signal::Matches => theme.info,
    }
}

/// A line's cell recoloured, its shape kept (a mode's double or rounded
/// line still shows the mode); a title's letter as it is.
fn recolour(buf: &mut Buffer, x: u16, y: u16, style: Style) {
    if let Some(cell) = buf.cell_mut((x, y))
        && is_line(cell.symbol())
    {
        cell.set_style(style);
    }
}

/// The colour `step` of `steps` from `near` to `far`: a container's
/// outline, fainter the farther it is from the focus. Colours that are
/// not RGB stay `near`.
fn shade(
    near: ratatui::style::Color,
    far: ratatui::style::Color,
    step: usize,
    steps: usize,
) -> ratatui::style::Color {
    use ratatui::style::Color;
    let (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) = (near, far) else {
        return near;
    };
    let mix = |a: u8, b: u8| -> u8 {
        let (a, b) = (i64::from(a), i64::from(b));
        let (step, steps) = (
            i64::try_from(step).unwrap_or(0),
            i64::try_from(steps).unwrap_or(1).max(1),
        );
        u8::try_from(a + (b - a) * step / (steps + 1)).unwrap_or(0)
    };
    Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
}

/// The area the tiled panes of `panes` take in `placement`, as one: a
/// container's, drawn (a tab not shown takes none).
fn tiled_area(placement: &crate::layout::Placement, panes: &[PaneId]) -> Option<Rect> {
    placement
        .panes
        .iter()
        .filter(|placed| !placed.floating && panes.contains(&placed.pane))
        .map(|placed| placed.area)
        .reduce(Rect::union)
}

impl<A: App> Manager<A> {
    /// A pane's title with its signals' marks: errors, matches, notices,
    /// then its progress or its running command's time.
    fn title_marks(
        &self,
        title: String,
        id: PaneId,
        (errors, matches, notices): (u64, u64, u64),
    ) -> String {
        let title = match (errors, matches) {
            (0, 0) => title,
            (errors, 0) => format!("{title}✗{errors} "),
            (0, matches) => format!("{title}◆{matches} "),
            (errors, matches) => format!("{title}✗{errors} ◆{matches} "),
        };
        let title = if notices > 0 {
            format!("{title}⚑ ")
        } else {
            title
        };
        // How long its command has run is on the bar, before the clock.
        match placed_progress(self, id) {
            Some(progress) => format!("{title}{progress} "),
            None => title,
        }
    }
}

/// Pane `id`'s progress, as its title shows it.
fn placed_progress<A: App>(manager: &Manager<A>, id: PaneId) -> Option<String> {
    manager
        .pane_progress(id)
        .map(crate::component::Progress::text)
}

/// How long pane `id`'s command has run, as the bar shows it before the
/// clock: from two seconds on, as `12s` or `3m04s`.
pub(crate) fn placed_running<A: App>(manager: &Manager<A>, id: PaneId) -> Option<String> {
    let secs = manager.pane_running(id)?.as_secs();
    (secs >= 2).then(|| match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
    })
}
/// A pane's grip: where its letter was drawn, else (no letter, with
/// `mode_chip off`) its top line's corner, so a pane with a top line is
/// never left with none to move by.
fn grip_or_corner(grip: Rect, area: Rect, sides: Borders) -> Rect {
    if grip.is_empty() && sides.contains(Borders::TOP) {
        Rect::new(area.x, area.y, 1, 1).intersection(area)
    } else {
        grip
    }
}
