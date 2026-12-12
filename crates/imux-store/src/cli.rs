//! `imux store`: a session's history, kept in an embedded SurrealDB (on
//! SurrealKV, at `$XDG_STATE_HOME/imux/db`), as an extension of its
//! kernel.
//!
//! It keeps:
//!
//! * **events**: every event of the topics it hears (plans, agents, the
//!   fleet, the mesh's audit trail and fleet-wide events, panes,
//!   clients): the session's history and audit log;
//! * **runs**: each `imux dag` run as a graph: `dag_run`, its `dag_task`s,
//!   `needs` edges between them, `pipe` edges, each task's state;
//! * **archive**: what panes write, as text, searchable: every plan task's
//!   and agent's pane, and any pane asked for (`store.watch`), within a
//!   size cap, the oldest dropped first.
//!
//! * **the mesh's records**: its configuration, revocations, peers'
//!   state and doors (`mesh.rs`), the mesh's files only a fallback.
//!
//! Methods: `store.mesh.*` (`mesh.rs`), `store.search`, `store.typed`, `store.notes`, `store.chat`,
//! `store.events`, `store.runs`, `store.run`, `store.watch`,
//! `store.metrics`, `store.query` (SurrealQL, for an admin), `command.output`
//! (`:output TEXT`); `perf.graph`, `perf.hot` and `perf.compare`.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

use crate::{database, mesh, pane, perf};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::Parser;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};

use pane::{CHUNK, Flush, Pane, pieces};

/// The topics kept.
/// The most rows a `store.*` query answers with: each is read into
/// memory whole (an archive row up to 8 KiB).
const MOST_ROWS: usize = 1000;

const TOPICS: [&str; 19] = [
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

/// imux's history, in an embedded SurrealDB: an extension serving the
/// store.* methods.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The session [default: the one this runs in, else 0]
    #[arg(short = 't', long = "target")]
    session: Option<String>,
    /// The database's folder [default: `$XDG_STATE_HOME/imux/db`]
    #[arg(long)]
    db: Option<PathBuf>,
    /// The archive's size cap, in megabytes
    #[arg(long, default_value_t = 200)]
    archive_mb: usize,
    /// How many days of metrics samples are kept
    #[arg(long, default_value_t = 7)]
    metrics_days: u32,
    /// How many days of events are kept
    #[arg(long, default_value_t = 30)]
    event_days: u32,
    /// How many days of input history (what was typed and pasted, the
    /// commands run, snippets) are kept
    #[arg(long, default_value_t = 30)]
    input_days: u32,
    /// How many days of the chat's messages are kept
    #[arg(long, default_value_t = 30)]
    chat_days: u32,
    /// How many hours of the instrumentation's spans are kept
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
                    eprintln!(
                        "imux store: {err}: another session's store holds it; \
                         this session's waits for it (nothing is kept here until then)"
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
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The database's folder by default.
fn default_db() -> Option<PathBuf> {
    imux_kernel::dirs::state_home().map(|state| state.join("imux/db"))
}

/// The SurrealQL that finds the newest chunks holding each of `words`,
/// and its parameters: the words bound as one list, never written into
/// the query, and tested in one expression however many they are.
fn search_query(words: &[String], session: &str, limit: usize) -> (String, Value) {
    (
        format!(
            "SELECT pane, title, at, text, seq FROM archive WHERE {} AND session = $sess ORDER BY seq DESC LIMIT $limit TIMEOUT {}",
            database::HOLDS_EVERY_WORD,
            database::ASKED_WITHIN,
        ),
        // `$session` is SurrealDB's own: bound as `$sess`.
        json!({ "words": words, "sess": session, "limit": limit }),
    )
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
    table: &'static str,
    /// How long its rows are kept, as SurrealQL takes it (`30d`).
    kept: String,
    /// The field its rows are timed by: `at`, a datetime; or `at_us`,
    /// microseconds since 1970 (spans, as ctm times them).
    clock: &'static str,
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
    fn new(table: &'static str, kept: String) -> Self {
        Self {
            table,
            kept,
            clock: "at",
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

    /// A table timed in microseconds since 1970 (`at_us`).
    fn in_micros(mut self) -> Self {
        self.clock = "at_us";
        self
    }

    /// The rows older than kept taken away.
    fn prune(&mut self, db: &database::Database) {
        self.since = 0;
        self.pruned = Some(std::time::Instant::now());
        let cut = if self.clock == "at" {
            "time::now() - <duration>$kept"
        } else {
            "time::unix(time::now() - <duration>$kept) * 1000000"
        };
        db.write(
            &format!("DELETE {} WHERE {} < {cut}", self.table, self.clock),
            json!({ "kept": self.kept }),
        );
        // Their bytes freed on disk in time, as the archive's are.
        db.deleted();
    }

    /// A row of `content` (a SurrealQL object, its values bound from
    /// `params`) written, the old taken away when it is time.
    fn write(&mut self, db: &database::Database, content: &str, params: Value) {
        self.run(
            db,
            &format!("CREATE {} CONTENT {content} RETURN NONE", self.table),
            params,
        );
    }

    /// `query` (which writes a row of the table: an `UPSERT`) run, the
    /// old taken away when it is time.
    fn run(&mut self, db: &database::Database, query: &str, params: Value) {
        db.write(query, params);
        self.wrote(db);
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
    feed: mpsc::Sender<(u32, Vec<u8>)>,
    watched: std::collections::BTreeMap<u32, Pane>,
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
        if topic == "note.saved" || topic == "note.deleted" {
            // The notes, kept for good (the person's to take away).
            let (query, params) = database::note_row(topic == "note.saved", data);
            self.db.write(query, params);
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
            let (query, params) = database::chat_row(&message);
            self.chat.run(&self.db, query, params);
            return;
        }
        if topic == "input.history" {
            // Each entry a row of its own, by session and number: a
            // command's end fills in its row.
            for entry in data["entries"].as_array().into_iter().flatten() {
                let (query, params) = database::typed_row(&data["session"], entry);
                self.typed.run(&self.db, query, params);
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
            let mut data = data.clone();
            if let Some(sample) = data.as_object_mut() {
                sample.insert("session".to_owned(), Value::from(self.session.name.clone()));
            }
            self.metrics
                .write(&self.db, "$data", json!({ "data": data }));
            return;
        }
        self.events.write(
            &self.db,
            "{ session: $sess, topic: $topic, data: $data, at: time::now() }",
            json!({ "sess": self.session.name, "topic": topic, "data": data }),
        );
        match topic {
            "dag.run" if data["tasks"].is_array() => self.run_graph(data),
            "dag.run" => {
                self.db.write(
                    "UPSERT type::record('dag_run', $run) MERGE { state: $state, ended: time::now() }",
                    json!({ "run": data["run"], "state": data["state"] }),
                );
            }
            "dag.task" => {
                self.db.write(
                    "UPSERT type::record('dag_task', [$run, $task]) MERGE { state: $state, pane: $pane, code: $code, at: time::now() }",
                    json!({
                        "run": data["run"], "task": data["task"], "state": data["state"],
                        "pane": data["pane"], "code": data["code"],
                    }),
                );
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
            eprintln!("imux store: dag run {}: {err}", data["run"]);
        }
    }

    /// [`Store::watch`] for an event, which nobody waits on: a failure
    /// told on stderr, as a database write's is.
    fn watch_told(&mut self, pane: u32, title: &str) {
        if let Err(err) = self.watch(pane, title) {
            eprintln!("imux store: archiving {title}: {err}");
        }
    }

    /// Archives pane `pane`'s output from now on, under `title`: an
    /// error when its stream cannot be opened, for the caller to answer
    /// with or tell.
    fn watch(&mut self, pane: u32, title: &str) -> Result<(), String> {
        if self.watched.contains_key(&pane) {
            return Ok(());
        }
        let (mut child, mut out) =
            imux_kernel::stream::Streams::new(&self.imux, self.target.as_deref())
                .read(pane, "output")?;
        let feed = self.feed.clone();
        // What the pane shows already, with its scrollback: the stream,
        // open before it, holds what comes after (a line may be kept twice,
        // none lost).
        let mut capture = Command::new(&self.imux);
        capture.arg("capture");
        if let Some(target) = &self.target {
            capture.args(["-t", target]);
        }
        capture.args(["-p", &pane.to_string(), "-S", "100000"]);
        std::thread::spawn(move || {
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
            let read = imux_kernel::read::each_chunk(&mut out, 16 * 1024, |chunk| {
                feed.send((pane, chunk.to_vec())).is_ok()
            });
            if let Err(err) = read {
                eprintln!("imux store: pane {pane}'s stream: {err}");
            }
            let _ = child.wait();
        });
        self.watched.insert(pane, Pane::new(title, Instant::now()));
        Ok(())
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
                eprintln!("imux store: the archive's count: {err}");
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
                    eprintln!("imux store: archive pane {pane}: {err}");
                    0
                }
            };
            if let Some(watched) = self.watched.get_mut(&pane) {
                watched.written(wrote, now);
            }
        }
        if archived > self.cap {
            match self.db.drop_oldest(archived - self.cap) {
                Ok(()) => archived = self.cap,
                Err(err) => {
                    // Counted again next time, the drop tried again.
                    eprintln!("imux store: the archive's oldest rows: {err}");
                    self.archived = None;
                    return;
                }
            }
        }
        self.archived = Some(archived);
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
        let (query, bound) = search_query(&words, session, limit);
        let found = self
            .db
            .ask(&query, bound)?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let hits: Vec<Value> = found
            .as_array()
            .into_iter()
            .flatten()
            .map(|chunk| {
                let lines = matching_lines(chunk["text"].as_str().unwrap_or_default(), &text, &words);
                json!({ "pane": chunk["pane"], "title": chunk["title"], "at": chunk["at"], "lines": lines })
            })
            .collect();
        Ok(Value::Array(hits))
    }

    /// Answers call `method` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value, role: Role) -> Result<Value, String> {
        use imux_kernel::params::text as given;
        let limit = imux_kernel::params::limit(params, "limit", 50, MOST_ROWS)?;
        let first = |results: Vec<Value>| results.into_iter().next().unwrap_or(Value::Null);
        if let Some(answer) = perf::Perf::call(&self.db, method, params, limit) {
            return answer;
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
                eprintln!("imux store: {}: {err}", mesh::CHANGED_TOPIC);
            }
            return answer;
        }
        // The archive, the events and the metrics are a session's: this
        // one's unless a call names another (a pane's number is its own).
        let session = given(params, "session")?.unwrap_or_else(|| self.session.name.clone());
        match method {
            "store.search" => self.search(params, &session, limit),
            "store.chat" => {
                let text = given(params, "text")?.unwrap_or_default();
                self.db.chat(&text, limit)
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
            "store.events" => Ok(first(self.db.ask(
                "SELECT topic, data, at FROM event WHERE session = $sess AND string::starts_with(topic, $topic) ORDER BY at DESC LIMIT $limit TIMEOUT 10s",
                json!({ "topic": given(params, "topic")?.unwrap_or_default(), "sess": session, "limit": limit }),
            )?)),
            "store.metrics" => Ok(first(self.db.ask(
                "SELECT at, fps, frames, draw_us, input_to_frame_us, bytes_in, bytes_out, messages, clients, rss_kb, cpu_ms FROM metric WHERE session = $sess AND at > time::now() - <duration>$since ORDER BY at DESC LIMIT $limit TIMEOUT 10s",
                json!({ "since": given(params, "since")?.unwrap_or_else(|| "1h".to_owned()), "sess": session, "limit": limit }),
            )?)),
            "store.runs" => Ok(first(self.db.ask(
                "SELECT record::id(id) AS run, plan, state, began, ended FROM dag_run ORDER BY began DESC LIMIT $limit TIMEOUT 10s",
                json!({ "limit": limit }),
            )?)),
            "store.run" => {
                let run = given(params, "run")?.ok_or("store.run: which run?")?;
                Ok(first(self.db.ask(
                    "SELECT task, command, node, state, code, ->needs->dag_task.task AS needs, ->pipe->dag_task.task AS pipes_to FROM dag_task WHERE run = type::record('dag_run', $run) ORDER BY task TIMEOUT 10s",
                    json!({ "run": run }),
                )?))
            }
            "store.watch" => {
                let pane = imux_kernel::params::pane(params.get("pane"))?
                    .ok_or("store.watch: which pane?")?;
                let title = given(params, "title")?.unwrap_or_else(|| format!("pane {pane}"));
                self.watch(pane, &title)?;
                Ok(json!({ "pane": pane }))
            }
            "store.query" => {
                if role < Role::Admin {
                    return Err("store.query needs the admin role".to_owned());
                }
                let query = given(params, "query")?.ok_or("store.query: what query?")?;
                // An admin's, held to the time any call is.
                Ok(Value::Array(self.db.ask(&query, params["params"].clone())?))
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
                            .map(move |line| format!("{title}: {}", line.as_str().unwrap_or_default().trim()))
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
        let ids: Vec<Value> = notes.iter().map(|note| note["id"].clone()).collect();
        let (query, params) = database::notes_only(&json!({ "ids": ids }));
        self.db.write(query, params);
        for note in &notes {
            let (query, params) = database::note_row(true, note);
            self.db.write(query, params);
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
        // Searching a viewer may; watching a pane needs an operator, a
        // query of its own an admin; the mesh's records as mesh.rs says.
        let roles = methods
            .iter()
            .map(|&method| {
                let role = match method {
                    "store.watch" => Role::Operator,
                    "store.query" => Role::Admin,
                    _ => Role::Viewer,
                };
                (method, role)
            })
            .chain(mesh::METHODS);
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
        }
    }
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
        let target = cli
            .session
            .clone()
            .or_else(|| std::env::var("IMUX_SESSION").ok());
        let imux = imux_program(cli.imux.clone());
        let session = Session::join(&imux, target.as_deref(), "store", &TOPICS)?;
        let (feed, text) = mpsc::channel();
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
            imux,
            target,
            cap: cli.archive_mb * 1024 * 1024 / CHUNK,
            archived: None,
            metrics: Retention::new("metric", format!("{}d", cli.metrics_days)),
            events: Retention::new("event", format!("{}d", cli.event_days)),
            typed: Retention::new("typed", format!("{}d", cli.input_days)),
            chat: Retention::new("chat", format!("{}d", cli.chat_days)),
            spans: Retention::new("span", format!("{}h", cli.perf_hours)).in_micros(),
        };
        store.serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux store: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_spans_are_taken_away_by_the_clock_as_every_table_s_rows() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("spans");
        let db = database::Database::open(&folder.path().join("db"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_micros()).unwrap_or(u64::MAX)
            });
        db.query(
            "CREATE span CONTENT { at_us: $old, node: 'old' }; CREATE span CONTENT { at_us: $now, node: 'new' }",
            json!({ "old": now - 7 * 3_600_000_000, "now": now }),
        )?;
        let mut spans = Retention::new("span", "6h".to_owned()).in_micros();
        spans.prune_due(&db);
        let left = db.query("SELECT VALUE node FROM span", json!({}))?;
        drop(db);
        assert_eq!(left, [json!(["new"])]);
        Ok(())
    }

    #[test]
    fn a_table_no_longer_written_still_loses_its_old_rows() -> Result<(), String> {
        let folder = crate::scratch::Scratch::new("prune");
        let db = database::Database::open(&folder.path().join("db"))?;
        db.query(
            "CREATE chat CONTENT { at: time::now() - 40d, text: 'old' }; CREATE chat CONTENT { at: time::now(), text: 'new' }",
            json!({}),
        )?;
        let mut chat = Retention::new("chat", "30d".to_owned());
        // Nothing written by it: its turn comes by the clock.
        chat.prune_due(&db);
        let left = db.query("SELECT VALUE text FROM chat", json!({}))?;
        drop(db);
        assert_eq!(left, [json!(["new"])]);
        assert!(chat.pruned.is_some());
        Ok(())
    }

    #[test]
    fn a_search_finds_every_word_in_any_order_each_bound() -> Result<(), String> {
        let words = database::words("Cargo ERROR cargo");
        assert_eq!(words, ["cargo", "error"], "lowercased, each once");
        let (query, bound) = search_query(&words, "s", 5);
        assert!(query.contains("CONTAINSALL $words"), "{query}");
        assert!(
            query.contains("session = $sess"),
            "a pane's number is its session's"
        );
        assert_eq!(bound["words"], json!(["cargo", "error"]));
        assert_eq!(bound["sess"], "s");
        assert_eq!(bound["limit"], 5);
        let chunk = "compiling\nerror: cargo failed\nwarning: unused\ncargo build\nerror[E0308]";
        assert_eq!(
            matching_lines(chunk, "cargo error", &words),
            ["error: cargo failed", "cargo build", "error[E0308]"]
        );
        // Run: every word, in any order, case ignored, this session's.
        let folder = crate::scratch::Scratch::new("search");
        let db = database::Database::open(&folder.path().join("db"))?;
        db.add_rows(
            "s",
            1,
            "t",
            &["cargo build\nERROR: it failed\n", "cargo test\n"],
        )?;
        db.add_rows("other", 1, "t", &["error cargo\n"])?;
        let (query, bound) = search_query(&words, "s", 5);
        let found = db.ask(&query, bound)?;
        assert_eq!(found[0].as_array().map(Vec::len), Some(1), "{found:?}");
        assert_eq!(found[0][0]["text"], "cargo build\nERROR: it failed\n");
        // A text of many words, past SurrealDB's depth of expressions
        // were each its own test: searched, its first words only.
        let many: Vec<String> = (0..130).map(|n| format!("w{n}")).collect();
        let many = database::words(&many.join(" "));
        assert_eq!(many.len(), database::MOST_WORDS);
        let (query, bound) = search_query(&many, "s", 5);
        assert_eq!(db.ask(&query, bound)?, [json!([])]);
        Ok(())
    }
}
