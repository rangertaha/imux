//! The command line, as nvim has it: the bottom line of the screen.
//!
//! Idle, it shows messages and hints (`render.rs`). `:` types a command
//! there, with completions in a menu above the line: the picker's
//! entries by name. With nothing typed they are ordered by what usually
//! follows the last command, the likeliest first, each with its
//! probability. Text that is a whole command (`workspace 3`) is offered
//! first, whether or not the menu lists it.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::picker::{Does, Item, items};
use super::{Flow, Input, Overlay, fuzzy, typing_nav};
use crate::app::App;
use crate::command::{Command, PickerTab};
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::text::cells;
use crate::theme::Theme;

/// The command line while a command is typed.
#[derive(Default)]
pub(crate) struct CmdLine {
    text: Input,
    on: usize,
}

impl CmdLine {
    /// How many completions the menu shows.
    const ROWS: usize = 12;

    /// The line with `typed` typed already, and a space after it.
    pub(crate) fn typed(typed: &str) -> Self {
        if typed.is_empty() {
            return Self::default();
        }
        Self {
            text: super::Input::of(&format!("{typed} ")),
            on: 0,
        }
    }

    /// The completions for what is typed: the entry, the characters of
    /// its name that matched, and how likely it is to follow the last
    /// command.
    fn matches<A: App>(&self, manager: &Manager<A>) -> Vec<(Item, Vec<usize>, f64)> {
        let query = self.text.text.trim();
        let next = manager.model().commands.next();
        // By the command an entry runs, which is how the chain names it.
        let likely = |item: &Item| match &item.does {
            Does::Run(command) => {
                let name = command.to_string();
                next.iter()
                    .find(|(followed, _)| *followed == name)
                    .map_or(0.0, |(_, p)| *p)
            }
            Does::Focus(_) => 0.0,
        };
        let offered: Vec<Item> = items(manager)
            .into_iter()
            .filter(|item| item.tab != PickerTab::Open || !query.is_empty())
            .collect();
        let mut found: Vec<(Item, Vec<usize>, f64)> =
            fuzzy::filter(query, offered, |item| &item.label)
                .into_iter()
                .map(|(item, matched)| {
                    let p = likely(&item);
                    (item, matched.hits, p)
                })
                .collect();
        if query.is_empty() {
            found.sort_by(|a, b| b.2.total_cmp(&a.2));
        } else if let Ok(command) = query.parse::<Command>()
            && !found
                .iter()
                .any(|(item, _, _)| item.does == Does::Run(command.clone()))
        {
            let whole = Item {
                tab: PickerTab::Commands,
                label: command.to_string(),
                note: String::new(),
                does: Does::Run(command),
            };
            found.insert(0, (whole, Vec::new(), 0.0));
        }
        found.truncate(Self::ROWS);
        found
    }
}

impl<A: App> Overlay<A> for CmdLine {
    fn line_keys(&self) -> Option<&'static str> {
        Some("Tab complete · Enter run · Esc cancel")
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let matches = self.matches(manager);
        if chord.key == Key::Esc || (chord.key == Key::Backspace && self.text.text.is_empty()) {
            return Flow::Close;
        }
        if chord.key == Key::Enter {
            let typed = self.text.text.trim();
            // The host's own commands first: `set tz UTC` is the host's,
            // whatever of ctm's it might match.
            if manager.host_takes(typed) {
                let typed = typed.to_owned();
                manager.host_command(&typed);
                return Flow::Close;
            }
            return match matches.get(self.on.min(matches.len().saturating_sub(1))) {
                Some((item, _, _)) => item.flow(),
                None if typed.is_empty() => Flow::Close,
                None => {
                    manager.say(format!("No command “{typed}”"));
                    Flow::Close
                }
            };
        }
        if let Some(on) =
            typing_nav(chord).and_then(|nav| nav.moved(self.on, matches.len(), Self::ROWS))
        {
            self.on = on;
        } else if self.text.key(chord) {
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
        let matches = self.matches(manager);
        self.on = self.on.min(matches.len().saturating_sub(1));
        let rows: Vec<Row> = matches
            .iter()
            .map(|(item, hits, p)| {
                let likely = if *p > 0.0 {
                    format!("{:.0}% next · ", p * 100.0)
                } else {
                    String::new()
                };
                let key = if item.note.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", item.note)
                };
                Row {
                    label: item.label.clone(),
                    hits: hits.clone(),
                    note: format!("{likely}{}{key}", item.tab.word()),
                }
            })
            .collect();
        let height = cells(rows.len()).min(screen.tiling.height);
        let menu = Rect::new(
            screen.tiling.x,
            screen.tiling.y + screen.tiling.height - height,
            screen.tiling.width,
            height,
        );
        crate::text::clear(buf, menu);
        buf.set_style(menu, theme.on_bar());
        list::draw(&rows, Some(self.on), menu, theme, buf);
        crate::text::clear(buf, screen.line);
        buf.set_style(screen.line, theme.on_bar());
        Some(list::input(
            ":",
            &self.text.text,
            "",
            screen.line,
            theme,
            buf,
        ))
    }
}
