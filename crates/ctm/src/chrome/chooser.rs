//! The chooser: a screen-wide searchable list whose rows a component's
//! source gives ([`ChooserSource`]), opened by
//! [`crate::Outcome::Choose`].
//!
//! Its keys are the same in every chooser: every printable key types
//! into its search; ↑ / ↓ (or Ctrl+p / Ctrl+n) move; Enter picks; Esc
//! leaves; Tab ticks a row where the source picks several; Alt+Enter is the
//! source's "add" (from the search), Ctrl+t its "more"; a source without
//! them ignores them. What a pick, an add or a more comes to is a
//! command: one of ctm's, or the host's.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::telescope::{self, Listed, Look, Order, Preview};
use super::{Flow, Overlay, Query};

use crate::app::App;
use crate::component::{Choice, ChooserSource, Outcome};
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::theme::Theme;

/// The chooser over a source.
pub(crate) struct Chooser<A: App> {
    source: Box<dyn ChooserSource<A>>,
    query: Query,
    on: usize,
    /// The ids ticked, where the source picks several.
    ticked: Vec<String>,
    /// Where its rows were drawn, up from the prompt or down a
    /// dropdown: what a click picks, and which way a key moves.
    listed: Option<Listed>,
    /// The source's tab searched, of its tabs.
    tab: usize,
    /// How much each id was picked here before, read as it is drawn or
    /// takes a key: with nothing typed the most picked come first.
    boosts: std::collections::HashMap<String, f64>,
    /// How many rows there were as it opened: the `all` of `shown / all`
    /// when its source keeps no count.
    all: usize,
    /// The rows' ids as last read, and for what text: a row above the
    /// selection gone since (a source that changes as it is open, the
    /// sessions that answer) leaves the selection on its row, never on
    /// the next one down.
    read: (String, Vec<String>),
}

impl<A: App> Chooser<A> {
    /// How many rows the dropdown shows at most.
    const DROP: u16 = 8;

    /// The chooser over `source`, its ticks the source's current picks.
    pub(crate) fn new(mut source: Box<dyn ChooserSource<A>>) -> Self {
        let every = source.rows("");
        // Counted once, as it opens: `shown / all` for a source that
        // keeps no count of its own.
        let all = every.len();
        let ticked = every
            .into_iter()
            .filter(|choice| choice.ticked)
            .map(|choice| choice.id)
            .collect();
        let query = Query::new(&format!("choose:{}", source.key()));
        Self {
            source,
            query,
            on: 0,
            ticked,
            listed: None,
            tab: 0,
            boosts: std::collections::HashMap::new(),
            all,
            read: (String::new(), Vec::new()),
        }
    }

    /// Reads again how much each row was picked here.
    fn read_boosts(&mut self, manager: &Manager<A>) {
        let now = ctm_core::usage::now_ms();
        self.boosts = manager
            .model()
            .pick_use
            .get(self.query.what())
            .map(|book| {
                book.0
                    .iter()
                    .map(|(id, usage)| (id.clone(), super::fuzzy::boost_of(usage.score_at(now))))
                    .collect()
            })
            .unwrap_or_default();
    }

    /// `choices` as rows: ticked or not where it picks several, the
    /// letters the search matched coloured.
    fn labelled(&self, choices: &[Choice]) -> Vec<Row> {
        let several = self.source.several();
        let query = self.query.text().trim().to_owned();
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
                let Row { label, hits, .. } = Row::matched(label, "", &query);
                Row {
                    label,
                    hits,
                    note: choice.note.clone(),
                    tone: choice.tone,
                    chip: choice.chip.clone(),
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
    /// The source matches; with nothing typed the most picked first, the
    /// rest in the source's own order, as every finder ranks. Picks are
    /// counted by a row's label, what it is: a finder whose ids are the
    /// rows' places, made anew each time it opens, ranks the same things.
    fn rows(&mut self) -> Vec<Choice> {
        let mut rows = self.source.rows(self.query.text());
        if self.query.is_empty() && !self.boosts.is_empty() {
            let boost = |choice: &Choice| self.boosts.get(&choice.label).copied().unwrap_or(0.0);
            rows.sort_by(|a, b| boost(b).total_cmp(&boost(a)));
        }
        let text = self.query.text();
        let (read, ids) = &self.read;
        if read == text
            && let Some(was) = ids.get(self.on)
            && rows.get(self.on).is_none_or(|now| now.id != *was)
            && let Some(at) = rows.iter().position(|row| row.id == *was)
        {
            self.on = at;
        }
        self.read = (
            text.to_owned(),
            rows.iter().map(|row| row.id.clone()).collect(),
        );
        rows
    }

    /// Whether the dropdown offers `+ add …` below its `count` rows.
    fn offers_add(&self) -> bool {
        self.source.anchor().is_some()
            && self.source.can_create()
            && !self.query.text().trim().is_empty()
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
                Row {
                    tone: choice.tone,
                    chip: choice.chip,
                    ..Row::new(format!("{tick}{}", choice.label), choice.note)
                }
            })
            .collect();
        let count = rows.len();
        if self.offers_add() {
            rows.push(Row::new(
                format!("+ add “{}”", self.query.text().trim()),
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
            .border_set(theme.lines())
            .border_style(Theme::coloured(theme.focused))
            .style(theme.plain());
        let inner = block.inner(area);
        ratatui::widgets::Widget::render(block, area, buf);
        // The rows in view, the selection kept in it.
        // As many as the box holds: on a short screen fewer than `shown`.
        let fits = usize::from(shown.min(inner.height)).max(1);
        let first = self.on.saturating_sub(fits - 1);
        let view: Vec<Row> = rows.into_iter().skip(first).take(fits).collect();
        list::draw(&view, Some(self.on - first), inner, theme, buf);
        self.listed = Some(Listed::new(area, inner, first, view.len(), Order::Down));
        if count == 0 && !self.offers_add() {
            list::line(" nothing matches", inner, theme.dim(), buf);
        }
        // What is typed, in the cell itself.
        crate::text::clear(buf, cell);
        buf.set_style(cell, theme.plain());
        let typed = crate::text::fit(self.query.text(), usize::from(cell.width));
        crate::text::put(
            buf,
            cell.x,
            cell.y,
            typed,
            usize::from(cell.width),
            theme.plain(),
        );
        let at = cell.x
            + crate::text::cells(crate::text::width(self.query.split().0))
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
    fn kind(&self) -> &'static str {
        "chooser"
    }

    fn chooses(&self) -> Option<String> {
        Some(self.source.key())
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        self.read_boosts(manager);
        let rows = self.rows();
        match (chord.key, chord.ctrl) {
            (Key::Esc, _) => return Flow::Close,
            // Alt+Enter, not Ctrl+a: that is the line's start, as in
            // every other line typed in.
            // `$mod` is Alt by default, read as `$mod+Return`.
            (Key::Enter, _) if chord.alt || chord.modifier => {
                self.query.remember(manager);
                let text = self.query.text().to_owned();
                let made = self.source.create(&text);
                return run(made, manager);
            }
            // The dropdown's last row: add one named by what is typed; or
            // nothing matches what is typed, in a list that makes one.
            (Key::Enter, _)
                if self.on_add(rows.len())
                    || (rows.is_empty()
                        && self.ticked.is_empty()
                        && self.source.can_create()
                        && !self.query.text().trim().is_empty()) =>
            {
                self.query.remember(manager);
                let text = self.query.text().to_owned();
                let made = self.source.create(&text);
                return run(made, manager);
            }
            (Key::Enter, _) => {
                self.query.remember(manager);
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
                // A ticked row what is typed now hides is still picked.
                let hidden = if picks
                    .iter()
                    .any(|id| !rows.iter().any(|choice| &choice.id == id))
                {
                    self.source.rows("")
                } else {
                    Vec::new()
                };
                for id in &picks {
                    if let Some(choice) = rows.iter().chain(&hidden).find(|choice| &choice.id == id)
                    {
                        manager.picked(self.query.what(), &choice.label);
                    }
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
            (Key::Char('t'), true) => {
                let text = self.query.text().to_owned();
                let more = self.source.more(&text);
                return run(more, manager);
            }
            _ => {}
        }
        // Tab is a tick here, never a step. Drawn from the bottom up, up is
        // to the rows after this one.
        let order = self.listed.map_or(Order::Up, |listed| listed.order());
        let nav = telescope::nav(chord, order);
        if chord.key != Key::Tab
            && let Some(on) = nav.and_then(|nav| {
                let page = self.listed.map_or(1, |listed| listed.page());
                nav.moved(self.on, rows.len() + usize::from(self.offers_add()), page)
            })
        {
            self.on = on;
        } else if self.query.key(chord, manager) {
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
        self.read_boosts(manager);
        if let Some(cell) = self.source.anchor() {
            return Some(self.draw_dropdown(cell, screen, theme, buf));
        }
        let several = self.source.several();
        let choices = self.rows();
        let rows = self.labelled(&choices);
        self.on = self.on.min(rows.len().saturating_sub(1));
        let tabs = self.source.tabs();
        let lines = choices
            .get(self.on)
            .map(|choice| choice.id.clone())
            .map(|id| self.source.preview(&id))
            .unwrap_or_default();
        let preview_title = self.source.preview_title();
        let preview = match &manager.shot {
            Some(shot) if !lines.is_empty() && self.shows_pane(&choices) => {
                Preview::Shot(preview_title, shot)
            }
            _ if lines.is_empty() => Preview::None,
            _ => Preview::Lines(preview_title, lines),
        };
        let title = tabs
            .get(self.tab)
            .cloned()
            .unwrap_or_else(|| self.source.title());
        // A list that makes one says how, while a name is typed.
        let typed = self.query.text().trim();
        let foot = (self.source.can_create() && !typed.is_empty()).then(|| {
            let key = manager.show_chord(Chord {
                modifier: true,
                ..Chord::plain(Key::Enter)
            });
            format!("{key} makes “{typed}”")
        });
        let look = Look {
            title: &title,
            rows: &rows,
            on: self.on,
            query: &self.query,
            hint: if several { "Tab ticks" } else { "" },
            total: self.source.total().unwrap_or(self.all.max(rows.len())),
            tabs: &tabs,
            tab: self.tab,
            preview,
            order: Order::Up,
            foot: foot.as_deref(),
        };
        let (cursor, listed) = telescope::draw(&look, screen, theme, buf);
        self.listed = listed;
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
        match telescope::Click::of(self.listed, at) {
            // Where it picks several, a click ticks the row as Tab does.
            telescope::Click::Row(row) if self.source.several() => {
                self.on = row;
                self.key(Chord::plain(Key::Tab), manager)
            }
            telescope::Click::Row(row) => {
                self.on = row;
                self.key(Chord::plain(Key::Enter), manager)
            }
            telescope::Click::Inside => Flow::Stay,
            telescope::Click::Outside => self.key(Chord::plain(Key::Esc), manager),
        }
    }
}
