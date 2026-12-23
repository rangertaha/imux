//! A table pane: a table a source fills (a script, a plugin, a service,
//! any program), drawn and worked in imux. The source writes JSON lines
//! to the pane's `feed` stream, as it would to a feed pane (a schema,
//! rows, upserts, removals, actions, alerts); what is done in the pane
//! comes back as JSON lines on its `events` stream: a row picked, an
//! action run with its form's values, a key the table does not take, its
//! size.
//!
//! The table itself is i3tui's `StreamTable`: its keys, menu, actions and
//! forms. This is what makes it a pane: the streams, the lines read on
//! the writer's thread and handed to the table, a copy of its rows kept
//! there too (what `pane.read` and `pane.list` say, with no client
//! drawing it), its view kept with the session.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_components::{Border, FeedSender, StreamTable, TableControl, TableEvent, feed_channel};
use i3tui_rows::Model;
use i3tui_tiles::{Chord, Component, ComponentPane, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Value, json};

use crate::shell::Shell;
use crate::streams::senders::Sender;

/// The component's name, as `pane.open {"kind": "table"}` names it.
pub(crate) const NAME: &str = "table";

/// The longest line a source may write, in bytes: past it the line is
/// dropped, and said.
const LONGEST_LINE: usize = 4 << 20;

/// What the table did, as its source hears it.
type Told = Rc<RefCell<Vec<Value>>>;

/// The rows as the source sent them, and what is said of its lines: the
/// writer's thread keeps them as they come (a pane is drawn only with a
/// client attached, and its rows are read without one: `pane.read`,
/// `pane.list`), and hands each line on to the table.
pub(crate) struct Fed {
    model: Model,
    /// Where the table's lines go.
    out: FeedSender,
    /// What the pane tells the table, past its lines.
    control: TableControl,
    /// Lines read, and the last that did not apply, and why.
    pub(crate) lines: u64,
    pub(crate) last_error: Option<String>,
    /// Its pane's number, as last drawn or typed in (what `imux stream
    /// -p` takes, and the FDC3 agent is told it is).
    pane: u32,
}

impl Fed {
    /// An empty one, its lines going to `out`.
    pub(crate) fn new(out: FeedSender, control: TableControl) -> Self {
        let mut fed = Self {
            model: Model::default(),
            out,
            control,
            lines: 0,
            last_error: None,
            pane: 0,
        };
        fed.set_input();
        fed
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
        self.control.send(json!({ "notes": notes }));
    }

    /// Lines read, kept and handed to the table: all of a chunk at once.
    pub(crate) fn apply(&mut self, lines: Vec<Result<Value, String>>) {
        let now = chrono::Local::now().format("%H:%M:%S").to_string();
        self.lines = self
            .lines
            .saturating_add(u64::try_from(lines.len()).unwrap_or(u64::MAX));
        for line in lines {
            match line.and_then(|line| self.model.apply(&line, &now).map(|()| line)) {
                Ok(line) => self.out.send(line),
                Err(why) => self.last_error = Some(why),
            }
        }
        self.set_input();
    }

    /// The table as text: its headings and rows as sorted, a tab between
    /// cells (what `pane.read` and a search read).
    pub(crate) fn text(&mut self) -> String {
        let model = &mut self.model;
        let keys: Vec<String> = model.shown().iter().map(|c| c.key.clone()).collect();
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
                .map(|key| i3tui_rows::model::shown(row.cells.get(key)))
                .collect();
            text.push_str(&cells.join("\t"));
        }
        text
    }

    /// The sort the table steps to from `key`: down, up, then off, as
    /// the table's own `sort` does.
    fn step_sort(&mut self, key: &str) {
        let next = match self.model.sort() {
            Some((on, false)) if on == key => Some((key, true)),
            Some((on, true)) if on == key => None,
            _ => Some((key, false)),
        };
        self.model.set_sort(next);
    }

    /// What the table said of its view, kept: its columns' order and
    /// what is hidden, or its sort.
    fn heard(&mut self, event: &Value) {
        let mut view = self.model.view();
        match event["event"].as_str() {
            Some("columns") => {
                view["order"] = event["values"]["order"].clone();
                view["hidden"] = event["values"]["hidden"].clone();
            }
            Some("sort") => {
                view["sort"] = match (event["path"][0].as_str(), event["state"].as_str()) {
                    (Some(column), Some(state)) => json!({"column": column, "up": state == "asc"}),
                    _ => Value::Null,
                };
            }
            _ => return,
        }
        self.model.set_view(&view);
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
    /// The table, in a kernel of its own.
    inner: ComponentPane,
    /// What the table did, for the source.
    told: Told,
    /// The key of the row the cursor last moved to.
    selected: Rc<RefCell<Option<String>>>,
    /// Its size as last drawn: a change is told to the source.
    size: (u16, u16),
    /// Who writes its `feed`, as its menu lists them, and when the
    /// session's senders last moved as looked.
    senders: (u64, Vec<Arc<Sender>>),
}

impl TablePane {
    /// A table pane, its streams made; `saved` its name and view as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let (out, changes) = feed_channel();
        let control = TableControl::new();
        let mut fed = Fed::new(out, control.clone());
        if let Some(view) = saved
            .map(|saved| &saved["view"])
            .filter(|view| !view.is_null())
        {
            fed.model.set_view(view);
            control.send(json!({ "view": view }));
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
        let told: Told = Rc::default();
        let selected: Rc<RefCell<Option<String>>> = Rc::default();
        let table = {
            let (told, selected) = (Rc::clone(&told), Rc::clone(&selected));
            StreamTable::new(Vec::new())
                .stream(changes)
                .control(control)
                .border(Border::None)
                .autofocus(true)
                .on_event(move |event: &TableEvent| {
                    if let Ok(event) = serde_json::to_value(event) {
                        told.borrow_mut().push(event);
                    }
                })
                .on_select(move |key: &str| *selected.borrow_mut() = Some(key.to_owned()))
        };
        let waking = Arc::clone(shell);
        let inner = ComponentPane::new(name.clone(), table)
            .with_waker(Arc::new(move || waking.waker.wake()));
        Self {
            id,
            name,
            shared,
            shell: Arc::clone(shell),
            inner,
            told,
            selected,
            size: (0, 0),
            senders: (u64::MAX, Vec::new()),
        }
    }

    /// The table brought up to date when no client draws it: laid out at
    /// a terminal's usual size, what came since drawn, what it then did
    /// told.
    fn catch_up(&mut self) -> Option<Outcome> {
        let (rows, cols) = match self.size {
            (0, 0) => (24, 80),
            size => size,
        };
        self.inner.draw_unseen(cols, rows);
        self.take_events()
    }

    /// Tells the table something past its lines.
    fn control(&self, command: Value) {
        self.shared.fed().control.send(command);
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
        let told = std::mem::take(&mut *self.told.borrow_mut());
        for event in told {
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
                Some("columns" | "sort") => self.shared.fed().heard(&event),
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
        self.catch_up();
        let _ = <ComponentPane as Component>::key(&mut self.inner, chord, pane);
        if !self.inner.take_unheard().is_empty() {
            self.tell(&json!({ "event": "key", "key": chord.to_string() }));
        }
        self.take_events().unwrap_or(Outcome::Handled)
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

/// The most rows the pane's text holds (`pane.read`): a table of more is
/// read in part.
const MOST_TEXT_ROWS: usize = 10_000;

impl Drop for TablePane {
    fn drop(&mut self) {
        self.shell.streams.remove_terminal(self.id);
    }
}

impl Component for TablePane {
    fn title(&self) -> Cow<'_, str> {
        // The source's title, else its name.
        match &self.shared.fed().model.title {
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
        self.shared.fed().numbered(view.id.get());
        <ComponentPane as Component>::render(&mut self.inner, area, buf, view);
        // What a command or a line made the table do.
        let _ = self.take_events();
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.press(chord, pane)
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        let taken = <ComponentPane as Component>::mouse(&mut self.inner, mouse);
        let _ = self.take_events();
        taken
    }

    fn click(&mut self, at: Position, double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let _ = self.catch_up();
        let _ = <ComponentPane as Component>::click(&mut self.inner, at, double, pane);
        self.take_events().unwrap_or(Outcome::Handled)
    }

    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        <ComponentPane as Component>::scroll(&mut self.inner, down, lines, pane)
    }

    fn stale(&self) -> bool {
        self.shared.dirty.load(Ordering::Acquire)
            || <ComponentPane as Component>::stale(&self.inner)
            || self.shell.streams.senders_moved() != self.senders.0
    }

    fn due(&self) -> Option<std::time::Duration> {
        <ComponentPane as Component>::due(&self.inner)
    }

    fn focus_lost(&mut self) {
        <ComponentPane as Component>::focus_lost(&mut self.inner);
    }

    fn set_keymap(&mut self, keymap: &i3tui_kernel::Keymap) {
        <ComponentPane as Component>::set_keymap(&mut self.inner, keymap);
    }

    fn set_theme(&mut self, theme: &Theme) {
        <ComponentPane as Component>::set_theme(&mut self.inner, theme);
    }

    fn cursor(&self) -> Option<Position> {
        <ComponentPane as Component>::cursor(&self.inner)
    }

    fn own_keys(&self) -> Vec<(String, String)> {
        <ComponentPane as Component>::own_keys(&self.inner)
    }

    fn position(&self) -> Option<String> {
        let len = self.shared.fed().model.len();
        Some(match &*self.selected.borrow() {
            Some(row) => format!("{row} · {len} rows"),
            None => format!("{len} rows"),
        })
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(self.shared.fed().text())
    }

    fn report(&self) -> Option<Value> {
        let fed = self.shared.fed();
        Some(json!({
            "terminal": self.id,
            "kind": NAME,
            "title": fed.model.title,
            "rows": fed.model.len(),
            "columns": fed.model.columns().len(),
            "lines": fed.lines,
            "last_error": fed.last_error,
            // The key of the row the cursor last moved to.
            "row": *self.selected.borrow(),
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
        let mut words = line.split_whitespace();
        let (verb, column) = (words.next(), words.next());
        let mut fed = self.shared.fed();
        let known = column.is_some_and(|key| fed.model.column(key).is_some());
        // The rows kept here sorted as the table will be, so a read
        // straight after says so.
        let command = match (verb, column) {
            (Some("sort"), Some(key)) if known => {
                fed.step_sort(key);
                json!({ "sort": key })
            }
            (Some("hide"), Some(key)) if known => {
                fed.model.toggle_hidden(key);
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
        fed.control.send(command);
        drop(fed);
        self.catch_up().unwrap_or(Outcome::Handled)
    }

    fn min_size(&self) -> (u16, u16) {
        (8, 3)
    }

    fn save(&self) -> Value {
        json!({ "name": self.name, "view": self.shared.fed().model.view() })
    }
}

/// The table as text, for the panes still drawn by imux-widgets' table
/// (nu, FDC3): its headings and rows as sorted, a tab between cells.
pub(crate) fn as_text(table: &mut imux_widgets::table::Table) -> String {
    use imux_widgets::table::model;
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

#[cfg(test)]
mod tests;
