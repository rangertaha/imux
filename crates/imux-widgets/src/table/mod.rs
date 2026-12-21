//! A table: columns and rows a source sends ([`model`]), worked with keys
//! and the mouse, with a menu (its input, its columns, its alerts) and
//! actions on rows, each with a form of [`crate::input`] fields. Made to
//! be filled by anything (a script, a plugin, a service, a program
//! writing JSON) and shown anywhere (a pane of its own, a part of one).
//!
//! [`Table`] takes the source's messages ([`Table::apply`]), keys
//! ([`Table::key`]), clicks and the wheel, and draws itself
//! ([`Table::render`]); what the person did comes out as [`Event`]s
//! ([`Table::take_events`]) for whatever holds it to tell the source.
//!
//! Its keys: `h j k l` (and the arrows) move, `k` from the first row up
//! to the headings, where `s` (or Enter) sorts by the column; on a row
//! `a` opens its actions (an action's key runs it), Enter picks it; `m`
//! opens the menu: Input, Columns (`j/k`, `h/l` move a column earlier or
//! later, Enter hides or shows it, `s` sorts), Alerts (Enter goes to an
//! alert's row, `c` clears). The mouse: a heading, a row, the `M` on the
//! headings (the menu), a row's `A` (its actions).
//!
//! Only the rows in sight are drawn; a sort is made again only when the
//! rows or the sort changed; a column's numbers are worked out only
//! while the Columns tab shows them, once for each change of the rows.
//!
//! ```
//! use imux_widgets::table::Table;
//! use serde_json::json;
//!
//! let mut table = Table::new(i3tui_tiles::Theme::default());
//! assert!(table.apply(&json!({"rows": [{"a": 1}]}), "09:00:00").is_err(), "the schema first");
//! table.apply(&json!({"schema": {"columns": [{"key": "a", "type": "number"}]}}), "09:00:00").unwrap();
//! table.apply(&json!({"rows": [{"key": "x", "a": 2}, {"key": "y", "a": 1}]}), "09:00:00").unwrap();
//! assert_eq!(table.model().len(), 2);
//! ```

pub mod colours;
pub mod model;
mod view;

use std::collections::HashMap;
use std::time::Instant;

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::Value as Json;

use crate::form::{Field, Form};
use crate::input::{DateInput, Input, Value};
pub use model::Model;
use model::{Action, FieldKind, FieldSpec, Row};

/// What the person did, for the source.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A row picked (Enter on it).
    Pick(Row),
    /// An action run on a row, with its form's values (none without a
    /// form); the FDC3 intent it raises, if its source said one.
    Action {
        /// The action's key.
        action: char,
        /// Its name.
        name: String,
        /// The FDC3 intent it raises.
        intent: Option<String>,
        /// The row it was run on.
        row: Row,
        /// Its form's values, by field name.
        values: Vec<(String, Value)>,
    },
    /// Something to say on the command line (a key that does nothing
    /// where the cursor is: why).
    Say(String),
    /// One of its sources ([`Table::set_sources`]) asked for from the
    /// menu's Input tab: its pane focused (Enter), or its script opened
    /// in an editor (`e`). The holder's to do: the source is not told.
    Source {
        /// Which, among those set.
        source: usize,
        /// Its script edited, not its pane focused.
        edit: bool,
    },
}

/// What writes a table's lines, as the holder knows it: listed on the
/// menu's Input tab, its pane focused or its script edited from there.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Source {
    /// Its name: its script's, or its program's.
    pub name: String,
    /// What else is known of it: its process, its pane.
    pub detail: String,
    /// Its script's path, when it has one: `e` edits it.
    pub script: Option<String>,
    /// Whether it runs in a pane: Enter focuses it.
    pub in_pane: bool,
}

/// Where the cursor is: on the headings (a column), or on a row (and a
/// column), by the place shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    /// The row, as sorted; none: the headings.
    pub row: Option<usize>,
    /// The column, among those shown.
    pub col: usize,
}

/// The menu's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// What fills the table.
    Input,
    /// Its columns: order, sort, hidden, numbers.
    Columns,
    /// The source's alerts.
    Alerts,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Input, Self::Columns, Self::Alerts];

    const fn name(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Columns => "Columns",
            Self::Alerts => "Alerts",
        }
    }
}

/// Which parts a table has, as its holder says ([`Table::with_menu`],
/// [`Table::with_actions`], [`Table::with_status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    menu: bool,
    actions: bool,
    status: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            menu: true,
            actions: true,
            status: true,
        }
    }
}

/// What floats over the table.
#[derive(Debug, Default)]
enum Popup {
    #[default]
    None,
    /// A row's actions, the one on.
    Actions { row: String, on: usize },
    /// The menu, its tab and the line on.
    Menu { tab: Tab, on: usize },
    /// An action's form, for a row.
    Form {
        action: char,
        row: String,
        form: Form,
    },
}

/// Where things were drawn, from the area's top-left: what a click is on.
#[derive(Debug, Default, Clone)]
struct Drawn {
    /// The columns in sight: each one's place among those shown, its
    /// first cell and width.
    columns: Vec<(usize, u16, u16)>,
    heading: u16,
    first_line: u16,
    top: usize,
    rows: usize,
    /// The `M` and `A` cells' column.
    marks: u16,
    popup: Option<Rect>,
    popup_rows: Option<Rect>,
    /// An action's form, as drawn: its fields and buttons.
    form: Option<crate::form::Drawn>,
    tabs: Vec<(Tab, u16, u16)>,
}

/// A table, worked and drawn.
#[derive(Debug)]
pub struct Table {
    model: Model,
    theme: Theme,
    cursor: Cursor,
    /// The first row in sight.
    top: usize,
    popup: Popup,
    drawn: Drawn,
    /// What fills it, for the Input tab: the holder's lines.
    input: Vec<String>,
    /// What writes its lines, for the Input tab: the holder's.
    sources: Vec<Source>,
    /// Each column's numbers, worked out at the model's generation.
    stats: (u64, Vec<(String, Option<model::Stats>)>),
    events: Vec<Event>,
    /// Where typing goes, when a form's field takes it.
    typing: Option<Position>,
    /// Whether its bar is drawn: a pane not focused draws its rows only.
    bar: bool,
    /// Which of its parts it has: its holder's to say.
    parts: Parts,
    /// The trend cells flashing, by row and column: when each began
    /// ([`colours::FLASH`]). Empty with no trend column: nothing to do.
    flashes: HashMap<(String, String), Instant>,
    /// When the soonest flash shown ends: drawn again then.
    flash_ends: Option<Instant>,
    /// How many flashes before those ended are forgotten ([`Self::flash`]).
    flashes_kept: usize,
}

/// The fewest flashes kept before those ended are looked for.
const FLASHES_KEPT: usize = 64;

impl Table {
    /// An empty table, drawn in `theme`.
    #[must_use]
    pub fn new(theme: Theme) -> Self {
        Self {
            model: Model::default(),
            theme,
            cursor: Cursor::default(),
            top: 0,
            popup: Popup::None,
            drawn: Drawn::default(),
            input: Vec::new(),
            sources: Vec::new(),
            stats: (u64::MAX, Vec::new()),
            events: Vec::new(),
            typing: None,
            flashes: HashMap::new(),
            flash_ends: None,
            flashes_kept: FLASHES_KEPT,
            bar: true,
            parts: Parts::default(),
        }
    }

    /// With its menu (`m`, the `M` at the headings' end) or without:
    /// a table without one draws no `M` and takes no `m` (nor `:menu`,
    /// `:alerts`). On at first.
    #[must_use]
    pub const fn with_menu(mut self, menu: bool) -> Self {
        self.parts.menu = menu;
        self
    }

    /// With its source's actions offered (`a`, the `A` on each row, an
    /// action's key, its form) or not: a table without them draws no
    /// `A` and runs none, whatever its schema declares. On at first.
    #[must_use]
    pub const fn with_actions(mut self, actions: bool) -> Self {
        self.parts.actions = actions;
        self
    }

    /// With its status bar (its title, status, where the cursor is, its
    /// keys) or without: a table without one gives that row to its rows,
    /// focused or not. On at first.
    #[must_use]
    pub const fn with_status(mut self, status: bool) -> Self {
        self.parts.status = status;
        self
    }

    /// Whether its bar is drawn now: it has one (by its holder and its
    /// source) and its pane shows it ([`Self::show_bar`]).
    pub(super) const fn bar_shown(&self) -> bool {
        self.bar && self.parts.status && !self.model.left_out.status
    }

    /// Whether a row's actions are offered: on (by its holder and its
    /// source), and some declared.
    fn offers_actions(&self) -> bool {
        self.parts.actions && !self.model.left_out.actions && !self.model.actions.is_empty()
    }

    /// Whether it has its menu: on, by its holder and its source.
    fn has_menu(&self) -> bool {
        self.parts.menu && !self.model.left_out.menu
    }

    /// The marks column's place in `width`: its last cell, or past it
    /// when no `M` nor `A` is drawn (the columns have it).
    fn marks_column(&self, width: u16) -> u16 {
        if self.has_menu() || self.offers_actions() {
            width - 1
        } else {
            width
        }
    }

    /// Whether its bar (title, status, where the cursor is, the keys) is
    /// drawn along its bottom: a pane draws it only while it has the
    /// focus, and the row it leaves goes to the table's rows.
    pub const fn show_bar(&mut self, shown: bool) {
        self.bar = shown;
    }

    /// Whether it would look different drawn now than when last drawn
    /// with nothing new from its source: a flash ended since.
    #[must_use]
    pub fn flash_ended(&self) -> bool {
        self.flash_ends.is_some_and(|ends| Instant::now() >= ends)
    }

    /// Its model.
    #[must_use]
    pub const fn model(&self) -> &Model {
        &self.model
    }

    /// Its model, to change as the holder likes (its view kept).
    pub const fn model_mut(&mut self) -> &mut Model {
        &mut self.model
    }

    /// Where the cursor is.
    #[must_use]
    pub const fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// What the Input tab says: the holder's lines (where its source
    /// writes, what it was sent).
    pub fn set_input(&mut self, lines: Vec<String>) {
        self.input = lines;
    }

    /// What writes its lines, listed on the Input tab (Enter focuses
    /// one's pane, `e` edits its script: [`Event::Source`]).
    pub fn set_sources(&mut self, sources: Vec<Source>) {
        if let Popup::Menu {
            tab: Tab::Input,
            on,
        } = &mut self.popup
        {
            *on = (*on).min(sources.len().saturating_sub(1));
        }
        self.sources = sources;
    }

    /// Its sources, as last set.
    #[must_use]
    pub fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// Takes one message from its source at `now` (`HH:MM:SS`), the
    /// cursor kept on its row wherever the row went.
    ///
    /// # Errors
    ///
    /// Why the message does not read ([`Model::apply`]).
    pub fn apply(&mut self, message: &Json, now: &str) -> Result<(), String> {
        self.keeping_row(|table| table.take(message, now))
    }

    /// Takes the lines its source sent at `now`, each a message or why it
    /// did not read, in order: the cursor kept on its row once for them
    /// all (the rows sorted once, not once a line). What the last line
    /// that did not read or apply said, if one did not.
    pub fn apply_lines(
        &mut self,
        lines: impl IntoIterator<Item = Result<Json, String>>,
        now: &str,
    ) -> Option<String> {
        self.keeping_row(|table| {
            lines
                .into_iter()
                .filter_map(|line| line.and_then(|message| table.take(&message, now)).err())
                .last()
        })
    }

    /// One message taken, its trend cells that moved flashing.
    fn take(&mut self, message: &Json, now: &str) -> Result<(), String> {
        let applied = self.model.apply(message, now);
        let ticks = self.model.take_ticks();
        self.flash(ticks);
        applied
    }

    /// Sorts by column `key` as `s` on it does (up, down, then as sent),
    /// the cursor kept on its row wherever the sort puts it.
    pub fn step_sort(&mut self, key: &str) {
        self.keeping_row(|table| table.model.step_sort(key));
    }

    /// Hides column `key`, or shows it again, the cursor kept on a
    /// column shown.
    pub fn toggle_hidden(&mut self, key: &str) {
        self.model.toggle_hidden(key);
        self.clamp();
    }

    /// `change` made, the cursor kept on its row (by the row's key)
    /// wherever the row went: rows sent, a new sort. Its row gone, the
    /// cursor stays at its place, on a row there.
    fn keeping_row<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        let row = self.row_key();
        let changed = change(self);
        if let Some(key) = row {
            let len = self.model.len();
            self.cursor.row = self
                .model
                .place_of(&key)
                .or_else(|| (len > 0).then(|| self.cursor.row.unwrap_or(0).min(len - 1)));
        }
        self.clamp();
        changed
    }

    /// The trend cells that moved, flashing from now. Flashes ended and
    /// those of rows gone are forgotten as they pile up, not only when
    /// drawn: a table no one looks at (no client attached) is fed on.
    fn flash(&mut self, ticks: Vec<(String, String, bool)>) {
        if ticks.is_empty() {
            return;
        }
        let at = Instant::now();
        for (row, column, _) in ticks {
            self.flashes.insert((row, column), at);
        }
        if self.flashes.len() > self.flashes_kept {
            let model = &self.model;
            self.flashes.retain(|(row, _), began| {
                at.duration_since(*began) < colours::FLASH && model.has_row(row)
            });
            // Looked at again when twice as many: each flash costs the
            // same, however many come.
            self.flashes_kept = (self.flashes.len() * 2).max(FLASHES_KEPT);
        }
    }

    /// The cursor to the first row shown whose FDC3 context is
    /// `context`'s ([`same_context`]): a context told over the table's
    /// channel, the table following what another pane picked. Nothing is
    /// told back (no pick): tables following each other never echo.
    /// Whether a row was found; without one the cursor stays.
    pub fn go_to_context(&mut self, context: &Json) -> bool {
        let found = (0..self.model.len()).find(|&at| {
            self.model
                .row(at)
                .and_then(|row| row.context.as_ref())
                .is_some_and(|own| same_context(own, context))
        });
        if let Some(at) = found {
            self.cursor.row = Some(at);
        }
        found.is_some()
    }

    /// What the person did since last asked.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Where typing goes, while a form's field takes it.
    #[must_use]
    pub const fn typing(&self) -> Option<Position> {
        self.typing
    }

    /// Whether something floats over it (its menu, actions, a form).
    #[must_use]
    pub const fn has_popup(&self) -> bool {
        !matches!(self.popup, Popup::None)
    }

    /// Opens its menu at `tab`.
    pub fn open_menu(&mut self, tab: Tab) {
        if self.has_menu() {
            self.popup = Popup::Menu { tab, on: 0 };
        }
    }

    /// Draws it in `area`.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        self.typing = self.draw(area, buf);
    }

    /// The key of the row the cursor is on.
    #[must_use]
    pub fn row_key(&mut self) -> Option<String> {
        let row = self.cursor.row?;
        self.model.row(row).map(|row| row.key.clone())
    }

    /// The row of key `key`.
    fn row_of(&mut self, key: &str) -> Option<Row> {
        let at = self.model.place_of(key)?;
        self.model.row(at).cloned()
    }

    /// The cursor kept on a column and row that are there.
    fn clamp(&mut self) {
        let shown = self.model.shown().len();
        self.cursor.col = self.cursor.col.min(shown.saturating_sub(1));
        let len = self.model.len();
        self.cursor.row = self
            .cursor
            .row
            .filter(|_| len > 0)
            .map(|row| row.min(len - 1));
    }

    fn say(&mut self, text: &str) {
        self.events.push(Event::Say(text.to_owned()));
    }

    /// Runs action `key` on row `row`: its form opened when it has one,
    /// else told at once.
    fn run_action(&mut self, key: char, row: &str) {
        let Some(action) = self
            .model
            .actions
            .iter()
            .find(|action| action.key == key)
            .cloned()
        else {
            return;
        };
        if action.fields.is_empty() {
            self.popup = Popup::None;
            self.send_action(&action, row, Vec::new());
        } else {
            // A field `from` a column begins with the row's cell there.
            let cells = self.row_of(row).map(|row| row.cells).unwrap_or_default();
            let form = Form::new(
                action
                    .fields
                    .iter()
                    .map(|spec| {
                        let cell = spec.from.as_ref().and_then(|key| cells.get(key));
                        match cell.map(|cell| model::shown(Some(cell))) {
                            Some(text) => field_of(&FieldSpec {
                                default: Some(text),
                                ..spec.clone()
                            }),
                            None => field_of(spec),
                        }
                    })
                    .collect(),
            );
            self.popup = Popup::Form {
                action: key,
                row: row.to_owned(),
                form,
            };
        }
    }

    fn send_action(&mut self, action: &Action, row: &str, values: Vec<(String, Value)>) {
        let Some(row) = self.row_of(row) else {
            self.say("that row is gone");
            return;
        };
        self.events.push(Event::Action {
            action: action.key,
            name: action.name.clone(),
            intent: action.intent.clone(),
            row,
            values,
        });
    }

    fn page(&self) -> usize {
        self.drawn.rows.max(1)
    }

    /// Moves the cursor down `by` rows (up, negative): from the headings
    /// onto the first row; up from the first onto the headings.
    fn move_rows(&mut self, by: isize) {
        let len = self.model.len();
        if len == 0 {
            self.cursor.row = None;
            return;
        }
        self.cursor.row = match self.cursor.row {
            None if by > 0 => Some(usize::try_from(by - 1).unwrap_or(0).min(len - 1)),
            None => None,
            Some(row) => {
                let to = isize::try_from(row).unwrap_or(0) + by;
                (to >= 0).then(|| usize::try_from(to).unwrap_or(0).min(len - 1))
            }
        };
    }

    /// Takes a key: whether it was the table's (else its holder's: a
    /// feed's source hears it).
    pub fn key(&mut self, chord: Chord) -> bool {
        match self.popup {
            Popup::Actions { .. } => self.actions_key(chord),
            Popup::Menu { .. } => self.menu_key(chord),
            Popup::Form { .. } => self.form_key(chord),
            Popup::None => return self.table_key(chord),
        }
        true
    }

    fn sort_here(&mut self) {
        if let Some(key) = self
            .model
            .shown()
            .get(self.cursor.col)
            .map(|column| column.key.clone())
        {
            self.step_sort(&key);
        }
    }

    fn table_key(&mut self, chord: Chord) -> bool {
        if chord.modifier || chord.alt {
            return false;
        }
        let shown = self.model.shown().len();
        let half = isize::try_from(self.page() / 2).unwrap_or(1).max(1);
        match (typed(chord), chord.ctrl) {
            (Key::Char('j') | Key::Down, false) => self.move_rows(1),
            (Key::Char('k') | Key::Up, false) => self.move_rows(-1),
            (Key::Char('h') | Key::Left, false) => {
                self.cursor.col = self.cursor.col.saturating_sub(1);
            }
            (Key::Char('l') | Key::Right, false) => {
                self.cursor.col = (self.cursor.col + 1).min(shown.saturating_sub(1));
            }
            (Key::Char('g') | Key::Home, false) => {
                self.cursor.row = (!self.model.is_empty()).then_some(0);
            }
            (Key::Char('G') | Key::End, false) => self.cursor.row = self.model.len().checked_sub(1),
            (Key::Char('d'), true) | (Key::PageDown, false) => self.move_rows(half),
            (Key::Char('u'), true) | (Key::PageUp, false) => self.move_rows(-half),
            (Key::Char('s'), false) => {
                if self.cursor.row.is_some() {
                    self.say("s sorts by a column: k up to the headings");
                } else {
                    self.sort_here();
                }
            }
            (Key::Char('a'), false) if self.parts.actions && !self.model.left_out.actions => {
                match self.row_key() {
                    Some(_) if self.model.actions.is_empty() => {
                        self.say("this table has no actions");
                    }
                    Some(row) => self.popup = Popup::Actions { row, on: 0 },
                    None => self.say("a opens a row's actions: j down to one"),
                }
            }
            (Key::Char('m'), false) if self.has_menu() => self.open_menu(Tab::Columns),
            (Key::Enter, false) => match self.row_key().and_then(|key| self.row_of(&key)) {
                Some(row) => self.events.push(Event::Pick(row)),
                None => self.sort_here(),
            },
            _ => return false,
        }
        true
    }

    fn actions_key(&mut self, chord: Chord) {
        let Popup::Actions { row, on } = &mut self.popup else {
            return;
        };
        let count = self.model.actions.len().max(1);
        let row = row.clone();
        match typed(chord) {
            // An action's own key first: one may be `q`.
            Key::Char(c) if self.model.actions.iter().any(|action| action.key == c) => {
                self.run_action(c, &row);
            }
            Key::Esc | Key::Char('q') => self.popup = Popup::None,
            Key::Char('j') | Key::Down => *on = (*on + 1) % count,
            Key::Char('k') | Key::Up => *on = (*on + count - 1) % count,
            Key::Enter => {
                if let Some(key) = self.model.actions.get(*on).map(|action| action.key) {
                    self.run_action(key, &row);
                }
            }
            _ => {}
        }
    }

    fn menu_key(&mut self, chord: Chord) {
        let Popup::Menu { tab, on } = &mut self.popup else {
            return;
        };
        let at = Tab::ALL.iter().position(|seen| seen == tab).unwrap_or(0);
        let round = |by: usize| Tab::ALL[(at + by) % Tab::ALL.len()];
        match chord.key {
            Key::Esc | Key::Char('m' | 'q') => {
                self.popup = Popup::None;
                return;
            }
            Key::Tab => {
                *tab = round(if chord.shift { Tab::ALL.len() - 1 } else { 1 });
                *on = 0;
                return;
            }
            Key::Char(n @ '1'..='3') => {
                *tab = Tab::ALL[usize::from(n as u8 - b'1')];
                *on = 0;
                return;
            }
            _ => {}
        }
        let (tab, on) = (*tab, *on);
        let lines = match tab {
            Tab::Input => self.sources.len(),
            Tab::Columns => self.model.order().len(),
            Tab::Alerts => self.model.alerts.len(),
        };
        let moved = |by: isize| -> usize {
            let to = isize::try_from(on).unwrap_or(0) + by;
            usize::try_from(to.max(0))
                .unwrap_or(0)
                .min(lines.saturating_sub(1))
        };
        let column = self.model.order().get(on).cloned();
        match (tab, chord.key) {
            (_, Key::Char('j') | Key::Down) => self.set_menu_line(moved(1)),
            (_, Key::Char('k') | Key::Up) => self.set_menu_line(moved(-1)),
            (Tab::Columns, Key::Char('h' | 'l') | Key::Left | Key::Right) => {
                if let Some(key) = column {
                    self.model
                        .move_column(&key, matches!(chord.key, Key::Char('h') | Key::Left));
                    if let Some(at) = self.model.order().iter().position(|seen| *seen == key) {
                        self.set_menu_line(at);
                    }
                }
            }
            (Tab::Columns, Key::Enter | Key::Space) => {
                if let Some(key) = column {
                    self.toggle_hidden(&key);
                }
            }
            (Tab::Columns, Key::Char('s')) => {
                if let Some(key) = column {
                    self.step_sort(&key);
                }
            }
            (Tab::Alerts, Key::Enter) => {
                // Newest first: line `on` is the alert that many from the end.
                let row = self
                    .model
                    .alerts
                    .iter()
                    .rev()
                    .nth(on)
                    .and_then(|alert| alert.row.clone());
                match row.and_then(|row| self.model.place_of(&row)) {
                    Some(at) => {
                        self.cursor.row = Some(at);
                        self.popup = Popup::None;
                    }
                    None => self.say("that alert is about no row here"),
                }
            }
            (Tab::Alerts, Key::Char('c')) => self.model.alerts.clear(),
            (Tab::Input, Key::Enter | Key::Char('e')) => {
                self.ask_source(on, chord.key != Key::Enter);
            }
            _ => {}
        }
    }

    /// Source `on` asked for: its pane focused, or its script edited
    /// (`edit`); said why not when it has none.
    fn ask_source(&mut self, on: usize, edit: bool) {
        let Some(source) = self.sources.get(on) else {
            self.say("no source writes to this table");
            return;
        };
        if edit && source.script.is_none() {
            let why = format!("{} runs no script file", source.name);
            self.say(&why);
            return;
        }
        if !edit && !source.in_pane {
            let why = format!("{} runs in no pane here", source.name);
            self.say(&why);
            return;
        }
        self.popup = Popup::None;
        self.events.push(Event::Source { source: on, edit });
    }

    fn set_menu_line(&mut self, line: usize) {
        if let Popup::Menu { on, .. } = &mut self.popup {
            *on = line;
        }
    }

    fn form_key(&mut self, chord: Chord) {
        let Popup::Form { action, row, form } = &mut self.popup else {
            return;
        };
        let (action, row) = (*action, row.clone());
        let submit = match (chord.key, chord.ctrl) {
            (Key::Esc, _) => {
                self.popup = Popup::None;
                return;
            }
            (Key::Char('s'), true) => true,
            (Key::Tab, false) => {
                form.next(!chord.shift);
                false
            }
            (Key::Down, false) => {
                form.next(true);
                false
            }
            (Key::Up, false) => {
                form.next(false);
                false
            }
            (Key::Enter, false) if form.on_button(1) => {
                self.popup = Popup::None;
                return;
            }
            (Key::Enter, false) => !form.newline(),
            _ => {
                form.key(chord);
                false
            }
        };
        if !submit {
            return;
        }
        match form.submit() {
            Ok(values) => {
                self.popup = Popup::None;
                if let Some(action) = self
                    .model
                    .actions
                    .iter()
                    .find(|seen| seen.key == action)
                    .cloned()
                {
                    self.send_action(&action, &row, values);
                }
            }
            Err(errors) => self.say(&errors.join(" · ")),
        }
    }

    /// The wheel: rows down (or up), three at a time.
    pub fn scroll(&mut self, down: bool) {
        if !self.has_popup() {
            self.move_rows(if down { 3 } else { -3 });
        }
    }

    /// A click at `at`, from the area's top-left as last drawn.
    pub fn click(&mut self, at: Position) {
        if let Some(popup) = self.drawn.popup {
            self.click_popup(popup, at);
            return;
        }
        let column = self
            .drawn
            .columns
            .iter()
            .find(|(_, x, width)| (*x..x + width).contains(&at.x))
            .map(|(col, ..)| *col);
        if at.y == self.drawn.heading {
            if at.x == self.drawn.marks {
                self.open_menu(Tab::Columns);
            } else if let Some(col) = column {
                self.cursor = Cursor { row: None, col };
            }
            return;
        }
        let Some(line) = at.y.checked_sub(self.drawn.first_line).map(usize::from) else {
            return;
        };
        let row = self.drawn.top + line;
        if line >= self.drawn.rows || row >= self.model.len() {
            return;
        }
        self.cursor.row = Some(row);
        if let Some(col) = column {
            self.cursor.col = col;
        }
        if at.x == self.drawn.marks
            && self.offers_actions()
            && let Some(row) = self.row_key()
        {
            self.popup = Popup::Actions { row, on: 0 };
        }
    }

    fn click_popup(&mut self, popup: Rect, at: Position) {
        if !popup.contains(at) {
            if !matches!(self.popup, Popup::Form { .. }) {
                self.popup = Popup::None;
            }
            return;
        }
        // An action's form: a field gone to, a button pressed.
        if let (Popup::Form { form, .. }, Some(drawn)) = (&mut self.popup, &self.drawn.form) {
            match form.click(drawn, at) {
                Some(crate::form::Clicked::Submit) => self.form_key(Chord {
                    ctrl: true,
                    ..Chord::plain(Key::Char('s'))
                }),
                Some(crate::form::Clicked::Cancel) => self.popup = Popup::None,
                Some(crate::form::Clicked::Field(_)) | None => {}
            }
            return;
        }
        if let Some(&(tab, ..)) = self
            .drawn
            .tabs
            .iter()
            .find(|(_, x, width)| at.y == popup.y + 1 && (*x..x + width).contains(&at.x))
        {
            self.open_menu(tab);
            return;
        }
        let Some(rows) = self.drawn.popup_rows.filter(|rows| rows.contains(at)) else {
            return;
        };
        let line = usize::from(at.y - rows.y);
        match &self.popup {
            Popup::Actions { row, .. } => {
                let row = row.clone();
                if let Some(key) = self.model.actions.get(line).map(|action| action.key) {
                    self.run_action(key, &row);
                }
            }
            Popup::Menu {
                tab: Tab::Columns, ..
            } => {
                if line < self.model.order().len() {
                    self.set_menu_line(line);
                    self.menu_key(Chord::plain(Key::Enter));
                }
            }
            Popup::Menu {
                tab: Tab::Input, ..
            } => {
                // The holder's lines, a blank, the heading, then the
                // sources.
                let first = self.input.len().max(1) + 2;
                if let Some(source) = line
                    .checked_sub(first)
                    .filter(|source| *source < self.sources.len())
                {
                    self.set_menu_line(source);
                }
            }
            Popup::Menu { .. } => self.set_menu_line(line),
            _ => {}
        }
    }

    /// Where the cursor is, as a list says it (`3/40`, `-/40` on the
    /// headings).
    #[must_use]
    pub fn position(&self) -> String {
        let len = self.model.len();
        match self.cursor.row {
            Some(row) => format!("{}/{len}", row + 1),
            None => format!("-/{len}"),
        }
    }
}

/// Whether FDC3 contexts `a` and `b` are of the same thing: one type,
/// and an identifier both have with the same value (FDC3's matching: a
/// ticker in one and a ticker and an ISIN in the other is a match).
/// Contexts with no identifiers match on their names.
#[must_use]
pub fn same_context(a: &Json, b: &Json) -> bool {
    if a["type"] != b["type"] || !a["type"].is_string() {
        return false;
    }
    match (a["id"].as_object(), b["id"].as_object()) {
        (Some(ids), Some(theirs)) if !ids.is_empty() => ids
            .iter()
            .any(|(name, id)| !id.is_null() && theirs.get(name) == Some(id)),
        _ => a["name"].is_string() && a["name"] == b["name"],
    }
}

/// A form's field as the source declared it.
fn field_of(spec: &FieldSpec) -> Field {
    let field = match &spec.kind {
        FieldKind::String => Field::text(&spec.name, &spec.label),
        FieldKind::Text => Field::lines(&spec.name, &spec.label),
        FieldKind::Number { min, max } => Field::number(
            &spec.name,
            &spec.label,
            min.unwrap_or(f64::NEG_INFINITY),
            max.unwrap_or(f64::INFINITY),
        ),
        FieldKind::Choice(options) => Field::select(&spec.name, &spec.label, options.clone()),
        FieldKind::Bool => Field::toggle(
            &spec.name,
            &spec.label,
            spec.default.as_deref() == Some("true"),
        ),
        FieldKind::Password { least } => Field::password(&spec.name, &spec.label, *least),
        FieldKind::Slider { min, max, step } => {
            Field::slider(&spec.name, &spec.label, (*min, *max, *step), *min)
        }
        FieldKind::Radio(options) => Field::radio(&spec.name, &spec.label, options.clone()),
        FieldKind::Checks(options) => Field::checks(&spec.name, &spec.label, options.clone()),
        FieldKind::Date { first, last } => Field::of(
            &spec.name,
            &spec.label,
            Input::Date(DateInput::new(crate::datepick::today_utc()).between(*first, *last)),
        ),
    };
    let field = if spec.required {
        field.required()
    } else {
        field
    };
    let field = match &spec.message {
        Some(message) => field.message(message),
        None => field,
    };
    match (&spec.kind, &spec.default) {
        (FieldKind::Choice(_) | FieldKind::Radio(_), Some(default)) => field.with_option(default),
        (FieldKind::Checks(_), Some(default)) => serde_json::from_str::<Vec<String>>(default)
            .unwrap_or_else(|_| vec![default.clone()])
            .iter()
            .fold(field, |field, option| field.with_option(option)),
        (_, Some(default)) => field.with_text(default),
        (_, None) => field,
    }
}

#[cfg(test)]
mod tests;

/// A chord's key as typed: a capital is its letter with Shift (`G` is
/// `g` shifted), and the table's keys are told apart by case.
fn typed(chord: Chord) -> Key {
    match chord.key {
        Key::Char(_) => chord.typed().map_or(chord.key, Key::Char),
        key => key,
    }
}
