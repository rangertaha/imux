//! A nushell pane: lines typed in a box below (the iterm's box: its
//! keys, its history, `:` for imux's command line), each run by the
//! pane's own live `nu --mcp` ([`engine`]), its result a block above,
//! the newest last. A value that is a table (a list of records, a
//! record, a list) is shown as i3tui's `StreamTable`, to sort and pick;
//! anything else as text.
//!
//! It takes part in FDC3: a context told it (its channel's, an intent's)
//! is `$env.CONTEXT` for the next line, and with `follow` on, the last
//! line runs again with it; a row picked broadcasts its context on the
//! pane's channel, and a row's actions raise their intents with it.

mod engine;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use i3tui_components::{Case, Headings};
use i3tui_tiles::widget::blocks::{LabelledRule, Status};
use i3tui_tiles::{Chord, Component, Key, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use serde_json::{Map, Value, json};

use crate::blocks::{self, Clock, Head, Typed};
use crate::iterm::{self, Did, Iterm};
use crate::shell::Shell;
use crate::table::view::{Changes, Rows, TableView};
use engine::{Done, Engine, Finished, Job};

/// The component's name, as `:open nu` and `pane.open {"kind": "nu"}`
/// name it.
pub(crate) const NAME: &str = "nu";

/// The most blocks kept: the oldest go.
const MOST_BLOCKS: usize = 200;

/// The most lines of text a block keeps: its last.
const MOST_TEXT_LINES: usize = 2000;

/// The most rows a table block shows (it scrolls the rest), and the most
/// it shows while it is picked.
const TABLE_ROWS: usize = 12;
const PICKED_TABLE_ROWS: usize = 30;

/// The most rows a table block keeps, and columns.
const MOST_ROWS: usize = 100_000;
const MOST_COLUMNS: usize = 64;

/// The widest a cell's nested value (a record in a record) is shown.
const WIDEST_NESTED: usize = 200;

/// A row's action: its key, name and the intent it raises.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Action {
    key: char,
    name: String,
    intent: String,
}

/// The actions a table's rows have unless the pane is given others
/// (`intent KEY INTENT NAME`): FDC3's own intents.
fn default_actions() -> Vec<Action> {
    [
        ('w', "Chart", "fdc3.ViewChart"),
        ('n', "News", "fdc3.ViewNews"),
        ('o', "Instrument", "fdc3.ViewInstrument"),
    ]
    .into_iter()
    .map(|(key, name, intent)| Action {
        key,
        name: name.to_owned(),
        intent: intent.to_owned(),
    })
    .collect()
}

/// What a block shows.
enum Shown {
    /// Its line runs.
    Running,
    /// Nothing (`cd`, `let`).
    Nothing,
    Text(Vec<String>),
    Table(Box<Held>),
    Failed(String),
}

/// A value that is a table: its rows, and the end its table is drawn from
/// until it first is ([`NuPane::views`]).
struct Held {
    rows: Rows,
    changes: Option<Changes>,
}

/// A line run, and what it came to.
struct Block {
    id: u64,
    line: String,
    cwd: Option<String>,
    /// When it was sent.
    since: Instant,
    took_ms: Option<u64>,
    shown: Shown,
}

impl Block {
    /// Its head, `picked` when walked to.
    fn head(&self, picked: bool) -> Head<'_> {
        let took = blocks::took(self.took_ms);
        Head {
            command: &self.line,
            cwd: self.cwd.as_deref().map(std::path::Path::new),
            status: match self.shown {
                Shown::Running => Status::Running(self.since.elapsed()),
                Shown::Failed(_) => Status::Failed(None, took),
                _ => Status::Ok(took),
            },
            folded: false,
            picked,
        }
    }
}

impl Block {
    /// Its rows, drawn `width` wide: its line, then what it shows.
    fn height(&self, picked: bool) -> usize {
        1 + match &self.shown {
            Shown::Running => 1,
            Shown::Nothing => 0,
            Shown::Text(lines) => lines.len(),
            Shown::Failed(why) => why.lines().count().max(1),
            Shown::Table(table) => table_height(table, picked),
        }
    }
}

/// The rows a table block takes under its line: its headings, then its
/// rows.
fn table_height(table: &Held, picked: bool) -> usize {
    let most = if picked {
        PICKED_TABLE_ROWS
    } else {
        TABLE_ROWS
    };
    table.rows.model.len().clamp(1, most) + 1
}

/// The tables drawn, by their blocks: each made when it is first in sight
/// or picked, on the session's thread (the blocks are filled on the
/// engine's), and gone with its block.
struct Views {
    tables: HashMap<u64, TableView>,
    shell: Arc<Shell>,
    theme: Theme,
    keymap: i3tui_kernel::Keymap,
}

impl Views {
    /// Block `id`'s table.
    fn of(&mut self, id: u64, held: &mut Held) -> Option<&mut TableView> {
        if let Some(changes) = held.changes.take() {
            // No menu nor actions for now, and never a status bar: a
            // value is looked at, not worked, and its block says what it
            // is.
            let mut view = TableView::new(NAME, changes, &self.shell, |table| {
                table
                    .menu(false)
                    .actions(false)
                    .bar(false)
                    .headings(Headings::Always)
                    .heading_case(Case::AsGiven)
            });
            Component::<i3tui_tiles::NoApp>::set_theme(&mut view.pane, &self.theme);
            view.pane.set_keymap(self.keymap.clone());
            self.tables.insert(id, view);
        }
        self.tables.get_mut(&id)
    }

    /// The tables of blocks gone, let go.
    fn keep(&mut self, blocks: &Blocks) {
        if !self.tables.is_empty() {
            self.tables
                .retain(|id, _| blocks.list.iter().any(|block| block.id == *id));
        }
    }
}

/// The blocks, and what the engine's thread finished since: shared with
/// it, so a block is filled with no client drawing the pane.
struct Blocks {
    list: VecDeque<Block>,
    /// The actions a new table's rows get.
    actions: Vec<Action>,
    /// Where nushell is, after its last line.
    cwd: Option<String>,
}

impl Blocks {
    /// A line finished: its block filled.
    fn finish(&mut self, finished: Finished) {
        if let Some(cwd) = &finished.cwd {
            self.cwd = Some(cwd.clone());
        }
        let actions = self.actions.clone();
        let Some(block) = self
            .list
            .iter_mut()
            .find(|block| block.id == finished.block)
        else {
            return;
        };
        block.took_ms = Some(finished.took_ms);
        block.cwd.clone_from(&finished.cwd);
        block.shown = match finished.done {
            Done::Value(value) => shown_of(value, &actions),
            Done::Text(text) => Shown::Text(text_lines(&text)),
            Done::Failed(why) => Shown::Failed(why),
        };
    }
}

struct Shared {
    blocks: Mutex<Blocks>,
    dirty: AtomicBool,
}

impl Shared {
    fn blocks(&self) -> MutexGuard<'_, Blocks> {
        self.blocks.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the programs in a pane know it by (`IMUX_TERMINAL`), as its
/// `report` says: its terminal, or a nu pane's own number.
pub(crate) fn runs_as(report: &Value) -> Option<u64> {
    report["terminal"]
        .as_u64()
        .or_else(|| report["runs_as"].as_u64())
}

/// The nushell pane.
pub(crate) struct NuPane {
    /// What its programs know it by (`IMUX_TERMINAL`), as a terminal's.
    id: u64,
    clock: Clock,
    name: String,
    shared: Arc<Shared>,
    shell: Arc<Shell>,
    engine: Engine,
    edit: Iterm,
    views: Views,
    next: u64,
    /// The block picked, while the blocks are walked (Ctrl+Up): keys go
    /// to it, not the box.
    picked: Option<u64>,
    /// Rows scrolled back from the newest.
    back: usize,
    /// The context told it last: `$env.CONTEXT` for the next line.
    context: Option<Value>,
    /// Whether a context told it runs the last line again.
    follow: bool,
    /// A context came while a line ran: the last line runs again once it
    /// is done, for the newest one.
    again: bool,
    last_line: Option<String>,
    /// Its pane's number, as last drawn or typed in.
    pane: u32,
    width: u16,
    out_rows: u16,
    cursor: Option<Position>,
}

impl NuPane {
    /// A nushell pane, its `nu` started in `saved`'s folder (else the
    /// session's), its name, `follow` and actions as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let field = |key: &str| saved.and_then(|saved| saved[key].as_str());
        let actions = saved
            .and_then(|saved| saved["actions"].as_array())
            .map_or_else(default_actions, |kept| {
                kept.iter()
                    .filter_map(|action| {
                        Some(Action {
                            key: action["key"].as_str()?.chars().next()?,
                            name: action["name"].as_str()?.to_owned(),
                            intent: action["intent"].as_str()?.to_owned(),
                        })
                    })
                    .collect()
            });
        let cwd = field("cwd").map(str::to_owned);
        let shared = Arc::new(Shared {
            blocks: Mutex::new(Blocks {
                list: VecDeque::new(),
                actions,
                cwd: cwd.clone(),
            }),
            dirty: AtomicBool::new(true),
        });
        let told = Arc::clone(&shared);
        let waker = shell.waker.clone();
        // As a terminal's program has them: an `imux` it runs is about this
        // session and pane.
        let id = shell.next_id();
        let of = Arc::clone(shell);
        let env = move || {
            let mut env = of
                .env
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            env.push(("IMUX_TERMINAL".to_owned(), id.to_string()));
            env
        };
        let engine = Engine::start(cwd.map(Into::into), env, move |finished| {
            told.blocks().finish(finished);
            told.dirty.store(true, Ordering::Release);
            waker.wake();
        });
        Self {
            clock: Clock::default(),
            name: field("name").unwrap_or(NAME).to_owned(),
            shared,
            shell: Arc::clone(shell),
            engine,
            edit: Iterm::default(),
            views: Views {
                tables: HashMap::new(),
                shell: Arc::clone(shell),
                theme: Theme::default(),
                keymap: i3tui_kernel::Keymap::default(),
            },
            next: 0,
            picked: None,
            back: 0,
            context: None,
            follow: saved.is_some_and(|saved| saved["follow"].as_bool() == Some(true)),
            again: false,
            id,
            last_line: None,
            pane: 0,
            width: 80,
            out_rows: 0,
            cursor: None,
        }
    }

    /// Runs the last line again for a context that came while a line ran,
    /// now that none does.
    fn run_again(&mut self) {
        if self.again && !self.running() {
            self.again = false;
            if let Some(line) = self.last_line.clone().filter(|_| self.follow) {
                self.submit(&line);
            }
        }
    }

    /// `line` run: a block for it, sent to nushell.
    fn submit(&mut self, line: &str) {
        self.next += 1;
        let id = self.next;
        {
            let mut blocks = self.shared.blocks();
            blocks.list.push_back(Block {
                id,
                line: line.to_owned(),
                cwd: None,
                since: Instant::now(),
                took_ms: None,
                shown: Shown::Running,
            });
            while blocks.list.len() > MOST_BLOCKS {
                blocks.list.pop_front();
            }
            self.views.keep(&blocks);
        }
        self.last_line = Some(line.to_owned());
        // It has the newest context: none waits for it.
        self.again = false;
        self.back = 0;
        let job = Job {
            block: id,
            line: line.to_owned(),
            context: self.context.clone(),
            width: self.width,
        };
        if let Err(why) = self.engine.send(job) {
            self.shared.blocks().finish(Finished {
                block: id,
                done: Done::Failed(why),
                cwd: None,
                took_ms: 0,
            });
        }
    }

    /// The blocks forgotten, their tables with them.
    fn clear(&mut self) {
        self.shared.blocks().list.clear();
        self.views.tables.clear();
        self.picked = None;
    }

    /// Whether a line runs, its block cleared or not.
    fn running(&self) -> bool {
        self.engine.running()
    }

    /// The line running stopped, if one is: with none, nushell is left
    /// as it is, its variables kept.
    fn stop(&mut self, pane: &mut PaneCtx<'_>) {
        // Nor started again for a context that came meanwhile.
        self.again = false;
        if self.running() {
            self.engine.interrupt();
            pane.say("stopped: nushell starts again, its variables gone");
        }
    }

    /// Asks the session's FDC3 agent `method`, as this pane.
    fn ask_fdc3(&self, method: &'static str, params: Value) {
        if self.pane != 0 {
            self.shell.push(crate::shell::TermEvent::Fdc3 {
                pane: self.pane,
                method,
                params,
            });
        }
    }

    /// A key for the block picked.
    fn picked_key(&mut self, picked: u64, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        let step = |blocks: &Blocks, older: bool| {
            let at = blocks.list.iter().position(|block| block.id == picked)?;
            let to = if older { at.checked_sub(1)? } else { at + 1 };
            blocks.list.get(to).map(|block| block.id)
        };
        let mut blocks = self.shared.blocks();
        match (chord.key, chord.ctrl) {
            (Key::Up, true) => {
                if let Some(id) = step(&blocks, true) {
                    self.picked = Some(id);
                }
                return Outcome::Handled;
            }
            (Key::Down, true) => {
                self.picked = step(&blocks, false);
                return Outcome::Handled;
            }
            _ => {}
        }
        let Some(block) = blocks.list.iter_mut().find(|block| block.id == picked) else {
            self.picked = None;
            return Outcome::Handled;
        };
        let Shown::Table(table) = &mut block.shown else {
            if chord.key == Key::Esc || chord == Chord::plain(Key::Char('q')) {
                self.picked = None;
            }
            return Outcome::Handled;
        };
        let height = u16::try_from(table_height(table, true)).unwrap_or(u16::MAX);
        let Some(view) = self.views.of(picked, table) else {
            return Outcome::Handled;
        };
        let pressed = view.press(chord, (height, self.width), pane);
        let events = view.take_events();
        for event in &events {
            table.rows.heard(event);
        }
        drop(blocks);
        // Escape ends a search in the table first, then goes back to the
        // box.
        if chord.key == Key::Esc && pressed.unheard {
            self.picked = None;
        }
        for event in events {
            let context = &event["context"];
            if context.is_null() {
                continue;
            }
            match event["event"].as_str() {
                Some("pick") => self.ask_fdc3("fdc3.broadcast", json!({ "context": context })),
                Some("action") if event["intent"].is_string() => self.ask_fdc3(
                    "fdc3.raise",
                    json!({ "intent": event["intent"], "context": context }),
                ),
                _ => {}
            }
        }
        pressed.outcome
    }

    /// What the FDC3 agent told it (`fdc3 JSON`): a context, an intent.
    fn told_fdc3(&mut self, told: &str, pane: &mut PaneCtx<'_>) {
        let Ok(told) = serde_json::from_str::<Value>(told) else {
            return;
        };
        let Some(context) = told.get("context").filter(|context| context.is_object()) else {
            return;
        };
        self.context = Some(context.clone());
        let kind = context["type"].as_str().unwrap_or("a context");
        match (told["kind"].as_str(), self.follow, self.last_line.clone()) {
            (Some("intent"), ..) => pane.say(format!(
                "{}: $env.CONTEXT is the {kind}",
                told["intent"].as_str().unwrap_or("an intent")
            )),
            (_, true, Some(_)) => {
                self.again = true;
                self.run_again();
            }
            _ => {}
        }
        self.shared.dirty.store(true, Ordering::Release);
    }
}

/// A line's value as a block shows it: a table when it is one (records,
/// a record, a list), else its text.
fn shown_of(value: Value, actions: &[Action]) -> Shown {
    match value {
        Value::Null => Shown::Nothing,
        Value::Array(list) if list.is_empty() => Shown::Nothing,
        Value::Array(list) => Shown::Table(Box::new(table_of(&list, actions))),
        Value::Object(record) => {
            let pairs: Vec<Value> = record
                .into_iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            Shown::Table(Box::new(table_of(&pairs, actions)))
        }
        Value::String(text) => Shown::Text(text_lines(&text)),
        other => Shown::Text(vec![other.to_string()]),
    }
}

/// Text as a block's lines: its last [`MOST_TEXT_LINES`], tabs as spaces.
fn text_lines(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.trim_end_matches('\n').lines().collect();
    let skip = lines.len().saturating_sub(MOST_TEXT_LINES);
    lines[skip..]
        .iter()
        .map(|line| line.replace('\t', "    "))
        .collect()
}

/// What a column's key begins with, before its field's name.
const COLUMN_KEY: &str = "field ";

/// A table of `list`: records' fields as columns (in the order first
/// seen), anything else one `value` column; each row's FDC3 context.
fn table_of(list: &[Value], actions: &[Action]) -> Held {
    let records = list.iter().all(Value::is_object);
    let mut columns: Vec<String> = Vec::new();
    if records {
        for record in list.iter().filter_map(Value::as_object) {
            for name in record.keys() {
                if columns.len() < MOST_COLUMNS && !columns.contains(name) {
                    columns.push(name.clone());
                }
            }
        }
    } else {
        columns.push("value".to_owned());
    }
    // Not by its name alone: a table drawn takes a column of key `time` for
    // a feed's and has its newest rows first, and these are in the order
    // the line gave them.
    let key_of = |name: &str| format!("{COLUMN_KEY}{name}");
    let numeric = |name: &str| {
        list.iter()
            .filter_map(|item| if records { item.get(name) } else { Some(item) })
            .filter(|value| !value.is_null())
            .all(Value::is_number)
    };
    let schema: Vec<Value> = columns
        .iter()
        .map(|name| {
            let mut column = json!({ "key": key_of(name), "name": name });
            if numeric(name) {
                column["type"] = json!("number");
            }
            column
        })
        .collect();
    let rows: Vec<Value> = list
        .iter()
        .take(MOST_ROWS)
        .enumerate()
        .map(|(at, item)| {
            let cells: Map<String, Value> = columns
                .iter()
                .filter_map(|name| {
                    let value = if records { item.get(name)? } else { item };
                    Some((key_of(name), cell(value)))
                })
                .collect();
            json!({ "key": at.to_string(), "cells": cells, "context": context_of(item) })
        })
        .collect();
    let actions: Vec<Value> = actions
        .iter()
        .map(|action| json!({ "key": action.key.to_string(), "name": action.name, "intent": action.intent }))
        .collect();
    let (mut held, changes) = Rows::new();
    let _ = held.apply(
        json!({ "schema": { "columns": schema, "actions": actions } }),
        "",
    );
    let _ = held.apply(json!({ "rows": rows }), "");
    Held {
        rows: held,
        changes: Some(changes),
    }
}

/// `2026-12-19T13:32:54.710892711-05:00`, a date as nushell writes one in
/// JSON, as a person reads it: `2026-12-19 13:32:54 -05:00`. None for any
/// other text.
fn date(text: &str) -> Option<String> {
    let shaped = |text: &str, shape: &str| {
        text.len() == shape.len()
            && text
                .bytes()
                .zip(shape.bytes())
                .all(|(is, wants)| match wants {
                    b'0' => is.is_ascii_digit(),
                    mark => is == mark,
                })
    };
    let (day, time) = (text.get(..11)?, text.get(11..19)?);
    if !shaped(day, "0000-00-00T") || !shaped(time, "00:00:00") {
        return None;
    }
    let rest = &text[19..];
    let zone = match rest.strip_prefix('.') {
        Some(fraction) => fraction.trim_start_matches(|digit: char| digit.is_ascii_digit()),
        None => rest,
    };
    if zone != "Z" && !shaped(zone, "+00:00") && !shaped(zone, "-00:00") {
        return None;
    }
    Some(format!("{} {time} {zone}", &day[..10]))
}

/// A cell as the table shows it: a scalar as it is, a date to the second,
/// anything nested as its JSON, cut.
fn cell(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(date(text).as_ref().unwrap_or(text)),
        Value::Array(_) | Value::Object(_) => {
            let text = value.to_string();
            match text.char_indices().nth(WIDEST_NESTED) {
                Some((at, _)) => json!(format!("{}…", &text[..at])),
                None => json!(text),
            }
        }
        scalar => scalar.clone(),
    }
}

/// A row's FDC3 context: the record itself when it is one (a `type`
/// with a dot), an instrument when it names a ticker or symbol, else
/// `nushell.row` holding it.
pub(crate) fn context_of(item: &Value) -> Value {
    if item["type"].as_str().is_some_and(|kind| kind.contains('.')) {
        return item.clone();
    }
    let ticker = ["ticker", "symbol", "Ticker", "Symbol"]
        .iter()
        .find_map(|name| item[*name].as_str());
    match ticker {
        Some(ticker) => {
            let mut context = json!({ "type": "fdc3.instrument", "id": { "ticker": ticker } });
            if let Some(name) = item["name"].as_str() {
                context["name"] = json!(name);
            }
            context
        }
        None => json!({ "type": "nushell.row", "row": item }),
    }
}

impl Component for NuPane {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.name)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.pane = view.id.get();
        self.width = area.width;
        self.shared.dirty.store(false, Ordering::Release);
        if area.height < 3 || area.width < 8 {
            return;
        }
        let box_rows = iterm::box_rows(self.edit.line.text(), area.height);
        let out_rows = area.height - box_rows - 1;
        self.out_rows = out_rows;
        self.run_again();
        self.clock.drawn(self.running());
        let mut shown = self.shared.blocks();
        let border = border_text(&shown, self.picked.is_some(), self.follow);
        // Held to the first row: turned past it, the wheel would have all of
        // that to turn back first.
        if view.sizes {
            let most = height_of(&shown, self.picked).saturating_sub(usize::from(out_rows));
            self.back = self.back.min(most);
        }
        draw_blocks(
            &mut shown,
            &mut self.views,
            view,
            self.picked,
            self.back,
            Rect::new(area.x, area.y, area.width, out_rows),
            buf,
        );
        drop(shown);
        let rule = Rect::new(area.x, area.y + out_rows, area.width, 1);
        LabelledRule::new(&border.0, &border.1).draw(rule, buf, &self.views.theme);
        let box_area = Rect::new(area.x, area.y + out_rows + 1, area.width, box_rows);
        let typed = if self.edit.colon {
            Typed::Colon
        } else {
            Typed::Line(&self.edit.line)
        };
        self.cursor = blocks::input(&typed, false, box_area, buf, &self.views.theme);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        self.shared.dirty.store(true, Ordering::Release);
        if let Some(picked) = self.picked {
            return self.picked_key(picked, chord, pane);
        }
        match self.edit.key(chord, false, Vec::new) {
            Did::Nothing => Outcome::Ignored,
            Did::Edited | Did::ShellComplete | Did::Finder => Outcome::Handled,
            Did::Submit(text) => {
                self.edit.ran(&text);
                if !text.trim().is_empty() {
                    self.submit(&text);
                }
                Outcome::Handled
            }
            Did::CommandLine(typed) => Outcome::CommandLine(typed),
            Did::Bytes(_) => {
                // Ctrl+C with nothing typed: the line running stopped.
                self.stop(pane);
                Outcome::Handled
            }
            Did::Clear => {
                self.clear();
                Outcome::Handled
            }
            Did::Blocks => {
                let last = self.shared.blocks().list.back().map(|block| block.id);
                match last {
                    Some(id) => self.picked = Some(id),
                    None => pane.say("no blocks: no line has run here yet"),
                }
                Outcome::Handled
            }
            Did::Page(up) => {
                let rows = usize::from(self.out_rows.max(1));
                self.back = if up {
                    self.back.saturating_add(rows)
                } else {
                    self.back.saturating_sub(rows)
                };
                Outcome::Handled
            }
        }
    }

    fn takes_paste(&self) -> bool {
        true
    }

    /// Into the box, to run when Enter says.
    fn paste(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        self.pane = pane.id.get();
        self.shared.dirty.store(true, Ordering::Release);
        // The table picked, being searched: typed in its search.
        if let Some(view) = self.picked.and_then(|id| self.views.tables.get_mut(&id))
            && view.pane.key_mode() == i3tui_kernel::KeyMode::Input
        {
            for c in text.trim_end().chars() {
                let c = if c.is_control() { ' ' } else { c };
                let _: Outcome = Component::key(&mut view.pane, Chord::plain(Key::Char(c)), pane);
            }
            return;
        }
        self.picked = None;
        self.edit.pasted(text);
        self.shared.dirty.store(true, Ordering::Release);
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        use ratatui::crossterm::event::MouseEventKind;
        match mouse.kind {
            MouseEventKind::ScrollUp => self.back = self.back.saturating_add(3),
            MouseEventKind::ScrollDown => self.back = self.back.saturating_sub(3),
            _ => return false,
        }
        self.shared.dirty.store(true, Ordering::Release);
        true
    }

    fn stale(&self) -> bool {
        // Each asked: one out of sight has its frame taken there, else it
        // would stay due.
        let mut stale = self.shared.dirty.load(Ordering::Acquire) || self.clock.stale();
        for view in self.views.tables.values() {
            stale |= Component::<i3tui_tiles::NoApp>::stale(&view.pane);
        }
        stale
    }

    fn due(&self) -> Option<std::time::Duration> {
        self.views
            .tables
            .values()
            .filter_map(|view| Component::<i3tui_tiles::NoApp>::due(&view.pane))
            .chain(self.clock.due())
            .min()
    }

    fn set_theme(&mut self, theme: &Theme) {
        self.views.theme = *theme;
        for view in self.views.tables.values_mut() {
            Component::<i3tui_tiles::NoApp>::set_theme(&mut view.pane, theme);
        }
    }

    fn set_keymap(&mut self, keymap: &i3tui_kernel::Keymap) {
        self.views.keymap = keymap.clone();
        for view in self.views.tables.values() {
            view.pane.set_keymap(keymap.clone());
        }
    }

    /// The table's walked to, for the bar's mode; the shell's line has none.
    fn shown_mode(&self) -> i3tui_kernel::KeyMode {
        self.picked
            .and_then(|id| self.views.tables.get(&id))
            .map_or_else(i3tui_kernel::KeyMode::default, |table| {
                table.pane.key_mode()
            })
    }

    fn cursor(&self) -> Option<Position> {
        if self.picked.is_some() {
            return None;
        }
        self.cursor
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(as_text(&mut self.shared.blocks()))
    }

    fn report(&self) -> Option<Value> {
        let blocks = self.shared.blocks();
        Some(json!({
            "kind": NAME,
            "runs_as": self.id,
            "fdc3": true,
            "blocks": blocks.list.len(),
            "running": blocks.list.iter().any(|block| matches!(block.shown, Shown::Running)),
            "cwd": blocks.cwd,
            "follow": self.follow,
            "context": self.context,
        }))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "follow [on|off]".to_owned(),
                "run the last line again each time a context comes".to_owned(),
            ),
            (
                "intent <key> <intent> <name>".to_owned(),
                "a row action raising an FDC3 intent, for tables from now on".to_owned(),
            ),
            (
                "run <line>".to_owned(),
                "run a line, as Enter in the box does".to_owned(),
            ),
            (
                "key <keys>".to_owned(),
                "press keys in it (C-Up j Enter)".to_owned(),
            ),
            ("clear".to_owned(), "forget the blocks".to_owned()),
            ("stop".to_owned(), "stop the line running".to_owned()),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        self.pane = pane.id.get();
        if line == crate::table::TAKE_FED {
            self.run_again();
            return Outcome::Handled;
        }
        self.shared.dirty.store(true, Ordering::Release);
        let line = line.trim();
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "fdc3" => self.told_fdc3(rest, pane),
            "run" if !rest.trim().is_empty() => self.submit(rest.trim()),
            "key" => {
                for key in rest.split_whitespace() {
                    match key.parse::<Chord>() {
                        Ok(chord) => {
                            self.key(chord, pane);
                        }
                        Err(_) => pane.say(format!("no key {key}")),
                    }
                }
            }
            "follow" => {
                self.follow = match rest.trim() {
                    "on" => true,
                    "off" => false,
                    _ => !self.follow,
                };
                pane.say(if self.follow {
                    "follow: a context runs the last line again"
                } else {
                    "follow off"
                });
            }
            "intent" => {
                let mut words = rest.split_whitespace();
                let (Some(key), Some(intent)) = (words.next(), words.next()) else {
                    pane.say("intent <key> <intent> <name>");
                    return Outcome::Handled;
                };
                let name = words.collect::<Vec<_>>().join(" ");
                let Some(key) = key.chars().next().filter(char::is_ascii_alphanumeric) else {
                    pane.say("an action's key is a letter or digit");
                    return Outcome::Handled;
                };
                let mut blocks = self.shared.blocks();
                blocks.actions.retain(|action| action.key != key);
                blocks.actions.push(Action {
                    key,
                    name: if name.is_empty() {
                        intent.to_owned()
                    } else {
                        name
                    },
                    intent: intent.to_owned(),
                });
                pane.say(format!(
                    "{key}: raises {intent} on the rows of tables from now on"
                ));
            }
            "clear" => self.clear(),
            "stop" => self.stop(pane),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn min_size(&self) -> (u16, u16) {
        (20, 4)
    }

    fn save(&self) -> Value {
        let blocks = self.shared.blocks();
        let actions: Vec<Value> = blocks
            .actions
            .iter()
            .map(|action| json!({ "key": action.key.to_string(), "name": action.name, "intent": action.intent }))
            .collect();
        json!({
            "name": self.name,
            "cwd": blocks.cwd,
            "follow": self.follow,
            "actions": actions,
        })
    }
}

/// The blocks as text (`pane.read`): each line after `❯`, then what it
/// came to, a table's cells a tab apart.
fn as_text(blocks: &mut Blocks) -> String {
    let mut text = String::new();
    for block in &mut blocks.list {
        text.push_str("❯ ");
        text.push_str(&block.line);
        text.push('\n');
        match &mut block.shown {
            Shown::Running => text.push_str("(running)\n"),
            Shown::Nothing => {}
            Shown::Text(lines) => {
                for line in lines.iter() {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            Shown::Failed(why) => {
                text.push_str("error: ");
                text.push_str(why);
                text.push('\n');
            }
            Shown::Table(table) => {
                text.push_str(&table.rows.text());
                text.push('\n');
            }
        }
    }
    text
}

/// How many rows `blocks` take, `picked` open.
fn height_of(blocks: &Blocks, picked: Option<u64>) -> usize {
    let rows = blocks.list.iter();
    rows.map(|block| block.height(Some(block.id) == picked))
        .sum()
}

/// The blocks, the newest last at the bottom of `area`, `back` rows
/// scrolled back; the picked one in sight.
fn draw_blocks(
    blocks: &mut Blocks,
    views: &mut Views,
    view: &PaneView<'_>,
    picked: Option<u64>,
    back: usize,
    area: Rect,
    buf: &mut Buffer,
) {
    i3tui_tiles::text::clear(buf, area);
    let heights: Vec<usize> = blocks
        .list
        .iter()
        .map(|block| block.height(Some(block.id) == picked))
        .collect();
    let total: usize = heights.iter().sum();
    let rows = usize::from(area.height);
    // Where the picked block ends, counted from the bottom: in sight.
    let back = match picked.and_then(|id| blocks.list.iter().position(|block| block.id == id)) {
        Some(at) => {
            let below: usize = heights[at + 1..].iter().sum();
            let above = below + heights[at];
            if below < back {
                below
            } else if above > back + rows {
                above.saturating_sub(rows)
            } else {
                back
            }
        }
        None => back.min(total.saturating_sub(rows)),
    };
    // Each block's first row, counted from the top of them all.
    let top = total.saturating_sub(rows + back);
    let mut at = 0;
    for (block, height) in blocks.list.iter_mut().zip(&heights) {
        let (start, end) = (at, at + height);
        at = end;
        if end <= top || start >= top + rows {
            continue;
        }
        draw_block(
            block,
            views,
            &PaneView {
                focused: view.focused && Some(block.id) == picked,
                ..*view
            },
            Some(block.id) == picked,
            start,
            top,
            area,
            buf,
        );
    }
}

/// One block, its rows from `start` (counted as in [`draw_blocks`]),
/// those from `top` in `area`.
#[expect(
    clippy::too_many_arguments,
    reason = "where it goes, and what draws it"
)]
fn draw_block(
    block: &mut Block,
    views: &mut Views,
    view: &PaneView<'_>,
    picked: bool,
    start: usize,
    top: usize,
    area: Rect,
    buf: &mut Buffer,
) {
    let y_of = |row: usize| -> Option<u16> {
        let from_top = row.checked_sub(top)?;
        let y = u16::try_from(from_top).ok()?;
        (y < area.height).then_some(area.y + y)
    };
    let width = usize::from(area.width);
    if let Some(y) = y_of(start) {
        let row = Rect::new(area.x, y, area.width, 1);
        block.head(picked).draw(row, buf, &views.theme);
    }
    let body = start + 1;
    match &mut block.shown {
        Shown::Running => {
            if let Some(y) = y_of(body) {
                buf.set_stringn(area.x + 2, y, "…", 1, Theme::coloured(views.theme.info));
            }
        }
        Shown::Nothing => {}
        Shown::Text(lines) => {
            for (n, line) in lines.iter().enumerate() {
                if let Some(y) = y_of(body + n) {
                    buf.set_stringn(area.x, y, line, width, Style::default());
                }
            }
        }
        Shown::Failed(why) => {
            for (n, line) in why.lines().enumerate() {
                if let Some(y) = y_of(body + n) {
                    buf.set_stringn(area.x, y, line, width, Theme::coloured(views.theme.danger));
                }
            }
        }
        Shown::Table(table) => {
            let height = table_height(table, picked);
            // Drawn whole into its place, then only its rows in sight kept.
            let first = body.max(top);
            let last = (body + height).min(top + usize::from(area.height));
            if first >= last {
                return;
            }
            let full = Rect::new(0, 0, area.width, u16::try_from(height).unwrap_or(u16::MAX));
            let mut own = Buffer::empty(full);
            if let Some(table) = views.of(block.id, table) {
                Component::<i3tui_tiles::NoApp>::render(&mut table.pane, full, &mut own, view);
            }
            for row in first..last {
                let (Some(y), Ok(from)) = (y_of(row), u16::try_from(row - body)) else {
                    continue;
                };
                for x in 0..area.width {
                    buf[(area.x + x, y)] = own[(x, from)].clone();
                }
            }
        }
    }
}

/// What the border between the blocks and the box says: where nushell
/// is; what keys do now.
fn border_text(blocks: &Blocks, walking: bool, follow: bool) -> (String, String) {
    let left = blocks.cwd.as_deref().map_or_else(
        || "nu".to_owned(),
        |cwd| format!("nu {}", iterm::shown_path(std::path::Path::new(cwd))),
    );
    let right = if walking {
        "jk rows · ⏎ pick · s sort · Ctrl+↑↓ blocks · Esc box".to_owned()
    } else if blocks
        .list
        .iter()
        .any(|block| matches!(block.shown, Shown::Running))
    {
        "Ctrl+c stops it · Ctrl+↑ blocks".to_owned()
    } else if follow {
        "following the channel · Ctrl+↑ blocks".to_owned()
    } else {
        "Ctrl+↑ blocks · :follow".to_owned()
    };
    (left, right)
}
