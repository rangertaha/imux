//! A pane's command box, as vim's command line but inside the pane:
//! `pane-cmdline` types one of the pane's own commands on its last row,
//! with completions above it (the command line runs them too).
//!
//! `Tab` takes the completion shown and moves on to the next, `Shift+Tab`
//! the one before; `Up` and `Down` step through what was run in panes of
//! its kind, as the command line's do; `Ctrl+r` puts in the value under
//! the pane's cursor; `Enter` runs; `Esc`, `Ctrl+c`, or Backspace on
//! nothing, closes. The app's commands are the global
//! command line's (`:`).

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::{Flow, Input, Overlay};
use crate::app::App;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::text::cells;
use crate::theme::Theme;
use crate::tree::PaneId;

/// The box while a command is typed.
pub(crate) struct PaneBox {
    pane: PaneId,
    text: Input,
    /// The completion `Tab` takes next.
    on: usize,
    /// What `Tab` completed from, so a second `Tab` cycles.
    from: Option<String>,
    /// Where `Up` / `Down` are in the history, as the command line's.
    recall: ctm_core::line::Recall,
}

impl PaneBox {
    /// How many completions show.
    const ROWS: usize = 6;

    /// The box of pane `pane`, `typed` in it already (none: empty).
    pub(crate) fn typed(pane: PaneId, typed: &str) -> Self {
        Self {
            pane,
            text: Input::of(typed),
            on: 0,
            from: None,
            recall: ctm_core::line::Recall::default(),
        }
    }

    /// The completions of what is typed (or what `Tab` started from).
    fn completions<A: App>(&self, manager: &Manager<A>) -> Vec<String> {
        let line = self.from.as_deref().unwrap_or(self.text.text());
        let mut found = manager.pane_complete(self.pane, line);
        found.truncate(Self::ROWS);
        found
    }

    /// `Tab`: the completion shown, then the next.
    /// `Tab` (or `Shift+Tab`, `back`): the next completion (the one
    /// before).
    fn take<A: App>(&mut self, back: bool, manager: &Manager<A>) {
        let found = self.completions(manager);
        if found.is_empty() {
            return;
        }
        let count = found.len();
        let at = if self.from.is_none() {
            self.from = Some(self.text.text().to_owned());
            if back { count - 1 } else { 0 }
        } else if back {
            // `on` is the one after the one shown.
            (self.on + 2 * count - 2) % count
        } else {
            self.on % count
        };
        self.text = Input::of(&found[at]);
        self.on = at + 1;
    }
}

impl<A: App> Overlay<A> for PaneBox {
    fn kind(&self) -> &'static str {
        "pane box"
    }

    fn via(&self) -> ctm_core::operator::Via {
        ctm_core::operator::Via::Line
    }

    fn wheel(&mut self, _down: bool, _manager: &mut Manager<A>) -> Flow {
        Flow::Stay
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        match chord.key {
            Key::Esc => return Flow::Close,
            Key::Char('c') if chord.ctrl => return Flow::Close,
            _ if chord.erases() && self.text.text().is_empty() => return Flow::Close,
            Key::Enter => {
                let line = self.text.text().trim().to_owned();
                if !line.is_empty() {
                    manager.run_in_pane(self.pane, &line);
                }
                return Flow::Close;
            }
            Key::Tab => self.take(chord.shift, manager),
            Key::Up | Key::Down if !chord.ctrl => {
                let history = manager.pane_history(self.pane);
                self.recall
                    .step(&mut self.text, chord.key == Key::Up, &history);
                self.from = None;
            }
            Key::Char('r') if chord.ctrl => {
                if let Some(value) = manager.pane_value(self.pane) {
                    let text = format!("{}{value}", self.text.text());
                    self.text = Input::of(&text);
                }
                self.from = None;
            }
            _ => {
                if self.text.key(chord) {
                    self.from = None;
                    self.recall.reset();
                    self.on = 0;
                }
            }
        }
        Flow::Stay
    }

    fn pane(&self) -> Option<PaneId> {
        Some(self.pane)
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let area = manager.pane_inside(self.pane, screen.tiling)?;
        if area.is_empty() {
            return None;
        }
        let row = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
        // The completions, above the box, inside the pane.
        let found = self.completions(manager);
        let room = area.height.saturating_sub(1);
        let height = cells(found.len()).min(room);
        if height > 0 {
            let menu = Rect::new(area.x, row.y - height, area.width, height);
            let rows: Vec<Row> = found
                .iter()
                .map(|line| Row::new(line.clone(), ""))
                .collect();
            crate::text::clear(buf, menu);
            buf.set_style(menu, theme.on_bar());
            let shown = self
                .from
                .as_ref()
                .map(|_| (self.on + found.len() - 1) % found.len());
            list::draw(&rows, shown, menu, theme, buf);
        }
        crate::text::clear(buf, row);
        buf.set_style(row, theme.on_bar());
        Some(list::input(":", &self.text, "", row, theme, buf))
    }
}
