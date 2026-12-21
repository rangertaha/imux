//! A table pane: a table a source fills (a script, a plugin, a service,
//! any program), drawn and worked in imux. The source writes JSON lines
//! to the pane's `feed` stream, as it would to a feed pane (the lines
//! [`imux_widgets::table::Model::apply`] reads: a schema, rows, upserts,
//! removals, actions, alerts); what is done in the pane comes back as
//! JSON lines on its `events` stream: a row picked, an action run with
//! its form's values, a key the table does not take, its size.
//!
//! The table itself is ctm-widgets' [`Table`]: its keys, menu, actions
//! and forms. This is what makes it a pane: the streams, the lines read
//! and applied on the writer's thread (parsed before the table is
//! locked, so a frame waits on no parsing; read with no client drawing
//! it), its view kept with the session.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_tiles::{Chord, Component, Outcome, PaneCtx, PaneView, Theme};
use imux_widgets::table::model::{self, Row};
use imux_widgets::table::{Event, Source, Tab, Table};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Map, Value, json};

use crate::shell::Shell;
use crate::streams::senders::Sender;

/// The component's name, as `pane.open {"kind": "table"}` names it.
pub(crate) const NAME: &str = "table";

/// The longest line a source may write, in bytes: past it the line is
/// dropped, and said.
const LONGEST_LINE: usize = 4 << 20;

/// The table and what is said of its lines: the writer's thread applies
/// them as they come (a pane is drawn only with a client attached, and
/// its rows are read without one: `pane.read`, `pane.list`).
struct Fed {
    table: Table,
    /// Lines read, and the last that did not apply, and why.
    lines: u64,
    last_error: Option<String>,
    /// Its pane's number, as last drawn or typed in (what `imux stream
    /// -p` takes, and the FDC3 agent is told it is).
    pane: u32,
}

impl Fed {
    /// The pane is numbered `pane`: its Input tab says so.
    fn numbered(&mut self, pane: u32) {
        if pane != self.pane {
            self.pane = pane;
            self.set_input();
        }
    }

    /// The menu's Input tab: where the table's lines come from, how many
    /// came, the last that did not read.
    fn set_input(&mut self) {
        let pane = match self.pane {
            0 => "N".to_owned(),
            pane => pane.to_string(),
        };
        let mut lines = vec![
            format!("JSON lines to:   imux stream --send -p {pane} feed"),
            format!("events from:     imux stream -p {pane} events"),
            format!("lines read:      {}", self.lines),
        ];
        if let Some(why) = &self.last_error {
            lines.push(format!("last refused:    {why}"));
        }
        self.table.set_input(lines);
    }

    /// Lines read, applied: all of a chunk at once, the rows sorted and
    /// the cursor's row found once for them, not once a line.
    fn apply(&mut self, lines: Vec<Result<Value, String>>) {
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        self.lines = self
            .lines
            .saturating_add(u64::try_from(lines.len()).unwrap_or(u64::MAX));
        if let Some(why) = self.table.apply_lines(lines, &now) {
            self.last_error = Some(why);
        }
        self.set_input();
    }
}

/// What the pane and the writes to its `feed` stream share.
struct Shared {
    fed: Mutex<Fed>,
    dirty: AtomicBool,
}

impl Shared {
    fn fed(&self) -> MutexGuard<'_, Fed> {
        self.fed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The pane's `feed` stream: what is written there, read into JSON
/// lines (before the table is locked: a frame waits for no parsing).
struct Feeding {
    shared: Arc<Shared>,
    shell: Arc<Shell>,
    /// What each writer sent of a line not yet ended.
    partial: Partial,
}

impl Feeding {
    /// `bytes` from connection `from`: the lines they end applied.
    fn take(&mut self, from: u64, bytes: &[u8]) {
        let read = self.partial.read(from, bytes);
        if !read.is_empty() {
            self.shared.fed().apply(read);
            if !self.shared.dirty.swap(true, Ordering::AcqRel) {
                self.shell.waker.wake();
            }
        }
    }
}

impl Write for Feeding {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.take(0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl crate::streams::Input for Feeding {
    fn write_from(&mut self, from: u64, bytes: &[u8]) -> io::Result<()> {
        self.take(from, bytes);
        Ok(())
    }

    fn ended(&mut self, from: u64) {
        self.partial.ended(from);
    }
}

/// What each writer of a pane's `feed` sent of a line not yet ended, by
/// its connection (0: the session's own writes). Sources write at once,
/// each in chunks cut anywhere: one buffer for all would splice one's
/// half line onto another's.
#[derive(Debug, Default)]
pub(crate) struct Partial(HashMap<u64, Vec<u8>>);

impl Partial {
    /// The lines `bytes` from connection `from` end ([`read_lines`]),
    /// after what it sent before.
    pub(crate) fn read(&mut self, from: u64, bytes: &[u8]) -> Vec<Result<Value, String>> {
        let partial = self.0.entry(from).or_default();
        let read = read_lines(partial, bytes);
        if partial.is_empty() {
            // Nothing waits: nothing kept for a connection that may not
            // write again.
            self.0.remove(&from);
        }
        read
    }

    /// Connection `from` ended: its line not ended is dropped.
    pub(crate) fn ended(&mut self, from: u64) {
        self.0.remove(&from);
    }

    /// How many connections have a line not yet ended.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> usize {
        self.0.len()
    }
}

/// The lines `bytes` end, after `partial` (what came before of the
/// first), each as JSON or why not; what is left of a line kept in
/// `partial`. A line past [`LONGEST_LINE`] is dropped, and said.
pub(crate) fn read_lines(partial: &mut Vec<u8>, bytes: &[u8]) -> Vec<Result<Value, String>> {
    let too_long = || {
        Err(format!(
            "a line of more than {} MiB, dropped",
            LONGEST_LINE >> 20
        ))
    };
    let mut read = Vec::new();
    let mut rest = bytes;
    while let Some(end) = rest.iter().position(|b| *b == b'\n') {
        let (line, after) = rest.split_at(end);
        rest = &after[1..];
        let whole = if partial.is_empty() {
            Cow::Borrowed(line)
        } else {
            let mut whole = std::mem::take(partial);
            whole.extend_from_slice(line);
            Cow::Owned(whole)
        };
        let text = String::from_utf8_lossy(&whole);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        read.push(if whole.len() > LONGEST_LINE {
            too_long()
        } else {
            serde_json::from_str(text).map_err(|err| format!("a line is not JSON: {err}"))
        });
    }
    if partial.len() + rest.len() > LONGEST_LINE {
        // Too long to be a line: what came so far dropped.
        partial.clear();
        read.push(too_long());
    } else {
        partial.extend_from_slice(rest);
    }
    read
}

/// A pane holding a table its source fills.
pub(crate) struct TablePane {
    /// Its number among the session's terminals: its streams'.
    id: u64,
    /// Its name: its title until the source gives one.
    name: String,
    shared: Arc<Shared>,
    shell: Arc<Shell>,
    /// Its size as last drawn: a change is told to the source.
    size: (u16, u16),
    /// What the table said with no key to say it after (a click's):
    /// said at the next key.
    unsaid: Option<String>,
    /// Who writes its `feed`, as its menu lists them, and when the
    /// session's senders last moved as looked.
    senders: (u64, Vec<Arc<Sender>>),
}

impl TablePane {
    /// A table pane, its streams made; `saved` its name and view as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let mut table = Table::new(Theme::default());
        if let Some(view) = saved
            .map(|saved| &saved["view"])
            .filter(|view| !view.is_null())
        {
            table.model_mut().set_view(view);
        }
        let mut fed = Fed {
            table,
            lines: 0,
            last_error: None,
            pane: 0,
        };
        fed.set_input();
        let shared = Arc::new(Shared {
            fed: Mutex::new(fed),
            dirty: AtomicBool::new(true),
        });
        let id = shell.next_id();
        shell.streams.add_terminal(
            id,
            Arc::new(Mutex::new(Box::new(Feeding {
                shared: Arc::clone(&shared),
                shell: Arc::clone(shell),
                partial: Partial::default(),
            }))),
        );
        let name = saved
            .and_then(|saved| saved["name"].as_str())
            .unwrap_or(NAME)
            .to_owned();
        Self {
            id,
            name,
            shared,
            shell: Arc::clone(shell),
            size: (0, 0),
            unsaid: None,
            senders: (u64::MAX, Vec::new()),
        }
    }

    /// Who writes its `feed`, looked at again when a sender came or
    /// went anywhere: the menu's Input tab lists them.
    fn look_at_senders(&mut self) {
        let moved = self.shell.streams.senders_moved();
        if moved == self.senders.0 {
            return;
        }
        let senders = self.shell.streams.senders(self.id);
        let sources = senders.iter().map(|sender| source_of(sender)).collect();
        self.shared.fed().table.set_sources(sources);
        self.senders = (moved, senders);
    }

    /// Source `source` asked for: its pane focused, or its script opened
    /// in the editor in a pane of its own (`edit`).
    fn ask_source(&self, source: usize, edit: bool) -> Option<Outcome> {
        let sender = self.senders.1.get(source)?;
        if !edit {
            return sender
                .terminal
                .map(|terminal| Outcome::Host(format!("reveal terminal:{terminal}")));
        }
        let script = sender.script.as_ref()?.display().to_string();
        let editor = self.shell.editor();
        let command = if cfg!(windows) {
            crate::shell::script(&format!("{editor} \"{script}\""))
        } else {
            let mut command = crate::shell::script(&format!("{editor} \"$1\""));
            command.extend(["sh".to_owned(), script]);
            command
        };
        Some(Outcome::Open {
            component: crate::term::NAME.to_owned(),
            saved: json!({ "command": command, "name": format!("edit · {}", sender.name) }),
            typed: true,
        })
    }

    /// What the FDC3 agent told pane `own` (its source is told on the
    /// `events` stream besides): a context on its channel from another
    /// pane moves the cursor to that context's row, if it has one.
    fn told_fdc3(&mut self, told: &str, own: u32) {
        let Ok(told) = serde_json::from_str::<Value>(told) else {
            return;
        };
        if told["kind"] != "context" || told["from"].as_u64() == Some(u64::from(own)) {
            return;
        }
        if self.shared.fed().table.go_to_context(&told["context"]) {
            self.shared.dirty.store(true, Ordering::Release);
        }
    }

    /// Tells the source of `event` on the pane's `events` stream.
    fn tell(&self, event: &Value) {
        self.shell.streams.event(self.id, event);
    }

    /// Asks the session's FDC3 agent `method`, as this pane.
    fn ask_fdc3(&self, method: &'static str, params: Value) {
        let pane = self.shared.fed().pane;
        if pane != 0 {
            self.shell.push(crate::shell::TermEvent::Fdc3 {
                pane,
                method,
                params,
            });
        }
    }

    /// What the table did, told to the source; what it said, said; what
    /// it asked of the session (a source's pane, its script), asked.
    fn take_events(&mut self, mut pane: Option<&mut PaneCtx<'_>>) -> Option<Outcome> {
        let mut asked = None;
        if let (Some(said), Some(pane)) = (self.unsaid.take(), pane.as_deref_mut()) {
            pane.say(said);
        }
        let events = self.shared.fed().table.take_events();
        for event in events {
            match event {
                Event::Pick(row) => {
                    let mut told = row_json(&row);
                    told["event"] = json!("pick");
                    self.tell(&told);
                    // Its context, to the panes on the pane's channel.
                    if let Some(context) = row.context {
                        self.ask_fdc3("fdc3.broadcast", json!({ "context": context }));
                    }
                }
                Event::Action {
                    action,
                    name,
                    intent,
                    row,
                    values,
                } => {
                    let mut told = row_json(&row);
                    told["event"] = json!("action");
                    told["action"] = json!(action.to_string());
                    told["name"] = json!(name);
                    told["values"] = Value::Object(
                        values
                            .into_iter()
                            .map(|(name, value)| (name, value.to_json()))
                            .collect::<Map<_, _>>(),
                    );
                    if let Some(intent) = &intent {
                        told["intent"] = json!(intent);
                    }
                    self.tell(&told);
                    // Its intent raised with the row's context.
                    if let (Some(intent), Some(context)) = (intent, row.context) {
                        self.ask_fdc3(
                            "fdc3.raise",
                            json!({ "intent": intent, "context": context }),
                        );
                    }
                }
                Event::Say(text) => match pane.as_deref_mut() {
                    Some(pane) => pane.say(text),
                    None => self.unsaid = Some(text),
                },
                Event::Source { source, edit } => asked = self.ask_source(source, edit),
            }
        }
        asked
    }
}

/// The table as text: its headings and rows as sorted, a tab between
/// cells (what `pane.read` and a search read).
pub(crate) fn as_text(table: &mut Table) -> String {
    let model = table.model_mut();
    let keys: Vec<String> = model
        .shown()
        .iter()
        .map(|column| column.key.clone())
        .collect();
    let mut text = model
        .shown()
        .iter()
        .map(|column| column.name.as_str())
        .collect::<Vec<_>>()
        .join("\t");
    for row in model.rows(0, MOST_TEXT_ROWS) {
        text.push('\n');
        let cells: Vec<String> = keys
            .iter()
            .map(|key| model::shown(row.cells.get(key)))
            .collect();
        text.push_str(&cells.join("\t"));
    }
    text
}

/// The most rows the pane's text holds (`pane.read`): a table of more is
/// read in part.
const MOST_TEXT_ROWS: usize = 10_000;

/// A sender as the menu lists it.
fn source_of(sender: &Sender) -> Source {
    let by = format!("pid {}", sender.by.unwrap_or(sender.pid));
    let pane = if sender.terminal.is_some() {
        " · in a pane"
    } else {
        ""
    };
    Source {
        name: sender.name.clone(),
        detail: format!("{by}{pane}"),
        script: sender
            .script
            .as_ref()
            .map(|script| script.display().to_string()),
        in_pane: sender.terminal.is_some(),
    }
}

/// A row as the source knows it: its key, cells and FDC3 context.
fn row_json(row: &Row) -> Value {
    json!({ "row": row.key, "cells": row.cells, "context": row.context })
}

impl Drop for TablePane {
    fn drop(&mut self) {
        self.shell.streams.remove_terminal(self.id);
    }
}

impl Component for TablePane {
    fn title(&self) -> Cow<'_, str> {
        // The source's title, else its name.
        match &self.shared.fed().table.model().title {
            Some(title) => Cow::Owned(title.clone()),
            None => Cow::Borrowed(&self.name),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.shared.dirty.store(false, Ordering::Release);
        if (area.height, area.width) != self.size && !area.is_empty() {
            self.size = (area.height, area.width);
            self.tell(&json!({ "event": "resize", "cols": area.width, "rows": area.height }));
        }
        self.look_at_senders();
        let mut fed = self.shared.fed();
        fed.numbered(view.id.get());
        fed.table.show_bar(view.focused);
        fed.table.render(area, buf);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        // Its number, for the agent, before it is first drawn.
        self.shared.fed().numbered(pane.id.get());
        if !self.shared.fed().table.key(chord) {
            // Not the table's: the source's, as a feed pane's keys are.
            self.tell(&json!({ "event": "key", "key": chord.to_string() }));
        }
        self.take_events(Some(pane)).unwrap_or(Outcome::Handled)
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        use ratatui::crossterm::event::{MouseButton, MouseEventKind};
        {
            let table = &mut self.shared.fed().table;
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    table.click(Position::new(mouse.column, mouse.row));
                }
                MouseEventKind::ScrollDown => table.scroll(true),
                MouseEventKind::ScrollUp => table.scroll(false),
                _ => return false,
            }
        }
        let _ = self.take_events(None);
        true
    }

    fn stale(&self) -> bool {
        // A flash ended is drawn at the loop's next look, no frames
        // spent while one lasts.
        self.shared.dirty.load(Ordering::Acquire)
            || self.shared.fed().table.flash_ended()
            || self.shell.streams.senders_moved() != self.senders.0
    }

    fn cursor(&self) -> Option<Position> {
        self.shared.fed().table.typing()
    }

    fn position(&self) -> Option<String> {
        Some(self.shared.fed().table.position())
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(as_text(&mut self.shared.fed().table))
    }

    fn report(&self) -> Option<Value> {
        let mut fed = self.shared.fed();
        let row = fed.table.row_key();
        let model = fed.table.model();
        Some(json!({
            "terminal": self.id,
            "kind": NAME,
            "title": model.title,
            "rows": model.len(),
            "columns": model.columns().len(),
            "lines": fed.lines,
            "last_error": fed.last_error,
            // The key of the row the cursor is on.
            "row": row,
            // Told the FDC3 agent's contexts (`fdc3 {...}`): it follows
            // its channel to the row picked elsewhere.
            "fdc3": true,
        }))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "sort <column>".to_owned(),
                "sort by a column: up, down, off".to_owned(),
            ),
            (
                "hide <column>".to_owned(),
                "hide a column, or show it again".to_owned(),
            ),
            ("menu".to_owned(), "open the table's menu".to_owned()),
            ("alerts".to_owned(), "open the table's alerts".to_owned()),
            (
                "key <keys>".to_owned(),
                "press keys in the table, as if typed".to_owned(),
            ),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        if let Some(told) = line.strip_prefix("fdc3 ") {
            self.told_fdc3(told, pane.id.get());
            return Outcome::Handled;
        }
        if let Some(keys) = line.trim().strip_prefix("key ") {
            // What a key asks of the session (a source's pane focused,
            // its script edited) is asked, as when it is typed.
            let mut asked = Outcome::Handled;
            for key in keys.split_whitespace() {
                match key.parse::<Chord>() {
                    Ok(chord) => match self.key(chord, pane) {
                        Outcome::Handled => {}
                        other => asked = other,
                    },
                    Err(_) => pane.say(format!("no key {key}")),
                }
            }
            return asked;
        }
        let mut words = line.split_whitespace();
        let (verb, column) = (words.next(), words.next());
        let mut fed = self.shared.fed();
        let table = &mut fed.table;
        let known = column.is_some_and(|key| table.model().column(key).is_some());
        // Through the table, not its model: the cursor kept on its row
        // and on a column shown.
        match (verb, column) {
            (Some("sort"), Some(key)) if known => table.step_sort(key),
            (Some("hide"), Some(key)) if known => table.toggle_hidden(key),
            (Some("sort" | "hide"), Some(key)) => pane.say(format!("no column {key}")),
            (Some("menu"), None) => table.open_menu(Tab::Columns),
            (Some("alerts"), None) => table.open_menu(Tab::Alerts),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn min_size(&self) -> (u16, u16) {
        (8, 3)
    }

    fn save(&self) -> Value {
        json!({ "name": self.name, "view": self.shared.fed().table.model().view() })
    }
}

#[cfg(test)]
mod tests;
