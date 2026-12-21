//! A timeline: a vertical time axis with cards hung on it.
//!
//! Time runs top to bottom down a gutter on the left, `▲` at its top and
//! `▼` at its foot, labels down it: the date where the day changes, the
//! time under it. To the right, cards, a lane a source (stories, events,
//! tracks): a source's entries of one bucket of time (an hour, a day, a
//! week or a month, as zoomed) together; an entry with an end a card of
//! its own, spanning the buckets it covers. A card's shape follows what
//! it holds: one entry a thin line, one column a list, several a table,
//! lines between its columns; titled with its source and how many.
//!
//! [`Timeline`] is the model: pure, its times Unix seconds, tested
//! without a terminal or a clock. [`Timeline::layout`] places it in an
//! area; [`TimelineView`] draws it in ctm's theme.
//!
//! The axis is laid bucket by bucket from the one at the top: a bucket
//! is as tall as the tallest card starting in it (one line when it has
//! none), so a card always sits beside its time's label.
//!
//! ```
//! use i3tui_tiles::Theme;
//! use imux_widgets::timeline::{Entry, Source, Timeline, TimelineView};
//! use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
//!
//! let day = 86_400;
//! let mut timeline = Timeline::new();
//! timeline.set_sources(vec![Source {
//!     name: "stories".to_owned(),
//!     columns: vec!["title".to_owned()],
//!     entries: vec![
//!         Entry::at("a", 10 * day, vec!["Port deal".to_owned()]),
//!         Entry::at("b", 12 * day, vec!["Strike".to_owned()]),
//!     ],
//! }]);
//! let theme = Theme::default();
//! let mut buf = Buffer::empty(Rect::new(0, 0, 50, 16));
//! TimelineView::new(&timeline, &theme).render(buf.area, &mut buf);
//! let text: String = buf.content().iter().map(|cell| cell.symbol()).collect();
//! assert!(text.contains("Port deal") && text.contains("1970-01-11"));
//! ```

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Widget};
use unicode_width::UnicodeWidthStr;

use i3tui_tiles::Theme;

use i3tui_tiles::time::{DAY, Step, clock_text, date_text};

/// The gutter's width: a label's (`2026-11-28`) and the axis line.
pub const GUTTER: u16 = 12;

/// The most lanes laid side by side; more overlapping go in the last.
pub const LANES: usize = 3;

/// The most rows a card shows; more are counted on its last line.
pub const ROWS: usize = 8;

/// One entry: what it is (its key, to open it), when (a moment, or from
/// its start to its end), and its cells, one a column of its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its key.
    pub key: String,
    /// When it starts (Unix seconds).
    pub start: i64,
    /// When it ends, for one that spans time.
    pub end: Option<i64>,
    /// Its cells, in its source's columns' order.
    pub cells: Vec<String>,
}

impl Entry {
    /// An entry `key` at the moment `start`.
    #[must_use]
    pub fn at(key: impl Into<String>, start: i64, cells: Vec<String>) -> Self {
        Self {
            key: key.into(),
            start,
            end: None,
            cells,
        }
    }

    /// An entry `key` from `start` to `end`.
    #[must_use]
    pub fn span(key: impl Into<String>, start: i64, end: i64, cells: Vec<String>) -> Self {
        Self {
            key: key.into(),
            start,
            end: Some(end.max(start)),
            cells,
        }
    }
}

/// A source of entries: its name (a card's title says it), its columns'
/// headings, its entries. Each source has a lane of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    /// Its name: `stories`.
    pub name: String,
    /// Its columns' headings.
    pub columns: Vec<String>,
    /// Its entries.
    pub entries: Vec<Entry>,
}

/// A card: its source, the entries it shows, and the time it covers
/// (local seconds, bucket starts: from `first` to the bucket starting
/// `last`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// Its source, by its place.
    pub source: usize,
    /// The bucket it starts in.
    pub first: i64,
    /// The bucket it ends in (`first` for a moment's card).
    pub last: i64,
    /// Its entries, by their place in its source's.
    pub entries: Vec<usize>,
}

/// A card's shape, by what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One entry: a thin box of one line, its cells in a row.
    Line,
    /// Rows of one column: a list, no headings.
    List,
    /// Rows of several columns: a table, headings and lines between.
    Table,
}

/// A card placed: which, and its area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    /// The card, by its place in [`Timeline::cards`].
    pub card: usize,
    /// Its area.
    pub area: Rect,
}

/// A label on the axis, at its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// Its line.
    pub y: u16,
    /// Its text.
    pub text: String,
    /// Whether it is a date (else a time under one).
    pub date: bool,
}

/// The timeline laid out in an area.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    /// The cards in sight.
    pub cards: Vec<Placed>,
    /// The axis's labels.
    pub labels: Vec<Label>,
    /// The lines lit by the range set, if any is in sight.
    pub lit: Option<(u16, u16)>,
}

/// A timeline's model: its sources, where it is scrolled to, its zoom,
/// and the card (and the row in it) the cursor is on.
#[derive(Debug, Clone, Default)]
pub struct Timeline {
    sources: Vec<Source>,
    cards: Vec<Card>,
    step: Step,
    /// The bucket at the top of the view.
    top: i64,
    /// The card the cursor is on.
    card: usize,
    /// The row inside it, while the cursor is in it.
    row: Option<usize>,
    /// The zone's offset from UTC, in seconds: what local time is.
    offset: i64,
    /// A range set ([`Timeline::set_range`]), lit on the axis.
    range: Option<(i64, i64)>,
}

impl Timeline {
    /// No sources yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Its sources.
    #[must_use]
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// Its sources, the cursor kept on the card holding the same entry;
    /// at the first card's time when it had none.
    pub fn set_sources(&mut self, sources: Vec<Source>) {
        let kept = self.selected().map(|entry| entry.key.clone());
        let fresh = self.sources.iter().all(|source| source.entries.is_empty());
        self.sources = sources;
        self.cards = self.group();
        self.card = kept
            .and_then(|key| {
                self.cards.iter().position(|card| {
                    card.entries
                        .iter()
                        .any(|at| self.sources[card.source].entries[*at].key == key)
                })
            })
            .unwrap_or(0)
            .min(self.cards.len().saturating_sub(1));
        if fresh && let Some(card) = self.cards.first() {
            self.top = card.first;
        }
        if self.row.is_some() {
            self.row = Some(0);
        }
    }

    /// The zone's offset from UTC, in seconds.
    pub fn set_offset(&mut self, offset: i64) {
        if self.offset != offset {
            self.offset = offset;
            self.cards = self.group();
        }
    }

    /// The range lit on the axis (Unix seconds), or none.
    pub const fn set_range(&mut self, range: Option<(i64, i64)>) {
        self.range = range;
    }

    /// Its zoom.
    #[must_use]
    pub const fn step(&self) -> Step {
        self.step
    }

    /// Its cards, in time order, a source's before the next's at a time.
    #[must_use]
    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    /// The card the cursor is on.
    #[must_use]
    pub const fn card(&self) -> usize {
        self.card
    }

    /// The row inside the card the cursor is in, if it is in one.
    #[must_use]
    pub const fn row(&self) -> Option<usize> {
        self.row
    }

    /// The source of the card the cursor is on, by its place.
    #[must_use]
    pub fn selected_source(&self) -> Option<usize> {
        self.cards.get(self.card).map(|card| card.source)
    }

    /// The entry the cursor is on: the card's row inside it, else the
    /// card's first.
    #[must_use]
    pub fn selected(&self) -> Option<&Entry> {
        let card = self.cards.get(self.card)?;
        let at = card.entries.get(self.row.unwrap_or(0))?;
        self.sources.get(card.source)?.entries.get(*at)
    }

    /// The entries grouped into cards: a moment's by its source and
    /// bucket, a span's its own; in time order.
    fn group(&self) -> Vec<Card> {
        let mut cards: Vec<Card> = Vec::new();
        for (source, of) in self.sources.iter().enumerate() {
            let mut order: Vec<usize> = (0..of.entries.len()).collect();
            order.sort_by_key(|at| of.entries[*at].start);
            for at in order {
                let entry = &of.entries[at];
                let first = self.step.floor(entry.start + self.offset);
                if let Some(end) = entry.end {
                    cards.push(Card {
                        source,
                        first,
                        last: self.step.floor(end + self.offset).max(first),
                        entries: vec![at],
                    });
                    continue;
                }
                let moment = cards.iter_mut().find(|card| {
                    card.source == source
                        && card.first == first
                        && of.entries[card.entries[0]].end.is_none()
                });
                match moment {
                    Some(card) => card.entries.push(at),
                    None => cards.push(Card {
                        source,
                        first,
                        last: first,
                        entries: vec![at],
                    }),
                }
            }
        }
        cards.sort_by_key(|card| (card.first, card.source, card.last));
        cards
    }

    /// Zoomed one step finer (`finer`) or coarser: whether it changed.
    pub fn zoom(&mut self, finer: bool) -> bool {
        let Some(step) = self.step.zoomed(finer) else {
            return false;
        };
        let at = self.cards.get(self.card).map(|card| card.first);
        self.step = step;
        self.cards = self.group();
        // The cursor's card in sight at the top, as near as it was.
        if let Some(at) = at {
            self.top = step.floor(at);
            self.card = self
                .cards
                .iter()
                .position(|card| card.first >= self.top)
                .unwrap_or(0);
        } else {
            self.top = step.floor(self.top);
        }
        self.row = None;
        true
    }

    /// Scrolled `steps` buckets later (or earlier, negative).
    pub fn scroll(&mut self, steps: i64) {
        for _ in 0..steps.unsigned_abs() {
            self.top = if steps > 0 {
                self.step.next(self.top)
            } else {
                self.step.previous(self.top)
            };
        }
    }

    /// The top at the bucket of `time` (Unix seconds), the cursor on the
    /// first card from there.
    pub fn go_to(&mut self, time: i64) {
        self.top = self.step.floor(time + self.offset);
        if let Some(card) = self.cards.iter().position(|card| card.last >= self.top) {
            self.card = card;
            self.row = None;
        }
    }

    /// The cursor to the next card (or the one before): whether there
    /// was one; the top brought to it when it is above.
    pub fn next_card(&mut self, forward: bool) -> bool {
        let next = if forward {
            Some(self.card + 1).filter(|next| *next < self.cards.len())
        } else {
            self.card.checked_sub(1)
        };
        let Some(next) = next else {
            return false;
        };
        self.card = next;
        self.row = None;
        if self.cards[next].first < self.top {
            self.top = self.cards[next].first;
        }
        true
    }

    /// Into the cursor's card, on its first row: whether there is one.
    pub fn enter(&mut self) -> bool {
        if self.cards.get(self.card).is_none() {
            return false;
        }
        self.row = Some(0);
        true
    }

    /// Out of the card the cursor is in: whether it was in one.
    pub const fn leave(&mut self) -> bool {
        self.row.take().is_some()
    }

    /// The cursor a row on (or back) inside its card: whether it moved.
    pub fn step_row(&mut self, forward: bool) -> bool {
        let (Some(row), Some(card)) = (self.row, self.cards.get(self.card)) else {
            return false;
        };
        let shown = card.entries.len().min(ROWS);
        let next = if forward {
            Some(row + 1).filter(|next| *next < shown)
        } else {
            row.checked_sub(1)
        };
        next.is_some_and(|next| {
            self.row = Some(next);
            true
        })
    }

    /// Card `card`'s shape: a line for one entry, a list for one column,
    /// else a table.
    #[must_use]
    pub fn shape(&self, card: &Card) -> Shape {
        if card.entries.len() == 1 {
            Shape::Line
        } else if self.sources[card.source].columns.len() <= 1 {
            Shape::List
        } else {
            Shape::Table
        }
    }

    /// The lines card `card` takes, its border in: a line's one; a list's
    /// rows (at most [`ROWS`], one more saying how many are left out); a
    /// table's its headings too.
    fn card_height(&self, card: &Card) -> u16 {
        let rows = card.entries.len().min(ROWS) + usize::from(card.entries.len() > ROWS);
        let inside = match self.shape(card) {
            Shape::Line => 1,
            Shape::List => rows,
            Shape::Table => rows + 1,
        };
        u16::try_from(inside + 2).unwrap_or(u16::MAX)
    }

    /// The width card `card` wants, its border in.
    fn card_width(&self, card: &Card) -> u16 {
        let inner = match self.shape(card) {
            Shape::Line => self.line_text(card).width(),
            Shape::List | Shape::Table => {
                let widths = self.widths(card);
                let cells = widths.iter().sum::<usize>() + widths.len().saturating_sub(1) * 3;
                cells.max(self.title(card).width() + 2)
            }
        };
        u16::try_from(inner + 2).unwrap_or(u16::MAX)
    }

    /// A line card's text: its entry's cells, ` · ` between.
    fn line_text(&self, card: &Card) -> String {
        let source = &self.sources[card.source];
        card.entries
            .first()
            .and_then(|at| source.entries.get(*at))
            .map(|entry| {
                entry
                    .cells
                    .iter()
                    .filter(|cell| !cell.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .unwrap_or_default()
    }

    /// A card's title, on its top edge: its source and how many it holds.
    fn title(&self, card: &Card) -> String {
        format!(
            " {} · {} ",
            self.sources[card.source].name,
            card.entries.len()
        )
    }

    /// Each column's widest in card `card`: its heading (a table's) or a
    /// cell.
    fn widths(&self, card: &Card) -> Vec<usize> {
        let source = &self.sources[card.source];
        let headed = self.shape(card) == Shape::Table;
        source
            .columns
            .iter()
            .enumerate()
            .map(|(column, heading)| {
                card.entries
                    .iter()
                    .take(ROWS)
                    .filter_map(|at| source.entries[*at].cells.get(column))
                    .map(|cell| cell.width())
                    .chain(headed.then(|| heading.width()))
                    .max()
                    .unwrap_or(0)
            })
            .collect()
    }

    /// Lays it out in `area`: the buckets from the top one down, each as
    /// tall as its tallest card starting there; a lane a source, side by
    /// side, a source's overlapping cards splitting its lane; the labels
    /// in the gutter.
    #[must_use]
    pub fn layout(&self, area: Rect) -> Layout {
        let mut out = Layout::default();
        if area.width <= GUTTER || area.height < 3 {
            return out;
        }
        // The axis between the arrows.
        let (first_line, last_line) = (area.y + 1, area.bottom().saturating_sub(1));
        // Each source's lane: its share of the room, by the widest card it
        // wants, at least a fair share's half.
        let room = area.width - GUTTER;
        let lanes = self.lanes(room);
        // Each source's sub-lanes' bottoms so far, and the cards placed.
        let mut bottoms: Vec<Vec<u16>> = vec![Vec::new(); self.sources.len()];
        let mut placing: Vec<(usize, u16, usize, u16)> = Vec::new();
        let mut bucket = self.top;
        let mut y = first_line;
        let mut last_day: Option<i64> = None;
        let mut bucket_lines: Vec<(i64, u16)> = Vec::new();
        while y < last_line {
            bucket_lines.push((bucket, y));
            let mut tallest = 1u16;
            for at in (0..self.cards.len()).filter(|at| self.cards[*at].first == bucket) {
                let card = &self.cards[at];
                let height = self.card_height(card);
                let subs = &mut bottoms[card.source];
                let sub = subs
                    .iter()
                    .position(|bottom| *bottom <= y)
                    .unwrap_or(subs.len())
                    .min(LANES - 1);
                if sub == subs.len() {
                    subs.push(0);
                }
                subs[sub] = y + height;
                placing.push((at, y, sub, height));
                if card.first == card.last {
                    tallest = tallest.max(height);
                }
            }
            self.label(&mut out.labels, bucket, y, tallest, &mut last_day);
            // A bucket with no card starting is one line; the next starts
            // under the tallest moment's card that started in it.
            y = y.saturating_add(if tallest > 1 { tallest + 1 } else { 1 });
            bucket = self.step.next(bucket);
        }
        let line_of = |time: i64| {
            bucket_lines
                .iter()
                .find(|(start, _)| *start >= time)
                .map_or(last_line, |(_, line)| *line)
        };
        for (at, top, sub, height) in placing {
            let card = &self.cards[at];
            // A span's card as tall as the buckets it spans.
            let height = if card.last > card.first {
                height.max(line_of(self.step.next(card.last)).saturating_sub(top))
            } else {
                height
            };
            let (x, wide) = lanes[card.source];
            let subs = u16::try_from(bottoms[card.source].len().max(1)).unwrap_or(1);
            let sub_wide = wide.saturating_sub(subs - 1) / subs;
            let sub = u16::try_from(sub).unwrap_or(0);
            let x = area.x + GUTTER + x + sub * (sub_wide + 1);
            let bottom = (top + height).min(last_line);
            out.cards.push(Placed {
                card: at,
                area: Rect::new(
                    x,
                    top,
                    self.card_width(card).min(sub_wide),
                    bottom.saturating_sub(top),
                ),
            });
        }
        out.lit = self.lit(&bucket_lines, last_line);
        out
    }

    /// Each source's lane in `room` cells: where it starts and its width,
    /// by the widest card it wants, the room shared out in proportion.
    fn lanes(&self, room: u16) -> Vec<(u16, u16)> {
        let count = self.sources.len().max(1);
        let wants: Vec<u32> = (0..self.sources.len())
            .map(|source| {
                self.cards
                    .iter()
                    .filter(|card| card.source == source)
                    .map(|card| u32::from(self.card_width(card)))
                    .max()
                    .unwrap_or(10)
                    .max(10)
            })
            .collect();
        let gaps = u16::try_from(count - 1).unwrap_or(0);
        let free = u32::from(room.saturating_sub(gaps));
        let total: u32 = wants.iter().sum::<u32>().max(1);
        let mut x = 0u16;
        wants
            .iter()
            .map(|want| {
                // Its want, when everything fits; else its share.
                let wide = if total <= free {
                    *want
                } else {
                    want * free / total
                };
                let wide = u16::try_from(wide).unwrap_or(u16::MAX);
                let lane = (x, wide);
                x = x.saturating_add(wide + 1);
                lane
            })
            .collect()
    }

    /// The label of the bucket starting `bucket`, at line `y`: the date
    /// where the day changes, the time under it at an hour's zoom.
    fn label(
        &self,
        labels: &mut Vec<Label>,
        bucket: i64,
        y: u16,
        tall: u16,
        last_day: &mut Option<i64>,
    ) {
        let day = bucket.div_euclid(DAY);
        if *last_day != Some(day) || self.step != Step::Hour {
            labels.push(Label {
                y,
                text: date_text(bucket),
                date: true,
            });
            *last_day = Some(day);
            if self.step == Step::Hour && tall > 1 {
                labels.push(Label {
                    y: y + 1,
                    text: clock_text(bucket),
                    date: false,
                });
            }
        } else {
            labels.push(Label {
                y,
                text: clock_text(bucket),
                date: false,
            });
        }
    }

    /// The lines the range set takes on the axis, where it is in sight.
    fn lit(&self, bucket_lines: &[(i64, u16)], last_line: u16) -> Option<(u16, u16)> {
        let (from, to) = self.range?;
        let (from, to) = (from + self.offset, to + self.offset);
        let lit: Vec<u16> = bucket_lines
            .iter()
            .filter(|(start, _)| *start < to && self.step.next(*start) > from)
            .map(|(_, line)| *line)
            .collect();
        let (first, last) = (lit.first()?, lit.last()?);
        let end = bucket_lines
            .iter()
            .find(|(_, line)| line > last)
            .map_or(last_line, |(_, line)| *line);
        Some((*first, end))
    }

    /// Whether `x`, `y` in `area` is the `▲` (`Some(false)`: earlier) or
    /// the `▼` (`Some(true)`: later).
    #[must_use]
    pub fn arrow_at(area: Rect, x: u16, y: u16) -> Option<bool> {
        let gutter = x >= area.x && x < area.x + GUTTER;
        if !gutter {
            return None;
        }
        if y == area.y {
            Some(false)
        } else if y + 1 == area.bottom() {
            Some(true)
        } else {
            None
        }
    }
}

/// A [`Timeline`] drawn in ctm's theme: the gutter, its arrows, labels and
/// axis line, then the cards, the cursor's in the accent.
#[derive(Debug, Clone, Copy)]
pub struct TimelineView<'a> {
    timeline: &'a Timeline,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> TimelineView<'a> {
    /// `timeline` drawn in `theme`, its cursor shown.
    #[must_use]
    pub const fn new(timeline: &'a Timeline, theme: &'a Theme) -> Self {
        Self {
            timeline,
            theme,
            focused: true,
        }
    }

    /// Its cursor shown in the accent (`focused`), else muted.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for TimelineView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let timeline = self.timeline;
        let theme = self.theme;
        let layout = timeline.layout(area);
        if area.width <= GUTTER || area.height < 3 {
            return;
        }
        let axis_x = area.x + GUTTER - 2;
        let muted = theme.dim();
        // The arrows, the axis line between them, the range lit on it.
        buf.set_string(axis_x, area.y, "▲", muted);
        buf.set_string(axis_x, area.bottom() - 1, "▼", muted);
        for y in area.y + 1..area.bottom() - 1 {
            buf.set_string(axis_x, y, "│", muted);
        }
        if let Some((from, to)) = layout.lit {
            for y in from..to.min(area.bottom() - 1) {
                buf.set_string(axis_x, y, "┃", Theme::coloured(theme.scope));
            }
        }
        for label in &layout.labels {
            let style = if label.date {
                Style::default().fg(theme.text.colour())
            } else {
                muted
            };
            let room = usize::from(GUTTER - 2);
            let text = if label.date {
                label.text.clone()
            } else {
                format!("{:>room$}", label.text)
            };
            buf.set_stringn(area.x, label.y, text, room, style);
        }
        for placed in &layout.cards {
            draw_card(timeline, placed, self.focused, theme, buf);
        }
    }
}

/// Draws one card: its border (the cursor's in the accent) and title, and
/// what its shape shows: a line's cells, a list's rows, a table's
/// headings and rows, lines between its columns; the cursor's row
/// reversed when it is inside.
fn draw_card(timeline: &Timeline, placed: &Placed, focused: bool, theme: &Theme, buf: &mut Buffer) {
    let Some(card) = timeline.cards.get(placed.card) else {
        return;
    };
    if placed.area.height < 3 || placed.area.width < 3 {
        return;
    }
    let on = placed.card == timeline.card;
    let colour = match (on, focused) {
        (true, true) => theme.focused.colour(),
        (true, false) => theme.muted.colour(),
        (false, _) => theme.unfocused.colour(),
    };
    let shape = timeline.shape(card);
    let mut block = Block::bordered()
        .border_type(if on {
            BorderType::Thick
        } else {
            BorderType::Plain
        })
        .border_style(Theme::coloured(colour));
    if shape != Shape::Line {
        block = block.title(Span::styled(timeline.title(card), theme.dim()));
    }
    let inner = block.inner(placed.area);
    block.render(placed.area, buf);
    if inner.height == 0 {
        return;
    }
    let room = usize::from(inner.width);
    let text = Style::default().fg(theme.text.colour());
    if shape == Shape::Line {
        let style = if on && timeline.row.is_some() {
            text.add_modifier(Modifier::REVERSED)
        } else {
            text
        };
        buf.set_stringn(inner.x, inner.y, timeline.line_text(card), room, style);
        return;
    }
    let source = &timeline.sources[card.source];
    let widths = timeline.widths(card);
    let line = |cells: &[String]| -> String {
        cells
            .iter()
            .zip(&widths)
            .map(|(cell, wide)| format!("{cell:<wide$}"))
            .collect::<Vec<_>>()
            .join(" │ ")
    };
    let mut y = inner.y;
    if shape == Shape::Table {
        let heading = Style::default()
            .fg(theme.heading.colour())
            .add_modifier(Modifier::BOLD);
        let headings: Vec<String> = source
            .columns
            .iter()
            .map(|heading| heading.to_uppercase())
            .collect();
        buf.set_stringn(inner.x, y, line(&headings), room, heading);
        y += 1;
    }
    for (at, entry) in card.entries.iter().take(ROWS).enumerate() {
        if y >= inner.bottom() {
            return;
        }
        let style = if on && timeline.row == Some(at) {
            text.add_modifier(Modifier::REVERSED)
        } else {
            text
        };
        buf.set_stringn(inner.x, y, line(&source.entries[*entry].cells), room, style);
        y += 1;
    }
    let left = card.entries.len().saturating_sub(ROWS);
    if left > 0 && y < inner.bottom() {
        buf.set_stringn(inner.x, y, format!("+{left} more"), room, theme.dim());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i3tui_tiles::time::HOUR;

    fn row(key: &str, day: i64, title: &str) -> Entry {
        Entry::at(key, day * DAY + 9 * HOUR, vec![title.to_owned()])
    }

    fn source(name: &str, columns: &[&str], entries: Vec<Entry>) -> Source {
        Source {
            name: name.to_owned(),
            columns: columns.iter().map(|column| (*column).to_owned()).collect(),
            entries,
        }
    }

    fn timeline() -> Timeline {
        let mut timeline = Timeline::new();
        timeline.set_sources(vec![source(
            "stories",
            &["title"],
            vec![
                row("a", 10, "Port deal"),
                row("b", 10, "Strike"),
                row("c", 12, "Talks"),
            ],
        )]);
        timeline
    }

    fn screen(timeline: &Timeline, width: u16, height: u16) -> Vec<String> {
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, width, height));
        TimelineView::new(timeline, &theme).render(buf.area, &mut buf);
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
    fn a_day_s_entries_are_one_card_a_span_its_own() {
        let mut timeline = timeline();
        assert_eq!(timeline.cards().len(), 2, "the 10th's two, the 12th's");
        assert_eq!(timeline.cards()[0].entries.len(), 2);
        timeline.set_sources(vec![source(
            "stories",
            &["title"],
            vec![
                row("a", 10, "Port deal"),
                Entry::span("t", 10 * DAY, 13 * DAY, vec!["Strike".to_owned()]),
            ],
        )]);
        assert_eq!(timeline.cards().len(), 2, "the span is its own card");
        // Zoomed out to weeks: the 11th (a Sunday) and the 13th of
        // January 1970 are two; to months, one.
        let mut timeline = self::timeline();
        assert!(timeline.zoom(false));
        assert_eq!(timeline.step(), Step::Week);
        assert_eq!(timeline.cards().len(), 2);
        assert!(timeline.zoom(false));
        assert_eq!(timeline.cards().len(), 1);
    }

    #[test]
    fn a_card_s_shape_follows_what_it_holds() {
        let mut timeline = Timeline::new();
        timeline.set_sources(vec![
            source(
                "stories",
                &["title"],
                vec![row("a", 10, "Port deal"), row("b", 10, "Strike")],
            ),
            source(
                "people",
                &["name", "title"],
                vec![
                    Entry::at("p", 10 * DAY, vec!["Ada".to_owned(), "Minister".to_owned()]),
                    Entry::at("q", 10 * DAY, vec!["Bo".to_owned(), "Director".to_owned()]),
                ],
            ),
            source("alerts", &["what"], vec![row("x", 10, "Port closed")]),
        ]);
        let shapes: Vec<Shape> = timeline
            .cards()
            .iter()
            .map(|card| timeline.shape(card))
            .collect();
        assert_eq!(shapes, [Shape::List, Shape::Table, Shape::Line]);
        let text = screen(&timeline, 100, 14).join("\n");
        assert!(
            text.contains("stories · 2") && text.contains("people · 2"),
            "{text}"
        );
        assert!(
            text.contains("Ada  │ Minister"),
            "a table's columns: {text}"
        );
        assert!(!text.contains("alerts · 1"), "a line has no title: {text}");
        assert!(text.contains("Port closed"), "{text}");
    }

    #[test]
    fn sources_sit_side_by_side_at_the_same_time() {
        let mut timeline = Timeline::new();
        timeline.set_sources(vec![
            source("stories", &["title"], vec![row("a", 10, "Port deal")]),
            source("events", &["what"], vec![row("e", 10, "Strike")]),
        ]);
        let layout = timeline.layout(Rect::new(0, 0, 80, 20));
        let (one, two) = (layout.cards[0].area, layout.cards[1].area);
        assert_eq!(one.y, two.y, "the same time, the same line");
        assert!(two.x > one.right(), "beside it: {layout:?}");
    }

    #[test]
    fn cards_hang_by_their_time_and_labels_say_when() {
        let timeline = timeline();
        let shown = screen(&timeline, 50, 16);
        let text = shown.join("\n");
        assert!(shown[0].contains('▲') && shown[15].contains('▼'), "{text}");
        assert!(
            text.contains("1970-01-11") && text.contains("1970-01-13"),
            "{text}"
        );
        let line_of = |needle: &str| shown.iter().position(|line| line.contains(needle));
        assert!(line_of("Port deal") > line_of("1970-01-11"), "{text}");
        assert!(line_of("Talks") >= line_of("1970-01-13"), "{text}");
        assert!(line_of("Strike") < line_of("Talks"), "{text}");
    }

    #[test]
    fn a_source_s_overlapping_cards_split_its_lane() {
        let mut timeline = Timeline::new();
        timeline.set_sources(vec![source(
            "events",
            &["what"],
            vec![
                Entry::span("x", 10 * DAY, 14 * DAY, vec!["Strike".to_owned()]),
                row("a", 11, "Port deal"),
            ],
        )]);
        let layout = timeline.layout(Rect::new(0, 0, 60, 30));
        assert_eq!(layout.cards.len(), 2);
        let (first, second) = (layout.cards[0].area, layout.cards[1].area);
        assert!(second.x > first.x, "{layout:?}");
        assert!(
            second.y < first.bottom(),
            "they overlap in time: {layout:?}"
        );
    }

    #[test]
    fn the_cursor_goes_card_to_card_and_into_one_s_rows() {
        let mut timeline = timeline();
        assert_eq!(
            timeline.selected().map(|entry| entry.key.as_str()),
            Some("a")
        );
        assert!(timeline.enter());
        assert!(timeline.step_row(true));
        assert_eq!(
            timeline.selected().map(|entry| entry.key.as_str()),
            Some("b")
        );
        assert!(!timeline.step_row(true), "its last row");
        assert!(timeline.leave());
        assert!(timeline.next_card(true));
        assert_eq!(
            timeline.selected().map(|entry| entry.key.as_str()),
            Some("c")
        );
        assert_eq!(timeline.selected_source(), Some(0));
        assert!(!timeline.next_card(true));
    }

    #[test]
    fn scrolling_moves_the_top_a_bucket_and_the_arrows_are_hit() {
        let mut timeline = timeline();
        let before = timeline.layout(Rect::new(0, 0, 50, 16)).labels[0]
            .text
            .clone();
        timeline.scroll(1);
        let after = timeline.layout(Rect::new(0, 0, 50, 16)).labels[0]
            .text
            .clone();
        assert_eq!(
            (before.as_str(), after.as_str()),
            ("1970-01-11", "1970-01-12")
        );
        let area = Rect::new(0, 0, 50, 16);
        assert_eq!(Timeline::arrow_at(area, 2, 0), Some(false));
        assert_eq!(Timeline::arrow_at(area, 2, 15), Some(true));
        assert_eq!(Timeline::arrow_at(area, 30, 0), None);
    }

    #[test]
    fn a_range_set_is_lit_on_the_axis() {
        let mut timeline = timeline();
        timeline.set_range(Some((10 * DAY, 11 * DAY)));
        let layout = timeline.layout(Rect::new(0, 0, 50, 16));
        let lit = layout.lit.unwrap_or_default();
        assert!(lit.1 > lit.0, "{layout:?}");
        assert_eq!(lit.0, 1, "from the 10th, the top bucket");
    }
}
