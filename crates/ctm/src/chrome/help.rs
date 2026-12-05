//! Help: every key and command, from the keymaps and the config as they
//! are, so it is never out of date.
//!
//! Tabs: This pane (the focused component's keys, its current mode
//! first), Motions, Tree (`$mod`, VISUAL, RESIZE), Leader, Commands, All.
//! Typing finds across every tab; Enter on a command runs it, on a key
//! says where it is bound; Esc closes.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;

use super::list::{self, Row};
use super::{Flow, Input, Overlay, typing_nav};
use crate::app::App;
use crate::command::Command;
use crate::config::{DEFAULT_MODE, Leader};
use crate::keymap::Role;
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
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
    let mut bound = |place: &str, of_mode: &str, with_mod: bool| {
        for (chord, command) in config.modes.get(of_mode).into_iter().flatten() {
            if chord.modifier == with_mod {
                out.push(HelpRow {
                    place: place.to_owned(),
                    keys: manager.show_chord(*chord),
                    does: command.to_string(),
                    tab: HelpTab::Tree,
                    action: command.to_string(),
                });
            }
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
    leader(&config.leader, "Space", &mut out);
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
    query: Input,
    on: usize,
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
            query: Input::default(),
            on: 0,
            made: std::cell::OnceCell::new(),
        }
    }

    /// Every key and command, made once.
    fn all<A: App>(&self, manager: &Manager<A>) -> &[HelpRow] {
        self.made.get_or_init(|| rows(manager, &self.mode))
    }

    /// The rows shown: the tab's (every tab's while finding), matching
    /// what was typed.
    fn shown<A: App>(&self, manager: &Manager<A>) -> Vec<HelpRow> {
        let all = self.all(manager).to_vec();
        let finding = !self.query.text.is_empty();
        let in_tab: Vec<HelpRow> = all
            .into_iter()
            .filter(|row| finding || self.tab.is_none_or(|tab| row.tab == tab))
            .collect();
        if !finding {
            return in_tab;
        }
        // What it does first, then its action and keys: `split`, `$mod+v`
        // and `focus left` all find theirs.
        let searched: Vec<(HelpRow, String)> = in_tab
            .into_iter()
            .map(|row| {
                let text = format!("{} · {} · {}", row.does, row.action, row.keys);
                (row, text)
            })
            .collect();
        super::fuzzy::filter(&self.query.text, searched, |(_, text)| text.as_str())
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
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        match chord.key {
            Key::Esc => return Flow::Close,
            Key::Tab => {
                self.turn(chord.shift, manager);
                return Flow::Stay;
            }
            Key::Enter => {
                let shown = self.shown(manager);
                let Some(row) = shown.get(self.on) else {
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
        if let Some(on) = typing_nav(chord).and_then(|nav| nav.moved(self.on, len, 20)) {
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
        let rows: Vec<Row> = self
            .shown(manager)
            .into_iter()
            .map(|row| Row::new(format!("{:<10} {}", row.keys, row.does), row.place))
            .collect();
        self.on = self.on.min(rows.len().saturating_sub(1));
        // A floating pane in the middle of the screen.
        let area = layout::floating(screen.whole());
        let tabs: Vec<String> = self
            .present(manager)
            .into_iter()
            .map(|tab| (Some(tab), tab.title()))
            .chain(std::iter::once((None, "All")))
            .map(|(tab, title)| {
                if tab == self.tab {
                    format!("[{title}]")
                } else {
                    title.to_owned()
                }
            })
            .collect();
        let title = format!(
            "Help · {} — {}",
            crate::config::mode_word(&self.mode),
            tabs.join(" ")
        );
        let inner = list::frame(&title, area, theme, buf);
        let cursor = list::input(
            "find: ",
            &self.query.text,
            "type to find · Tab tabs · Enter · Esc",
            inner,
            theme,
            buf,
        );
        let below = ratatui::layout::Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(1),
        );
        list::draw(&rows, Some(self.on), below, theme, buf);
        Some(cursor)
    }

    fn chip(&self) -> &'static str {
        "HELP"
    }
}
