//! A pane's command box, as vim's command line but inside the pane: `:`
//! in NORMAL types one of the pane's own commands on its last row, with
//! completions above it.
//!
//! `Tab` takes the completion shown and moves on to the next; `Up` and
//! `Down` step through what was run in panes of its kind; `Ctrl+r` puts
//! in the value under the pane's cursor; `Enter` runs; `Esc`, or
//! Backspace on nothing, closes. The app's commands are the global
//! command line's (`Space :`).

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
    /// Where `Up` / `Down` are in the history, the newest 0.
    back: Option<usize>,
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
            back: None,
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
    fn take<A: App>(&mut self, manager: &Manager<A>) {
        let found = self.completions(manager);
        if found.is_empty() {
            return;
        }
        if self.from.is_none() {
            self.from = Some(self.text.text().to_owned());
            self.on = 0;
        }
        let at = self.on % found.len();
        self.text = Input::of(&found[at]);
        self.on = at + 1;
    }

    /// `Up` (`older`) or `Down`: a line run before in panes of this kind.
    fn recall<A: App>(&mut self, older: bool, manager: &Manager<A>) {
        let past = manager.pane_history(self.pane);
        if past.is_empty() {
            return;
        }
        self.back = match (self.back, older) {
            (None, true) => Some(0),
            (None, false) => return,
            (Some(at), true) => Some((at + 1).min(past.len() - 1)),
            (Some(0), false) => None,
            (Some(at), false) => Some(at - 1),
        };
        let line = self
            .back
            .and_then(|at| past.get(past.len() - 1 - at))
            .cloned()
            .unwrap_or_default();
        self.text = Input::of(&line);
        self.from = None;
    }
}

impl<A: App> Overlay<A> for PaneBox {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        match chord.key {
            Key::Esc => return Flow::Close,
            _ if chord.erases() && self.text.text().is_empty() => return Flow::Close,
            Key::Enter => {
                let line = self.text.text().trim().to_owned();
                if !line.is_empty() {
                    manager.run_in_pane(self.pane, &line);
                }
                return Flow::Close;
            }
            Key::Tab => self.take(manager),
            Key::Up => self.recall(true, manager),
            Key::Down => self.recall(false, manager),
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
                    self.back = None;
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
