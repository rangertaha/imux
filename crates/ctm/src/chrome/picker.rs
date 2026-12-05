//! The picker: everything there is to go to, open or run, in tabs.
//!
//! Start (restoring the last session), Open (the panes), one tab per
//! group of the host's components (one, Launch, unless the host groups
//! them) and Commands. Typing finds in every tab, by name; the tab
//! showing changes to the first that has a match.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};

use super::list::{self, Row};
use super::{Flow, Input, Overlay, fuzzy, typing_nav};
use crate::app::App;
use crate::command::{Command, PickerTab};
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::{ComponentGroup, Manager};
use crate::text::cells;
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
    "split h",
    "split v",
    "fullscreen toggle",
    "floating toggle",
    "focus mode_toggle",
    "kill",
    "collapse",
    "expand",
    "resize even",
    "mode move",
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
        });
    }
    for text in CATALOG {
        if let Ok(command) = text.parse::<Command>() {
            out.push(Item {
                tab: PickerTab::Commands,
                label: (*text).to_owned(),
                note: manager.key_of(&command).unwrap_or_default(),
                does: Does::Run(command),
            });
        }
    }
    out
}

/// The picker.
pub(crate) struct Picker {
    items: Vec<Item>,
    tabs: Vec<(PickerTab, String)>,
    query: Input,
    tab: PickerTab,
    on: usize,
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
        Self {
            items: items(manager),
            tabs,
            query: Input::default(),
            tab,
            on: 0,
        }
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
    fn view(&self) -> View {
        let matches = fuzzy::filter(&self.query.text, self.items.iter().collect(), |item| {
            &item.label
        });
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

impl<A: App> Overlay<A> for Picker {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        self.refresh(manager);
        let View {
            live,
            showing,
            shown,
            ..
        } = self.view();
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
            return chosen.map_or(Flow::Close, |(item, _)| item.flow());
        }
        self.tab = showing;
        // The navigation typing leaves free; any other key, Ctrl+u among
        // them, is the query's.
        if let Some(on) = typing_nav(chord)
            .and_then(|nav| nav.moved(self.on, shown.len(), usize::from(Self::ROWS)))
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
        self.refresh(manager);
        let View {
            showing,
            shown,
            counts,
            ..
        } = self.view();
        let rows: Vec<Row> = shown
            .into_iter()
            .map(|(item, hits)| Row {
                label: item.label,
                hits,
                note: item.note,
            })
            .collect();
        self.on = self.on.min(rows.len().saturating_sub(1));
        let height = cells(rows.len().max(1)).min(Self::ROWS) + 4;
        let inner = list::frame(
            "Picker",
            layout::overlay(screen.tiling, 76, height),
            theme,
            buf,
        );
        let tabs: Vec<Span<'_>> = counts
            .into_iter()
            .flat_map(|(tab, title, count)| {
                let style = if tab == showing {
                    Theme::chip(theme.focused)
                } else {
                    theme.dim()
                };
                [
                    Span::styled(format!(" {title} {count} "), style),
                    Span::raw(" "),
                ]
            })
            .collect();
        crate::text::put_line(buf, inner.x, inner.y, &Line::from(tabs), inner.width);
        let cursor = list::input(
            "> ",
            &self.query.text,
            "type to find in every tab · ← → or Tab switch tabs · ↑↓ · Enter · Esc",
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
            theme,
            buf,
        );
        let body = Rect::new(
            inner.x,
            inner.y + 2,
            inner.width,
            inner.height.saturating_sub(2),
        );
        if rows.is_empty() {
            list::line(" Nothing matches", body, theme.dim(), buf);
        } else {
            list::draw(&rows, Some(self.on), body, theme, buf);
        }
        Some(cursor)
    }
}
