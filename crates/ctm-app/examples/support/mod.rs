//! What the examples share: [`Demo`], an application on ctm-app's runner
//! (a manager, a hint over the bar, `:q` to leave, `:borders focus|all`),
//! [`Registry`], its components by name, and three components to show
//! things with: [`Lines`] (text), [`Fields`] (name: value lines, each an
//! item the scope's keys move and lock), [`Board`] (a small table, its
//! columns items).

#![allow(dead_code)]

use std::borrow::Cow;
use std::time::Instant;

use ctm::{
    Act, Bind, Component, Components, Config, Direction, Effect, Keymaps, Manager, ModeMap,
    Outcome, PaneCtx, PaneView,
};
use ctm_app::{Application, Flow};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

/// A component's maker: from what it saved, if anything.
pub(crate) type Make = fn(Option<&serde_json::Value>) -> Box<dyn Component>;

/// A maker that holds what it makes from (a list shared with others).
type Maker = Box<dyn Fn(Option<&serde_json::Value>) -> Box<dyn Component>>;

/// The example's components: each its name, title and maker.
pub(crate) struct Registry {
    parts: Vec<(&'static str, &'static str, Maker)>,
}

impl Registry {
    /// Components `parts`, the first the default.
    #[must_use]
    pub(crate) fn new(parts: Vec<(&'static str, &'static str, Make)>) -> Self {
        Self {
            parts: parts
                .into_iter()
                .map(|(name, title, make)| (name, title, Box::new(make) as Maker))
                .collect(),
        }
    }

    /// And component `name`, made by `make`, which may hold what it
    /// makes from.
    #[must_use]
    pub(crate) fn with(
        mut self,
        name: &'static str,
        title: &'static str,
        make: impl Fn(Option<&serde_json::Value>) -> Box<dyn Component> + 'static,
    ) -> Self {
        self.parts.push((name, title, Box::new(make)));
        self
    }
}

impl Components for Registry {
    fn names(&self) -> Vec<String> {
        self.parts
            .iter()
            .map(|(name, ..)| (*name).to_owned())
            .collect()
    }

    fn default_name(&self) -> String {
        self.parts
            .first()
            .map_or_else(String::new, |(name, ..)| (*name).to_owned())
    }

    fn commands(&self) -> Vec<String> {
        vec!["borders".to_owned()]
    }

    fn title(&self, name: &str) -> Option<String> {
        self.parts
            .iter()
            .find(|(part, ..)| *part == name)
            .map(|(_, title, _)| (*title).to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        self.parts
            .iter()
            .find(|(part, ..)| *part == name)
            .map(|(_, _, make)| make(saved))
    }
}

/// An example's application: a manager, what to try said over the bar.
pub(crate) struct Demo {
    manager: Manager,
    hint: String,
    exiting: bool,
    /// Where its session is kept, when it keeps one.
    session: Option<std::path::PathBuf>,
}

impl Demo {
    /// A manager over the default config (and `config`'s lines read over
    /// it) and `registry`, `hint` over the bar.
    #[must_use]
    pub(crate) fn new(registry: Registry, config: &str, hint: &str) -> Self {
        let config = Config::parse(config).unwrap_or_default();
        Self {
            manager: Manager::new(config, Box::new(registry)),
            hint: hint.to_owned(),
            exiting: false,
            session: None,
        }
    }

    /// With its session kept in `file` (in the system's temporary
    /// folder): restored now when there is one, written as it ends.
    /// Whether one was restored.
    pub(crate) fn with_session(&mut self, file: &str) -> bool {
        let path = std::env::temp_dir().join(file);
        let restored = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| ctm::State::from_json(&text).ok())
            .is_some_and(|state| self.manager.restore(state).is_ok());
        self.session = Some(path);
        restored
    }

    /// Runs ctm command `text` (`open notes`, `layout tabbed v`).
    pub(crate) fn command(&mut self, text: &str) {
        if let Err(why) = self.manager.command(text) {
            eprintln!("{text}: {why}");
        }
    }

    /// Runs it on the terminal until the person leaves.
    pub(crate) fn run(mut self) {
        if let Err(why) = ctm_app::run(&mut self) {
            eprintln!("{why:?}");
        }
    }
}

impl Application for Demo {
    type App = ctm::NoApp;

    fn manager(&mut self) -> &mut Manager {
        &mut self.manager
    }

    fn event(&mut self, event: ctm::Event, _now: Instant) -> Flow {
        for effect in self.manager.update(event) {
            match effect {
                Effect::Exit => self.exiting = true,
                Effect::Host(command) => {
                    let outline = command
                        .strip_prefix("borders")
                        .and_then(|value| ctm::Outline::named(value.trim()));
                    if let Some(outline) = outline {
                        self.manager.set_borders(outline);
                    }
                }
                _ => {}
            }
        }
        if self.exiting {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }

    fn exiting(&self) -> bool {
        self.exiting
    }

    fn exit(&mut self) {
        self.exiting = true;
    }

    fn notice(&self) -> Option<&str> {
        Some(&self.hint)
    }

    fn save(&mut self) {
        if let (Some(path), Some(text)) = (&self.session, self.manager.state().to_json()) {
            let _ = std::fs::write(path, text);
        }
    }
}

/// Text, a line a row.
pub(crate) struct Lines {
    title: String,
    lines: Vec<String>,
}

impl Lines {
    /// `lines` under `title`.
    #[must_use]
    pub(crate) fn new(title: &str, lines: &[&str]) -> Self {
        Self {
            title: title.to_owned(),
            lines: lines.iter().map(|line| (*line).to_owned()).collect(),
        }
    }
}

impl Component for Lines {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        for (y, line) in (area.y..area.bottom()).zip(&self.lines) {
            buf.set_stringn(
                area.x + 1,
                y,
                line,
                usize::from(area.width.saturating_sub(1)),
                Style::default(),
            );
        }
    }
}

/// One item of a list: its text, and whether it is locked in its place.
#[derive(Clone)]
struct Item {
    text: String,
    locked: bool,
}

/// Items in an order the person changes: a cursor, a move past locked
/// ones, a lock. What [`Fields`] and [`Board`] keep.
#[derive(Clone)]
struct Order {
    items: Vec<Item>,
    at: usize,
}

impl Order {
    fn of(texts: &[&str]) -> Self {
        Self {
            items: texts
                .iter()
                .map(|text| Item {
                    text: (*text).to_owned(),
                    locked: false,
                })
                .collect(),
            at: 0,
        }
    }

    fn step(&mut self, later: bool) -> bool {
        let next = if later {
            Some(self.at + 1).filter(|next| *next < self.items.len())
        } else {
            self.at.checked_sub(1)
        };
        next.is_some_and(|next| {
            self.at = next;
            true
        })
    }

    fn shift(&mut self, later: bool) -> bool {
        if self.items.get(self.at).is_none_or(|item| item.locked) {
            return false;
        }
        let mut to = self.at;
        loop {
            let next = if later {
                Some(to + 1).filter(|next| *next < self.items.len())
            } else {
                to.checked_sub(1)
            };
            let Some(next) = next else {
                return false;
            };
            to = next;
            if !self.items[to].locked {
                break;
            }
        }
        self.items.swap(self.at, to);
        self.at = to;
        true
    }

    fn lock(&mut self) -> Option<bool> {
        let item = self.items.get_mut(self.at)?;
        item.locked = !item.locked;
        Some(item.locked)
    }

    fn label(&self, at: usize) -> String {
        let item = &self.items[at];
        if item.locked {
            format!("🔒 {}", item.text)
        } else {
            item.text.clone()
        }
    }
}

/// A record's fields, a `name: value` line each, one under another: each
/// an item (`$mod+j` / `$mod+k` along them, `$mod+Shift+j` / `k` move
/// one, `$mod+Shift+x` locks one).
pub(crate) struct Fields {
    title: String,
    order: Order,
}

impl Fields {
    /// `fields` (`name: value`) under `title`.
    #[must_use]
    pub(crate) fn new(title: &str, fields: &[&str]) -> Self {
        Self {
            title: title.to_owned(),
            order: Order::of(fields),
        }
    }
}

impl Component for Fields {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        for (at, y) in (0..self.order.items.len()).zip(area.y..area.bottom()) {
            let style = if at == self.order.at && pane.focused {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let text = self.order.label(at);
            buf.set_stringn(
                area.x + 1,
                y,
                text,
                usize::from(area.width.saturating_sub(1)),
                style,
            );
        }
    }

    fn has_items(&self) -> bool {
        true
    }

    fn focus_item(&mut self, direction: Direction) -> bool {
        matches!(direction, Direction::Up | Direction::Down)
            && self.order.step(direction == Direction::Down)
    }

    fn enter_items(&mut self, from: Direction) {
        if from == Direction::Down {
            self.order.at = self.order.items.len().saturating_sub(1);
        } else if from == Direction::Up {
            self.order.at = 0;
        }
    }

    fn move_item(&mut self, direction: Direction) -> bool {
        matches!(direction, Direction::Up | Direction::Down)
            && self.order.shift(direction == Direction::Down)
    }

    fn lock_item(&mut self) -> Option<bool> {
        self.order.lock()
    }

    fn item_name(&self) -> Option<String> {
        let text = &self.order.items.get(self.order.at)?.text;
        Some(text.split(':').next().unwrap_or(text).to_owned())
    }
}

/// A small table: its columns items, side by side (`$mod+h` / `$mod+l`
/// along them, `$mod+Shift+h` / `l` move one, `$mod+Shift+x` locks one),
/// its rows under them.
pub(crate) struct Board {
    title: String,
    columns: Order,
    /// The headings as made: a column's cells are at its place here.
    made: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Board {
    /// `columns`' headings over `rows`, a cell each column, under `title`.
    #[must_use]
    pub(crate) fn new(title: &str, columns: &[&str], rows: &[&[&str]]) -> Self {
        Self {
            title: title.to_owned(),
            columns: Order::of(columns),
            made: columns.iter().map(|column| (*column).to_owned()).collect(),
            rows: rows
                .iter()
                .map(|row| row.iter().map(|cell| (*cell).to_owned()).collect())
                .collect(),
        }
    }
}

impl Component for Board {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        const WIDE: u16 = 14;
        for (at, item) in self.columns.items.iter().enumerate() {
            let x = area.x + 1 + u16::try_from(at).unwrap_or(0) * WIDE;
            if x >= area.right() {
                break;
            }
            let mut style = Style::default().add_modifier(Modifier::BOLD);
            if at == self.columns.at && pane.focused {
                style = style.add_modifier(Modifier::REVERSED);
            }
            let room = usize::from(WIDE.min(area.right() - x));
            buf.set_stringn(
                x,
                area.y,
                self.columns.label(at).to_uppercase(),
                room,
                style,
            );
            for (y, row) in (area.y + 1..area.bottom()).zip(&self.rows) {
                let cell = row
                    .get(self.column_of(&item.text))
                    .map_or("", String::as_str);
                buf.set_stringn(x, y, cell, room, Style::default());
            }
        }
    }

    fn has_items(&self) -> bool {
        true
    }

    fn focus_item(&mut self, direction: Direction) -> bool {
        matches!(direction, Direction::Left | Direction::Right)
            && self.columns.step(direction == Direction::Right)
    }

    fn enter_items(&mut self, from: Direction) {
        if from == Direction::Right {
            self.columns.at = self.columns.items.len().saturating_sub(1);
        } else if from == Direction::Left {
            self.columns.at = 0;
        }
    }

    fn move_item(&mut self, direction: Direction) -> bool {
        matches!(direction, Direction::Left | Direction::Right)
            && self.columns.shift(direction == Direction::Right)
    }

    fn lock_item(&mut self) -> Option<bool> {
        self.columns.lock()
    }

    fn item_name(&self) -> Option<String> {
        self.columns
            .items
            .get(self.columns.at)
            .map(|item| item.text.clone())
    }
}

impl Board {
    /// The cell a column's heading reads in each row: its place as made.
    fn column_of(&self, heading: &str) -> usize {
        self.made
            .iter()
            .position(|made| made == heading)
            .unwrap_or(0)
    }
}

/// A component with several modes, for the menu's MODES: NORMAL, VISUAL
/// (`v`), INSERT (`i`, typing), REVIEW (no key here enters it: the menu
/// lists it dimmed).
pub(crate) struct Moded {
    typed: String,
}

impl Moded {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            typed: String::new(),
        }
    }
}

impl Component for Moded {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("modes")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let lines = [
            format!("typed: {}", self.typed),
            String::new(),
            "v VISUAL · i INSERT (Esc back) · the menu (Alt+Shift+m) lists them".to_owned(),
            format!("focused: {}", pane.focused),
        ];
        for (y, line) in (area.y..area.bottom()).zip(lines) {
            buf.set_stringn(
                area.x + 1,
                y,
                line,
                usize::from(area.width.saturating_sub(1)),
                Style::default(),
            );
        }
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "modes".to_owned(),
            modes: vec![
                ModeMap::new("normal", "NORMAL").binds([
                    Bind::act("v", "visual", "select").enters_mode("visual"),
                    Bind::act("i", "insert", "type").enters_mode("insert"),
                    Bind::act("x", "clear", "clear what was typed"),
                ]),
                ModeMap::new("visual", "VISUAL")
                    .border(ctm::Border::Thick)
                    .binds([Bind::act("Esc", "normal", "back to NORMAL")]),
                ModeMap::new("insert", "INSERT")
                    .text()
                    .border(ctm::Border::Double)
                    .binds([Bind::act("Esc", "normal", "back to NORMAL")]),
                ModeMap::new("review", "REVIEW")
                    .border(ctm::Border::Rounded)
                    .binds([Bind::act("Esc", "normal", "back to NORMAL")]),
            ],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        match act.action.as_str() {
            "visual" => pane.set_mode("visual"),
            "insert" => pane.set_mode("insert"),
            "normal" => pane.set_mode("normal"),
            "clear" => self.typed.clear(),
            _ => match act.text {
                Some(text) => self.typed.push(text),
                None => return Outcome::Ignored,
            },
        }
        Outcome::Handled
    }
}
