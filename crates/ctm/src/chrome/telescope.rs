//! One look for every finder, as Telescope (and search.nvim) draw theirs:
//! a box of results, a box with the prompt below them titled by what is
//! searched, the tabs under that, and a preview of the row on beside
//! them when there is one and room for it. The launcher, help, the
//! menu's search and every component's chooser (find, the
//! input history, notes) draw through [`draw`], and read their keys and
//! clicks through [`nav`] and [`Listed`], so they look and move alike.
//!
//! The rows run up from the prompt, the best by it ([`Order::Up`]), or
//! down from a prompt on top for a list whose order is its own, as a
//! tree's is ([`Order::Down`], Telescope's `ascending`).

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::{Input, Nav, typing_nav};
use crate::keys::Chord;
use crate::layout::{self, Screen};
use crate::theme::Theme;

/// How wide a finder is at least for the row on to be previewed beside
/// its results.
const PREVIEW_WIDE: u16 = 56;

/// Which way the rows run from the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Order {
    /// Up from a prompt at the bottom, the first row by it.
    Up,
    /// Down from a prompt at the top, in the list's own order.
    Down,
}

/// What the row on looks like, beside the results.
pub(crate) enum Preview<'a> {
    /// Nothing to show.
    None,
    /// Lines, titled: a line starting `▶ ` is the row's own, highlighted.
    Lines(String, Vec<String>),
    /// A pane as it last drew itself, titled.
    Shot(String, &'a Buffer),
}

/// A finder as drawn.
pub(crate) struct Look<'a> {
    /// What is searched: the prompt's title.
    pub(crate) title: &'a str,
    pub(crate) rows: &'a [Row],
    /// The row on.
    pub(crate) on: usize,
    pub(crate) query: &'a Input,
    /// Shown in the prompt while nothing is typed.
    pub(crate) hint: &'a str,
    /// How many there are in all, for `shown / all`.
    pub(crate) total: usize,
    /// The tabs, and the one searched.
    pub(crate) tabs: &'a [String],
    pub(crate) tab: usize,
    pub(crate) preview: Preview<'a>,
    pub(crate) order: Order,
    /// A line under it all: what its own keys do, a note.
    pub(crate) foot: Option<&'a str>,
}

/// Where a finder's rows were drawn: what a click picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Listed {
    /// The whole finder: a click in it off the rows keeps it open.
    whole: Rect,
    area: Rect,
    /// The first row shown.
    start: usize,
    /// How many rows were drawn from it: a click past them picks none.
    drawn: usize,
    order: Order,
}

impl Listed {
    /// `drawn` rows drawn in `area` of the finder drawn in `whole`,
    /// running `order`, `start` the first.
    pub(crate) fn new(whole: Rect, area: Rect, start: usize, drawn: usize, order: Order) -> Self {
        Self {
            whole,
            area,
            start,
            drawn,
            order,
        }
    }

    /// How many rows fit: a page.
    pub(crate) fn page(&self) -> usize {
        usize::from(self.area.height)
    }

    /// Which way they run.
    pub(crate) fn order(&self) -> Order {
        self.order
    }

    /// What a click at `at` is on.
    pub(crate) fn click(&self, at: Position) -> Click {
        match self.row_at(at) {
            Some(row) => Click::Row(row),
            None if self.whole.contains(at) => Click::Inside,
            None => Click::Outside,
        }
    }

    /// The row at `at`, when one is drawn there.
    pub(crate) fn row_at(&self, at: Position) -> Option<usize> {
        if !self.area.contains(at) {
            return None;
        }
        let shown = usize::from(match self.order {
            Order::Up => self.area.y + self.area.height - 1 - at.y,
            Order::Down => at.y - self.area.y,
        });
        (shown < self.drawn).then_some(self.start + shown)
    }
}

/// What a click in a finder is on, as every finder takes it: a row picks
/// it as Enter does, the rest of the finder is left as it is, and a click
/// outside it closes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Click {
    Row(usize),
    Inside,
    Outside,
}

impl Click {
    /// A click at `at` on a finder drawn as `listed` (none: not drawn).
    pub(crate) fn of(listed: Option<Listed>, at: Position) -> Self {
        listed.map_or(Self::Outside, |listed| listed.click(at))
    }
}

/// What a key moves in a finder's list, its rows running `order`: up is
/// toward the rows after this one when they run up from the prompt.
pub(crate) fn nav(chord: Chord, order: Order) -> Option<Nav> {
    typing_nav(chord).map(|nav| match (order, nav) {
        (Order::Up, Nav::Step(n)) => Nav::Step(-n),
        (Order::Up, Nav::Half(n)) => Nav::Half(-n),
        (Order::Up, Nav::Page(n)) => Nav::Page(-n),
        (_, nav) => nav,
    })
}

/// Draws `look` floating in the middle of the screen: where the cursor
/// is in the prompt, and where the rows went.
pub(crate) fn draw(
    look: &Look<'_>,
    screen: &Screen,
    theme: &Theme,
    buf: &mut Buffer,
) -> (Position, Option<Listed>) {
    let area = layout::floating(screen.whole());
    let below = u16::from(!look.tabs.is_empty()) * 2 + u16::from(look.foot.is_some());
    let boxes = Rect::new(
        area.x,
        area.y,
        area.width,
        area.height.saturating_sub(below),
    );
    // Beside the results only where both halves read: on a narrow
    // screen the rows keep the whole width, as Telescope's flex layout.
    let shows = !matches!(look.preview, Preview::None) && area.width >= PREVIEW_WIDE;
    let (left, right) = if shows {
        let half = area.width / 2;
        (
            Rect::new(boxes.x, boxes.y, half, boxes.height),
            Some(Rect::new(
                boxes.x + half + 1,
                boxes.y,
                boxes.width - half - 1,
                boxes.height,
            )),
        )
    } else {
        (boxes, None)
    };
    let prompt_high = 3.min(left.height);
    let results_high = left.height - prompt_high;
    let (results, prompt) = match look.order {
        Order::Up => (
            Rect::new(left.x, left.y, left.width, results_high),
            Rect::new(left.x, left.y + results_high, left.width, prompt_high),
        ),
        Order::Down => (
            Rect::new(left.x, left.y + prompt_high, left.width, results_high),
            Rect::new(left.x, left.y, left.width, prompt_high),
        ),
    };
    let inner = framed("Results", results, theme, buf);
    let listed = draw_rows(look, inner, theme, buf)
        .map(|(start, drawn)| Listed::new(area, inner, start, drawn, look.order));
    let typed = framed(look.title, prompt, theme, buf);
    let count = format!(" {} / {} ", look.rows.len(), look.total);
    let room = Rect::new(
        typed.x,
        typed.y,
        typed
            .width
            .saturating_sub(crate::text::cells(crate::text::width(&count))),
        typed.height,
    );
    let cursor = list::input("> ", look.query, look.hint, room, theme, buf);
    crate::text::put(
        buf,
        typed.x + room.width,
        typed.y,
        &count,
        usize::from(typed.width - room.width),
        theme.dim(),
    );
    let mut y = boxes.y + boxes.height;
    if !look.tabs.is_empty() {
        clear_row(area, y, theme, buf);
        clear_row(area, y + 1, theme, buf);
        tab_line(look.tabs, look.tab, area, y + 1, theme, buf);
        y += 2;
    }
    if let Some(foot) = look.foot {
        clear_row(area, y, theme, buf);
        let row = Rect::new(area.x, y, area.width, 1);
        list::line(&format!(" {foot}"), row, theme.dim(), buf);
    }
    if let Some(right) = right {
        draw_preview_in(&look.preview, right, theme, buf);
    }
    (cursor, listed)
}

/// `preview` in its box, `area`: a pane as it drew itself, or lines.
pub(crate) fn draw_preview_in(preview: &Preview<'_>, area: Rect, theme: &Theme, buf: &mut Buffer) {
    match preview {
        Preview::Shot(title, shot) => {
            let inner = framed(title, area, theme, buf);
            draw_shot(shot, inner, buf);
        }
        Preview::Lines(title, lines) => draw_preview(lines, title, area, theme, buf),
        Preview::None => {}
    }
}

/// Row `y` of `area` blanked, for what is drawn under the boxes.
fn clear_row(area: Rect, y: u16, theme: &Theme, buf: &mut Buffer) {
    let row = Rect::new(area.x, y, area.width, 1);
    crate::text::clear(buf, row);
    buf.set_style(row, theme.plain());
}

/// The rows in the results' `inner`, the one on marked: the first drawn
/// and how many were, none when there is no room.
fn draw_rows(
    look: &Look<'_>,
    inner: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) -> Option<(usize, usize)> {
    if inner.height == 0 || inner.width == 0 {
        return None;
    }
    if look.rows.is_empty() {
        let at = match look.order {
            Order::Up => Rect::new(
                inner.x,
                inner.y + inner.height.saturating_sub(1),
                inner.width,
                1,
            ),
            Order::Down => inner,
        };
        list::line(" nothing matches", at, theme.dim(), buf);
        return Some((0, 0));
    }
    let height = usize::from(inner.height).max(1);
    let start = (look.on + 1).saturating_sub(height);
    let chips = list::chip_width(look.rows);
    for (index, row) in look.rows.iter().enumerate().skip(start).take(height) {
        let shown = crate::text::cells(index - start);
        let y = match look.order {
            Order::Up => inner.y + inner.height - 1 - shown,
            Order::Down => inner.y + shown,
        };
        let line = Rect::new(inner.x, y, inner.width, 1);
        let selected = index == look.on;
        list::draw_chipped(
            std::slice::from_ref(row),
            selected.then_some(0),
            line,
            theme,
            buf,
            chips,
        );
        if selected {
            crate::text::put(buf, inner.x, y, ">", 1, theme.selected_row());
        }
    }
    Some((start, look.rows.len().saturating_sub(start).min(height)))
}

/// The tabs' line at row `y` of `area`, `Panes | Output | History |`,
/// tab `on` highlighted.
fn tab_line(tabs: &[String], on: usize, area: Rect, y: u16, theme: &Theme, buf: &mut Buffer) {
    let mut x = area.x + 1;
    for (at, name) in tabs.iter().enumerate() {
        let label = format!(" {name} ");
        let style = if at == on {
            Theme::chip(theme.focused)
        } else {
            theme.plain()
        };
        let wide = crate::text::cells(crate::text::width(&label));
        if x + wide >= area.x + area.width {
            break;
        }
        crate::text::put(buf, x, y, &label, usize::from(wide), style);
        x += wide;
        crate::text::put(buf, x, y, "|", 1, theme.dim());
        x += 1;
    }
}

/// The preview of the row on, titled `title`, in `area`: its own line
/// highlighted across.
fn draw_preview(preview: &[String], title: &str, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let inner = framed(title, area, theme, buf);
    for (row, line) in preview.iter().take(usize::from(inner.height)).enumerate() {
        // The row's own line, highlighted across.
        let (text, style) = match line.strip_prefix("▶ ") {
            Some(text) => (text, theme.plain().bg(theme.tabs)),
            None => (line.strip_prefix("  ").unwrap_or(line), theme.plain()),
        };
        let y = inner.y + crate::text::cells(row);
        if style != theme.plain() {
            buf.set_style(Rect::new(inner.x, y, inner.width, 1), style);
        }
        crate::text::put(buf, inner.x, y, text, usize::from(inner.width), style);
    }
}

/// A pane as it drew itself (`shot`), in `inner`: its rows from the top,
/// its blank rows at the end left off; the last of them where they are
/// more than fit (a terminal's prompt is at its bottom), cut at the right.
pub(crate) fn draw_shot(shot: &Buffer, inner: Rect, buf: &mut Buffer) {
    let area = shot.area;
    let blank = |y: u16| {
        (area.x..area.x + area.width).all(|x| {
            shot.cell((x, y)).is_none_or(|cell| {
                cell.symbol().trim().is_empty() && cell.bg == ratatui::style::Color::Reset
            })
        })
    };
    let rows = (area.y..area.y + area.height)
        .rev()
        .find(|&y| !blank(y))
        .map_or(0, |y| y - area.y + 1);
    let skip = rows.saturating_sub(inner.height);
    for dy in 0..rows.min(inner.height) {
        for dx in 0..area.width.min(inner.width) {
            if let (Some(cell), Some(into)) = (
                shot.cell((area.x + dx, area.y + skip + dy)),
                buf.cell_mut((inner.x + dx, inner.y + dy)),
            ) {
                *into = cell.clone();
            }
        }
    }
}

/// Clears `area` and draws a box with square corners (its lines the theme's) there, `title`
/// centred on its top line, as search.nvim's; gives the inside.
fn framed(title: &str, area: Rect, theme: &Theme, buf: &mut Buffer) -> Rect {
    use ratatui::style::Modifier;
    use ratatui::text::Span;
    use ratatui::widgets::{Block, Widget as _};
    crate::text::clear(buf, area);
    let block = Block::bordered()
        .border_set(theme.lines())
        .border_style(Theme::coloured(theme.focused))
        .title(Span::styled(
            format!(" {title} "),
            Theme::coloured(theme.focused).add_modifier(Modifier::BOLD),
        ))
        .title_alignment(ratatui::layout::Alignment::Center)
        .style(theme.plain());
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}
