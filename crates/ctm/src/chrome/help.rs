//! Help: every key and command, from the keymaps and the config as they
//! are, so it is never out of date.
//!
//! Tabs: This pane (the focused component's keys, its current mode
//! first), Motions, Tree (`$mod`, VISUAL, RESIZE), Leader, Commands, All.
//! Typing finds across every tab; Enter on a command runs it, on a key
//! says where it is bound; Esc closes.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;

use super::list::Row;
use super::telescope::{self, Listed, Look, Order, Preview};
use super::{Flow, Overlay, Query};
use crate::app::App;
use crate::command::Command;
use crate::config::{DEFAULT_MODE, Leader};
use crate::keymap::Role;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::theme::Theme;

/// A tab of help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpTab {
    /// The focused pane's keys, by mode.
    Pane,
    /// The focused pane's motions.
    Motions,
    /// What the focused pane's marks mean.
    Marks,
    /// The tree's keys: `$mod`, and the binding modes.
    Tree,
    /// The leader's keys.
    Leader,
    /// The commands, by name.
    Commands,
}

impl HelpTab {
    /// The tabs in order; All comes after them.
    pub const ALL: [Self; 6] = [
        Self::Pane,
        Self::Motions,
        Self::Marks,
        Self::Tree,
        Self::Leader,
        Self::Commands,
    ];

    /// Its title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Pane => "This pane",
            Self::Motions => "Motions",
            Self::Marks => "Marks",
            Self::Tree => "Tree",
            Self::Leader => "Leader",
            Self::Commands => "Commands",
        }
    }
}

/// A key and what it does, for help and for a host's own panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    /// Where the key works: a mode's name, `any mode`, `leader`, the
    /// component's title and mode, or `command`.
    pub place: String,
    /// The key or keys.
    pub keys: String,
    /// What they do.
    pub does: String,
    /// Its tab.
    pub tab: HelpTab,
    /// The action's name, as `map` names it (a command's text).
    pub action: String,
}

/// Every key and command there is now: the focused pane's, the tree's in
/// binding mode `mode`, the leader's, and the commands.
pub(crate) fn rows<A: App>(manager: &Manager<A>, mode: &str) -> Vec<HelpRow> {
    let config = manager.config();
    let mut out = Vec::new();
    if let Some((title, current, keymaps)) = manager.focused_keymaps() {
        // The current mode first.
        let mut modes: Vec<_> = keymaps.modes.iter().collect();
        modes.sort_by_key(|of| of.name != current);
        for of in modes {
            let place = format!("{title} · {}", of.word);
            for bind in &of.binds {
                let row = HelpRow {
                    place: place.clone(),
                    keys: bind.keys_text(),
                    does: bind.help.clone(),
                    tab: HelpTab::Pane,
                    action: format!("{}.{} {}", keymaps.component, of.name, bind.action),
                };
                if bind.role == Role::Motion && of.name == current {
                    out.push(HelpRow {
                        tab: HelpTab::Motions,
                        ..row.clone()
                    });
                }
                out.push(row);
            }
        }
    }
    if let Some((title, ..)) = manager.focused_keymaps() {
        for (mark, means) in manager.focused_legend() {
            out.push(HelpRow {
                place: title.clone(),
                keys: mark,
                does: means,
                tab: HelpTab::Marks,
                action: String::new(),
            });
        }
    }
    // A mode's keys, and its sequences (`]e`) by the key they start with.
    // One row for each command, its keys joined (`←|h`, `Alt+←|Alt+h`).
    let mut bound = |place: &str, of_mode: &str, with_mod: bool| {
        let chords = config
            .modes
            .get(of_mode)
            .into_iter()
            .flatten()
            .filter(|(chord, _)| chord.modifier == with_mod)
            .map(|(chord, command)| (manager.show_chord(*chord), command.to_string()));
        let sequences = config
            .sequences
            .get(of_mode)
            .into_iter()
            .flatten()
            .filter(|(chords, _)| {
                chords
                    .first()
                    .is_some_and(|first| first.modifier == with_mod)
            })
            .map(|(chords, command)| (manager.show_sequence(chords), command.to_string()));
        for (keys, command) in crate::manager::merged_keys(chords.chain(sequences)) {
            out.push(HelpRow {
                place: place.to_owned(),
                keys,
                does: command.clone(),
                tab: HelpTab::Tree,
                action: command,
            });
        }
    };
    // The mode on first, by its word (COMMAND, VISUAL); the `$mod` keys,
    // COMMAND's from any mode; then every other mode's.
    let word = crate::config::mode_word;
    bound(&word(mode), mode, false);
    if mode != DEFAULT_MODE {
        bound(&word(mode), mode, true);
    }
    bound("any mode", DEFAULT_MODE, true);
    for other in config
        .modes
        .keys()
        .filter(|name| name.as_str() != mode && !name.contains(':'))
    {
        bound(&word(other), other, false);
    }
    // A kind of pane's keys (`pane "terminal" { … }`) and a container's
    // (`tabbed bindsym Left …`), by where they work.
    for block in config.modes.keys().filter(|name| name.contains(':')) {
        let place = match block.split_once(':') {
            Some(("pane", kind)) => format!("{kind} panes"),
            Some(("layout", layout)) => format!("{layout} containers"),
            _ => block.clone(),
        };
        bound(&place, block, false);
        bound(&place, block, true);
    }
    leader(&config.leader, &manager.leader_key(), &mut out);
    for text in super::picker::CATALOG {
        if let Ok(command) = text.parse::<Command>() {
            out.push(HelpRow {
                place: "command".to_owned(),
                keys: manager.key_of(&command).unwrap_or_default(),
                does: format!(":{text}"),
                tab: HelpTab::Commands,
                action: (*text).to_owned(),
            });
        }
    }
    out
}

/// The leader's keys under `path`, groups followed down.
fn leader(keys: &std::collections::BTreeMap<Key, Leader>, path: &str, out: &mut Vec<HelpRow>) {
    for (key, does) in keys {
        let keys = format!("{path} {key}");
        match does {
            Leader::Run(command) => out.push(HelpRow {
                place: "leader".to_owned(),
                keys,
                does: command.to_string(),
                tab: HelpTab::Leader,
                action: command.to_string(),
            }),
            Leader::Group(_, inner) => leader(inner, &keys, out),
        }
    }
}

/// The help overlay.
pub(crate) struct Help {
    mode: String,
    /// The tab shown; none for All.
    tab: Option<HelpTab>,
    query: Query,
    on: usize,
    /// Where its rows were drawn: what a click picks.
    listed: Option<Listed>,
    /// Every key and command, made the first time they are asked for:
    /// what help shows does not change while it is open.
    made: std::cell::OnceCell<Vec<HelpRow>>,
}

impl Help {
    /// Help for binding mode `mode`, on This pane (Tree with no pane).
    pub(crate) fn new(mode: &str, has_pane: bool) -> Self {
        Self {
            mode: mode.to_owned(),
            tab: Some(if has_pane {
                HelpTab::Pane
            } else {
                HelpTab::Tree
            }),
            query: Query::new("help"),
            on: 0,
            listed: None,
            made: std::cell::OnceCell::new(),
        }
    }

    /// Every key and command, made once.
    fn all<A: App>(&self, manager: &Manager<A>) -> &[HelpRow] {
        self.made.get_or_init(|| rows(manager, &self.mode))
    }

    /// The rows shown: the tab's, matching what was typed. A search
    /// starts in All, every tab's; Tab narrows it as it narrows the list.
    fn shown<A: App>(&self, manager: &Manager<A>) -> Vec<HelpRow> {
        self.found(manager).0
    }

    /// [`Self::shown`]'s rows and the tab they are of (none: every tab).
    fn found<A: App>(&self, manager: &Manager<A>) -> (Vec<HelpRow>, Option<HelpTab>) {
        let all = self.all(manager).to_vec();
        if self.query.text().is_empty() {
            let rows = all
                .into_iter()
                .filter(|row| self.tab.is_none_or(|tab| row.tab == tab))
                .collect();
            return (rows, self.tab);
        }
        let in_tab = all
            .into_iter()
            .filter(|row| self.tab.is_none_or(|tab| row.tab == tab))
            .collect();
        (self.matching(manager, in_tab), self.tab)
    }

    /// The rows of `in_tab` matching what was typed, the best first.
    fn matching<A: App>(&self, manager: &Manager<A>, in_tab: Vec<HelpRow>) -> Vec<HelpRow> {
        // What it does first, then its action and keys: `split`, `$mod+v`
        // and `focus left` all find theirs.
        let searched: Vec<(HelpRow, String)> = in_tab
            .into_iter()
            .map(|row| {
                let text = format!("{} · {} · {}", row.does, row.action, row.keys);
                (row, text)
            })
            .collect();
        let boost = self.query.boost(manager);
        super::fuzzy::filter_by(
            self.query.text(),
            searched,
            |(_, text)| text.as_str(),
            |(row, _)| boost(&row.action),
        )
        .into_iter()
        .map(|((row, _), _)| row)
        .collect()
    }

    /// The tabs with something in them, in order: an empty one (a pane
    /// with no marks) is left out.
    fn present<A: App>(&self, manager: &Manager<A>) -> Vec<HelpTab> {
        let rows = self.all(manager);
        HelpTab::ALL
            .iter()
            .copied()
            .filter(|tab| rows.iter().any(|row| row.tab == *tab))
            .collect()
    }

    /// The next tab (All after the last), or the one before.
    fn turn<A: App>(&mut self, back: bool, manager: &Manager<A>) {
        let mut cycle: Vec<Option<HelpTab>> = self.present(manager).into_iter().map(Some).collect();
        cycle.push(None);
        let at = cycle.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let next = if back { at + cycle.len() - 1 } else { at + 1 } % cycle.len();
        self.tab = cycle[next];
        self.on = 0;
    }
}

impl<A: App> Overlay<A> for Help {
    fn kind(&self) -> &'static str {
        "help"
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        match chord.key {
            Key::Esc => return Flow::Close,
            Key::Tab => {
                self.turn(chord.shift, manager);
                return Flow::Stay;
            }
            Key::Enter => {
                let shown = self.shown(manager);
                let row = shown.get(self.on);
                self.query
                    .entered(manager, row.map(|row| row.action.as_str()));
                let Some(row) = row else {
                    return Flow::Close;
                };
                if row.tab == HelpTab::Commands
                    && let Ok(command) = row.action.parse::<Command>()
                {
                    return Flow::Run(command);
                }
                manager.say(format!("{}: {} ({})", row.keys, row.does, row.place));
                return Flow::Close;
            }
            _ => {}
        }
        let len = self.shown(manager).len();
        let page = self.listed.map_or(1, |listed| listed.page());
        if let Some(on) =
            telescope::nav(chord, Order::Down).and_then(|nav| nav.moved(self.on, len, page))
        {
            self.on = on;
        } else {
            let was_empty = self.query.text().is_empty();
            if self.query.key(chord, manager) {
                self.on = 0;
                // A search starts in every tab (All); Tab narrows it.
                if was_empty && !self.query.text().is_empty() {
                    self.tab = None;
                }
            }
        }
        Flow::Stay
    }

    /// A click on a row picks it, as Enter on it; one outside closes.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        match telescope::Click::of(self.listed, at) {
            telescope::Click::Row(row) => {
                self.on = row;
                self.key(Chord::plain(Key::Enter), manager)
            }
            telescope::Click::Inside => Flow::Stay,
            telescope::Click::Outside => self.key(Chord::plain(Key::Esc), manager),
        }
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let shown = self.shown(manager);
        let rows: Vec<Row> = shown
            .iter()
            .map(|row| {
                Row::matched(
                    format!("{:<10} {}", row.keys, row.does),
                    row.place.clone(),
                    self.query.text(),
                )
            })
            .collect();
        self.on = self.on.min(rows.len().saturating_sub(1));
        let present = self.present(manager);
        let tab = present
            .iter()
            .position(|tab| Some(*tab) == self.tab)
            .unwrap_or(present.len());
        let tabs: Vec<String> = present
            .iter()
            .map(|tab| tab.title().to_owned())
            .chain(std::iter::once("All".to_owned()))
            .collect();
        let preview = shown.get(self.on).map_or(Preview::None, |row| {
            let lines = vec![
                format!("  {}", row.does),
                String::new(),
                format!("  keys    {}", row.keys),
                format!("  action  {}", row.action),
                format!("  where   {}", row.place),
            ];
            Preview::Lines(row.tab.title().to_owned(), lines)
        });
        let title = format!("Help · {}", crate::config::mode_word(&self.mode));
        // Out of the rows of the tab shown.
        let scope = self.found(manager).1;
        let total = self
            .all(manager)
            .iter()
            .filter(|row| scope.is_none_or(|tab| row.tab == tab))
            .count();
        let look = Look {
            title: &title,
            rows: &rows,
            on: self.on,
            query: &self.query,
            hint: "type to find in every tab · Tab narrows",
            total,
            tabs: &tabs,
            tab,
            preview,
            order: Order::Down,
            foot: None,
        };
        let (cursor, listed) = telescope::draw(&look, screen, theme, buf);
        self.listed = listed;
        Some(cursor)
    }

    fn chip(&self) -> &'static str {
        "HELP"
    }
}
