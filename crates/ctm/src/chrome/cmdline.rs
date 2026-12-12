//! The command line, as nvim has it.
//!
//! It is on the focused pane's status line (`statusline.rs`), else the
//! tiling's last row, shown only while in use (`render.rs`).
//! `:` types a command there, with completions in a menu above it, as
//! narrow as nvim's: the picker's entries by name, those beginning with
//! what is typed first, and what the focused pane completes the line to.
//! With nothing typed they are ordered by what usually follows the last
//! command, the likeliest first, each with its probability. Text that is
//! a whole command (`workspace 3`) is offered first, whether or not the
//! menu lists it. Tab and Shift+Tab, and Down and Up once something is
//! typed, put the next completion (the one before) in the line; on an
//! empty line Up and Down step through the lines run before.
//!
//! A pane with an input box of its own (an iterm) has it on its last
//! row instead ([`CmdLine::in_pane`]): the same line, drawn where the
//! typing is.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::picker::{Does, Item, items};
use super::{Flow, Input, Overlay, fuzzy, typing_nav};
use crate::app::App;
use crate::command::PickerTab;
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
    /// Tab's completions, as they were when it was first pressed, and the
    /// one in the line: Tab and Shift+Tab step through them.
    wild: Option<(Vec<String>, usize)>,
    /// Up and Down through the history.
    recall: ctm_core::line::Recall,
    /// The pane whose last row it is on, when a pane asked for it there
    /// ([`crate::Outcome::CommandLine`]); else the status line.
    pane: Option<crate::tree::PaneId>,
}

impl CmdLine {
    /// How many completions the menu shows.
    const ROWS: usize = 12;
    /// How wide the menu is at least.
    const NARROWEST: u16 = 24;

    /// The line with `typed` typed already, and a space after it.
    pub(crate) fn typed(typed: &str) -> Self {
        if typed.is_empty() {
            return Self::default();
        }
        // One space after it, to go on typing: never a second.
        Self {
            text: super::Input::of(&format!("{} ", typed.trim_end())),
            ..Self::default()
        }
    }

    /// The line on pane `pane`'s last row, `typed` typed already, as it
    /// is (no space added): a pane's input box handing its `:` over.
    pub(crate) fn in_pane(pane: crate::tree::PaneId, typed: &str) -> Self {
        Self {
            text: super::Input::of(typed),
            pane: Some(pane),
            ..Self::default()
        }
    }

    /// The completions for what is typed: the entry, the characters of
    /// its name that matched, and how likely it is to follow the last
    /// command.
    fn matches<A: App>(&self, manager: &Manager<A>) -> Vec<(Item, Vec<usize>, f64)> {
        let query = self.text.text().trim();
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
        let mut offered: Vec<Item> = items(manager)
            .into_iter()
            .filter(|item| item.tab != PickerTab::Open || !query.is_empty())
            .collect();
        if !query.is_empty() {
            offered.extend(settings(manager, self.text.text().trim_start()));
        }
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
        } else {
            // What begins with what is typed first, then what has a word
            // beginning so, then the rest as they matched.
            let typed = query.to_lowercase();
            let rank = |item: &Item| {
                let label = item.label.to_lowercase();
                if label.starts_with(&typed) {
                    0
                } else if label
                    .split_whitespace()
                    .any(|word| word.starts_with(&typed))
                {
                    1
                } else {
                    2
                }
            };
            found.sort_by_key(|(item, _, _)| rank(item));
            // The focused pane's own completions of the line (a
            // command's arguments).
            let own = manager
                .tree()
                .focused()
                .map(|pane| manager.pane_complete(pane, self.text.text()))
                .unwrap_or_default();
            for line in own.into_iter().rev() {
                // One the entries offer already (a command's name, as its
                // entry completes it: `zap ` for one taking more).
                if found
                    .iter()
                    .any(|(item, _, _)| completion(item).trim_end() == line.trim_end())
                {
                    continue;
                }
                let item = Item {
                    tab: PickerTab::Commands,
                    label: line.clone(),
                    note: "this pane".to_owned(),
                    does: crate::chrome::picker::Does::Run(crate::command::Command::CommandLine(
                        line.clone(),
                    )),
                    completes: Some(line),
                };
                found.insert(0, (item, Vec::new(), 0.0));
            }
        }
        if !query.is_empty()
            && let Ok(command) = manager.resolve(query)
            && !found
                .iter()
                .any(|(item, _, _)| item.does == Does::Run(command.clone()))
        {
            let whole = Item {
                tab: PickerTab::Commands,
                label: command.to_string(),
                note: String::new(),
                does: Does::Run(command),
                completes: None,
            };
            found.insert(0, (whole, Vec::new(), 0.0));
        }
        // The host's completions of its commands' arguments (`trigger
        // deploy env=`), first of all, before the line as it is.
        if !query.is_empty() {
            for item in host_completions(manager, self.text.text())
                .into_iter()
                .rev()
            {
                found.insert(0, (item, Vec::new(), 0.0));
            }
        }
        // One row a name: the launcher's `chat` and the host's are one
        // to whoever types it.
        let mut seen = std::collections::HashSet::new();
        found.retain(|(item, _, _)| seen.insert(item.label.clone()));
        found.truncate(Self::ROWS);
        found
    }
}

/// The host's completions of `line` (its commands' arguments), as
/// entries.
fn host_completions<A: App>(manager: &Manager<A>, line: &str) -> Vec<Item> {
    manager
        .host_complete(line)
        .into_iter()
        .map(|(line, note)| Item {
            tab: PickerTab::Commands,
            label: line.clone(),
            note,
            does: Does::Run(crate::command::Command::CommandLine(line.clone())),
            completes: Some(line),
        })
        .collect()
}

/// What a row of the menu says of `item`, short: what it does, as the
/// line is read. A pane's own command, its terminal's description; one
/// of the config's that runs another listed, `= that` (`noh` is
/// `= nohl`); a component, what it opens; the host's, what it does; a
/// command of ctm's, its key.
fn short_note(item: &Item, listed: &[(Item, Vec<usize>, f64)]) -> String {
    let note = item.note.as_str();
    let note = note.strip_prefix("this pane · ").unwrap_or(note);
    let note = note.strip_suffix(" · default").unwrap_or(note);
    // `pane nohl`: the config's name for a command listed itself.
    if let Some(name) = note.strip_prefix("pane ")
        && listed.iter().any(|(other, _, _)| {
            other.label.split_whitespace().next() == Some(name) && other.label != item.label
        })
    {
        return format!("= {name}");
    }
    note.to_owned()
}

/// The settings `:set` changes, each with its value now: `set NAME`
/// (Tab puts `set NAME ` in the line); once a setting's name is typed,
/// `set NAME VALUE` for each value it takes, the one it has marked.
fn settings<A: App>(manager: &Manager<A>, query: &str) -> Vec<Item> {
    let item = |label: String, note: String, line: &str, completes| Item {
        tab: PickerTab::Commands,
        label,
        note,
        does: Does::Run(crate::command::Command::Set(line.to_owned())),
        completes,
    };
    let mut out = Vec::new();
    for setting in manager.config().settings() {
        let named = format!("set {} ", setting.name);
        if query.starts_with(&named) {
            for choice in setting.choices {
                let now = if *choice == setting.value { "now" } else { "" };
                out.push(item(
                    format!("set {} {choice}", setting.name),
                    now.to_owned(),
                    &format!("{} {choice}", setting.name),
                    None,
                ));
            }
        }
        let choices = if setting.choices.is_empty() {
            String::new()
        } else {
            format!(" · {}", setting.choices.join("|"))
        };
        out.push(item(
            format!("set {}", setting.name),
            format!("{}{choices}", setting.value),
            setting.name,
            Some(named),
        ));
    }
    out
}

/// The text a completion puts in the line: a command's name as it is
/// typed (`gs`, `msg`, `split v`: the label it is listed by, never what
/// it turns into, `pane send …` or `host msg`), else the command an
/// entry runs, as written.
fn completion(item: &Item) -> String {
    if let Some(line) = &item.completes {
        return line.clone();
    }
    match &item.does {
        Does::Run(_) if item.tab == PickerTab::Commands => item.label.clone(),
        Does::Run(command) => command.to_string(),
        Does::Focus(_) => item.label.clone(),
    }
}

impl CmdLine {
    /// Tab (`back`: Shift+Tab): the next completion in the line, from the
    /// list as it was at the first Tab.
    fn wild(&mut self, back: bool, matches: &[(Item, Vec<usize>, f64)]) {
        let (list, at) = match self.wild.take() {
            Some((list, at)) if !list.is_empty() => {
                let len = list.len();
                let at = if back {
                    (at + len - 1) % len
                } else {
                    (at + 1) % len
                };
                (list, at)
            }
            _ => {
                let list: Vec<String> = matches
                    .iter()
                    .map(|(item, _, _)| completion(item))
                    .collect();
                if list.is_empty() {
                    return;
                }
                let at = if back {
                    list.len() - 1
                } else {
                    self.on.min(list.len() - 1)
                };
                (list, at)
            }
        };
        self.text.set(&list[at]);
        self.on = at;
        self.wild = Some((list, at));
    }
}

impl<A: App> Overlay<A> for CmdLine {
    fn kind(&self) -> &'static str {
        "command line"
    }

    fn via(&self) -> ctm_core::operator::Via {
        ctm_core::operator::Via::Line
    }

    fn wheel(&mut self, _down: bool, _manager: &mut Manager<A>) -> Flow {
        Flow::Stay
    }

    fn pane(&self) -> Option<crate::tree::PaneId> {
        self.pane
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let matches = self.matches(manager);
        let cancel = chord.key == Key::Esc
            || (chord.ctrl && chord.key == Key::Char('c'))
            || (chord.erases() && self.text.text().is_empty());
        if cancel {
            return Flow::Close;
        }
        // vim's command-line keys.
        match (chord.key, chord.ctrl, chord.shift) {
            (Key::Tab, _, shift) => {
                self.wild(shift, &matches);
                return Flow::Stay;
            }
            // On an empty line, or one stepped to: the lines run before.
            (Key::Up | Key::Down, false, _)
                if self.text.text().is_empty() || self.recall.recalling() =>
            {
                let history = manager.command_history().to_vec();
                self.recall
                    .step(&mut self.text, chord.key == Key::Up, &history);
                self.wild = None;
                return Flow::Stay;
            }
            // Something typed: the completions, as Tab steps them.
            (Key::Up | Key::Down, false, _) => {
                self.wild(chord.key == Key::Up, &matches);
                return Flow::Stay;
            }
            _ => {}
        }
        if chord.key == Key::Enter {
            let typed = self.text.text().trim().to_owned();
            manager.remember_command(&typed);
            let typed = typed.as_str();
            // Read as every way of running a line reads it (the pane's,
            // the host's, ctm's: `Manager::resolve`); a line none takes,
            // or one whose rows the person moved down, is the row picked.
            // A row moved to; after Tab the line is the completion, and
            // `on` the place in Tab's list, not in these rows.
            let picked = self.wild.is_none() && self.on > 0 && self.on < matches.len();
            // A whole line read: run as read, as every way runs it
            // (counted, the host's too), never a fuzzy row in its place
            // (the pane's `search foo`, ctm's `split v`).
            if let Some(command) = (!picked)
                .then(|| manager.resolve(typed))
                .and_then(Result::ok)
            {
                return Flow::Run(command);
            }
            let row = if picked { self.on } else { 0 };
            return match matches.get(row) {
                Some((item, _, _)) => item.flow(),
                None if typed.is_empty() => Flow::Close,
                None => {
                    // Said as every other way of running one says it.
                    manager.say(crate::command::CommandError(typed.to_owned()).to_string());
                    Flow::Close
                }
            };
        }
        if let Some(on) =
            typing_nav(chord).and_then(|nav| nav.moved(self.on, matches.len(), Self::ROWS))
        {
            self.on = on;
            self.wild = None;
        } else if self.text.key(chord) {
            self.on = 0;
            self.wild = None;
            self.recall.reset();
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
                Row {
                    label: item.label.clone(),
                    hits: hits.clone(),
                    note: format!("{likely}{}", short_note(item, &matches)),
                    tone: crate::component::Tone::Plain,
                    chip: String::new(),
                }
            })
            .collect();
        // Its row: the pane's last, when a pane asked for it there (and
        // is shown), else the focused pane's status line.
        let line = self
            .pane
            .and_then(|pane| manager.pane_inside(pane, screen.tiling))
            .filter(|area| !area.is_empty())
            .map_or(screen.line, |area| {
                Rect::new(area.x, area.y + area.height - 1, area.width, 1)
            });
        let height = cells(rows.len()).min(line.y.saturating_sub(screen.tiling.y));
        // Above the input, the focused pane's status line (else the
        // tiling's last row), from where the typing starts, as nvim's: as
        // wide as its rows need, never the whole line.
        let y = line.y - height;
        let tiling = screen.tiling;
        // As wide as the widest label and the widest note beside it.
        let widest = |part: fn(&Row) -> &str| {
            rows.iter()
                .map(|row| crate::text::width(part(row)))
                .max()
                .unwrap_or(0)
        };
        let needs = widest(|row| &row.label) + 2 + widest(|row| &row.note) + 2;
        let wide = cells(needs).max(Self::NARROWEST).min(tiling.width);
        let x = (line.x + 1)
            .min((tiling.x + tiling.width).saturating_sub(wide))
            .max(tiling.x);
        let menu = Rect::new(x, y, wide, height);
        crate::text::clear(buf, menu);
        buf.set_style(menu, theme.on_bar());
        list::draw_columns(&rows, Some(self.on), menu, theme, buf);
        crate::text::clear(buf, line);
        buf.set_style(line, theme.plain());
        Some(list::input(":", &self.text, "", line, theme, buf))
    }
}
