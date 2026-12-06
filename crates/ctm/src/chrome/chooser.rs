//! The chooser: a screen-wide searchable list whose rows a component's
//! source gives ([`ChooserSource`]), opened by
//! [`crate::Outcome::Choose`].
//!
//! Its keys are the same in every chooser: every printable key types
//! into its search; ↑ / ↓ (or Ctrl+p / Ctrl+n) move; Enter picks; Esc
//! leaves; Tab ticks a row where the source picks several; Ctrl+a is the
//! source's "add" (from the search), Ctrl+t its "more"; a source without
//! them ignores them. What a pick, an add or a more comes to is a
//! command: one of ctm's, or the host's.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::{Flow, Input, Overlay, typing_nav};

use crate::app::App;
use crate::component::{Choice, ChooserSource, Outcome};
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::Manager;
use crate::theme::Theme;

/// The chooser over a source.
pub(crate) struct Chooser<A: App> {
    source: Box<dyn ChooserSource<A>>,
    query: Input,
    on: usize,
    /// The ids ticked, where the source picks several.
    ticked: Vec<String>,
    /// Where its rows were drawn and the first of them shown: what a
    /// click picks.
    listed: Option<(Rect, usize)>,
    /// Whether they were drawn from the bottom up (search.nvim's, the best
    /// by the prompt), or down from the top (a dropdown's).
    bottom_up: bool,
    /// The source's tab searched, of its tabs.
    tab: usize,
}

impl<A: App> Chooser<A> {
    /// How many rows the dropdown shows at most.
    const DROP: u16 = 8;

    /// The chooser over `source`, its ticks the source's current picks.
    pub(crate) fn new(mut source: Box<dyn ChooserSource<A>>) -> Self {
        let ticked = source
            .rows("")
            .into_iter()
            .filter(|choice| choice.ticked)
            .map(|choice| choice.id)
            .collect();
        Self {
            source,
            query: Input::default(),
            on: 0,
            ticked,
            listed: None,
            bottom_up: false,
            tab: 0,
        }
    }

    /// Draws `rows` in `inner` from the bottom up, the best by the prompt,
    /// the one on marked `>`.
    fn draw_results(&mut self, rows: &[Row], inner: Rect, theme: &Theme, buf: &mut Buffer) {
        if rows.is_empty() {
            list::line(" nothing matches", inner, theme.dim(), buf);
            self.listed = None;
        } else {
            let height = usize::from(inner.height).max(1);
            let start = (self.on + 1).saturating_sub(height);
            for (index, row) in rows.iter().enumerate().skip(start).take(height) {
                let y = inner.y + inner.height - 1 - crate::text::cells(index - start);
                let line = Rect::new(inner.x, y, inner.width, 1);
                let selected = index == self.on;
                list::draw(
                    std::slice::from_ref(row),
                    selected.then_some(0),
                    line,
                    theme,
                    buf,
                );
                if selected {
                    crate::text::put(buf, inner.x, y, ">", 1, Theme::chip(theme.focused));
                }
            }
            self.listed = Some((inner, start));
            self.bottom_up = true;
        }
    }

    /// `choices` as rows: ticked or not where it picks several, the
    /// letters the search matched coloured.
    fn labelled(&self, choices: &[Choice]) -> Vec<Row> {
        let several = self.source.several();
        let query = self.query.text.trim().to_owned();
        choices
            .iter()
            .map(|choice| {
                let tick = if !several {
                    ""
                } else if self.ticked.contains(&choice.id) {
                    "[x] "
                } else {
                    "[ ] "
                };
                let label = format!("{tick}{}", choice.label);
                // The letters the search matched, coloured.
                let hits =
                    super::fuzzy::fuzzy(&query, &label).map_or_else(Vec::new, |found| found.hits);
                Row {
                    label,
                    hits,
                    note: choice.note.clone(),
                }
            })
            .collect()
    }

    /// Whether the row on is a pane, shown as it draws.
    fn shows_pane(&mut self, choices: &[Choice]) -> bool {
        choices
            .get(self.on)
            .is_some_and(|choice| self.source.preview_pane(&choice.id).is_some())
    }

    /// The rows for what is typed now.
    fn rows(&mut self) -> Vec<Choice> {
        self.source.rows(&self.query.text)
    }

    /// Whether the dropdown offers `+ add …` below its `count` rows.
    fn offers_add(&self) -> bool {
        self.source.anchor().is_some()
            && self.source.can_create()
            && !self.query.text.trim().is_empty()
    }

    /// Whether the selection is on the `+ add …` row.
    fn on_add(&self, count: usize) -> bool {
        self.offers_add() && self.on == count
    }

    /// The dropdown at `cell`: what is typed in the cell, the rows under
    /// it (above when there is no room below), as wide as the column
    /// within 24 to 40 cells, eight rows at most.
    fn draw_dropdown(
        &mut self,
        cell: Rect,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Position {
        let several = self.source.several();
        let mut rows: Vec<Row> = self
            .rows()
            .into_iter()
            .map(|choice| {
                let tick = if several && self.ticked.contains(&choice.id) {
                    "✓ "
                } else if several {
                    "  "
                } else {
                    ""
                };
                Row::new(format!("{tick}{}", choice.label), choice.note)
            })
            .collect();
        let count = rows.len();
        if self.offers_add() {
            rows.push(Row::new(
                format!("+ add “{}”", self.query.text.trim()),
                String::new(),
            ));
        }
        if rows.is_empty() {
            rows.push(Row::new("nothing matches", String::new()));
        }
        self.on = self.on.min(rows.len().saturating_sub(1));
        let tiling = screen.tiling;
        let width = cell.width.clamp(24, 40).min(tiling.width);
        let shown = u16::try_from(rows.len())
            .unwrap_or(u16::MAX)
            .min(Self::DROP);
        let height = shown + 2;
        let room_below = (tiling.y + tiling.height).saturating_sub(cell.y + 1);
        let y = if room_below >= height {
            cell.y + 1
        } else {
            cell.y.saturating_sub(height).max(tiling.y)
        };
        let x = cell.x.min((tiling.x + tiling.width).saturating_sub(width));
        let area = Rect::new(x, y, width, height.min(tiling.height));
        crate::text::clear(buf, area);
        let block = ratatui::widgets::Block::bordered()
            .border_style(Theme::coloured(theme.focused))
            .style(theme.plain());
        let inner = block.inner(area);
        ratatui::widgets::Widget::render(block, area, buf);
        // The rows in view, the selection kept in it.
        let first = self.on.saturating_sub(usize::from(shown).saturating_sub(1));
        let view: Vec<Row> = rows
            .into_iter()
            .skip(first)
            .take(usize::from(shown))
            .collect();
        list::draw(&view, Some(self.on - first), inner, theme, buf);
        self.listed = Some((inner, first));
        self.bottom_up = false;
        if count == 0 && !self.offers_add() {
            list::line(" nothing matches", inner, theme.dim(), buf);
        }
        // What is typed, in the cell itself.
        crate::text::clear(buf, cell);
        buf.set_style(cell, theme.plain());
        let typed = crate::text::fit(&self.query.text, usize::from(cell.width));
        crate::text::put(
            buf,
            cell.x,
            cell.y,
            typed,
            usize::from(cell.width),
            theme.plain(),
        );
        let at = cell.x
            + crate::text::cells(crate::text::width(&self.query.text))
                .min(cell.width.saturating_sub(1));
        Position::new(at, cell.y)
    }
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
fn draw_shot(shot: &Buffer, inner: Rect, buf: &mut Buffer) {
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

/// Clears `area` and draws a box with rounded corners there, `title`
/// centred on its top line, as search.nvim's; gives the inside.
fn framed(title: &str, area: Rect, theme: &Theme, buf: &mut Buffer) -> Rect {
    use ratatui::style::Modifier;
    use ratatui::text::Span;
    use ratatui::widgets::{Block, BorderType, Widget as _};
    crate::text::clear(buf, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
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

/// What a command a source gave comes to: one of ctm's runs, any other
/// goes to the host.
fn run<A: App>(outcome: Outcome<A>, manager: &mut Manager<A>) -> Flow {
    match outcome {
        Outcome::Handled | Outcome::Ignored => Flow::Stay,
        Outcome::Run(command) => Flow::Run(command),
        other => {
            manager.follow_outcome(other);
            Flow::Close
        }
    }
}

impl<A: App> Overlay<A> for Chooser<A> {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let rows = self.rows();
        match (chord.key, chord.ctrl) {
            (Key::Esc, _) => return Flow::Close,
            // The dropdown's last row: add one named by what is typed.
            (Key::Enter, _) if self.on_add(rows.len()) => {
                let text = self.query.text.clone();
                let made = self.source.create(&text);
                return run(made, manager);
            }
            (Key::Enter, _) => {
                let picks = if self.source.several()
                    && !(self.ticked.is_empty() && self.source.row_when_none_ticked())
                {
                    self.ticked.clone()
                } else {
                    rows.get(self.on)
                        .map(|choice| vec![choice.id.clone()])
                        .unwrap_or_default()
                };
                if picks.is_empty() && !self.source.several() {
                    return Flow::Close;
                }
                let picked = self.source.pick(picks);
                return match run(picked, manager) {
                    Flow::Stay => Flow::Close,
                    flow => flow,
                };
            }
            // Tab and Shift+Tab: the next tab, the one before.
            (Key::Tab, false) if !self.source.several() && !self.source.tabs().is_empty() => {
                let count = self.source.tabs().len();
                self.tab = if chord.shift {
                    (self.tab + count - 1) % count
                } else {
                    (self.tab + 1) % count
                };
                self.source.set_tab(self.tab);
                self.on = 0;
                return Flow::Stay;
            }
            (Key::Tab, false) if self.source.several() => {
                if let Some(choice) = rows.get(self.on) {
                    if let Some(at) = self.ticked.iter().position(|id| *id == choice.id) {
                        self.ticked.remove(at);
                    } else {
                        self.ticked.push(choice.id.clone());
                    }
                }
                return Flow::Stay;
            }
            (Key::Char('a'), true) => {
                let text = self.query.text.clone();
                let made = self.source.create(&text);
                return run(made, manager);
            }
            (Key::Char('t'), true) => {
                let text = self.query.text.clone();
                let more = self.source.more(&text);
                return run(more, manager);
            }
            _ => {}
        }
        // Tab is a tick here, never a step. Drawn from the bottom up, up is
        // to the rows after this one.
        let nav = typing_nav(chord).map(|nav| match (self.bottom_up, nav) {
            (true, super::Nav::Step(n)) => super::Nav::Step(-n),
            (true, super::Nav::Half(n)) => super::Nav::Half(-n),
            (true, super::Nav::Page(n)) => super::Nav::Page(-n),
            (_, nav) => nav,
        });
        if chord.key != Key::Tab
            && let Some(on) = nav
                .and_then(|nav| nav.moved(self.on, rows.len() + usize::from(self.offers_add()), 10))
        {
            self.on = on;
        } else if self.query.key(chord) {
            self.on = 0;
        }
        Flow::Stay
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        if let Some(cell) = self.source.anchor() {
            return Some(self.draw_dropdown(cell, screen, theme, buf));
        }
        let several = self.source.several();
        let choices = self.rows();
        let rows = self.labelled(&choices);
        self.on = self.on.min(rows.len().saturating_sub(1));
        // As search.nvim draws it, floating in the middle: the results
        // (the best at the bottom), the prompt below them titled by the
        // tab, the tabs below that, and what the row holds beside them.
        let area = layout::floating(screen.whole());
        let tabs = self.source.tabs();
        let preview = choices
            .get(self.on)
            .map(|choice| choice.id.clone())
            .map(|id| self.source.preview(&id))
            .unwrap_or_default();
        let tab_rows = u16::from(!tabs.is_empty()) * 2;
        let boxes = Rect::new(
            area.x,
            area.y,
            area.width,
            area.height.saturating_sub(tab_rows),
        );
        let (left, right) = if !preview.is_empty() && area.width >= 56 {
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
        let results = Rect::new(left.x, left.y, left.width, left.height - prompt_high);
        let prompt = Rect::new(left.x, left.y + results.height, left.width, prompt_high);
        let inner = framed("Results", results, theme, buf);
        self.draw_results(&rows, inner, theme, buf);
        let title = tabs
            .get(self.tab)
            .cloned()
            .unwrap_or_else(|| self.source.title());
        let typed = framed(&title, prompt, theme, buf);
        let of = self.source.total().unwrap_or(rows.len());
        let count = format!("{} / {of} ", rows.len());
        let hint = if several { "Tab ticks" } else { "" };
        let room = Rect::new(
            typed.x,
            typed.y,
            typed
                .width
                .saturating_sub(crate::text::cells(crate::text::width(&count))),
            typed.height,
        );
        let cursor = list::input("> ", &self.query.text, hint, room, theme, buf);
        crate::text::put(
            buf,
            typed.x + room.width,
            typed.y,
            &count,
            usize::from(typed.width - room.width),
            theme.dim(),
        );
        if !tabs.is_empty() {
            tab_line(
                &tabs,
                self.tab,
                area,
                boxes.y + boxes.height + 1,
                theme,
                buf,
            );
        }
        if let Some(right) = right {
            let title = self.source.preview_title();
            match &manager.shot {
                Some(shot) if self.shows_pane(&choices) => {
                    let inner = framed(&title, right, theme, buf);
                    draw_shot(shot, inner, buf);
                }
                _ => draw_preview(&preview, &title, right, theme, buf),
            }
        }
        Some(cursor)
    }

    fn chip(&self) -> &'static str {
        "CHOOSE"
    }

    fn preview_pane(&mut self) -> Option<u32> {
        if self.source.anchor().is_some() {
            return None;
        }
        let choices = self.rows();
        let id = choices
            .get(self.on.min(choices.len().saturating_sub(1)))?
            .id
            .clone();
        self.source.preview_pane(&id)
    }

    fn stale(&self) -> bool {
        self.source.stale()
    }

    /// A click on a row picks it, as Enter on it; one outside closes.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        let Some((area, top)) = self.listed.filter(|(area, _)| area.contains(at)) else {
            return Flow::Close;
        };
        self.on = if self.bottom_up {
            top + usize::from(area.y + area.height - 1 - at.y)
        } else {
            top + usize::from(at.y - area.y)
        };
        self.key(Chord::plain(Key::Enter), manager)
    }
}
