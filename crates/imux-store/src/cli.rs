//! `imux store`: a session's history, kept in SQLite (at
//! `$XDG_STATE_HOME/imux/store/store.sqlite3`, its tables `SeaORM`
//! entities), as an extension of its kernel.
//!
//! It keeps:
//!
//! * **events**: every event of the topics it hears (plans, agents, the
//!   fleet, the mesh's audit trail and fleet-wide events, panes,
//!   clients): the session's history and audit log;
//! * **runs**: each `imux dag` run as a graph: `dag_run`, its `dag_task`s,
//!   the `dag_need`s between them, `dag_pipe`s, each task's state;
//! * **archive**: what panes write, as text, searchable: every plan task's
//!   and agent's pane, and any pane asked for (`store.watch`), within a
//!   size cap, the oldest dropped first.
//!
//! * **the mesh's records**: its configuration, revocations, peers'
//!   state and doors (`mesh.rs`), the mesh's files only a fallback.
//! * **the context channels** as a session last changed them
//!   (`fdc3.channels.saved`), given to each session as its store starts.
//! * **the fleet's inventory** once changed from imux (`fleet.rs`).
//!
//! Methods: `store.mesh.*` (`mesh.rs`), `store.search`, `store.typed`, `store.notes`, `store.chat`,
//! `store.events`, `store.runs`, `store.run`, `store.watch`,
//! `store.metrics`, `store.query` (SQL, read only, for an admin), `command.output`
//! (`:output TEXT`); `perf.graph`, `perf.hot` and `perf.compare`.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use crate::database::Kept;
use crate::{database, fleet, mesh, pane, perf};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::Parser;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};

use pane::{CHUNK, Flush, Pane, pieces};

/// How many chunks of the watched panes' output wait for the store's
/// loop at most.
const FEED: usize = 256;
/// The most rows a `store.*` query answers with: each is read into
/// memory whole (an archive row up to 8 KiB).
const MOST_ROWS: usize = 1000;

/// The session renamed: `{"name"}`, its new name. Heard, this goes on as it
/// is, what it archives with it, never started again.
const RENAMED: &str = "session.renamed";

/// The topics kept.
const TOPICS: [&str; 21] = [
    RENAMED,
    "fdc3.channels.saved",
    mesh::PEER_TOPIC,
    "perf.spans",
    "chat.say",
    "note.saved",
    "note.deleted",
    "input.history",
    "usage.panes",
    "operator.events",
    "pane.failed",
    "mesh.audit",
    "mesh.event.*",
    "metrics.sample",
    "dag.*",
    "agent.*",
    "fleet.*",
    "pane.opened",
    "pane.closed",
    "pane.exited",
    "client.*",
];

/// imux's history, in SQLite: an extension serving the store.* methods.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The database's folder [default: `$XDG_STATE_HOME/imux/store`]
    #[arg(long)]
    db: Option<PathBuf>,
    /// The archive's size cap, in megabytes; 0 is none
    #[arg(long, default_value_t = 200)]
    archive_mb: usize,
    /// How many days of metrics samples are kept; 0 keeps them for ever
    #[arg(long, default_value_t = 7)]
    metrics_days: u32,
    /// How many days of events are kept; 0 keeps them for ever
    #[arg(long, default_value_t = 30)]
    event_days: u32,
    /// How many days of input history (what was typed and pasted, the
    /// commands run, snippets) are kept; 0 keeps it for ever
    #[arg(long, default_value_t = 30)]
    input_days: u32,
    /// How many days of the chat's messages are kept; 0 keeps them for ever
    #[arg(long, default_value_t = 30)]
    chat_days: u32,
    /// How many hours of the instrumentation's spans are kept; 0 keeps
    /// them for ever
    #[arg(long, default_value_t = 6)]
    perf_hours: u32,
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// The database at `path`, waited for while another session's store
/// holds it (one store opens it at a time): said once, then tried each
/// half minute, rather than ending and being started again and again.
fn open_waiting(path: &std::path::Path) -> Result<database::Database, String> {
    let mut said = false;
    loop {
        match database::Database::open(path) {
            Err(err) if err.contains("locked") => {
                if !said {
                    let held = if err.contains("keychain") {
                        ""
                    } else {
                        "another session's store holds it; "
                    };
                    imux_kernel::complain!(
                        "imux store: {err}: {held}this session's waits for it \
                         (nothing is kept here until then)"
                    );
                    said = true;
                }
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            opened => return opened,
        }
    }
}

/// Milliseconds since 1970, by this clock.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The database's folder by default.
pub(crate) fn default_db() -> Option<PathBuf> {
    imux_kernel::dirs::state_home().map(|state| state.join("imux/store"))
}

/// The lines of `chunk` to show for a search: those with the whole text
/// first, then those with the most of its words, in the chunk's order
/// among equals; at most eight.
fn matching_lines<'a>(chunk: &'a str, text: &str, words: &[String]) -> Vec<&'a str> {
    let mut scored: Vec<(usize, usize, &str)> = chunk
        .lines()
        .enumerate()
        .filter_map(|(at, line)| {
            let lower = line.to_lowercase();
            let held = words
                .iter()
                .filter(|word| lower.contains(word.as_str()))
                .count();
            let score = held + if lower.contains(text) { words.len() } else { 0 };
            (held > 0).then_some((score, at, line))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(8);
    scored.sort_by_key(|(_, at, _)| *at);
    scored.into_iter().map(|(_, _, line)| line).collect()
}

/// How many rows are written between takings away of the old ones.
const PRUNE_EVERY: u32 = 500;

/// A table whose rows are kept for a while: written to one at a time,
/// its old rows taken away once every [`PRUNE_EVERY`] writes, never at
/// each. Every kept-for-a-while table goes through one.
struct Retention {
    /// The table (`event`, `metric`).
    table: database::Kept,
    /// How long its rows are kept.
    kept: Duration,
    /// Rows written since the old ones were last taken away.
    since: u32,
    /// When the old were last taken away.
    pruned: Option<std::time::Instant>,
}

/// How often the old rows of every table are taken away, written to or
/// not: a table no longer written (input history turned off, a quiet
/// chat) still keeps no more than it says.
const PRUNE_AFTER: Duration = Duration::from_secs(3600);

impl Retention {
    fn new(table: database::Kept, kept: Duration) -> Self {
        Self {
            table,
            kept,
            // The first write of a run takes the old away: a store that
            // runs for fewer than PRUNE_EVERY writes still keeps no more
            // than it says.
            since: PRUNE_EVERY,
            pruned: None,
        }
    }

    /// The old taken away, if not for [`PRUNE_AFTER`] (or ever this run).
    fn prune_due(&mut self, db: &database::Database) {
        if self.pruned.is_none_or(|at| at.elapsed() >= PRUNE_AFTER) {
            self.prune(db);
        }
    }

    /// The rows older than kept taken away; kept for no time at all is
    /// kept for ever.
    fn prune(&mut self, db: &database::Database) {
        self.since = 0;
        if self.kept.is_zero() {
            return;
        }
        self.pruned = Some(std::time::Instant::now());
        db.prune(self.table, self.kept);
    }

    /// A write of its rows counted, the old taken away when it is time.
    fn wrote(&mut self, db: &database::Database) {
        self.since += 1;
        if self.since >= PRUNE_EVERY {
            self.prune(db);
        }
    }
}

/// The extension.
struct Store {
    session: Session,
    db: database::Database,
    /// Text read from panes' output streams, by pane.
    text: mpsc::Receiver<(u32, Vec<u8>)>,
    feed: mpsc::SyncSender<(u32, Vec<u8>)>,
    watched: std::collections::BTreeMap<u32, Pane>,
    /// When they were last noted for a store after this one.
    noted: Instant,
    imux: PathBuf,
    target: Option<String>,
    /// The archive's cap, in chunks.
    cap: usize,
    /// The chunks archived, counted once and then kept: no count of the
    /// table at each write.
    archived: Option<usize>,
    /// The metrics samples, kept `--metrics-days`.
    metrics: Retention,
    /// The events, kept `--event-days`.
    events: Retention,
    /// The input history, kept `--input-days`.
    typed: Retention,
    /// The chat's messages, kept `--chat-days`.
    chat: Retention,
    /// `perf.spans`' spans, kept `--perf-hours`: taken away by the clock
    /// as every table is, instrumentation on or off.
    spans: Retention,
    /// Set when it is asked to end (`SIGTERM`: its session stops it, or
    /// ends): what panes wrote and is not yet kept is written first.
    asked_to_end: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Store {
    /// Keeps event `topic` and what it does to the runs' graphs; begins
    /// archiving a plan task's or an agent's pane.
    fn keep(&mut self, topic: &str, data: &Value) {
        if topic == "perf.spans" {
            // Spans and the graph they grow: not an event each.
            perf::Perf::keep(&self.db, data);
            self.spans.wrote(&self.db);
            return;
        }
        if topic == "fdc3.channels.saved" {
            // The channels as the session changed them, every session's.
            self.db.keep_channels(data);
            return;
        }
        if topic == "note.saved" || topic == "note.deleted" {
            // The notes, kept for good (the person's to take away).
            self.db.keep_note(topic == "note.saved", data);
            return;
        }
        if topic == "chat.say" || topic == "mesh.event.chat.say" {
            // A message by its id: heard here and over the mesh, kept
            // once, for a while.
            let peer = (topic != "chat.say").then(|| data["id"].as_str().unwrap_or("?"));
            let message = database::chat_message(
                if peer.is_some() { &data["data"] } else { data },
                peer,
                now_ms(),
            );
            self.db.keep_chat(&message);
            self.chat.wrote(&self.db);
            return;
        }
        if topic == RENAMED {
            if let Some(name) = data["name"].as_str().filter(|name| !name.is_empty()) {
                self.renamed(name);
            }
            return;
        }
        if topic == "input.history" {
            // Each entry a row of its own, by session and number: a
            // command's end fills in its row.
            for entry in data["entries"].as_array().into_iter().flatten() {
                self.db.keep_typed(&data["session"], entry);
                self.typed.wrote(&self.db);
            }
            return;
        }
        if topic == mesh::PEER_TOPIC {
            // A node's peers' state, its last word kept: not an event.
            mesh::keep_peer(&self.db, &self.session.name, data);
            return;
        }
        if topic == "metrics.sample" {
            // A series of its own, kept for a while: not an event.
            // Said with its session, as every row a session's is.
            self.db.keep_metric(&self.session.name, data);
            self.metrics.wrote(&self.db);
            return;
        }
        self.db.keep_event(&self.session.name, topic, data);
        self.events.wrote(&self.db);
        match topic {
            "dag.run" if data["tasks"].is_array() => self.run_graph(data),
            "dag.run" => self.db.run_state(&data["run"], &data["state"]),
            "dag.task" => {
                self.db.task_state(data);
                if data["state"] == "running"
                    && let Some(pane) = data["pane"]
                        .as_u64()
                        .and_then(|pane| u32::try_from(pane).ok())
                {
                    let title = format!(
                        "{} {}",
                        data["run"].as_str().unwrap_or_default(),
                        data["task"].as_str().unwrap_or_default()
                    );
                    self.watch_told(pane, &title);
                }
            }
            "agent.spawned" => {
                if let Some(pane) = data["pane"]
                    .as_u64()
                    .and_then(|pane| u32::try_from(pane).ok())
                {
                    self.watch_told(
                        pane,
                        &format!("agent {}", data["agent"].as_str().unwrap_or_default()),
                    );
                }
            }
            "pane.closed" => {
                // What it wrote, all of it, then forgotten.
                if let Some(watched) = data["pane"]
                    .as_u64()
                    .and_then(|pane| u32::try_from(pane).ok())
                    .and_then(|pane| self.watched.get_mut(&pane))
                {
                    watched.close(Instant::now());
                    self.archive(Flush::Due);
                }
            }
            _ => {}
        }
    }

    /// The session is `to` now: reached by it, and what was kept of it by
    /// its old name with it, never left for another session of that name.
    fn renamed(&mut self, to: &str) {
        let from = std::mem::replace(&mut self.session.name, to.to_owned());
        self.target = Some(to.to_owned());
        mesh::forget_peers(&self.db, &from);
        self.db.rename_session(&from, to);
    }

    /// A plan's run as a graph: the run, its tasks, `needs` and `pipe`
    /// edges.
    fn run_graph(&self, data: &Value) {
        let tasks: Vec<Value> = data["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|task| json!({ "task": task["task"], "command": task["run"], "node": task["node"], "needs": task["needs"] }))
            .collect();
        // Each end as imux dag read it: its task (none for `-` or a
        // file) and its text, never read again here.
        let pipes: Vec<Value> = data["pipes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pipe| {
                let (from, to) = (&pipe["from"], &pipe["to"]);
                Some(json!({
                    "from": from["task"].as_str()?,
                    "to": to["task"].as_str()?,
                    "from_end": from["text"],
                    "to_end": to["text"],
                }))
            })
            .collect();
        if let Err(err) = self.db.add_run(&data["run"], &data["plan"], &tasks, &pipes) {
            imux_kernel::complain!("imux store: dag run {}: {err}", data["run"]);
        }
    }

    /// [`Store::watch`] for an event, which nobody waits on: a failure
    /// told on stderr, as a database write's is.
    fn watch_told(&mut self, pane: u32, title: &str) {
        let already = self.watched.contains_key(&pane);
        match self.watch(pane, title) {
            Ok(()) if !already => self.note_watched(pane, title),
            Ok(()) => {}
            Err(err) => imux_kernel::complain!("imux store: archiving {title}: {err}"),
        }
    }

    /// Archives pane `pane`'s output from now on, under `title`: an
    /// error when its stream cannot be opened, for the caller to answer
    /// with or tell.
    fn watch(&mut self, pane: u32, title: &str) -> Result<(), String> {
        if self.watched.contains_key(&pane) {
            return Ok(());
        }
        // One that is not there, or is no terminal, has no streams.
        self.session.call("pane.streams", json!({ "pane": pane }))?;
        // Renamed, and not heard of yet: read by its name now.
        if let Some(name) = self.session.name_now() {
            self.target = Some(name);
        }
        let mut reading = imux_kernel::stream::Streams::new(&self.imux, self.target.as_deref())
            .read(pane, "output")?;
        let feed = self.feed.clone();
        // What the pane shows already, with its scrollback, taken once the
        // stream is open: that holds what comes after (a line may be kept
        // twice, none lost).
        let mut capture = Command::new(&self.imux);
        capture.arg("capture");
        if let Some(target) = &self.target {
            capture.arg(format!("--target={target}"));
        }
        capture.args(["-p", &pane.to_string(), "-S", "100000"]);
        imux_kernel::process::thread(move || {
            let _ = reading.wait_open();
            if let Ok(shown) = capture.stderr(Stdio::null()).output()
                && shown.status.success()
                && !shown.stdout.is_empty()
            {
                let mut shown = shown.stdout;
                shown.truncate(shown.trim_ascii_end().len());
                shown.push(b'\n');
                if feed.send((pane, shown)).is_err() {
                    return;
                }
            }
            // The bytes as they come: the pane's parser makes them text.
            let read = imux_kernel::read::each_chunk(&mut reading.out, 16 * 1024, |chunk| {
                feed.send((pane, chunk.to_vec())).is_ok()
            });
            if let Err(err) = read {
                imux_kernel::complain!("imux store: pane {pane}'s stream: {err}");
            }
            let _ = reading.child.wait();
        })?;
        self.watched.insert(pane, Pane::new(title, Instant::now()));
        Ok(())
    }

    /// Notes that pane `pane` is archived under `title`, known by its
    /// program: a store started after this one ended goes on with it.
    fn note_watched(&mut self, pane: u32, title: &str) {
        let pid = self
            .session
            .call("pane.list", json!({}))
            .ok()
            .and_then(|panes| pid_of(&panes, pane));
        if let Some(pid) = pid {
            self.db.keep_event(
                &self.session.name,
                WATCHED,
                &json!({ "pane": pane, "title": title, "pid": pid }),
            );
        }
    }

    /// Notes the watched panes again, twice in the shortest time events
    /// are kept: a pane archived for longer is still known by a store
    /// started after this one.
    fn note_again(&mut self) {
        if self.noted.elapsed() < NOTE_AGAIN {
            return;
        }
        self.noted = Instant::now();
        let watched = self.watched.iter();
        let panes: Vec<(u32, String)> = watched
            .map(|(id, pane)| (*id, pane.title.clone()))
            .collect();
        for (pane, title) in panes {
            self.note_watched(pane, &title);
        }
    }

    /// The panes the store before this one archived, their programs
    /// running still: archived on.
    fn watch_again(&mut self) {
        let Ok(panes) = self.session.call("pane.list", json!({})) else {
            return;
        };
        let known = self.db.query(
            "SELECT data FROM event WHERE topic = ? ORDER BY id DESC",
            &[WATCHED.into()],
        );
        let known = match known {
            Ok(known) => known,
            Err(err) => {
                imux_kernel::complain!("imux store: the panes archived before: {err}");
                return;
            }
        };
        for row in known {
            let data = match &row["data"] {
                Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
                data => data.clone(),
            };
            if let Some(pane) = data["pane"]
                .as_u64()
                .and_then(|pane| u32::try_from(pane).ok())
                && let Some(title) = data["title"].as_str()
                && data["pid"]
                    .as_u64()
                    .is_some_and(|pid| pid_of(&panes, pane) == Some(pid))
            {
                self.watch_told(pane, title);
            }
        }
    }

    /// Writes what the watched panes wrote, a chunk at a time, and drops
    /// the oldest chunks past the cap.
    fn archive(&mut self, flush: Flush) {
        let now = Instant::now();
        while let Ok((pane, bytes)) = self.text.try_recv() {
            if let Some(watched) = self.watched.get_mut(&pane) {
                watched.feed(&bytes, now);
            }
        }
        let due: Vec<(u32, String, String)> = self
            .watched
            .iter_mut()
            .filter_map(|(pane, watched)| {
                let text = watched.due(flush, now)?.to_owned();
                Some((*pane, watched.title.clone(), text))
            })
            .collect();
        if !due.is_empty() {
            self.write_rows(due, now);
        }
        self.watched.retain(|_, watched| !watched.done(now));
    }

    /// Writes `due` (pane, title, text) as rows of a chunk at most, each
    /// pane's text taken away only as far as its rows were written; then
    /// drops the oldest rows past the cap. A failure is told and tried
    /// again, never lost unseen.
    fn write_rows(&mut self, due: Vec<(u32, String, String)>, now: Instant) {
        // Counted once, then kept: no count of the table at each write.
        let mut archived = match self.archived.map_or_else(|| self.db.archive_rows(), Ok) {
            Ok(archived) => archived,
            Err(err) => {
                imux_kernel::complain!("imux store: the archive's count: {err}");
                for (pane, ..) in due {
                    self.took(pane, 0, now);
                }
                return;
            }
        };
        for (pane, title, text) in due {
            // No row over a chunk, so that the cap, in chunks, holds the
            // archive to its megabytes.
            let rows = pieces(&text);
            let wrote = match self.db.add_rows(&self.session.name, pane, &title, &rows) {
                Ok(()) => {
                    archived += rows.len();
                    text.len()
                }
                Err(err) => {
                    imux_kernel::complain!("imux store: archive pane {pane}: {err}");
                    0
                }
            };
            self.took(pane, wrote, now);
        }
        if archived > self.cap {
            match self.db.drop_oldest(archived - self.cap) {
                Ok(()) => archived = self.cap,
                Err(err) => {
                    // Counted again next time, the drop tried again.
                    imux_kernel::complain!("imux store: the archive's oldest rows: {err}");
                    self.archived = None;
                    return;
                }
            }
        }
        self.archived = Some(archived);
    }

    /// The database took the first `wrote` bytes of what pane `pane` had
    /// due.
    fn took(&mut self, pane: u32, wrote: usize, now: Instant) {
        let watched = self.watched.get_mut(&pane);
        let lost = watched.map_or(0, |watched| watched.written(wrote, now));
        if lost > 0 {
            imux_kernel::complain!(
                "imux store: archive pane {pane}: its oldest {lost} bytes not written are let go"
            );
        }
    }

    /// `store.search`: the newest chunks of session `session`'s archive
    /// holding every word, anywhere, in any order, with their lines that
    /// hold the most.
    fn search(&mut self, params: &Value, session: &str, limit: usize) -> Result<Value, String> {
        self.archive(Flush::Lines);
        let text = imux_kernel::params::text(params, "text")?
            .unwrap_or_default()
            .to_lowercase();
        let words = database::words(&text);
        if words.is_empty() {
            return Err("store.search: what text?".to_owned());
        }
        let found = self.db.search(words.clone(), session, limit)?;
        let hits: Vec<Value> = found
            .iter()
            .map(|chunk| {
                let lines = matching_lines(chunk["text"].as_str().unwrap_or_default(), &text, &words);
                json!({ "pane": chunk["pane"], "title": chunk["title"], "at": chunk["at"], "lines": lines })
            })
            .collect();
        Ok(Value::Array(hits))
    }

    /// Answers `method` if it is one of the fleet's or the mesh's records
    /// (`fleet.rs`, `mesh.rs`), a change told to what reads them.
    fn records(&mut self, method: &str, params: &Value) -> Option<Result<Value, String>> {
        if let Some(answer) = crate::chunks::call(&self.db, method, params) {
            return Some(answer);
        }
        if let Some(answer) = fleet::call(&self.db, method, params) {
            // Told, so the fleet reads it again at once.
            if answer.is_ok()
                && fleet::changes(method)
                && let Err(err) = self.session.publish(fleet::CHANGED_TOPIC, json!({}))
            {
                imux_kernel::complain!("imux store: {}: {err}", fleet::CHANGED_TOPIC);
            }
            return Some(answer);
        }
        if let Some(answer) = mesh::call(&self.db, &self.session.name, method, params) {
            // A change of the mesh's access told, whoever made it: the
            // node takes it, and refreshes its copy, at once.
            if answer.is_ok()
                && let Some(what) = mesh::changes(method)
                && let Err(err) = self
                    .session
                    .publish(mesh::CHANGED_TOPIC, json!({ "what": what }))
            {
                imux_kernel::complain!("imux store: {}: {err}", mesh::CHANGED_TOPIC);
            }
            return Some(answer);
        }
        None
    }

    /// Answers call `method` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value, role: Role) -> Result<Value, String> {
        use imux_kernel::params::text as given;
        let needs = least_role(method);
        if role < needs {
            return Err(format!("{method} needs the {} role", needs.name()));
        }
        let limit = imux_kernel::params::limit(params, "limit", 50, MOST_ROWS)?;
        if let Some(answer) = perf::Perf::call(&self.db, method, params, limit) {
            return answer;
        }
        if let Some(answer) = self.records(method, params) {
            return answer;
        }
        // The archive, the events and the metrics are a session's: this
        // one's unless a call names another (a pane's number is its own).
        let session = given(params, "session")?.unwrap_or_else(|| self.session.name.clone());
        match method {
            "store.search" => self.search(params, &session, limit),
            "store.chat" => {
                let text = given(params, "text")?.unwrap_or_default();
                self.db.chat(&text, role >= Role::Operator, limit)
            }
            "store.notes" => {
                let text = given(params, "text")?.unwrap_or_default();
                self.db.notes(&text, limit)
            }
            "store.typed" => {
                let text = given(params, "text")?.unwrap_or_default();
                // Named as input.history names it: one or many, refused
                // when it is none.
                let kind = given(params, "kind")?
                    .map(|kind| imux_kernel::typed::kind(&kind))
                    .transpose()?;
                let session = given(params, "session")?;
                self.db.typed(&text, kind, session.as_deref(), limit)
            }
            "store.events" => {
                let topic = given(params, "topic")?.unwrap_or_default();
                self.db.events(&session, &topic, limit)
            }
            "store.metrics" => {
                let since = given(params, "since")?.unwrap_or_else(|| "1h".to_owned());
                self.db
                    .metrics(&session, database::duration(&since)?, limit)
            }
            "store.runs" => self.db.runs(limit),
            "store.run" => {
                let run = given(params, "run")?.ok_or("store.run: which run?")?;
                self.db.run_tasks(&run)
            }
            "store.watch" => {
                let pane = imux_kernel::params::pane(params.get("pane"))?
                    .ok_or("store.watch: which pane?")?;
                let title = given(params, "title")?.unwrap_or_else(|| format!("pane {pane}"));
                let already = self.watched.contains_key(&pane);
                self.watch(pane, &title)?;
                if !already {
                    self.note_watched(pane, &title);
                }
                Ok(json!({ "pane": pane }))
            }
            "store.query" => {
                let query = given(params, "query")?.ok_or("store.query: what query?")?;
                // Its `?` bound in order; read only, and held to the time
                // any call is.
                let bound = match &params["params"] {
                    Value::Null => Vec::new(),
                    Value::Array(values) => values.clone(),
                    _ => {
                        return Err(
                            "store.query: params is a list, bound to its ? in order".to_owned()
                        );
                    }
                };
                Ok(Value::Array(self.db.query(&query, &bound)?))
            }
            "command.output" => {
                let text = given(params, "args")?.unwrap_or_default();
                let hits = self.call("store.search", &json!({ "text": text, "limit": 5 }), role)?;
                let said: Vec<String> = hits
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|hit| {
                        let title = hit["title"].as_str().unwrap_or_default().to_owned();
                        hit["lines"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .take(1)
                            .map(move |line| {
                                format!("{title}: {}", line.as_str().unwrap_or_default().trim())
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                Ok(Value::from(if said.is_empty() {
                    format!("nothing archived holds {text:?}")
                } else {
                    said.join("  |  ")
                }))
            }
            _ => Err(format!("no method {method}")),
        }
    }

    /// Every note there is, read when it comes (its changes come after as
    /// note.saved and note.deleted): one taken away while no store ran
    /// goes now. Unread (the folder unreadable), the notes kept stay.
    fn keep_notes(&mut self) {
        let Ok(all) = self
            .session
            .call("note.list", json!({ "whole": true, "limit": u64::MAX }))
        else {
            return;
        };
        let notes = all["notes"].as_array().cloned().unwrap_or_default();
        let ids: Vec<String> = notes
            .iter()
            .map(|note| {
                note["id"]
                    .as_str()
                    .map_or_else(|| note["id"].to_string(), str::to_owned)
            })
            .collect();
        self.db.notes_only(ids);
        for note in &notes {
            if note["text"].is_string() {
                self.db.keep_note(true, note);
            } else if let Ok(whole) = self.session.call("note.read", json!({ "id": note["id"] })) {
                // Left out of the list for room: read by itself.
                self.db.keep_note(true, &whole);
            }
        }
    }

    /// The context channels kept, given to the session, which takes them
    /// in place of the config's (unless it changed its own already: then
    /// it says them again, and they are kept). None kept: nothing said.
    fn give_channels(&mut self) {
        match self.db.channels() {
            Ok(Value::Array(channels)) if !channels.is_empty() => {
                if let Err(err) = self
                    .session
                    .call("fdc3.channel.load", json!({ "channels": channels }))
                {
                    imux_kernel::complain!("imux store: the channels kept: {err}");
                }
            }
            Ok(_) => {}
            Err(err) => imux_kernel::complain!("imux store: the channels kept: {err}"),
        }
    }

    /// Its last turn, however it ends (its session gone, or asked to end
    /// by `SIGTERM`, the usual way): what panes wrote is kept, and what
    /// this session's node said of its peers is forgotten (none is
    /// connected once it is gone).
    fn end(&mut self) {
        self.archive(Flush::All);
        mesh::forget_peers(&self.db, &self.session.name);
    }

    /// Serves calls, keeps events and archives until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        let methods = [
            "store.search",
            "store.typed",
            "store.notes",
            "store.chat",
            "store.events",
            "store.runs",
            "store.run",
            "store.watch",
            "store.metrics",
            "store.query",
            "command.output",
            "perf.graph",
            "perf.hot",
            "perf.compare",
        ];
        // The mesh's records as mesh.rs says.
        let roles = methods
            .iter()
            .map(|&method| (method, least_role(method)))
            .chain(mesh::METHODS)
            .chain(fleet::METHODS)
            .chain(crate::chunks::METHODS);
        let roles: std::collections::BTreeMap<String, Role> = roles
            .map(|(method, role)| (method.to_owned(), role))
            .collect();
        self.session.send(&ToKernel::Provide {
            methods: roles.keys().cloned().collect(),
            roles,
        })?;
        // What this session's node said of its peers in a run before.
        mesh::forget_peers(&self.db, &self.session.name);
        // Told, so what keeps records in files while no store runs (the
        // mesh) moves them here.
        self.session.publish("store.ready", json!({}))?;
        self.session.call(
            "command.register",
            json!({ "name": "output", "help": "searches the archive of panes' output: output TEXT" }),
        )?;
        self.keep_notes();
        self.give_channels();
        self.watch_again();
        loop {
            match self.session.next(Duration::from_millis(500)) {
                Some(FromKernel::Call {
                    id,
                    method,
                    params,
                    role,
                }) => {
                    let result = self.call(&method, &params, role);
                    self.session.send(&ToKernel::Reply { id, result })?;
                }
                Some(FromKernel::Event { topic, data }) => self.keep(&topic, &data),
                Some(_) => {}
                None => {
                    if self.session.gone() {
                        self.end();
                        return Err("the session ended".to_owned());
                    }
                }
            }
            if self.asked_to_end.load(std::sync::atomic::Ordering::Relaxed) {
                // Within the session's grace: nothing held is lost.
                self.end();
                return Ok(());
            }
            self.archive(Flush::Due);
            self.db.compact_due();
            for table in [
                &mut self.metrics,
                &mut self.events,
                &mut self.typed,
                &mut self.chat,
                &mut self.spans,
            ] {
                table.prune_due(&self.db);
            }
            self.note_again();
        }
    }
}

/// `days` days.
fn days(days: u32) -> Duration {
    Duration::from_hours(u64::from(days) * 24)
}

/// `imux store ARGS` (`args` its words, the first the program's name).
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let cli = Cli::parse_from(args);
    let run = || -> Result<(), String> {
        // Never a shared folder (`/tmp`) when there is no state folder:
        // the archive holds what panes wrote.
        let path =
            cli.db.clone().or_else(default_db).ok_or(
                "no state folder for the database: set XDG_STATE_HOME or HOME, or give --db",
            )?;
        imux_kernel::dirs::private_dir(&path).map_err(|err| err.to_string())?;
        let db = open_waiting(&path)?;
        // The fleet's inventory as it is here, for sessions whose stores
        // wait on this database.
        crate::fleet::sync_copy(&db);
        let target = cli.session.clone();
        let imux = imux_program(cli.imux.clone());
        let session = Session::join(&imux, target.as_deref(), "store", &TOPICS)?;
        // Bounded: a store held up (a long query, a database failing)
        // never grows without end; 256 chunks of 16 KiB at most. Its panes
        // are never held back by it: one that writes on past what its
        // stream keeps for a reader behind has a gap in the archive.
        let (feed, text) = mpsc::sync_channel(FEED);
        // Asked to end, it ends at its next turn (half a second at most),
        // what it holds written, rather than at once with it lost.
        let asked_to_end = std::sync::Arc::default();
        signal_hook::flag::register(
            signal_hook::consts::SIGTERM,
            std::sync::Arc::clone(&asked_to_end),
        )
        .map_err(|err| format!("SIGTERM: {err}"))?;
        let mut store = Store {
            asked_to_end,
            session,
            db,
            text,
            feed,
            watched: std::collections::BTreeMap::new(),
            noted: Instant::now(),
            imux,
            target,
            cap: match cli.archive_mb {
                0 => usize::MAX,
                most => most.saturating_mul(1024 * 1024) / CHUNK,
            },
            archived: None,
            metrics: Retention::new(Kept::Metric, days(cli.metrics_days)),
            events: Retention::new(Kept::Event, days(cli.event_days)),
            typed: Retention::new(Kept::Typed, days(cli.input_days)),
            chat: Retention::new(Kept::Chat, days(cli.chat_days)),
            spans: Retention::new(Kept::Span, Duration::from_hours(u64::from(cli.perf_hours))),
        };
        store.serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            imux_kernel::complain!("imux store: {err}");
            ExitCode::FAILURE
        }
    }
}

/// The event a pane's archiving is noted as.
const WATCHED: &str = "store.watched";

/// How often the panes archived are noted again: half of a day, the
/// shortest `--event-days`.
const NOTE_AGAIN: Duration = Duration::from_hours(12);

/// The program running in pane `pane`, as `pane.list` answered `panes`.
fn pid_of(panes: &Value, pane: u32) -> Option<u64> {
    panes
        .as_array()?
        .iter()
        .find(|row| row["pane"] == pane && row["status"]["exited"] == false)?["status"]["pid"]
        .as_u64()
}

/// The least role that may call the store's `method`: searching a
/// viewer may; what was typed into the terminals (passwords at a prompt
/// too, as `input.history`) and watching a pane need an operator, a
/// query of its own an admin.
fn least_role(method: &str) -> Role {
    match method {
        "store.typed" | "store.watch" => Role::Operator,
        "store.query" => Role::Admin,
        _ => Role::Viewer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A viewer never reads back what was typed: `input.history` needs
    /// an operator, so the store's copy of it does too.
    #[test]
    fn what_was_typed_is_an_operator_s_to_read_back() {
        assert_eq!(least_role("store.typed"), Role::Operator);
        assert_eq!(least_role("store.watch"), Role::Operator);
        assert_eq!(least_role("store.query"), Role::Admin);
        assert_eq!(least_role("store.search"), Role::Viewer);
    }

    /// Now less `ago`, in microseconds since 1970.
    fn micros_ago(ago: Duration) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            });
        now - u64::try_from(ago.as_micros()).unwrap_or(0)
    }

    #[test]
    fn old_spans_are_taken_away_by_the_clock_as_every_table_s_rows() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("spans");
        let db = database::Database::open(&folder.path().join("db"))?;
        let span = |node: &str, at: u64| json!({ "node": node, "at_us": at, "took_us": 1 });
        db.add_spans(
            "s",
            &[
                span("old", micros_ago(Duration::from_hours(7))),
                span("new", micros_ago(Duration::ZERO)),
            ],
            &[],
        )?;
        let mut spans = Retention::new(Kept::Span, Duration::from_hours(6));
        spans.prune_due(&db);
        let left = db.query("SELECT node FROM span", &[])?;
        drop(db);
        assert_eq!(left, [json!({ "node": "new" })]);
        Ok(())
    }

    #[test]
    fn a_table_no_longer_written_still_loses_its_old_rows() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("prune");
        let db = database::Database::open(&folder.path().join("db"))?;
        let ms = |ago: Duration| micros_ago(ago) / 1000;
        for (id, text, at_ms) in [
            ("1", "old", ms(Duration::from_hours(40 * 24))),
            ("2", "new", ms(Duration::ZERO)),
        ] {
            db.keep_chat(&json!({ "id": id, "text": text, "at_ms": at_ms }));
        }
        let mut chat = Retention::new(Kept::Chat, days(30));
        // Nothing written by it: its turn comes by the clock.
        chat.prune_due(&db);
        let left = db.query("SELECT text FROM chat", &[])?;
        drop(db);
        assert_eq!(left, [json!({ "text": "new" })]);
        assert!(chat.pruned.is_some());
        Ok(())
    }

    #[test]
    fn kept_for_0_days_is_kept_for_ever() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("prune-never");
        let db = database::Database::open(&folder.path().join("db"))?;
        let old = micros_ago(Duration::from_hours(400 * 24)) / 1000;
        db.keep_chat(&json!({ "id": "1", "text": "old", "at_ms": old }));
        let mut chat = Retention::new(Kept::Chat, days(0));
        chat.prune_due(&db);
        chat.wrote(&db);
        let left = db.query("SELECT text FROM chat", &[])?;
        drop(db);
        assert_eq!(left, [json!({ "text": "old" })]);
        Ok(())
    }

    #[test]
    fn a_search_finds_every_word_in_any_order_case_ignored() -> Result<(), String> {
        let words = database::words("Cargo ERROR cargo");
        assert_eq!(words, ["cargo", "error"], "lowercased, each once");
        let chunk = "compiling\nerror: cargo failed\nwarning: unused\ncargo build\nerror[E0308]";
        assert_eq!(
            matching_lines(chunk, "cargo error", &words),
            ["error: cargo failed", "cargo build", "error[E0308]"]
        );
        // Every word, in any order, case ignored (any script's), this
        // session's: a pane's number is its session's.
        let folder = crate::scratch::Scratch::new("search");
        let db = database::Database::open(&folder.path().join("db"))?;
        db.add_rows(
            "s",
            1,
            "t",
            &["cargo build\nERROR: it failed\n", "cargo test\n", "ÉCOLE\n"],
        )?;
        db.add_rows("other", 1, "t", &["error cargo\n"])?;
        let found = db.search(words, "s", 5)?;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "cargo build\nERROR: it failed\n");
        assert_eq!(db.search(database::words("école"), "s", 5)?.len(), 1);
        // A text of many words: searched, its first words only, each a
        // bound value.
        let many: Vec<String> = (0..130).map(|n| format!("w{n}")).collect();
        let many = database::words(&many.join(" "));
        assert_eq!(many.len(), database::MOST_WORDS);
        assert_eq!(db.search(many, "s", 5)?, Vec::<Value>::new());
        Ok(())
    }
}
