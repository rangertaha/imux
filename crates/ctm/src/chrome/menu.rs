//! The menu, the one there is: the active pane's keys and commands, the
//! workspaces, the modes, the session, help; to reach by the mouse or the
//! keyboard. It opens from the menu's name at the bar's left end (a
//! click, the leader's `s m`, `menu`, a right-click on a pane): a one-line
//! bar over the main bar; an item drops its submenu below it, and a
//! deeper one cascades sideways (left where there is no room to the
//! right). The item chosen says on the command line what it runs and
//! its key, so the menu teaches both.
//!
//! It is made when it opens, from what is there (the composite pattern:
//! a tree of items, each running something or opening more): the
//! component's keys in its mode, grouped as the Space panel groups them
//! (Move, Modes, Actions), what the component adds of its own
//! ([`crate::Component::menu`]: its subject's actions), and Pane, ctm's
//! commands for the pane. Each item shows its key.
//!
//! `/` searches it, as a command palette: every item at any depth, by its
//! label, where it is (`PANE › Layout`), its command and its key, so
//! `spl` finds the splits and `detach` finds Detach; Enter runs the one
//! on, Esc goes back to the menu.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};

mod keys;

use super::list::Row;
use super::telescope::{self, Look, Order, Preview};
use super::{Flow, Overlay};
use crate::app::App;
use crate::command::Command;
use crate::component::MenuEntry;
use crate::keymap::Role;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::text::{cells, fit, width};
use crate::theme::Theme;
use crate::tree::PaneId;

/// What an item does when chosen.
#[derive(Debug, Clone)]
enum Does {
    /// The pane's component's action, as its key would.
    Act(String),
    /// One of ctm's commands.
    Run(Command),
    /// Its items, a level down.
    Open(Vec<Item>),
    /// The mode the pane is in: marked, nothing to do.
    Here,
    /// A mode no key of this mode enters (something else opens it):
    /// listed dimmed, not chosen.
    Dimmed,
    /// Searches the menu (`/`).
    Find,
}

/// The menu searched: what is typed, the items found (where each is,
/// and the item), and the one on.
#[derive(Debug)]
struct Finding {
    query: super::Query,
    found: Vec<(String, Item)>,
    on: usize,
}

/// An item: what it says, its key, what it does.
#[derive(Debug, Clone)]
struct Item {
    label: String,
    key: String,
    does: Does,
}

impl Item {
    fn new(label: &str, key: String, does: Does) -> Self {
        Self {
            label: label.to_owned(),
            key,
            does,
        }
    }
}

/// ctm's commands for a pane, in its Pane menu: what it says, the
/// command.
const PANE: [(&str, &str); 8] = [
    // Its name, typed on the command line (`label NAME`).
    ("Rename", "cmdline label"),
    // Where the next pane opens, as $mod+b and $mod+v: none opened.
    ("Next opens right", "split h"),
    ("Next opens below", "split v"),
    ("Lock", "lock"),
    ("Float", "floating toggle"),
    ("Fullscreen", "fullscreen toggle"),
    ("Status bar", "statusbar"),
    ("Close", "kill"),
];

/// The layouts its Pane menu's Layout offers.
const LAYOUTS: [(&str, &str); 5] = [
    ("Turn split", "layout toggle split"),
    ("Stacked", "layout stacking"),
    ("Cards", "layout cards"),
    ("Carousel", "layout carousel"),
    ("Default", "layout default"),
];

/// Where the tabs go, in its Layout menu's Tabbed.
const TABS: [(&str, &str); 4] = [
    ("Top (Default)", "layout tabbed"),
    ("Left", "layout tabbed left"),
    ("Bottom", "layout tabbed bottom"),
    ("Right", "layout tabbed right"),
];

/// The menu, open on a pane.
pub(crate) struct Menu {
    /// The pane it is the menu of; none for the workspace menu.
    pane: Option<PaneId>,
    items: Vec<Item>,
    /// The item chosen at each level open: the bar's first.
    open: Vec<usize>,
    /// Where each item was drawn, by its path: what a click chooses.
    drawn: Vec<(Rect, Vec<usize>)>,
    /// Searching it (`/`).
    finding: Option<Finding>,
    /// Where the items found were drawn: what a click runs.
    listed_found: Option<telescope::Listed>,
}

impl Menu {
    /// The widest a drop-down is: compact, its labels cut to fit.
    const WIDEST: u16 = 44;

    /// The menu, the one there is (docs/keys.md): PANE, the active
    /// pane's (its keys, what its component adds, rename, split, layout,
    /// send to, close); WORKSPACES, each to go to, New, Rename, Close,
    /// Save and Load layout, Map, Explorer, Timer; MODES, each with the
    /// key into it; KEYS, every key by mode and task ([`keys`]); the
    /// host's own (SESSION); HELP. Opened on PANE.
    pub(crate) fn main<A: App>(manager: &Manager<A>) -> Self {
        Self::opened_on(manager, "PANE")
    }

    /// The menu opened on WORKSPACES (`menu workspace`).
    pub(crate) fn workspaces<A: App>(manager: &Manager<A>) -> Self {
        Self::opened_on(manager, "WORKSPACES")
    }

    /// The menu, section `section` dropped down (the first when it has
    /// none of that name: PANE with no pane focused).
    fn opened_on<A: App>(manager: &Manager<A>, section: &str) -> Self {
        use crate::command::WorkspaceArg;
        let tree = manager.tree();
        let run = |label: &str, command: Command| {
            let key = manager.key_of(&command).unwrap_or_default();
            Item::new(label, key, Does::Run(command))
        };
        let mut list: Vec<Item> = tree
            .workspaces()
            .map(|(n, ws)| {
                let mark = if n == tree.current() { "●" } else { " " };
                let label = if ws.name.is_empty() {
                    format!("{mark} {n}")
                } else {
                    format!("{mark} {n} {}", ws.name)
                };
                // The one showing is where the menu is: `●`, as MODES marks
                // the mode it is in, does nothing (`workspace N` on the
                // current one goes back to the one before).
                if n == tree.current() {
                    Item::new(&label, String::new(), Does::Here)
                } else {
                    run(&label, Command::Workspace(WorkspaceArg::Number(n)))
                }
            })
            .collect();
        let numbers: Vec<u16> = tree.workspaces().map(|(n, _)| n).collect();
        if let Some(free) = (1..=crate::tree::Tree::WORKSPACES).find(|n| !numbers.contains(n)) {
            list.push(run("New", Command::Workspace(WorkspaceArg::Number(free))));
        }
        list.push(run(
            "Rename",
            Command::CommandLine("rename workspace to".to_owned()),
        ));
        list.push(run(
            "Close",
            Command::CommandLine("close workspace".to_owned()),
        ));
        // A host's saved layouts, when it has them: never an item that
        // runs a command no one reads.
        if manager.host_takes("layout save") {
            list.push(run(
                "Save layout",
                Command::CommandLine("layout save".to_owned()),
            ));
        }
        if manager.host_takes("layouts") {
            list.push(run("Load layout", Command::Host("layouts".to_owned())));
        }
        list.push(run("Map", Command::Map));
        list.push(run("Explorer", Command::Explore));
        list.push(run("Timer", Command::CommandLine("timer ".to_owned())));
        let modes = Self::modes_menu(manager);
        let focused = tree.focused();
        let mut items = Vec::new();
        if let Some(pane) = focused {
            items.push(Item::new(
                "PANE",
                String::new(),
                Does::Open(Self::pane_items(manager, pane)),
            ));
        }
        items.push(Item::new("WORKSPACES", String::new(), Does::Open(list)));
        items.push(Item::new("MODES", String::new(), Does::Open(modes)));
        // Every key there is, by mode and by task.
        items.push(Item::new(
            "KEYS",
            String::new(),
            Does::Open(keys::items(manager)),
        ));
        // The host's own (SESSION), after them.
        items.extend(groups(manager, manager.host_menu()));
        items.push(Item::new(
            "HELP",
            String::new(),
            Does::Open(Self::help(manager)),
        ));
        let at = items
            .iter()
            .position(|item| item.label == section)
            .unwrap_or(0);
        Self {
            pane: focused,
            items,
            open: vec![at, 0],
            drawn: Vec::new(),
            finding: None,
            listed_found: None,
        }
    }

    /// MODES: every mode, as the bar's chip names them, each with the key
    /// that enters it from COMMAND (COMMAND's, the key back from VISUAL):
    /// COMMAND, INPUT, VISUAL with the focused pane's reading modes under
    /// it (VISUAL › SCROLL), RESIZE, a config's and extensions' own; the
    /// one on marked.
    fn modes_menu<A: App>(manager: &Manager<A>) -> Vec<Item> {
        let on = manager.mode();
        let mut modes: Vec<Item> = Vec::new();
        for name in keys::modes_in_order(manager.config()) {
            let word = crate::config::mode_word(name);
            let key = if name == crate::config::DEFAULT_MODE {
                // The key back from the mode it is opened in (INPUT's
                // `$mod+i`, not VISUAL's Escape, which INPUT types); from
                // COMMAND itself, VISUAL's.
                let from = if on == crate::config::DEFAULT_MODE {
                    crate::config::VISUAL_MODE
                } else {
                    on
                };
                let back = keys::keys_into(manager, from, name);
                let back = if back.is_empty() {
                    keys::keys_into(manager, crate::config::VISUAL_MODE, name)
                } else {
                    back
                };
                back.split(", ").next().unwrap_or_default().to_owned()
            } else {
                keys::keys_into(manager, crate::config::DEFAULT_MODE, name)
            };
            let deep = manager.focused_deep();
            modes.push(
                if name == on && !(deep && name == crate::config::VISUAL_MODE) {
                    Item::new(&format!("● {word}"), key, Does::Here)
                } else {
                    Item::new(
                        &format!("  {word}"),
                        key,
                        Does::Run(Command::Mode(name.clone())),
                    )
                },
            );
            if name == crate::config::VISUAL_MODE
                && let Some((_, pane_mode, keymaps)) = manager.focused_keymaps()
                && let Some(binds) = keymaps.mode(&pane_mode).map(|mode| mode.binds.clone())
            {
                let key_of = |command: &Command| manager.key_of(command);
                modes.extend(self::modes(
                    &keymaps,
                    &pane_mode,
                    &binds,
                    &key_of,
                    Some("VISUAL"),
                ));
            }
        }
        modes
    }

    /// HELP: for someone who knows none of the keys yet.
    fn help<A: App>(manager: &Manager<A>) -> Vec<Item> {
        let run = |label: &str, command: Command| {
            let key = manager.key_of(&command).unwrap_or_default();
            Item::new(label, key, Does::Run(command))
        };
        vec![
            run("Learn: a five-minute tour", Command::Tour(true)),
            run("Keys and commands", Command::Help),
            run(
                "Search commands",
                Command::Picker(crate::command::PickerTab::Commands),
            ),
            run("Command line", Command::CommandLine(String::new())),
            run(
                "INPUT mode: type into the pane",
                Command::Mode(crate::config::INPUT_MODE.to_owned()),
            ),
            run(
                "VISUAL mode: the tree, the history",
                Command::Mode(crate::config::VISUAL_MODE.to_owned()),
            ),
            run("The leader's keys", Command::Leader),
            Item::new("Find in this menu", "/".to_owned(), Does::Find),
        ]
    }

    /// Every item that does something, at any depth, with where it is:
    /// `PANE › Layout`.
    fn leaves(&self) -> Vec<(String, Item)> {
        fn walk(items: &[Item], path: &str, out: &mut Vec<(String, Item)>) {
            for item in items {
                match &item.does {
                    Does::Open(inside) => {
                        let deeper = if path.is_empty() {
                            item.label.clone()
                        } else {
                            format!("{path} › {}", item.label)
                        };
                        walk(inside, &deeper, out);
                    }
                    Does::Run(_) | Does::Act(_) => out.push((path.to_owned(), item.clone())),
                    Does::Here | Does::Dimmed | Does::Find => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, "", &mut out);
        out
    }

    /// The items found for the query, the best first: by the label, where
    /// it is, its command and its key.
    fn find<A: App>(&mut self, manager: &Manager<A>) {
        let leaves = self.leaves();
        let Some(finding) = self.finding.as_mut() else {
            return;
        };
        finding.on = 0;
        let searched: Vec<((String, Item), String)> = leaves
            .into_iter()
            .map(|(path, item)| {
                let command = match &item.does {
                    Does::Run(command) => command.to_string(),
                    Does::Act(action) => action.clone(),
                    _ => String::new(),
                };
                let text = format!("{} · {path} · {command} · {}", item.label, item.key);
                ((path, item), text)
            })
            .collect();
        let boost = finding.query.boost(manager);
        finding.found = super::fuzzy::filter_by(
            finding.query.text(),
            searched,
            |(_, text)| text.as_str(),
            |((_, item), _)| boost(&item.label),
        )
        .into_iter()
        .map(|((found, _), _)| found)
        .collect();
    }

    /// Runs `item`: its command, or its action on the pane.
    fn run<A: App>(&self, item: Item, manager: &mut Manager<A>) -> Flow {
        match item.does {
            Does::Run(command) => Flow::Run(command),
            Does::Act(action) => {
                // The bar's menu has no pane: the focused one's.
                if let Some(pane) = self.pane.or_else(|| manager.tree().focused()) {
                    manager.act_on_pane(pane, &action);
                }
                Flow::Close
            }
            Does::Open(_) | Does::Here | Does::Dimmed | Does::Find => Flow::Stay,
        }
    }

    /// Starts searching it.
    fn start_finding<A: App>(&mut self, manager: &Manager<A>) {
        self.finding = Some(Finding {
            query: super::Query::new("menu"),
            found: Vec::new(),
            on: 0,
        });
        self.find(manager);
    }

    /// A key while searching it.
    fn finding_key<A: App>(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let page = self.listed_found.map_or(1, |listed| listed.page());
        let Some(finding) = self.finding.as_mut() else {
            return Flow::Stay;
        };
        match chord.key {
            Key::Esc => self.finding = None,
            Key::Enter => {
                let chosen = finding.found.get(finding.on).cloned();
                finding.query.entered(
                    manager,
                    chosen.as_ref().map(|(_, item)| item.label.as_str()),
                );
                // Nothing matches: closed, as every finder closes on it.
                return chosen.map_or(Flow::Close, |(_, item)| self.run(item, manager));
            }
            // As every finder moves: the rows run up from the prompt.
            _ => {
                if let Some(on) = telescope::nav(chord, Order::Up)
                    .and_then(|nav| nav.moved(finding.on, finding.found.len(), page))
                {
                    finding.on = on;
                } else if finding.query.key(chord, manager) {
                    self.find(manager);
                }
            }
        }
        Flow::Stay
    }

    /// The items found, as every finder shows them ([`telescope`]): the
    /// one on's place, key and what it runs beside them.
    fn draw_finding(
        &mut self,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        self.listed_found = None;
        let finding = self.finding.as_ref()?;
        let rows: Vec<Row> = finding
            .found
            .iter()
            .map(|(path, item)| {
                let note = match (path.is_empty(), item.key.is_empty()) {
                    (false, false) => format!("{path} · {}", item.key),
                    (false, true) => path.clone(),
                    (true, _) => item.key.clone(),
                };
                Row::matched(item.label.clone(), note, finding.query.text())
            })
            .collect();
        let preview = finding
            .found
            .get(finding.on)
            .map_or(Preview::None, |(path, item)| {
                let runs = match &item.does {
                    Does::Run(command) => format!(":{command}"),
                    Does::Act(action) => action.clone(),
                    _ => String::new(),
                };
                let mut lines = vec![format!("  {}", item.label), String::new()];
                for (name, value) in [("where", path), ("key", &item.key), ("runs", &runs)] {
                    if !value.is_empty() {
                        lines.push(format!("  {name:<6} {value}"));
                    }
                }
                Preview::Lines("Menu item".to_owned(), lines)
            });
        let total = self.leaves().len();
        let look = Look {
            title: "Menu",
            rows: &rows,
            on: finding.on,
            query: &finding.query,
            hint: "every item at any depth",
            total,
            tabs: &[],
            tab: 0,
            preview,
            order: Order::Up,
            foot: None,
        };
        let (cursor, listed) = telescope::draw(&look, screen, theme, buf);
        self.listed_found = listed;
        Some(cursor)
    }

    /// The PANE drop-down for pane `pane` (the focused one): its
    /// component's keys in its mode, what it adds, then ctm's commands
    /// for a pane (rename, split, layout, send to, close).
    fn pane_items<A: App>(manager: &Manager<A>, pane: PaneId) -> Vec<Item> {
        let mut items = Vec::new();
        if let Some((_, mode, keymaps)) = manager.focused_keymaps()
            && let Some(binds) = keymaps.mode(&mode).map(|mode| mode.binds.clone())
        {
            let group = |keep: &dyn Fn(&crate::keymap::Bind) -> bool| -> Vec<Item> {
                binds
                    .iter()
                    .filter(|bind| bind.role != Role::Operator && keep(bind))
                    .map(|bind| {
                        Item::new(
                            &bind.title(),
                            bind.keys_text(),
                            Does::Act(bind.action.clone()),
                        )
                    })
                    .collect()
            };
            for (title, inside) in [
                (
                    "MOVE",
                    group(&|bind| bind.role == Role::Motion && bind.enters.is_none()),
                ),
                (
                    "MODES",
                    modes(
                        &keymaps,
                        &mode,
                        &binds,
                        &|command| manager.key_of(command),
                        None,
                    ),
                ),
                (
                    "ACTIONS",
                    group(&|bind| bind.role == Role::Act && bind.enters.is_none()),
                ),
            ] {
                if !inside.is_empty() {
                    items.push(Item::new(title, String::new(), Does::Open(inside)));
                }
            }
        }
        items.extend(groups(manager, manager.pane_menu(pane)));
        let run = |label: &str, text: &str| -> Option<Item> {
            let command: Command = text.parse().ok()?;
            let key = if command == Command::StatusBar {
                // A pane key, not a chord: `zS` unless the component
                // took `g` or a `map` line moved it.
                manager
                    .focused_keymaps()
                    .and_then(|(_, _, keymaps)| {
                        keymaps.modes.first().and_then(|first| {
                            first
                                .binds
                                .iter()
                                .find(|bind| bind.action == "status-bar")
                                .map(crate::keymap::Bind::keys_text)
                        })
                    })
                    .unwrap_or_default()
            } else {
                manager.key_of(&command).unwrap_or_default()
            };
            Some(Item::new(label, key, Does::Run(command)))
        };
        let mut pane_items: Vec<Item> = PANE
            .iter()
            .filter_map(|(label, text)| run(label, text))
            .collect();
        // A level further: its layout, and the workspace to send it to.
        let mut layouts: Vec<Item> = LAYOUTS
            .iter()
            .filter_map(|(label, text)| run(label, text))
            .collect();
        let tabs: Vec<Item> = TABS
            .iter()
            .filter_map(|(label, text)| run(label, text))
            .collect();
        layouts.insert(1, Item::new("Tabbed", String::new(), Does::Open(tabs)));
        pane_items.insert(3, Item::new("Layout", String::new(), Does::Open(layouts)));
        let send: Vec<Item> = (1..=crate::tree::Tree::WORKSPACES)
            .filter_map(|n| {
                run(
                    &format!("Workspace {n}"),
                    &format!("move container to workspace {n}"),
                )
            })
            .collect();
        pane_items.insert(4, Item::new("Send to", String::new(), Does::Open(send)));
        items.extend(pane_items);
        items
    }

    /// The menu's ground: the tab line's band, its text muted.
    fn band(theme: &Theme) -> Style {
        Style::default().fg(theme.muted).bg(theme.tabs)
    }

    /// The items of the level `depth` levels down the open path.
    /// What the item chosen does, said on the command line's row, so the
    /// menu teaches: the command to type after `:`, and its key.
    fn teaching<A: App>(&self, manager: &Manager<A>) -> Option<String> {
        let depth = self.open.len().checked_sub(1)?;
        let item = self.level(depth).get(self.open[depth])?;
        let what = match &item.does {
            Does::Run(command) => format!(":{command}"),
            Does::Act(action) => action.clone(),
            Does::Open(items) => format!("{} items  →", items.len()),
            Does::Here => "already here: the mode the pane is in, the workspace showing".to_owned(),
            Does::Dimmed => "no key of this mode enters it".to_owned(),
            Does::Find => "type to find any item, its command or its key".to_owned(),
        };
        let key = if item.key.is_empty() {
            match &item.does {
                Does::Run(command) => manager.key_of(command).unwrap_or_default(),
                _ => String::new(),
            }
        } else {
            item.key.clone()
        };
        Some(if key.is_empty() {
            format!(" {what}")
        } else {
            format!(" {what}   key: {key}")
        })
    }

    fn draw_teaching<A: App>(
        &self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) {
        let line = screen.line;
        if line.is_empty() {
            return;
        }
        let Some(text) = self.teaching(manager) else {
            return;
        };
        buf.set_style(line, theme.dim());
        for x in line.x..line.x + line.width {
            buf[(x, line.y)].set_symbol(" ");
        }
        buf.set_string(
            line.x,
            line.y,
            fit(&text, usize::from(line.width)),
            theme.dim(),
        );
    }

    fn level(&self, depth: usize) -> &[Item] {
        let mut items: &[Item] = &self.items;
        for at in self.open.iter().take(depth) {
            match items.get(*at).map(|item| &item.does) {
                Some(Does::Open(inside)) => items = inside,
                _ => return &[],
            }
        }
        items
    }

    /// Chooses the item the open path ends on: its submenu opens, or it
    /// runs and the menu closes.
    fn choose<A: App>(&mut self, manager: &mut Manager<A>) -> Flow {
        let depth = self.open.len() - 1;
        let Some(item) = self.level(depth).get(self.open[depth]).cloned() else {
            return Flow::Stay;
        };
        match item.does {
            Does::Open(inside) if !inside.is_empty() => {
                self.open.push(0);
                Flow::Stay
            }
            Does::Find => {
                self.start_finding(manager);
                Flow::Stay
            }
            _ => self.run(item, manager),
        }
    }

    /// Each item's underlined letter at a level: its first not taken by
    /// one before it, nor one of the keys that move (`h` `j` `k` `l`).
    fn letters(items: &[Item]) -> Vec<Option<(usize, char)>> {
        let mut taken: Vec<char> = Vec::new();
        items
            .iter()
            .map(|item| {
                let found = item.label.chars().enumerate().find(|(_, c)| {
                    c.is_alphanumeric()
                        && !matches!(c.to_ascii_lowercase(), 'h' | 'j' | 'k' | 'l')
                        && !taken.contains(&c.to_ascii_lowercase())
                });
                if let Some((_, c)) = found {
                    taken.push(c.to_ascii_lowercase());
                }
                found
            })
            .collect()
    }

    /// Draws `text` at (`x`, `y`), its letter `letter` underlined.
    fn put(
        buf: &mut Buffer,
        (x, y): (u16, u16),
        text: &str,
        letter: Option<(usize, char)>,
        style: Style,
    ) {
        // Off the screen (a terminal too small for it): nothing.
        if !buf.area.contains(Position::new(x, y)) {
            return;
        }
        let room = usize::from(buf.area.right() - x);
        buf.set_stringn(x, y, text, room, style);
        if let Some((at, _)) = letter
            && let Some(cell) = buf.cell_mut((x + cells(at + 1), y))
        {
            cell.set_style(style.add_modifier(Modifier::UNDERLINED));
        }
    }

    /// Draws the drop-down of level `depth` at `area`, recording where
    /// each item went.
    fn draw_box(&mut self, depth: usize, area: Rect, theme: &Theme, buf: &mut Buffer) -> usize {
        // Within the screen, or not at all.
        let area = area.intersection(buf.area);
        if area.width < 3 || area.height < 1 {
            return 0;
        }
        let items = self.level(depth).to_vec();
        let letters = Self::letters(&items);
        crate::text::clear(buf, area);
        // The tab line's colours: its band, the chosen one inverted in
        // the accent, keys in the accent; no border, the band its edge.
        let band = Self::band(theme);
        buf.set_style(area, band);
        let inner = area;
        let wide = usize::from(inner.width);
        // Longer than its room: it scrolls, the chosen item in sight.
        let room = usize::from(inner.height).max(1);
        let chosen = self.open.get(depth).copied().unwrap_or(0);
        let first = chosen.saturating_sub(room - 1);
        for (at, item) in items.iter().enumerate().skip(first).take(room) {
            let y = inner.y + cells(at - first);
            let on = self.open.get(depth) == Some(&at);
            let (label_style, key_style) = if on {
                let chosen = theme.selected_row().add_modifier(Modifier::BOLD);
                (chosen, chosen)
            } else if matches!(item.does, Does::Dimmed) {
                let dim = band.fg(theme.muted).add_modifier(Modifier::DIM);
                (dim, dim)
            } else if matches!(item.does, Does::Here) {
                let here = band.fg(theme.text).add_modifier(Modifier::BOLD);
                (here, here)
            } else {
                (band.fg(theme.text), band.fg(theme.focused))
            };
            let more = if matches!(item.does, Does::Open(_)) {
                "›"
            } else {
                item.key.as_str()
            };
            // The key whole when the label leaves it room; else half each.
            let more = fit(
                more,
                wide.saturating_sub(width(&item.label).min(wide / 2) + 3),
            );
            let label_room = wide.saturating_sub(width(&more) + 3);
            let label = format!(" {:<label_room$} ", fit(&item.label, label_room));
            buf.set_style(Rect::new(inner.x, y, inner.width, 1), label_style);
            Self::put(buf, (inner.x, y), &label, letters[at], label_style);
            let key_x = inner.x + inner.width.saturating_sub(cells(width(&more) + 1));
            Self::put(buf, (key_x, y), &more, None, key_style);
            let mut path: Vec<usize> = self.open.iter().take(depth).copied().collect();
            path.push(at);
            self.drawn
                .push((Rect::new(inner.x, y, inner.width, 1), path));
        }
        first
    }
}

/// Groups a component or the host adds to a menu, each a heading of one
/// word in capitals (as the bar's others) over its items; an item whose
/// action is `:line` runs one of ctm's commands, its key the one bound.
fn groups<A: App>(manager: &Manager<A>, groups: Vec<(String, Vec<MenuEntry>)>) -> Vec<Item> {
    groups
        .into_iter()
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(title, entries)| {
            let inside = entries
                .into_iter()
                .map(|entry| {
                    let command = entry
                        .action
                        .strip_prefix(':')
                        .and_then(|line| line.parse::<Command>().ok());
                    match command {
                        Some(command) => {
                            let key = if entry.key.is_empty() {
                                manager.key_of(&command).unwrap_or_default()
                            } else {
                                entry.key
                            };
                            Item::new(&entry.label, key, Does::Run(command))
                        }
                        None => Item::new(&entry.label, entry.key, Does::Act(entry.action)),
                    }
                })
                .collect();
            let word = title.split_whitespace().next().unwrap_or("").to_uppercase();
            Item::new(&word, String::new(), Does::Open(inside))
        })
        .collect()
}

/// The width a drop-down of `items` takes, within `most`: a label and
/// its key, a space either side and between.
fn box_width(items: &[Item], most: u16) -> u16 {
    let wide = items
        .iter()
        .map(|item| {
            let more = if matches!(item.does, Does::Open(_)) {
                1
            } else {
                width(&item.key)
            };
            width(&item.label) + more + 3
        })
        .max()
        .unwrap_or(10);
    u16::try_from(wide).unwrap_or(u16::MAX).min(most).max(6)
}

impl<A: App> Overlay<A> for Menu {
    fn kind(&self) -> &'static str {
        "menu"
    }

    fn via(&self) -> ctm_core::operator::Via {
        ctm_core::operator::Via::Menu
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        if self.finding.is_some() {
            return self.finding_key(chord, manager);
        }
        if chord.key == Key::Char('/') && !chord.ctrl && !chord.alt {
            self.start_finding(manager);
            return Flow::Stay;
        }
        let depth = self.open.len() - 1;
        let count = self.level(depth).len().max(1);
        let on = self.open[depth];
        let bar = depth == 0;
        // Enter, or on the bar down: open or run.
        if chord.key == Key::Enter || (bar && matches!(chord.key, Key::Down | Key::Char('j'))) {
            return self.choose(manager);
        }
        // In a drop-down across: a submenu opens; on anything else, the
        // next menu of the bar drops down, as menu bars do. Never runs.
        if !bar && matches!(chord.key, Key::Right | Key::Char('l')) {
            let opens = self
                .level(depth)
                .get(on)
                .is_some_and(|item| matches!(&item.does, Does::Open(inside) if !inside.is_empty()));
            if opens {
                return self.choose(manager);
            }
            let tops = self.level(0).len().max(1);
            let next = (self.open[0] + 1) % tops;
            let drops = self
                .level(0)
                .get(next)
                .is_some_and(|item| matches!(&item.does, Does::Open(inside) if !inside.is_empty()));
            self.open = if drops { vec![next, 0] } else { vec![next] };
            return Flow::Stay;
        }
        match chord.key {
            // Backspace goes back a level, as in the leader's panel.
            Key::Esc | Key::Backspace => {
                return if bar {
                    Flow::Close
                } else {
                    self.open.pop();
                    Flow::Stay
                };
            }
            Key::Left | Key::Char('h') if bar => self.open[0] = (on + count - 1) % count,
            Key::Right | Key::Char('l') if bar => self.open[0] = (on + 1) % count,
            Key::Left | Key::Char('h') => {
                self.open.pop();
            }
            // Down and Up stop at the ends, as every list's do; moved by
            // the keys every list takes (its letters are its items', so j
            // and k, but not g G).
            Key::Char('j') if !bar => self.open[depth] = (on + 1).min(count - 1),
            Key::Char('k') if !bar => self.open[depth] = on.saturating_sub(1),
            Key::Home if !bar => self.open[depth] = 0,
            Key::End if !bar => self.open[depth] = count - 1,
            _ if !bar
                && let Some(to) = super::NavKeys::default()
                    .read(chord, true)
                    .and_then(|nav| nav.moved(on, count, count)) =>
            {
                self.open[depth] = to;
            }
            Key::Down | Key::Char('j') => self.open[depth] = (on + 1).min(count - 1),
            Key::Up | Key::Char('k') => self.open[depth] = on.saturating_sub(1),
            // A plain letter: `$mod`+x and Ctrl+x are not its letter.
            Key::Char(c) if !chord.ctrl && !chord.alt && !chord.modifier => {
                let letters = Self::letters(self.level(depth));
                if let Some(at) = letters
                    .iter()
                    .position(|letter| letter.is_some_and(|(_, l)| l.eq_ignore_ascii_case(&c)))
                {
                    self.open[depth] = at;
                    return self.choose(manager);
                }
            }
            _ => {}
        }
        Flow::Stay
    }

    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        if self.finding.is_some() {
            return match telescope::Click::of(self.listed_found, at) {
                telescope::Click::Row(row) => {
                    if let Some(finding) = self.finding.as_mut() {
                        finding.on = row;
                    }
                    self.finding_key(Chord::plain(Key::Enter), manager)
                }
                telescope::Click::Inside => Flow::Stay,
                telescope::Click::Outside => self.finding_key(Chord::plain(Key::Esc), manager),
            };
        }
        let Some(path) = self
            .drawn
            .iter()
            .rev()
            .find(|(area, _)| area.contains(at))
            .map(|(_, path)| path.clone())
        else {
            return Flow::Close;
        };
        self.open = path;
        self.choose(manager)
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        self.drawn.clear();
        let tiling = screen.tiling;
        let inside = tiling;
        let letters = Self::letters(&self.items);
        let labels: Vec<String> = self
            .items
            .iter()
            .map(|item| format!(" {} ", item.label))
            .collect();
        let total: u16 = labels.iter().map(|label| cells(width(label))).sum();
        // Its bar over the main bar, from its left end, where the menu's
        // name is; its drop-downs below (above, the bar at the foot).
        let (y, right) = (
            screen.bar.y,
            (screen.bar.x + total + 1).min(screen.bar.x + screen.bar.width + 1),
        );
        let up = screen.bar.y > tiling.y;
        let room = inside.width.saturating_sub(2);
        let mut x = right.saturating_sub(1 + total.min(room));
        let start = x;
        let band = Self::band(theme);
        buf.set_style(
            Rect::new(start, y, right.saturating_sub(1) - start, 1),
            band,
        );
        for (at, label) in labels.iter().enumerate() {
            let wide = cells(width(label)).min(right.saturating_sub(1).saturating_sub(x));
            if wide == 0 {
                break;
            }
            let style = if self.open[0] == at {
                theme.selected_row().add_modifier(Modifier::BOLD)
            } else {
                band.add_modifier(Modifier::BOLD)
            };
            Self::put(
                buf,
                (x, y),
                &fit(label, usize::from(wide)),
                letters[at],
                style,
            );
            self.drawn.push((Rect::new(x, y, wide, 1), vec![at]));
            x += wide;
        }
        if self.finding.is_some() {
            return self.draw_finding(screen, theme, buf);
        }
        // The drop-downs, each below or beside the one before.
        let mut parent: Option<(Rect, usize)> = None;
        for depth in 1..self.open.len() {
            let items = self.level(depth).to_vec();
            if items.is_empty() {
                break;
            }
            let wide = box_width(&items, inside.width.clamp(6, Self::WIDEST));
            // Within the tiling: below the bar, above the command line; or
            // from the main bar at the foot, above it.
            let bottom = if up { y } else { tiling.y + tiling.height };
            let room = if up {
                y.saturating_sub(tiling.y)
            } else {
                bottom.saturating_sub(y + 1)
            };
            let high = u16::try_from(items.len()).unwrap_or(u16::MAX).min(room);
            let area = match parent {
                None => {
                    let under = self
                        .drawn
                        .iter()
                        .find(|(_, path)| path.as_slice() == [self.open[0]])
                        .map_or(start, |(area, _)| area.x);
                    // Within the screen: a list near the bar's right end
                    // goes leftward as far as it needs.
                    let limit = screen.bar.x + screen.bar.width;
                    let x = under.min(limit.saturating_sub(wide)).max(inside.x);
                    let top = if up { y.saturating_sub(high) } else { y + 1 };
                    Rect::new(x, top, wide, high)
                }
                Some((parent, first)) => {
                    let row = parent.y + cells(self.open[depth - 1].saturating_sub(first));
                    let x = if parent.x + parent.width + wide <= tiling.x + tiling.width {
                        parent.x + parent.width
                    } else {
                        parent.x.saturating_sub(wide)
                    };
                    let row = row.min(bottom.saturating_sub(high));
                    Rect::new(x, row, wide, high.min(bottom.saturating_sub(row)))
                }
            };
            let first = self.draw_box(depth, area, theme, buf);
            parent = Some((area, first));
        }
        self.draw_teaching(manager, screen, theme, buf);
        None
    }

    fn chip(&self) -> &'static str {
        "MENU"
    }
}

/// The MODES submenu: each of the pane's modes by its word (its name
/// beside when another mode shares the word: `INPUT (filter)`, the
/// default mode's word alone), the one
/// it is in marked; another mode is a sub-mode of the default one, said
/// so (`NORMAL › SCROLL`). A mode a key of this one enters runs that key
/// (a submenu of them when several do); else the key of `pane <mode>`,
/// when one is bound (a terminal's SCROLL, `$mod+PageUp`); the default mode
/// is `Esc`'s; one nothing enters is dimmed. `under` a mode's word
/// (VISUAL), only the pane's reading modes (not its first, nor taking
/// text), each said to be below it: `VISUAL › SCROLL`.
fn modes(
    keymaps: &crate::keymap::Keymaps,
    current: &str,
    binds: &[crate::keymap::Bind],
    key_of: &dyn Fn(&Command) -> Option<String>,
    under: Option<&str>,
) -> Vec<Item> {
    let default = keymaps.default_mode().unwrap_or_default();
    let items: Vec<Item> = keymaps
        .modes
        .iter()
        .filter(|mode| under.is_none() || (mode.name != default && !mode.text))
        .map(|mode| {
            let shared = keymaps
                .modes
                .iter()
                .filter(|other| other.word == mode.word)
                .count()
                > 1;
            // The default mode says so: a terminal's TERM, where every key
            // typed goes to its program.
            let word = if shared && mode.name != default {
                format!("{} ({})", mode.word, mode.name)
            } else if mode.name == default {
                format!("{} (Default)", mode.word)
            } else {
                mode.word.clone()
            };
            // A sub-mode of the default one (NORMAL › SCROLL), or of `under`.
            let word = match (under, keymaps.mode(default)) {
                (Some(under), _) => format!("{under} › {}", mode.word),
                (None, Some(parent)) if mode.name != default => {
                    format!("{} › {word}", parent.word)
                }
                _ => word,
            };
            if mode.name == current {
                return Item::new(&format!("● {word}"), String::new(), Does::Here);
            }
            let label = format!("  {word}");
            let entering: Vec<&crate::keymap::Bind> = if mode.name == default {
                // Back to the default mode: the key leaving this one.
                binds
                    .iter()
                    .filter(|bind| bind.keys_text() == "Esc")
                    .take(1)
                    .collect()
            } else {
                binds
                    .iter()
                    .filter(|bind| bind.enters.as_deref() == Some(mode.name.as_str()))
                    .collect()
            };
            match entering.as_slice() {
                [] => {
                    let command = Command::Pane(mode.name.clone());
                    match key_of(&command) {
                        Some(key) if mode.name != default => {
                            Item::new(&label, key, Does::Run(command))
                        }
                        _ => Item::new(&label, String::new(), Does::Dimmed),
                    }
                }
                [bind] => Item::new(&label, bind.keys_text(), Does::Act(bind.action.clone())),
                several => Item::new(
                    &label,
                    String::new(),
                    Does::Open(
                        several
                            .iter()
                            .map(|bind| {
                                Item::new(
                                    &bind.title(),
                                    bind.keys_text(),
                                    Does::Act(bind.action.clone()),
                                )
                            })
                            .collect(),
                    ),
                ),
            }
        })
        .collect();
    items
}
