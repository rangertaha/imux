//! A table pane: a table a source fills (a script, a plugin, a service,
//! any program), drawn and worked in imux. The source writes JSON lines
//! to the pane's `feed` stream, as it would to a feed pane (a schema,
//! rows, upserts, removals, actions, alerts); what is done in the pane
//! comes back as JSON lines on its `events` stream: a row picked, an
//! action run with its form's values, a key the table does not take, its
//! size.
//!
//! The table itself is i3tui's `StreamTable` ([`view`]): its keys, menu,
//! actions and forms. This is what makes it a pane: the streams, the lines read on
//! the writer's thread and handed to the table, a copy of its rows kept
//! there too (what `pane.read` and `pane.list` say, with no client
//! drawing it), its view kept with the session.

pub(crate) mod view;

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_tiles::{Chord, Component, ComponentPane, Key, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Value, json};

use crate::shell::Shell;
use crate::streams::senders::Sender;
use view::{Changes, Rows, TableView};

/// The component's name, as `pane.open {"kind": "table"}` names it.
pub(crate) const NAME: &str = "table";

/// What the session runs in a pane a source feeds, now and then: the
/// lines come since it was last drawn taken in, or they would pile up
/// with no one looking.
pub(crate) const TAKE_FED: &str = "take-fed";

/// The longest line a source may write, in bytes: past it the line is
/// dropped, and said.
const LONGEST_LINE: usize = 4 << 20;

/// The rows as the source sent them, and what is said of its lines: the
/// writer's thread keeps them as they come (a pane is drawn only with a
/// client attached, and its rows are read without one: `pane.read`,
/// `pane.list`), and hands each line on to the table.
pub(crate) struct Fed {
    rows: Rows,
    /// Lines read, and the last that did not apply, and why.
    pub(crate) lines: u64,
    pub(crate) last_error: Option<String>,
    /// Its pane's number, as last drawn or typed in (what `imux stream
    /// -p` takes, and the FDC3 agent is told it is).
    pane: u32,
}

impl Fed {
    /// An empty one, and the end its table is drawn from.
    pub(crate) fn new() -> (Self, Changes) {
        let (rows, changes) = Rows::new();
        let mut fed = Self {
            rows,
            lines: 0,
            last_error: None,
            pane: 0,
        };
        fed.set_input();
        (fed, changes)
    }

    /// The pane is numbered `pane`: its Sources tab says so.
    fn numbered(&mut self, pane: u32) {
        if pane != self.pane {
            self.pane = pane;
            self.set_input();
        }
    }

    /// The menu's Sources tab: where the table's lines come from, how
    /// many came, the last that did not read.
    fn set_input(&mut self) {
        let pane = match self.pane {
            0 => "N".to_owned(),
            pane => pane.to_string(),
        };
        let mut notes = vec![
            json!([
                "JSON lines to",
                format!("imux stream --send -p {pane} feed")
            ]),
            json!(["events from", format!("imux stream -p {pane} events")]),
            json!(["lines read", self.lines.to_string()]),
        ];
        if let Some(why) = &self.last_error {
            notes.push(json!(["last refused", why]));
        }
        self.rows.control.send(json!({ "notes": notes }));
    }

    /// Lines read, kept and handed to the table: all of a chunk at once.
    pub(crate) fn apply(&mut self, lines: Vec<Result<Value, String>>) {
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        self.lines = self
            .lines
            .saturating_add(u64::try_from(lines.len()).unwrap_or(u64::MAX));
        for line in lines {
            if let Err(why) = line.and_then(|line| self.rows.apply(line, &now)) {
                self.last_error = Some(why);
            }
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
/// lines (before the rows are locked: a frame waits for no parsing).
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
pub(crate) struct Partial(HashMap<u64, Unended>);

/// What came of a line not yet ended.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Unended {
    pub(crate) bytes: Vec<u8>,
    /// It is too long: said, and the rest of it is passed over.
    dropped: bool,
}

impl Partial {
    /// The lines `bytes` from connection `from` end ([`read_lines`]),
    /// after what it sent before.
    pub(crate) fn read(&mut self, from: u64, bytes: &[u8]) -> Vec<Result<Value, String>> {
        let partial = self.0.entry(from).or_default();
        let read = read_lines(partial, bytes);
        if *partial == Unended::default() {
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
pub(crate) fn read_lines(partial: &mut Unended, bytes: &[u8]) -> Vec<Result<Value, String>> {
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
        if std::mem::take(&mut partial.dropped) {
            continue;
        }
        let whole = if partial.bytes.is_empty() {
            Cow::Borrowed(line)
        } else {
            let mut whole = std::mem::take(&mut partial.bytes);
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
    if partial.dropped {
        return read;
    }
    if partial.bytes.len() + rest.len() > LONGEST_LINE {
        *partial = Unended {
            bytes: Vec::new(),
            dropped: true,
        };
        read.push(too_long());
    } else {
        partial.bytes.extend_from_slice(rest);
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
    table: TableView,
    /// Its size as last drawn: a change is told to the source.
    size: (u16, u16),
    /// How many lines had come as last taken in unseen ([`TAKE_FED`]).
    taken: u64,
    /// Who writes its `feed`, as its menu lists them, and when the
    /// session's senders last moved as looked.
    senders: (u64, Vec<Arc<Sender>>),
}

impl TablePane {
    /// A table pane, its streams made; `saved` its name and view as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let (mut fed, changes) = Fed::new();
        if let Some(view) = saved
            .map(|saved| &saved["view"])
            .filter(|view| !view.is_null())
        {
            fed.rows.model.set_view(view);
            fed.rows.control.send(json!({ "view": view }));
        }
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
        let table = TableView::new(&name, changes, shell, |table| table);
        Self {
            id,
            name,
            shared,
            shell: Arc::clone(shell),
            table,
            size: (0, 0),
            taken: 0,
            senders: (u64::MAX, Vec::new()),
        }
    }

    /// The table brought up to date when no client draws it: laid out at
    /// a terminal's usual size, what came since drawn, what it then did
    /// told.
    fn catch_up(&mut self) -> Option<Outcome> {
        self.table.catch_up(self.size);
        self.take_events()
    }

    /// Tells the table something past its lines.
    fn control(&self, command: Value) {
        self.shared.fed().rows.control.send(command);
    }

    /// Who writes its `feed`, looked at again when a sender came or
    /// went anywhere: the menu's Sources tab lists them.
    fn look_at_senders(&mut self) {
        let moved = self.shell.streams.senders_moved();
        if moved == self.senders.0 {
            return;
        }
        let senders = self.shell.streams.senders(self.id);
        let inputs: Vec<Value> = senders.iter().map(|sender| input_of(sender)).collect();
        self.control(json!({ "inputs": inputs }));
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
        self.control(json!({ "go": told["context"] }));
        let _ = self.catch_up();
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

    /// What the table did, told to the source; its view kept; what it
    /// asked of the session (a source's pane, its script), asked.
    fn take_events(&mut self) -> Option<Outcome> {
        let mut asked = None;
        for event in self.table.take_events() {
            let context = &event["context"];
            match event["event"].as_str() {
                Some("pick") if !context.is_null() => {
                    // Its context, to the panes on the pane's channel.
                    self.ask_fdc3("fdc3.broadcast", json!({ "context": context }));
                }
                Some("action") => {
                    // Its intent raised with the row's context.
                    if let (Some(intent), false) = (event["intent"].as_str(), context.is_null()) {
                        self.ask_fdc3(
                            "fdc3.raise",
                            json!({ "intent": intent, "context": context }),
                        );
                    }
                }
                Some("columns" | "sort") => self.shared.fed().rows.heard(&event),
                Some("source") => {
                    let at = event["value"]
                        .as_u64()
                        .and_then(|at| usize::try_from(at).ok());
                    let edit = event["state"] == "edit";
                    asked = at.and_then(|at| self.ask_source(at, edit)).or(asked);
                    continue;
                }
                _ => {}
            }
            self.tell(&event);
        }
        asked
    }

    /// Hands `chord` to the table, and what it doesn't take to the
    /// source, as a feed pane's keys are.
    fn press(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        // Its number, for the agent, before it is first drawn.
        self.shared.fed().numbered(pane.id.get());
        let pressed = self.table.press(chord, self.size, pane);
        if pressed.unheard && chord.key != Key::Tab {
            self.tell(&json!({ "event": "key", "key": chord.to_string() }));
        }
        // What it copied goes on the clipboard, when it asks nothing else.
        self.take_events().unwrap_or(pressed.outcome)
    }
}

/// A sender as the menu lists it.
fn input_of(sender: &Sender) -> Value {
    let by = format!("pid {}", sender.by.unwrap_or(sender.pid));
    let pane = if sender.terminal.is_some() {
        " · in a pane"
    } else {
        ""
    };
    let script = sender
        .script
        .as_ref()
        .map(|script| format!(" · {}", script.display()))
        .unwrap_or_default();
    json!({
        "name": sender.name,
        "detail": format!("{by}{pane}{script}"),
        "live": sender.terminal.is_some(),
    })
}

impl Drop for TablePane {
    fn drop(&mut self) {
        self.shell.streams.remove_terminal(self.id);
    }
}

impl Component for TablePane {
    fn title(&self) -> Cow<'_, str> {
        // The source's title, else its name.
        match &self.shared.fed().rows.model.title {
            Some(title) => Cow::Owned(title.clone()),
            None => Cow::Borrowed(&self.name),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.shared.dirty.store(false, Ordering::Release);
        if view.sizes && (area.height, area.width) != self.size && !area.is_empty() {
            self.size = (area.height, area.width);
            self.tell(&json!({ "event": "resize", "cols": area.width, "rows": area.height }));
        }
        self.look_at_senders();
        self.shared.fed().numbered(view.id.get());
        <ComponentPane as Component>::render(&mut self.table.pane, area, buf, view);
        // What a command or a line made the table do.
        let _ = self.take_events();
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.press(chord, pane)
    }

    fn takes_paste(&self) -> bool {
        true
    }

    /// Into what types in it: its search, a form's field.
    fn paste(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        let _ = self.catch_up();
        self.table.paste(text, self.size, pane);
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        <ComponentPane as Component>::mouse(&mut self.table.pane, mouse)
    }

    /// What a mouse event or a paste did, told and asked as a click's is.
    fn asked(&mut self) -> Outcome {
        let asked = <ComponentPane as Component>::asked(&mut self.table.pane);
        self.take_events().unwrap_or(asked)
    }

    fn click(&mut self, at: Position, double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let _ = self.catch_up();
        let clicked = <ComponentPane as Component>::click(&mut self.table.pane, at, double, pane);
        self.take_events().unwrap_or(clicked)
    }

    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        <ComponentPane as Component>::scroll(&mut self.table.pane, down, lines, pane)
    }

    fn stale(&self) -> bool {
        // Asked first, always: out of sight, what came is taken there.
        <ComponentPane as Component>::stale(&self.table.pane)
            || self.shared.dirty.load(Ordering::Acquire)
            || self.shell.streams.senders_moved() != self.senders.0
    }

    fn due(&self) -> Option<std::time::Duration> {
        <ComponentPane as Component>::due(&self.table.pane)
    }

    fn focus_lost(&mut self) {
        <ComponentPane as Component>::focus_lost(&mut self.table.pane);
    }

    fn set_keymap(&mut self, keymap: &i3tui_kernel::Keymap) {
        <ComponentPane as Component>::set_keymap(&mut self.table.pane, keymap);
    }

    fn set_theme(&mut self, theme: &Theme) {
        <ComponentPane as Component>::set_theme(&mut self.table.pane, theme);
    }

    fn cursor(&self) -> Option<Position> {
        <ComponentPane as Component>::cursor(&self.table.pane)
    }

    /// What it is doing with the keys, for the bar's mode.
    fn shown_mode(&self) -> i3tui_kernel::KeyMode {
        self.table.pane.key_mode()
    }

    fn own_keys(&self) -> Vec<(String, String)> {
        <ComponentPane as Component>::own_keys(&self.table.pane)
    }

    fn position(&self) -> Option<String> {
        let fed = self.shared.fed();
        let len = fed.rows.model.len();
        let selected = self.table.selected();
        Some(match selected.filter(|row| fed.rows.model.has_row(row)) {
            Some(row) => format!("{row} · {len} rows"),
            None => format!("{len} rows"),
        })
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(self.shared.fed().rows.text())
    }

    fn report(&self) -> Option<Value> {
        let fed = self.shared.fed();
        Some(json!({
            "terminal": self.id,
            "kind": NAME,
            "title": fed.rows.model.title,
            "rows": fed.rows.model.len(),
            "columns": fed.rows.model.columns().len(),
            "lines": fed.lines,
            "last_error": fed.last_error,
            // The key of the row the cursor last moved to.
            "row": self.table.selected().filter(|row| fed.rows.model.has_row(row)),
            // Told the FDC3 agent's contexts (`fdc3 {...}`): it follows
            // its channel to the row picked elsewhere.
            "fdc3": true,
        }))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "sort <column>".to_owned(),
                "sort by a column: down, up, off".to_owned(),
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
        if line == TAKE_FED {
            let lines = self.shared.fed().lines;
            if self.shared.dirty.load(Ordering::Acquire) && lines != self.taken {
                self.taken = lines;
                return self.catch_up().unwrap_or(Outcome::Handled);
            }
            return Outcome::Handled;
        }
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
                    Ok(chord) => match self.press(chord, pane) {
                        Outcome::Handled => {}
                        other => asked = other,
                    },
                    Err(_) => pane.say(format!("no key {key}")),
                }
            }
            return asked;
        }
        // The rest of the line is the column: its key may have spaces.
        let (verb, column) = match line.trim().split_once(char::is_whitespace) {
            Some((verb, column)) => (Some(verb), Some(column.trim())),
            None => (Some(line.trim()), None),
        };
        let mut fed = self.shared.fed();
        let is_column = |key: &str| fed.rows.model.column(key).is_some();
        // No such column: its first word, whatever follows it.
        let column = column.map(|key| match key.split_whitespace().next() {
            Some(first) if !is_column(key) && is_column(first) => first,
            _ => key,
        });
        let known = column.is_some_and(is_column);
        // The rows kept here sorted as the table will be, so a read
        // straight after says so.
        let command = match (verb, column) {
            (Some("sort"), Some(key)) if known => {
                fed.rows.step_sort(key);
                json!({ "sort": key })
            }
            (Some("hide"), Some(key)) if known => {
                fed.rows.model.toggle_hidden(key);
                json!({ "hide": key })
            }
            (Some("sort" | "hide"), Some(key)) => {
                pane.say(format!("no column {key}"));
                return Outcome::Handled;
            }
            (Some("menu"), None) => json!({ "menu": "columns" }),
            (Some("alerts"), None) => json!({ "menu": "alerts" }),
            _ => return Outcome::Ignored,
        };
        fed.rows.control.send(command);
        drop(fed);
        self.catch_up().unwrap_or(Outcome::Handled)
    }

    fn min_size(&self) -> (u16, u16) {
        (8, 3)
    }

    fn save(&self) -> Value {
        json!({ "name": self.name, "view": self.shared.fed().rows.model.view() })
    }
}

#[cfg(test)]
mod tests;
