//! The picker: everything there is to go to, open or run, in tabs.
//!
//! Start (restoring the last session), Open (the panes), one tab per
//! group of the host's components (one, Launch, unless the host groups
//! them) and Commands. Typing finds in every tab, by name; the tab
//! showing changes to the first that has a match.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;

use super::list::Row;
use super::telescope::{self, Listed, Look, Order, Preview};
use super::{Flow, Overlay, Query, fuzzy};
use crate::app::App;
use crate::command::{Command, PickerTab};
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::{ComponentGroup, Manager};
use crate::theme::Theme;
use crate::tree::PaneId;

/// The commands the picker and the command line offer by name, besides
/// those that take a direction or a number, which keys are for.
pub(crate) const CATALOG: &[&str] = &[
    "settings",
    "help",
    "tour",
    "map",
    "stats",
    "undo",
    "focus predicted",
    "workspace predicted",
    "workspace back_and_forth",
    "focus parent",
    "focus child",
    "label",
    "layout default",
    "layout toggle split",
    "layout stacking",
    "layout tabbed",
    "layout cards",
    "layout carousel",
    "explore",
    "lock",
    "numbers",
    "errors next",
    "errors previous",
    "errors clear",
    "matches next",
    "matches previous",
    "watch off",
    "notices",
    "notices clear",
    "timer",
    "timer cancel",
    "split h",
    "split v",
    "fullscreen toggle",
    "floating toggle",
    "focus mode_toggle",
    "kill",
    "collapse",
    "expand",
    "resize even",
    "mode resize",
    "exit",
];

/// What choosing an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Does {
    /// Runs a command.
    Run(Command),
    /// Goes to a pane.
    Focus(PaneId),
}

/// An entry of the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// The tab it is in.
    pub(crate) tab: PickerTab,
    /// Its name: what typing finds it by.
    pub(crate) label: String,
    /// What there is to know about it.
    pub(crate) note: String,
    /// What choosing it does.
    pub(crate) does: Does,
    /// What Tab on the command line puts there, when not its name: a
    /// component's command that takes more, its name and a space
    /// (`search `), never its usage.
    pub(crate) completes: Option<String>,
}

impl Item {
    /// What the overlay asks for when the entry is chosen.
    pub(crate) fn flow(&self) -> Flow {
        match &self.does {
            Does::Run(command) => Flow::Run(command.clone()),
            Does::Focus(pane) => Flow::Focus(*pane),
        }
    }
}

/// The tabs, in order, each with its title: Start while a session is
/// offered, Open, the host's groups, Commands.
pub(crate) fn tabs<A: App>(manager: &Manager<A>) -> Vec<(PickerTab, String)> {
    let mut out = Vec::new();
    if manager.offered().is_some() {
        out.push((PickerTab::Start, "Start".to_owned()));
    }
    out.push((PickerTab::Open, "Open".to_owned()));
    for group in manager.component_groups() {
        out.push(match group {
            ComponentGroup::Components { word, title, .. } => (PickerTab::Group(word), title),
            ComponentGroup::Commands => (PickerTab::Commands, "Commands".to_owned()),
        });
    }
    out
}

/// Every entry, tab by tab.
pub(crate) fn items<A: App>(manager: &Manager<A>) -> Vec<Item> {
    let mut out = Vec::new();
    if let Some(state) = manager.offered() {
        out.push(Item {
            tab: PickerTab::Start,
            label: "restore the last session".to_owned(),
            note: format!("{} panes · the state file", state.panes.len()),
            does: Does::Run(Command::Restore),
            completes: None,
        });
    }
    let tree = manager.tree();
    for pane in tree.panes() {
        let workspace = tree
            .workspace_of(pane)
            .map_or_else(String::new, |n| format!("workspace {n}"));
        let focused = if tree.focused() == Some(pane) {
            " · focused"
        } else {
            ""
        };
        out.push(Item {
            tab: PickerTab::Open,
            label: manager.pane_name(pane),
            note: format!("{workspace}{focused}"),
            does: Does::Focus(pane),
            completes: None,
        });
    }
    for group in manager.component_groups() {
        let ComponentGroup::Components { word, members, .. } = group else {
            continue;
        };
        for entry in members {
            out.push(Item {
                tab: PickerTab::Group(word.clone()),
                label: entry.title,
                note: match (entry.about, entry.default) {
                    (Some(about), true) => format!("{about} · default"),
                    (Some(about), false) => about,
                    (None, true) => "component · default".to_owned(),
                    (None, false) => "component".to_owned(),
                },
                does: Does::Run(Command::Open(Some(entry.name))),
                completes: None,
            });
        }
    }
    // The focused pane's own commands, first among the commands.
    for (name, command) in manager.pane_owns().1 {
        out.push(Item {
            tab: PickerTab::Commands,
            label: name,
            note: format!("this pane · {command}"),
            does: Does::Run(command),
            completes: None,
        });
    }
    // Its component's own (a terminal's `scroll`): run as its pane's box
    // runs them; one that takes more is put on the line to finish.
    for (usage, about) in manager.component_commands() {
        let name = usage
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        // Offered only where typing its name runs it: a name ctm or the
        // host takes is theirs (a terminal's `buffers` is ctm's `:ls`).
        if !matches!(manager.resolve(&name), Ok(Command::Pane(_))) {
            continue;
        }
        let more = usage.split_whitespace().nth(1).is_some();
        out.push(Item {
            tab: PickerTab::Commands,
            note: format!("this pane · {about}"),
            does: Does::Run(if more {
                Command::CommandLine(format!("{name} "))
            } else {
                Command::Pane(name.clone())
            }),
            completes: Some(if more { format!("{name} ") } else { name }),
            label: usage,
        });
    }
    // The host's own (imux's `notes`, `chat`, `detach`), as typed.
    for name in manager.host_command_names() {
        out.push(Item {
            tab: PickerTab::Commands,
            note: manager.host_command_about(&name).unwrap_or_default(),
            does: Does::Run(Command::Host(name.clone())),
            label: name,
            completes: None,
        });
    }
    for text in CATALOG {
        if let Ok(command) = text.parse::<Command>() {
            out.push(Item {
                tab: PickerTab::Commands,
                label: (*text).to_owned(),
                note: manager.key_of(&command).unwrap_or_default(),
                does: Does::Run(command),
                completes: None,
            });
        }
    }
    out
}

/// The picker.
pub(crate) struct Picker {
    items: Vec<Item>,
    tabs: Vec<(PickerTab, String)>,
    query: Query,
    tab: PickerTab,
    on: usize,
    /// Where its rows were drawn: what a click picks.
    listed: Option<Listed>,
    /// The pane the row on goes to, by number: previewed as it draws.
    pane_on: Option<u32>,
}

impl Picker {
    /// How many rows it shows at most.
    const ROWS: u16 = 14;

    /// The picker over `manager`'s entries, on `tab`: Launch is the
    /// first of the host's groups.
    pub(crate) fn new<A: App>(manager: &Manager<A>, tab: &PickerTab) -> Self {
        let tabs = tabs(manager);
        let tab = match tab {
            PickerTab::Launch => tabs
                .iter()
                .map(|(tab, _)| tab)
                .find(|tab| matches!(tab, PickerTab::Group(_)))
                .cloned()
                .unwrap_or(PickerTab::Commands),
            other => other.clone(),
        };
        let mut picker = Self {
            items: items(manager),
            tabs,
            query: Query::new("picker"),
            tab,
            on: 0,
            listed: None,
            pane_on: None,
        };
        picker.pane_on = picker.pane_now(manager);
        picker
    }

    /// Reads the entries and the tabs again: a host's components can
    /// arrive while the picker is open (a registry that reads a
    /// service), and a pane can go.
    fn refresh<A: App>(&mut self, manager: &Manager<A>) {
        self.items = items(manager);
        self.tabs = tabs(manager);
    }

    /// What the picker shows for what is typed: the tabs that have a
    /// match, the tab showing (this one, or the first with a match when
    /// it has none), its entries with the characters matched, and how
    /// many entries each tab has.
    fn view<A: App>(&self, manager: &Manager<A>) -> View {
        let boost = self.query.boost(manager);
        let matches = fuzzy::filter_by(
            self.query.text(),
            self.items.iter().collect(),
            |item| &item.label,
            |item| boost(&item.label),
        );
        let count = |tab: &PickerTab| matches.iter().filter(|(item, _)| item.tab == *tab).count();
        let live: Vec<PickerTab> = self
            .tabs
            .iter()
            .map(|(tab, _)| tab.clone())
            .filter(|tab| count(tab) > 0)
            .collect();
        let showing = if live.contains(&self.tab) {
            self.tab.clone()
        } else {
            live.first().cloned().unwrap_or_else(|| self.tab.clone())
        };
        View {
            counts: self
                .tabs
                .iter()
                .map(|(tab, title)| (tab.clone(), title.clone(), count(tab)))
                .collect(),
            shown: matches
                .iter()
                .filter(|(item, _)| item.tab == showing)
                .map(|(item, found)| ((*item).clone(), found.hits.clone()))
                .collect(),
            live,
            showing,
        }
    }
}

/// What the picker shows.
struct View {
    live: Vec<PickerTab>,
    showing: PickerTab,
    shown: Vec<(Item, Vec<usize>)>,
    /// Each tab, its title, and how many entries it has.
    counts: Vec<(PickerTab, String, usize)>,
}

impl Picker {
    /// The pane the row on goes to, by number, as the rows are now.
    fn pane_now<A: App>(&self, manager: &Manager<A>) -> Option<u32> {
        let View { shown, .. } = self.view(manager);
        match shown
            .get(self.on.min(shown.len().saturating_sub(1)))?
            .0
            .does
        {
            Does::Focus(pane) => Some(pane.get()),
            Does::Run(_) => None,
        }
    }

    /// A key, before the pane on is worked out again.
    fn take_key<A: App>(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        self.refresh(manager);
        let View {
            live,
            showing,
            shown,
            ..
        } = self.view(manager);
        // Left and Right move in the query; at its ends, with nowhere to
        // go, they turn the tab, as Tab does.
        let arrow = matches!(chord.key, Key::Left | Key::Right);
        if arrow && self.query.key(chord, manager) {
            return Flow::Stay;
        }
        let turn = match (chord.key, chord.shift) {
            (Key::Right, _) | (Key::Tab, false) => Some(1),
            (Key::Left, _) | (Key::Tab, true) => Some(live.len().saturating_sub(1)),
            _ => None,
        };
        if let Some(turn) = turn {
            if let Some(at) = live.iter().position(|tab| *tab == showing) {
                self.tab = live[(at + turn) % live.len()].clone();
                self.on = 0;
            }
            return Flow::Stay;
        }
        if chord.key == Key::Esc {
            return Flow::Close;
        }
        if chord.key == Key::Enter {
            let chosen = shown.get(self.on.min(shown.len().saturating_sub(1)));
            self.query
                .entered(manager, chosen.map(|(item, _)| item.label.as_str()));
            return chosen.map_or(Flow::Close, |(item, _)| item.flow());
        }
        self.tab = showing;
        // The navigation typing leaves free; any other key, Ctrl+u among
        // them, is the query's.
        let page = self
            .listed
            .map_or(usize::from(Self::ROWS), |listed| listed.page());
        if let Some(on) =
            telescope::nav(chord, Order::Up).and_then(|nav| nav.moved(self.on, shown.len(), page))
        {
            self.on = on;
        } else if self.query.key(chord, manager) {
            self.on = 0;
        }
        Flow::Stay
    }
}

impl<A: App> Overlay<A> for Picker {
    fn kind(&self) -> &'static str {
        "picker"
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let flow = self.take_key(chord, manager);
        self.pane_on = self.pane_now(manager);
        flow
    }

    fn preview_pane(&mut self) -> Option<u32> {
        self.pane_on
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
        self.refresh(manager);
        let View {
            showing,
            shown,
            counts,
            ..
        } = self.view(manager);
        let shown_items: Vec<Item> = shown.iter().map(|(item, _)| item.clone()).collect();
        let rows: Vec<Row> = shown
            .into_iter()
            .map(|(item, hits)| Row {
                label: item.label,
                hits,
                note: item.note,
                tone: crate::component::Tone::Plain,
                chip: String::new(),
            })
            .collect();
        self.on = self.on.min(rows.len().saturating_sub(1));
        let item_on = shown_items.get(self.on);
        self.pane_on = self.pane_now(manager);
        let preview = match (item_on, &manager.shot) {
            (Some(item), Some(shot)) if self.pane_on.is_some() => {
                Preview::Shot(item.label.clone(), shot)
            }
            (Some(item), _) => {
                let does = match &item.does {
                    Does::Run(command) => format!(":{command}"),
                    Does::Focus(pane) => format!("go to pane {}", pane.get()),
                };
                let mut lines = vec![format!("  {}", item.label), String::new()];
                if !item.note.is_empty() {
                    lines.push(format!("  {}", item.note));
                }
                lines.push(format!("  runs  {does}"));
                Preview::Lines(item.tab.word().to_owned(), lines)
            }
            (None, _) => Preview::None,
        };
        let tab = counts
            .iter()
            .position(|(tab, ..)| *tab == showing)
            .unwrap_or_default();
        let title = counts
            .get(tab)
            .map_or_else(|| "Picker".to_owned(), |(_, title, _)| title.clone());
        let total = self.items.iter().filter(|item| item.tab == showing).count();
        let tabs: Vec<String> = counts
            .into_iter()
            .map(|(_, title, count)| format!("{title} {count}"))
            .collect();
        let look = Look {
            title: &title,
            rows: &rows,
            on: self.on,
            query: &self.query,
            hint: "type to find in every tab · ← → or Tab switch tabs",
            total,
            tabs: &tabs,
            tab,
            preview,
            order: Order::Up,
            foot: None,
        };
        let (cursor, listed) = telescope::draw(&look, screen, theme, buf);
        self.listed = listed;
        Some(cursor)
    }
}
