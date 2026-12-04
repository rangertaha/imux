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
        }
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
        // Tab is a tick here, never a step.
        if chord.key != Key::Tab
            && let Some(on) = typing_nav(chord)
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
        _manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        if let Some(cell) = self.source.anchor() {
            return Some(self.draw_dropdown(cell, screen, theme, buf));
        }
        let several = self.source.several();
        let choices = self.rows();
        let rows: Vec<Row> = choices
            .iter()
            .map(|choice| {
                let tick = if !several {
                    ""
                } else if self.ticked.contains(&choice.id) {
                    "[x] "
                } else {
                    "[ ] "
                };
                Row::new(format!("{tick}{}", choice.label), choice.note.clone())
            })
            .collect();
        self.on = self.on.min(rows.len().saturating_sub(1));
        // A floating pane in the middle of the screen, as Telescope's:
        // the results above, the prompt below them, what the row holds
        // beside them when the source says.
        let area = layout::floating(screen.whole());
        let preview = choices
            .get(self.on)
            .map(|choice| choice.id.clone())
            .map(|id| self.source.preview(&id))
            .unwrap_or_default();
        let (left, right) = if !preview.is_empty() && area.width >= 56 {
            let half = area.width / 2;
            (
                Rect::new(area.x, area.y, half, area.height),
                Some(Rect::new(
                    area.x + half,
                    area.y,
                    area.width - half,
                    area.height,
                )),
            )
        } else {
            (area, None)
        };
        let prompt_high = 3.min(left.height);
        let results = Rect::new(left.x, left.y, left.width, left.height - prompt_high);
        let prompt = Rect::new(left.x, left.y + results.height, left.width, prompt_high);
        let inner = list::frame(&self.source.title(), results, theme, buf);
        if rows.is_empty() {
            list::line(" nothing matches", inner, theme.dim(), buf);
            self.listed = None;
        } else {
            list::draw(&rows, Some(self.on), inner, theme, buf);
            let top = (self.on + 1).saturating_sub(usize::from(inner.height));
            self.listed = Some((inner, top));
        }
        let hint = if several {
            "Tab ticks · Enter · Esc"
        } else {
            "Enter picks · Esc"
        };
        let counted = format!("{} found", rows.len());
        let typed = list::frame(&counted, prompt, theme, buf);
        let cursor = list::input("> ", &self.query.text, hint, typed, theme, buf);
        if let Some(right) = right {
            let inner = list::frame("Preview", right, theme, buf);
            for (row, line) in preview.iter().take(usize::from(inner.height)).enumerate() {
                // The line itself, marked by its source, in the accent.
                let style = if line.starts_with('▶') {
                    ratatui::style::Style::default().fg(theme.focused)
                } else {
                    theme.plain()
                };
                crate::text::put(
                    buf,
                    inner.x,
                    inner.y + crate::text::cells(row),
                    line,
                    usize::from(inner.width),
                    style,
                );
            }
        }
        Some(cursor)
    }

    fn chip(&self) -> &'static str {
        "CHOOSE"
    }

    fn stale(&self) -> bool {
        self.source.stale()
    }

    /// A click on a row picks it, as Enter on it; one outside closes.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        let Some((area, top)) = self.listed.filter(|(area, _)| area.contains(at)) else {
            return Flow::Close;
        };
        self.on = top + usize::from(at.y - area.y);
        self.key(Chord::plain(Key::Enter), manager)
    }
}
