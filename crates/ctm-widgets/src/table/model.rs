//! A table's model: the columns, rows, actions and alerts its source
//! sent, and how this table shows them (column order, hidden columns,
//! sort). Pure: read and tested without a terminal or a clock.
//!
//! The source sends JSON objects ([`Model::apply`]). Its first is its
//! **schema**: `{"schema": {"title", "columns": [{"key", "name", "type"}],
//! "actions": [...], "menu"}}`, the columns' types `string`, `number` or
//! `bool`; `"menu": false`, `"actions": false` and `"status": false`
//! leave the table's menu, actions and status bar out;
//! no row is taken before it, and a later one replaces the columns and
//! actions (the rows kept). Then each says one or more of `title`,
//! `status`, `rows` (all of them, in place of those there), `upsert` (by
//! key: changed or added), `remove` (keys), `alert` / `alerts`, and
//! `clear` (`"rows"`, `"alerts"`).

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use serde_json::Value;

/// The most rows a table keeps: past it, rows added are refused.
pub const MOST_ROWS: usize = 100_000;

/// The most columns a table keeps.
pub const MOST_COLUMNS: usize = 256;

/// The most actions a table offers.
pub const MOST_ACTIONS: usize = 36;

/// The most alerts kept: the oldest go.
pub const MOST_ALERTS: usize = 200;

/// The longest text of a cell kept, in characters: past it, cut.
pub const LONGEST_CELL: usize = 1024;

/// The tones a source may name.
const TONES: &str = "up, down, buy, sell, warn, alert, info or muted";

/// The most trend cells' moves kept for the holder to take: past it, the
/// oldest go (a holder that never draws).
const MOST_NEW_TICKS: usize = 4096;

/// What a column holds, as its schema says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColumnKind {
    /// Text: drawn from the left, sorted by its letters.
    #[default]
    Text,
    /// Numbers: drawn from the right, sorted by value.
    Number,
    /// True or false.
    Bool,
}

/// A column, as its source's schema names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Its key: the field of a row's cells it shows.
    pub key: String,
    /// Its heading.
    pub name: String,
    /// What it holds.
    pub kind: ColumnKind,
    /// A price that ticks (`"trend": true`): each change of a cell's
    /// number marked up or down, and flashed.
    pub trend: bool,
    /// A change or a profit (`"sign": true`): above nought in the up
    /// colour, below in the down colour.
    pub sign: bool,
    /// Every cell in one tone (`"tone": "bid"`: a book's bid side).
    pub tone: Option<Tone>,
}

/// A tone of the colour code ([`super::colours`]): what a cell or a row
/// means, drawn the same in every table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// Gained, ticked up.
    Up,
    /// Lost, ticked down.
    Down,
    /// The buy side: a bid, a long, a buy order or fill.
    Buy,
    /// The sell side: an ask (offer), a short, a sell order or fill.
    Sell,
    /// Near a limit: a price alert close, a big move, a partial fill.
    Warn,
    /// Needs action now: an alert hit, a reject, a breach.
    Alert,
    /// Yours or working: an own order, a selected instrument.
    Info,
    /// Done or out of date: filled, cancelled, stale, a halted line.
    Muted,
}

impl Tone {
    /// The tone a source names, by its name or a word desks use for it.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "up" | "gain" | "positive" => Self::Up,
            "down" | "loss" | "negative" => Self::Down,
            "buy" | "bid" | "long" => Self::Buy,
            "sell" | "ask" | "offer" | "short" => Self::Sell,
            "warn" | "warning" => Self::Warn,
            "alert" | "danger" | "error" | "reject" => Self::Alert,
            "info" | "own" | "working" => Self::Info,
            "muted" | "dim" | "filled" | "cancelled" | "stale" | "halted" => Self::Muted,
            _ => return None,
        })
    }
}

/// A row: its key, its cells by column key, and the FDC3 context it is,
/// if its source says.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its key: the source names a row by it to change or remove it.
    pub key: String,
    /// Its cells, by column key.
    pub cells: HashMap<String, Value>,
    /// The FDC3 context it is (`{"type": "fdc3.instrument", ...}`).
    pub context: Option<Value>,
    /// The tone the whole row is drawn in (`"highlight": "buy"`).
    pub highlight: Option<Tone>,
}

/// What a field of an action's form holds.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    /// One line of text.
    String,
    /// Lines of text.
    Text,
    /// A number from `min` to `max`, each if given.
    Number {
        /// The least it may be.
        min: Option<f64>,
        /// The most it may be.
        max: Option<f64>,
    },
    /// One of these.
    Choice(Vec<String>),
    /// On or off.
    Bool,
    /// A passphrase, typed hidden, of at least `least` characters.
    Password {
        /// The fewest characters it may have.
        least: usize,
    },
    /// A number from `min` to `max` by `step`, on a slider.
    Slider {
        /// Its least.
        min: f64,
        /// Its most.
        max: f64,
        /// Its step (0: a hundredth of the range).
        step: f64,
    },
    /// One of these, all shown in a row.
    Radio(Vec<String>),
    /// Any of these, checkboxes in a row.
    Checks(Vec<String>),
    /// A day, `2026-12-13`, from `first` to `last` if given (days since
    /// 1970-01-01).
    Date {
        /// The first day it may be.
        first: Option<i64>,
        /// The last day it may be.
        last: Option<i64>,
    },
}

/// A field of an action's form.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldSpec {
    /// Its name, in the values sent.
    pub name: String,
    /// Its label, on the form.
    pub label: String,
    /// What it holds.
    pub kind: FieldKind,
    /// Whether it may not be left empty.
    pub required: bool,
    /// What to say when the value is wrong: the source's words.
    pub message: Option<String>,
    /// Its value to begin with.
    pub default: Option<String>,
    /// The column whose cell in the row acted on it begins with, over
    /// `default` (an edit form showing what is there).
    pub from: Option<String>,
}

/// An action on a row: its key, its name, its form (none: it runs at
/// once), and the FDC3 intent it raises with the row's context.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    /// The key that runs it, in the actions popup.
    pub key: char,
    /// Its name.
    pub name: String,
    /// Its form's fields: none, it runs at once.
    pub fields: Vec<FieldSpec>,
    /// The FDC3 intent it raises.
    pub intent: Option<String>,
}

/// An alert the source sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    /// `info`, `warn` or `error`.
    pub level: String,
    /// What it says.
    pub text: String,
    /// The row it is about, by key.
    pub row: Option<String>,
    /// When it came, as `HH:MM:SS` local time.
    pub at: String,
}

/// A column's numbers: least, most and mean, over the rows that hold a
/// number there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    /// The least.
    pub min: f64,
    /// The most.
    pub max: f64,
    /// The mean.
    pub mean: f64,
}

/// What a table's source left out of it, in its schema.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Its menu (`"menu": false`).
    pub menu: bool,
    /// Its actions (`"actions": false` in place of a list): no `A`, none
    /// run.
    pub actions: bool,
    /// Its status bar (`"status": false`): the row it would take is the
    /// rows'.
    pub status: bool,
}

/// A table's model.
#[derive(Debug, Default)]
pub struct Model {
    /// Its title, as its source said.
    pub title: Option<String>,
    /// What its source says it is doing.
    pub status: Option<String>,
    columns: Vec<Column>,
    rows: Vec<Row>,
    /// Each row's place in `rows`, by key.
    index: HashMap<String, usize>,
    /// The actions on its rows.
    pub actions: Vec<Action>,
    /// Newest last.
    pub alerts: VecDeque<Alert>,
    /// The columns' keys in the order shown: this pane's, kept as the
    /// source's columns change.
    order: Vec<String>,
    /// The columns hidden here.
    hidden: BTreeSet<String>,
    /// The column sorted by and whether up (least first).
    sort: Option<(String, bool)>,
    /// The rows' places in the order shown, made again only when the
    /// rows or the sort changed.
    sorted: Vec<usize>,
    stale_sort: bool,
    /// Counts changes, for what is worked out from the rows (stats).
    pub generation: u64,
    /// The way each trend cell last moved (up: true), by row and column.
    ticks: HashMap<String, HashMap<String, bool>>,
    /// The trend cells moved since the holder last took them
    /// ([`Model::take_ticks`]): row, column, up.
    new_ticks: VecDeque<(String, String, bool)>,
    /// Red for up and green for down (`"colours": "red-up"`), as markets
    /// in China, Japan and Korea draw them.
    pub red_up: bool,
    /// What its source left out of the table: its menu, its actions.
    pub left_out: LeftOut,
    /// Whether the source sent its schema.
    schema: bool,
    /// The number the next row sent without a key is keyed by, if no
    /// row has that key: counted up, never reused, so a new row never
    /// takes the key of one there (a place would, after a removal).
    next_key: u64,
}

impl Model {
    /// Takes one message its source sent, at `now` (`HH:MM:SS`, an
    /// alert's time).
    ///
    /// # Errors
    ///
    /// Why the message does not read; what read of it before is kept.
    pub fn apply(&mut self, message: &Value, now: &str) -> Result<(), String> {
        let Some(object) = message.as_object() else {
            return Err("a line is a JSON object".to_owned());
        };
        let mut said = false;
        if let Some(schema) = object.get("schema") {
            self.set_schema(schema)?;
            said = true;
        }
        for alone in ["columns", "actions"] {
            if object.contains_key(alone) {
                return Err(format!(
                    "{alone} come in the schema: {{\"schema\": {{\"{alone}\": [...]}}}}"
                ));
            }
        }
        let rows_said = ["rows", "upsert", "remove"]
            .iter()
            .any(|key| object.contains_key(*key))
            || object.get("clear").and_then(Value::as_str) == Some("rows");
        if rows_said && !self.schema {
            return Err("send the schema first: {\"schema\": {\"columns\": [...]}}".to_owned());
        }
        if let Some(title) = object.get("title") {
            self.title = text_of(title);
            said = true;
        }
        if let Some(status) = object.get("status") {
            self.status = text_of(status);
            said = true;
        }
        if let Some(clear) = object.get("clear").and_then(Value::as_str) {
            match clear {
                "rows" => self.set_rows(&[])?,
                "alerts" => self.alerts.clear(),
                other => return Err(format!("no {other} to clear: rows or alerts")),
            }
            said = true;
        }
        if let Some(rows) = object.get("rows") {
            let rows = rows.as_array().ok_or("rows is a list")?;
            self.set_rows(rows)?;
            said = true;
        }
        if let Some(rows) = object.get("upsert") {
            let rows = rows.as_array().ok_or("upsert is a list")?;
            self.upsert(rows)?;
            said = true;
        }
        if let Some(keys) = object.get("remove") {
            let keys = keys.as_array().ok_or("remove is a list of keys")?;
            self.remove(keys);
            said = true;
        }
        if let Some(alert) = object.get("alert") {
            self.alert(alert, now)?;
            said = true;
        }
        if let Some(alerts) = object.get("alerts") {
            for alert in alerts.as_array().ok_or("alerts is a list")? {
                self.alert(alert, now)?;
            }
            said = true;
        }
        if said {
            Ok(())
        } else {
            Err(format!(
                "nothing a table takes in {}: schema, title, status, rows, upsert, remove, alert, clear",
                cut(&message.to_string(), 60)
            ))
        }
    }

    /// Takes the source's schema: its title, columns and actions.
    fn set_schema(&mut self, schema: &Value) -> Result<(), String> {
        let object = schema.as_object().ok_or("the schema is an object")?;
        let columns = object.get("columns").ok_or("the schema has columns")?;
        self.set_columns(columns)?;
        self.left_out.actions = object.get("actions") == Some(&Value::Bool(false));
        match object.get("actions") {
            None | Some(Value::Null | Value::Bool(false)) => self.actions.clear(),
            Some(actions) => self.set_actions(actions)?,
        }
        let left_out = |key: &str| match object.get(key) {
            None | Some(Value::Null | Value::Bool(true)) => Ok(false),
            Some(Value::Bool(false)) => Ok(true),
            Some(other) => Err(format!("the schema's {key} {other}: true or false")),
        };
        self.left_out.menu = left_out("menu")?;
        self.left_out.status = left_out("status")?;
        if let Some(title) = object.get("title") {
            self.title = text_of(title);
        }
        self.red_up = match object.get("colours").and_then(Value::as_str) {
            None | Some("green-up") => false,
            Some("red-up") => true,
            Some(other) => {
                return Err(format!("the schema's colours {other}: green-up or red-up"));
            }
        };
        self.schema = true;
        Ok(())
    }

    /// Whether the source sent its schema.
    #[must_use]
    pub const fn has_schema(&self) -> bool {
        self.schema
    }

    fn set_columns(&mut self, columns: &Value) -> Result<(), String> {
        let columns = columns.as_array().ok_or("columns is a list")?;
        if columns.len() > MOST_COLUMNS {
            return Err(format!("more than {MOST_COLUMNS} columns"));
        }
        let mut made = Vec::with_capacity(columns.len());
        for column in columns {
            let mut look = (false, false, None);
            let (key, name, kind) = match column {
                Value::String(key) => (key.clone(), key.clone(), ColumnKind::Text),
                Value::Object(object) => {
                    let key = object
                        .get("key")
                        .and_then(Value::as_str)
                        .ok_or("a column has a key")?
                        .to_owned();
                    let name = object
                        .get("name")
                        .and_then(Value::as_str)
                        .map_or_else(|| key.clone(), ToOwned::to_owned);
                    let kind = match object.get("type").and_then(Value::as_str) {
                        None | Some("string" | "text") => ColumnKind::Text,
                        Some("number") => ColumnKind::Number,
                        Some("bool") => ColumnKind::Bool,
                        Some(other) => {
                            return Err(format!(
                                "column {key}'s type {other}: string, number or bool"
                            ));
                        }
                    };
                    let on = |flag: &str| object.get(flag).and_then(Value::as_bool) == Some(true);
                    let tone = match object.get("tone").and_then(Value::as_str) {
                        None => None,
                        Some(name) => Some(
                            Tone::named(name)
                                .ok_or_else(|| format!("column {key}'s tone {name}: {TONES}"))?,
                        ),
                    };
                    look = (on("trend"), on("sign"), tone);
                    (key, name, kind)
                }
                _ => return Err("a column is a key or {key, name, type}".to_owned()),
            };
            if made.iter().any(|seen: &Column| seen.key == key) {
                return Err(format!("column {key} twice"));
            }
            let (trend, sign, tone) = look;
            made.push(Column {
                key,
                name,
                kind,
                trend,
                sign,
                tone,
            });
        }
        // This pane's order kept: the columns it had where they were, the
        // new after them.
        let mut order: Vec<String> = self
            .order
            .iter()
            .filter(|key| made.iter().any(|column| &column.key == *key))
            .cloned()
            .collect();
        for column in &made {
            if !order.contains(&column.key) {
                order.push(column.key.clone());
            }
        }
        self.order = order;
        self.columns = made;
        self.changed();
        Ok(())
    }

    fn set_rows(&mut self, rows: &[Value]) -> Result<(), String> {
        if rows.len() > MOST_ROWS {
            return Err(format!("more than {MOST_ROWS} rows"));
        }
        let mut made = Vec::with_capacity(rows.len());
        let mut index = HashMap::with_capacity(rows.len());
        let trend = self.trend_keys();
        // Every row replaced: rows without a key numbered from 0 again
        // (the same list sent again pairs up, its trend cells ticking),
        // past the keys the list names, so none merges into another.
        let named = named_keys(rows);
        let mut next = 0;
        for row in rows {
            let row = row_of(row, || unused_key(&mut next, |key| named.contains(key)))?;
            if !trend.is_empty()
                && let Some(&before) = self.index.get(&row.key)
            {
                let before = self.rows[before].cells.clone();
                self.tick(&trend, &row.key, &before, &row.cells);
            }
            if let Some(&was) = index.get(&row.key) {
                made[was] = row;
            } else {
                index.insert(row.key.clone(), made.len());
                made.push(row);
            }
        }
        self.rows = made;
        self.index = index;
        self.next_key = next;
        if !self.ticks.is_empty() {
            let index = &self.index;
            self.ticks.retain(|key, _| index.contains_key(key));
        }
        self.changed();
        Ok(())
    }

    /// The keys of the columns whose cells tick: none, no work.
    fn trend_keys(&self) -> Vec<String> {
        self.columns
            .iter()
            .filter(|column| column.trend)
            .map(|column| column.key.clone())
            .collect()
    }

    /// Row `key`'s trend cells that moved from `before` to `after`, kept.
    fn tick(
        &mut self,
        trend: &[String],
        key: &str,
        before: &HashMap<String, Value>,
        after: &HashMap<String, Value>,
    ) {
        for column in trend {
            let (Some(was), Some(now)) = (
                before.get(column).and_then(number_of),
                after.get(column).and_then(number_of),
            ) else {
                continue;
            };
            let up = match now.partial_cmp(&was) {
                Some(Ordering::Greater) => true,
                Some(Ordering::Less) => false,
                _ => continue,
            };
            self.ticks
                .entry(key.to_owned())
                .or_default()
                .insert(column.clone(), up);
            if self.new_ticks.len() >= MOST_NEW_TICKS {
                self.new_ticks.pop_front();
            }
            self.new_ticks
                .push_back((key.to_owned(), column.clone(), up));
        }
    }

    /// The way row `key`'s cell in `column` last moved (up: true), if it
    /// is a trend cell that has.
    #[must_use]
    pub fn tick_of(&self, key: &str, column: &str) -> Option<bool> {
        self.ticks.get(key)?.get(column).copied()
    }

    /// The trend cells moved since last asked: row, column, up.
    pub fn take_ticks(&mut self) -> Vec<(String, String, bool)> {
        std::mem::take(&mut self.new_ticks).into()
    }

    fn upsert(&mut self, rows: &[Value]) -> Result<(), String> {
        let trend = self.trend_keys();
        // A row without a key is a new row: its key one no row has, nor
        // any row of this list names.
        let named = named_keys(rows);
        let mut refused = Ok(());
        for row in rows {
            // A highlight said (a tone, or null: none) replaces the row's.
            let highlight_said = row.get("highlight").is_some();
            let (index, next) = (&self.index, &mut self.next_key);
            let row = match row_of(row, || {
                unused_key(next, |key| index.contains_key(key) || named.contains(key))
            }) {
                Ok(row) => row,
                Err(why) => {
                    refused = Err(why);
                    break;
                }
            };
            if let Some(&at) = self.index.get(&row.key) {
                if !trend.is_empty() {
                    let before = std::mem::take(&mut self.rows[at].cells);
                    self.tick(&trend, &row.key, &before, &row.cells);
                    self.rows[at].cells = before;
                }
                // Cells not said keep what they were.
                let kept = &mut self.rows[at];
                kept.cells.extend(row.cells);
                if row.context.is_some() {
                    kept.context = row.context;
                }
                if highlight_said {
                    kept.highlight = row.highlight;
                }
            } else {
                if self.rows.len() >= MOST_ROWS {
                    refused = Err(format!("more than {MOST_ROWS} rows"));
                    break;
                }
                self.index.insert(row.key.clone(), self.rows.len());
                self.rows.push(row);
            }
        }
        // The rows taken before one refused are kept: sorted and counted
        // as any change is.
        self.changed();
        refused
    }

    fn remove(&mut self, keys: &[Value]) {
        let gone: BTreeSet<String> = keys.iter().filter_map(key_of).collect();
        if gone.is_empty() {
            return;
        }
        self.rows.retain(|row| !gone.contains(&row.key));
        self.ticks.retain(|key, _| !gone.contains(key));
        self.index = self
            .rows
            .iter()
            .enumerate()
            .map(|(at, row)| (row.key.clone(), at))
            .collect();
        self.changed();
    }

    fn set_actions(&mut self, actions: &Value) -> Result<(), String> {
        let actions = actions.as_array().ok_or("actions is a list")?;
        if actions.len() > MOST_ACTIONS {
            return Err(format!("more than {MOST_ACTIONS} actions"));
        }
        let mut made: Vec<Action> = Vec::with_capacity(actions.len());
        for action in actions {
            let action = action_of(action)?;
            if made.iter().any(|seen| seen.key == action.key) {
                return Err(format!("action key {} twice", action.key));
            }
            made.push(action);
        }
        self.actions = made;
        Ok(())
    }

    fn alert(&mut self, alert: &Value, now: &str) -> Result<(), String> {
        let (level, text, row) = match alert {
            Value::String(text) => ("info".to_owned(), text.clone(), None),
            Value::Object(object) => (
                object
                    .get("level")
                    .and_then(Value::as_str)
                    .unwrap_or("info")
                    .to_owned(),
                object
                    .get("text")
                    .and_then(text_of_ref)
                    .ok_or("an alert has text")?,
                object.get("row").and_then(key_of),
            ),
            _ => return Err("an alert is text or {level, text, row}".to_owned()),
        };
        if !matches!(level.as_str(), "info" | "warn" | "error") {
            return Err(format!("no alert level {level}: info, warn or error"));
        }
        if self.alerts.len() >= MOST_ALERTS {
            self.alerts.pop_front();
        }
        self.alerts.push_back(Alert {
            level,
            text: cut(&text, LONGEST_CELL),
            row,
            at: now.to_owned(),
        });
        Ok(())
    }

    fn changed(&mut self) {
        self.stale_sort = true;
        self.generation = self.generation.wrapping_add(1);
    }

    /// The columns as the source sent them.
    #[must_use]
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The column of key `key`.
    #[must_use]
    pub fn column(&self, key: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.key == key)
    }

    /// Every column's key in this pane's order, hidden ones too.
    #[must_use]
    pub fn order(&self) -> &[String] {
        &self.order
    }

    /// The columns shown, in this pane's order.
    #[must_use]
    pub fn shown(&self) -> Vec<&Column> {
        self.order
            .iter()
            .filter(|key| !self.hidden.contains(*key))
            .filter_map(|key| self.column(key))
            .collect()
    }

    /// Whether column `key` is hidden here.
    #[must_use]
    pub fn is_hidden(&self, key: &str) -> bool {
        self.hidden.contains(key)
    }

    /// Hides column `key`, or shows it again.
    pub fn toggle_hidden(&mut self, key: &str) {
        if !self.hidden.remove(key) {
            self.hidden.insert(key.to_owned());
        }
    }

    /// Moves column `key` one place earlier (`earlier`) or later in this
    /// pane's order.
    pub fn move_column(&mut self, key: &str, earlier: bool) {
        let Some(at) = self.order.iter().position(|seen| seen == key) else {
            return;
        };
        let to = if earlier {
            at.checked_sub(1)
        } else {
            Some(at + 1).filter(|to| *to < self.order.len())
        };
        if let Some(to) = to {
            self.order.swap(at, to);
        }
    }

    /// How the table is sorted: the column's key and whether up.
    #[must_use]
    pub fn sort(&self) -> Option<(&str, bool)> {
        self.sort.as_ref().map(|(key, up)| (key.as_str(), *up))
    }

    /// `s` on column `key`: up, then down, then as the source sent them.
    pub fn step_sort(&mut self, key: &str) {
        self.sort = match &self.sort {
            Some((on, true)) if on == key => Some((key.to_owned(), false)),
            Some((on, false)) if on == key => None,
            _ => Some((key.to_owned(), true)),
        };
        self.stale_sort = true;
    }

    /// Whether a row of key `key` is there.
    #[must_use]
    pub fn has_row(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    /// How many rows there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether it has no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The row shown `n`th, as sorted.
    pub fn row(&mut self, n: usize) -> Option<&Row> {
        self.resort();
        let at = *self.sorted.get(n)?;
        self.rows.get(at)
    }

    /// The place the row of key `key` is shown at, as sorted.
    pub fn place_of(&mut self, key: &str) -> Option<usize> {
        let at = *self.index.get(key)?;
        self.resort();
        self.sorted.iter().position(|seen| *seen == at)
    }

    /// The rows shown `from` on, `count` of them, as sorted.
    pub fn rows(&mut self, from: usize, count: usize) -> Vec<&Row> {
        self.resort();
        let rows = &self.rows;
        self.sorted
            .iter()
            .skip(from)
            .take(count)
            .filter_map(|at| rows.get(*at))
            .collect()
    }

    fn resort(&mut self) {
        if !self.stale_sort && self.sorted.len() == self.rows.len() {
            return;
        }
        self.stale_sort = false;
        self.sorted = (0..self.rows.len()).collect();
        let Some((key, up)) = self.sort.clone() else {
            return;
        };
        // Each cell's key worked out once, not at each comparison.
        let keys: Vec<SortKey> = self
            .rows
            .iter()
            .map(|row| SortKey::of(row.cells.get(&key)))
            .collect();
        self.sorted
            .sort_by(|a, b| compare(&keys[*a], &keys[*b], up));
    }

    /// Column `key`'s numbers, over the rows holding one there: none
    /// when none does.
    #[must_use]
    pub fn stats(&self, key: &str) -> Option<Stats> {
        let mut count = 0_u32;
        let (mut min, mut max, mut sum) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
        for value in self
            .rows
            .iter()
            .filter_map(|row| number_of(row.cells.get(key)?))
        {
            count += 1;
            min = min.min(value);
            max = max.max(value);
            sum += value;
        }
        (count > 0).then(|| Stats {
            min,
            max,
            mean: sum / f64::from(count),
        })
    }

    /// This pane's view, to keep with the session: the order, the hidden
    /// columns, the sort.
    #[must_use]
    pub fn view(&self) -> Value {
        serde_json::json!({
            "order": self.order,
            "hidden": self.hidden,
            "sort": self.sort.as_ref().map(|(key, up)| serde_json::json!({"column": key, "up": up})),
        })
    }

    /// Takes this pane's view as kept ([`Self::view`]).
    pub fn set_view(&mut self, view: &Value) {
        let keys = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .map(|keys| {
                    keys.iter()
                        .filter_map(|key| key.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        self.order = keys(&view["order"]);
        self.hidden = keys(&view["hidden"]).into_iter().collect();
        self.sort = view["sort"]["column"]
            .as_str()
            .map(|key| (key.to_owned(), view["sort"]["up"].as_bool().unwrap_or(true)));
        self.stale_sort = true;
    }
}

/// A cell's value as shown.
#[must_use]
pub fn shown(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(on)) => on.to_string(),
        Some(other) => other.to_string(),
    }
}

/// A number shown short: whole numbers whole, else two places.
#[must_use]
pub fn short(number: f64) -> String {
    if number.fract() == 0.0 && number.abs() < 1e15 {
        format!("{number:.0}")
    } else {
        format!("{number:.2}")
    }
}

/// A cell as a sort sees it: its number, its text in lower case, or
/// nothing.
enum SortKey {
    Number(f64),
    Text(String),
    Empty,
}

impl SortKey {
    /// The key of cell `value`.
    fn of(value: Option<&Value>) -> Self {
        match value {
            None | Some(Value::Null) => Self::Empty,
            Some(value) => number_of(value).map_or_else(
                || {
                    Self::Text(match value {
                        Value::String(text) => text.to_lowercase(),
                        other => shown(Some(other)).to_lowercase(),
                    })
                },
                Self::Number,
            ),
        }
    }
}

/// Two cells in order, `up` (least first) or down: numbers by value,
/// before text; text by its letters, case aside; empty cells last
/// either way.
fn compare(a: &SortKey, b: &SortKey, up: bool) -> Ordering {
    let order = match (a, b) {
        (SortKey::Empty, SortKey::Empty) => return Ordering::Equal,
        (SortKey::Empty, _) => return Ordering::Greater,
        (_, SortKey::Empty) => return Ordering::Less,
        (SortKey::Number(x), SortKey::Number(y)) => x.total_cmp(y),
        (SortKey::Number(_), SortKey::Text(_)) => Ordering::Less,
        (SortKey::Text(_), SortKey::Number(_)) => Ordering::Greater,
        (SortKey::Text(x), SortKey::Text(y)) => x.cmp(y),
    };
    if up { order } else { order.reverse() }
}

/// A cell's number: a JSON number, or text that reads as one.
pub(super) fn number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        _ => None,
    }
}

fn text_of(value: &Value) -> Option<String> {
    text_of_ref(value).map(|text| cut(&text, LONGEST_CELL))
}

fn text_of_ref(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// The keys `rows` name, when one of them names none (its key is to be
/// none of these); else none, nothing looked at.
fn named_keys(rows: &[Value]) -> HashSet<String> {
    let keyed = |row: &Value| {
        row.get("key")
            .is_some_and(|key| matches!(key, Value::String(_) | Value::Number(_)))
    };
    if rows.iter().all(keyed) {
        return HashSet::new();
    }
    rows.iter()
        .filter_map(|row| row.get("key").and_then(key_of))
        .collect()
}

/// A key for a row sent without one: the next number counted from
/// `next` that `taken` says no row has.
fn unused_key(next: &mut u64, taken: impl Fn(&str) -> bool) -> String {
    loop {
        let key = next.to_string();
        *next += 1;
        if !taken(&key) {
            return key;
        }
    }
}

fn key_of(value: &Value) -> Option<String> {
    match value {
        Value::String(key) => Some(key.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// `text` cut to `most` characters.
#[must_use]
pub fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// A row as its source wrote it: `{key, cells, context}`, or an object
/// whose fields are its cells (`key` and `context` apart). Without a
/// key, the one `keyless` gives.
fn row_of(row: &Value, keyless: impl FnOnce() -> String) -> Result<Row, String> {
    let object = row.as_object().ok_or("a row is an object")?;
    let key = object.get("key").and_then(key_of).unwrap_or_else(keyless);
    let context = object
        .get("context")
        .filter(|context| !context.is_null())
        .cloned();
    // `"highlight": null` (or "none") takes a row's tone away.
    let highlight = match object.get("highlight") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) if name == "none" => None,
        Some(Value::String(name)) => Some(
            Tone::named(name).ok_or_else(|| format!("row {key}'s highlight {name}: {TONES}"))?,
        ),
        Some(_) => return Err(format!("row {key}'s highlight is a tone's name")),
    };
    let fields = match object.get("cells") {
        Some(Value::Object(cells)) => cells,
        Some(_) => return Err("a row's cells are an object".to_owned()),
        None => object,
    };
    let cells = fields
        .iter()
        .filter(|(name, _)| {
            object.contains_key("cells")
                || !matches!(name.as_str(), "key" | "context" | "highlight")
        })
        .map(|(name, value)| {
            let value = match value {
                Value::String(text) if text.chars().count() > LONGEST_CELL => {
                    Value::String(cut(text, LONGEST_CELL))
                }
                other => other.clone(),
            };
            (name.clone(), value)
        })
        .collect();
    Ok(Row {
        key,
        cells,
        context,
        highlight,
    })
}

fn action_of(action: &Value) -> Result<Action, String> {
    let object = action.as_object().ok_or("an action is an object")?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or("an action has a name")?
        .to_owned();
    let key = object
        .get("key")
        .and_then(Value::as_str)
        .and_then(|key| {
            let mut chars = key.chars();
            chars.next().filter(|_| chars.next().is_none())
        })
        .filter(|key| key.is_alphanumeric() && *key != 'j' && *key != 'k')
        .ok_or_else(|| format!("action {name} has a key: one letter or digit, not j or k"))?;
    let intent = object
        .get("intent")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let fields = match object.get("fields") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(fields)) => fields.iter().map(field_of).collect::<Result<_, _>>()?,
        Some(_) => return Err(format!("action {name}'s fields are a list")),
    };
    Ok(Action {
        key,
        name,
        fields,
        intent,
    })
}

fn field_of(field: &Value) -> Result<FieldSpec, String> {
    let object = field.as_object().ok_or("a field is an object")?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or("a field has a name")?
        .to_owned();
    let number = |key: &str| object.get(key).and_then(Value::as_f64);
    let kind = match object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("string")
    {
        "string" => FieldKind::String,
        "text" => FieldKind::Text,
        "number" => FieldKind::Number {
            min: number("min"),
            max: number("max"),
        },
        kind @ ("choice" | "radio" | "checks") => {
            let options: Vec<String> = object
                .get("options")
                .and_then(Value::as_array)
                .map(|options| options.iter().filter_map(text_of_ref).collect())
                .unwrap_or_default();
            if options.is_empty() {
                return Err(format!("field {name} is a {kind} of no options"));
            }
            match kind {
                "radio" => FieldKind::Radio(options),
                "checks" => FieldKind::Checks(options),
                _ => FieldKind::Choice(options),
            }
        }
        "bool" => FieldKind::Bool,
        "password" => FieldKind::Password {
            least: object
                .get("least")
                .and_then(Value::as_u64)
                .and_then(|least| usize::try_from(least).ok())
                .unwrap_or(0),
        },
        "slider" => {
            let (Some(min), Some(max)) = (number("min"), number("max")) else {
                return Err(format!("field {name} is a slider: it has a min and a max"));
            };
            FieldKind::Slider {
                min,
                max,
                step: number("step").unwrap_or(0.0),
            }
        }
        "date" => {
            let day = |key: &str| match object.get(key).and_then(Value::as_str) {
                None => Ok(None),
                Some(text) => crate::datepick::parse_day(text)
                    .map(Some)
                    .map_err(|why| format!("field {name}'s {key}: {why}")),
            };
            FieldKind::Date {
                first: day("min")?,
                last: day("max")?,
            }
        }
        other => {
            return Err(format!(
                "field {name}'s type {other}: string, text, number, choice, bool, password, \
                 slider, radio, checks or date"
            ));
        }
    };
    Ok(FieldSpec {
        label: object
            .get("label")
            .and_then(Value::as_str)
            .map_or_else(|| name.clone(), ToOwned::to_owned),
        name,
        kind,
        required: object
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        message: object
            .get("message")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        default: object.get("default").and_then(text_of_ref),
        from: object
            .get("from")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(lines: &[Value]) -> Model {
        let mut model = Model::default();
        for line in lines {
            assert_eq!(model.apply(line, "12:00:00"), Ok(()), "{line}");
        }
        model
    }

    fn keys(model: &mut Model) -> Vec<String> {
        let len = model.len();
        model
            .rows(0, len)
            .into_iter()
            .map(|row| row.key.clone())
            .collect()
    }

    #[test]
    fn rows_come_whole_or_by_key_and_sort_by_a_column_up_down_and_off() {
        let mut m = model(&[
            json!({"schema": {"columns": ["ticker", {"key": "price", "name": "Price", "type": "number"}]}}),
            json!({"rows": [
                {"key": "AAPL", "ticker": "AAPL", "price": 190.5},
                {"key": "MSFT", "cells": {"ticker": "MSFT", "price": 410}},
                {"key": "IBM", "ticker": "IBM", "price": "150"},
            ]}),
        ]);
        assert_eq!(m.len(), 3);
        assert_eq!(m.column("price").map(|c| c.name.as_str()), Some("Price"));
        m.step_sort("price");
        assert_eq!(
            keys(&mut m),
            ["IBM", "AAPL", "MSFT"],
            "numbers, text that reads as one too"
        );
        m.step_sort("price");
        assert_eq!(keys(&mut m), ["MSFT", "AAPL", "IBM"]);
        m.step_sort("price");
        assert_eq!(keys(&mut m), ["AAPL", "MSFT", "IBM"], "as sent");
        // An upsert changes the cells it says and keeps the rest.
        m.step_sort("price");
        assert_eq!(
            m.apply(
                &json!({"upsert": [{"key": "AAPL", "price": 500}, {"key": "TSLA", "price": 1}]}),
                "12:00:00"
            ),
            Ok(())
        );
        assert_eq!(keys(&mut m), ["TSLA", "IBM", "MSFT", "AAPL"]);
        assert_eq!(
            m.row(3).map(|row| shown(row.cells.get("ticker"))),
            Some("AAPL".to_owned())
        );
        assert_eq!(m.apply(&json!({"remove": ["IBM"]}), "12:00:00"), Ok(()));
        assert_eq!(keys(&mut m), ["TSLA", "MSFT", "AAPL"]);
        assert_eq!(m.place_of("AAPL"), Some(2));
    }

    #[test]
    fn rows_without_a_key_never_take_the_key_of_a_row_there() {
        let mut m = model(&[json!({"schema": {"columns": [{"key": "x", "type": "number"}]}})]);
        let apply = |m: &mut Model, line: Value| assert_eq!(m.apply(&line, "12:00:00"), Ok(()));
        let xs = |m: &mut Model| {
            let len = m.len();
            m.rows(0, len)
                .iter()
                .map(|row| shown(row.cells.get("x")))
                .collect::<Vec<_>>()
        };
        apply(&mut m, json!({"upsert": [{"x": 1}, {"x": 2}]}));
        apply(&mut m, json!({"remove": ["0"]}));
        // One fewer row: a place's number is the key of the row there.
        apply(&mut m, json!({"upsert": [{"x": 3}]}));
        assert_eq!(xs(&mut m), ["2", "3"], "a row of its own");
        // A list naming the key a row without one would be numbered by.
        apply(&mut m, json!({"rows": [{"x": 1}, {"key": "0", "x": 2}]}));
        assert_eq!(xs(&mut m), ["1", "2"]);
        apply(&mut m, json!({"upsert": [{"x": 5}, {"key": "2", "x": 6}]}));
        assert_eq!(xs(&mut m), ["1", "2", "5", "6"]);
    }

    #[test]
    fn an_upsert_refused_part_way_keeps_the_rows_it_took_sorted() {
        let mut m = model(&[
            json!({"schema": {"columns": [{"key": "x", "type": "number"}]}}),
            json!({"rows": [{"key": "a", "x": 1}, {"key": "b", "x": 2}]}),
        ]);
        m.step_sort("x");
        assert_eq!(keys(&mut m), ["a", "b"]);
        let generation = m.generation;
        let refused = m.apply(
            &json!({"upsert": [{"key": "a", "x": 3}, {"key": "c", "highlight": "plaid"}]}),
            "12:00:00",
        );
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(keys(&mut m), ["b", "a"], "sorted again with a's new cell");
        assert_ne!(m.generation, generation, "its numbers worked out again");
    }

    #[test]
    fn empty_cells_sort_last_up_and_down() {
        let mut m = model(&[
            json!({"schema": {"columns": [{"key": "x", "type": "number"}, "t"]}}),
            json!({"rows": [
                {"key": "a", "x": 1, "t": "b"},
                {"key": "none", "x": null},
                {"key": "c", "x": 3, "t": "A"},
                {"key": "word", "x": "n/a", "t": "c"},
            ]}),
        ]);
        m.step_sort("x");
        assert_eq!(keys(&mut m), ["a", "c", "word", "none"]);
        m.step_sort("x");
        assert_eq!(
            keys(&mut m),
            ["word", "c", "a", "none"],
            "empties still last"
        );
        m.step_sort("t");
        assert_eq!(keys(&mut m), ["c", "a", "word", "none"], "case aside");
        m.step_sort("t");
        assert_eq!(keys(&mut m), ["word", "a", "c", "none"]);
    }

    #[test]
    fn this_pane_s_order_and_hidden_columns_survive_new_columns_and_are_kept() {
        let mut m = model(&[json!({"schema": {"columns": ["a", "b", "c"]}})]);
        m.move_column("c", true);
        m.move_column("c", true);
        m.toggle_hidden("b");
        let shown = |m: &Model| m.shown().iter().map(|c| c.key.clone()).collect::<Vec<_>>();
        assert_eq!(shown(&m), ["c", "a"]);
        assert_eq!(
            m.apply(
                &json!({"schema": {"columns": ["a", "b", "c", "d"]}}),
                "12:00:00"
            ),
            Ok(())
        );
        assert_eq!(shown(&m), ["c", "a", "d"], "the new one after");
        m.step_sort("a");
        let view = m.view();
        let mut back = model(&[json!({"schema": {"columns": ["a", "b", "c", "d"]}})]);
        back.set_view(&view);
        assert_eq!(shown(&back), ["c", "a", "d"]);
        assert_eq!(back.sort(), Some(("a", true)));
    }

    #[test]
    fn no_row_is_taken_before_the_schema() {
        let mut m = Model::default();
        assert_eq!(
            m.apply(&json!({"rows": [{"a": 1}]}), "12:00:00"),
            Err("send the schema first: {\"schema\": {\"columns\": [...]}}".to_owned())
        );
        assert!(!m.has_schema());
        assert_eq!(
            m.apply(&json!({"status": "starting"}), "12:00:00"),
            Ok(()),
            "a status may come before"
        );
        assert_eq!(m.apply(&json!({"schema": {"title": "Prices", "columns": [{"key": "a", "type": "number"}]}}), "12:00:00"), Ok(()));
        assert_eq!(m.title.as_deref(), Some("Prices"));
        assert_eq!(m.columns()[0].kind, ColumnKind::Number);
        assert_eq!(m.apply(&json!({"rows": [{"a": 1}]}), "12:00:00"), Ok(()));
        assert!(
            m.apply(
                &json!({"schema": {"columns": [{"key": "a", "type": "date"}]}}),
                "12:00:00"
            )
            .is_err()
        );
    }

    #[test]
    fn stats_are_over_the_numbers_alone() {
        let m = model(&[
            json!({"schema": {"columns": ["n"]}}),
            json!({"rows": [{"n": 1}, {"n": "3"}, {"n": "x"}, {}]}),
        ]);
        assert_eq!(
            m.stats("n"),
            Some(Stats {
                min: 1.0,
                max: 3.0,
                mean: 2.0
            })
        );
        assert_eq!(m.stats("missing"), None);
    }

    #[test]
    fn actions_and_alerts_read_and_wrong_lines_say_why() {
        let mut m = model(&[json!({"schema": {"columns": [], "actions": [
            {"key": "a", "name": "Buy"},
            {"key": "v", "name": "Order", "intent": "ViewOrder", "fields": [
                {"name": "qty", "type": "number", "min": 0, "max": 9, "message": "Invalid number must be between 0-9"},
                {"name": "side", "type": "choice", "options": ["First", "Second", "Third"]},
                {"name": "note", "type": "text"},
            ]},
        ]}})]);
        assert_eq!(m.actions.len(), 2);
        assert_eq!(m.actions[1].intent.as_deref(), Some("ViewOrder"));
        assert_eq!(
            m.actions[1].fields[0].kind,
            FieldKind::Number {
                min: Some(0.0),
                max: Some(9.0)
            }
        );
        assert_eq!(
            m.apply(
                &json!({"alert": {"level": "warn", "text": "stale", "row": "AAPL"}}),
                "12:00:00"
            ),
            Ok(())
        );
        assert_eq!(
            m.alerts
                .back()
                .map(|a| (a.level.as_str(), a.row.as_deref())),
            Some(("warn", Some("AAPL")))
        );
        for _ in 0..MOST_ALERTS + 5 {
            let _ = m.apply(&json!({"alert": "x"}), "12:00:00");
        }
        assert_eq!(m.alerts.len(), MOST_ALERTS, "the oldest go");
        assert!(
            m.apply(
                &json!({"schema": {"columns": [], "actions": [{"key": "j", "name": "x"}]}}),
                "12:00:00"
            )
            .is_err(),
            "j moves"
        );
        assert!(
            m.apply(
                &json!({"alert": {"level": "loud", "text": "x"}}),
                "12:00:00"
            )
            .is_err()
        );
        assert!(
            m.apply(&json!({"schema": {"columns": ["a", "a"]}}), "12:00:00")
                .is_err()
        );
        assert!(
            m.apply(&json!({"columns": ["a"]}), "12:00:00").is_err(),
            "only in the schema"
        );
        assert!(m.apply(&json!({"nothing": 1}), "12:00:00").is_err());
        assert!(m.apply(&json!([1]), "12:00:00").is_err());
    }
}
