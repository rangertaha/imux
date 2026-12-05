//! `imux-store`: a session's history, kept in an embedded SurrealDB (on
//! SurrealKV, at `$XDG_STATE_HOME/imux/db`), as an extension of its
//! kernel.
//!
//! It keeps:
//!
//! * **events**: every event of the topics it hears (plans, agents, the
//!   fleet, the mesh's audit trail and fleet-wide events, panes,
//!   clients): the session's history and audit log;
//! * **runs**: each `imux-dag` run as a graph: `dag_run`, its `dag_task`s,
//!   `needs` edges between them, `pipe` edges, each task's state;
//! * **archive**: what panes write, as text, searchable: every plan task's
//!   and agent's pane, and any pane asked for (`store.watch`), within a
//!   size cap, the oldest dropped first.
//!
//! Methods: `store.search`, `store.events`, `store.runs`, `store.run`,
//! `store.watch`, `store.query` (SurrealQL, for an admin); `:history TEXT`.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::Parser;
use imux_kernel::client::{Session, imux_program};
use imux_kernel::{FromKernel, Role, ToKernel};
use serde_json::{Value, json};
use surrealdb::Surreal;
use surrealdb::engine::local::{Db, SurrealKv};

/// The topics kept.
const TOPICS: [&str; 10] = [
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

/// How much archived text is written at once, and how often.
const CHUNK: usize = 8 * 1024;
const FLUSH: Duration = Duration::from_secs(2);
/// How long a closed pane is kept for what it wrote still on its way.
const CLOSED_LINGER: Duration = Duration::from_secs(3);
/// How long a line with no end waits before it is written as it is.
const UNFINISHED: Duration = Duration::from_secs(30);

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
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// The database's folder by default.
fn default_db() -> PathBuf {
    // XDG: a value empty or relative is as if unset.
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .unwrap_or_else(std::env::temp_dir)
        .join("imux/db")
}

/// `text` without its terminal escapes, its carriage returns and bells.
/// `text` with an escape sequence it ends inside of cut off: what is
/// whole now, and the start of the sequence, to go before what comes
/// next (a read may end in the middle of one).
/// What follows ESC in a sequence of three characters, not two: a
/// character set's (`ESC ( B`), `ESC # 8`, and SS2 and SS3 (`ESC O A`,
/// a key as some programs echo it).
const CHARSET: [char; 10] = ['(', ')', '*', '+', '-', '.', '/', '#', 'N', 'O'];

fn split_unfinished(text: &str) -> (&str, &str) {
    let Some(at) = text.rfind('\x1b') else {
        return (text, "");
    };
    let after = &text[at + 1..];
    let finished = match after.chars().next() {
        None => false,
        Some('[') => after[1..].chars().any(|c| ('@'..='~').contains(&c)),
        Some(c) if STRING.contains(&c) => after.contains('\x07') || after.contains("\x1b\\"),
        // A character set's (`ESC ( B`): one character more.
        Some(c) if CHARSET.contains(&c) => after.chars().nth(1).is_some(),
        Some(_) => true,
    };
    if finished {
        (text, "")
    } else if after.len() > MOST_UNFINISHED {
        // Long (an inline image): what was read of it is let go, its
        // start kept so that the rest is skipped too, never archived.
        (&text[..at], &text[at..at + 2])
    } else {
        text.split_at(at)
    }
}

/// What follows ESC in a string to its terminator (BEL or ST): OSC, DCS
/// (sixel), SOS, PM and APC (kitty's graphics).
const STRING: [char; 5] = [']', 'P', 'X', '^', '_'];

/// The most of an unfinished escape kept from one read to the next.
const MOST_UNFINISHED: usize = 4096;

/// The longest whole UTF-8 of `bytes`, taken out of it; a character cut
/// at its end stays, for the next read to finish.
fn take_utf8(bytes: &mut Vec<u8>) -> String {
    // Past each byte that is not UTF-8 (kept, lossily), to a character
    // cut at the end: up to it.
    let mut whole = 0;
    loop {
        match std::str::from_utf8(&bytes[whole..]) {
            Ok(_) => {
                whole = bytes.len();
                break;
            }
            Err(err) => {
                whole += err.valid_up_to();
                let Some(bad) = err.error_len() else {
                    break;
                };
                whole += bad;
            }
        }
    }
    let rest = bytes.split_off(whole);
    let text = String::from_utf8_lossy(bytes).into_owned();
    *bytes = rest;
    text
}

fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // ESC ESC: the first let go, the second the sequence's start.
            '\x1b' if chars.peek() == Some(&'\x1b') => {}
            '\x1b' => match chars.next() {
                // CSI: to its final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, DCS, SOS, PM, APC: to BEL or ST.
                // Ended as a terminal ends it: by any other ESC too (the
                // next sequence, then read as one), or by CAN or SUB, so
                // one never ended swallows no more than that.
                Some(c) if STRING.contains(&c) => loop {
                    match chars.peek() {
                        None => break,
                        Some('\x07' | '\x18' | '\x1a') => {
                            chars.next();
                            break;
                        }
                        Some('\x1b') => {
                            let mut ahead = chars.clone();
                            ahead.next();
                            if ahead.next() == Some('\\') {
                                chars.next();
                                chars.next();
                            }
                            break;
                        }
                        Some(_) => {
                            chars.next();
                        }
                    }
                },
                // A character set's: its one character more.
                Some(c) if CHARSET.contains(&c) => {
                    chars.next();
                }
                _ => {}
            },
            '\r' | '\x07' | '\x08' => {}
            c => out.push(c),
        }
    }
    out
}

/// The SurrealQL that finds the newest chunks holding each of `words`,
/// and its parameters: each word bound, never written into the query.
fn search_query(words: &[&str], limit: u64) -> (String, Value) {
    let mut bound = serde_json::Map::new();
    let wheres: Vec<String> = words
        .iter()
        .enumerate()
        .map(|(n, word)| {
            bound.insert(format!("w{n}"), Value::from(*word));
            format!("string::contains(string::lowercase(text), $w{n})")
        })
        .collect();
    bound.insert("limit".to_owned(), Value::from(limit));
    (
        format!(
            "SELECT pane, title, at, text FROM archive WHERE {} ORDER BY at DESC LIMIT $limit",
            wheres.join(" AND ")
        ),
        Value::Object(bound),
    )
}

/// The lines of `chunk` to show for a search: those with the whole text
/// first, then those with the most of its words, in the chunk's order
/// among equals; at most eight.
fn matching_lines<'a>(chunk: &'a str, text: &str, words: &[&str]) -> Vec<&'a str> {
    let mut scored: Vec<(usize, usize, &str)> = chunk
        .lines()
        .enumerate()
        .filter_map(|(at, line)| {
            let lower = line.to_lowercase();
            let held = words.iter().filter(|word| lower.contains(*word)).count();
            let score = held + if lower.contains(text) { words.len() } else { 0 };
            (held > 0).then_some((score, at, line))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(8);
    scored.sort_by_key(|(_, at, _)| *at);
    scored.into_iter().map(|(_, _, line)| line).collect()
}

/// A pane being archived: its text so far, waiting to be written.
struct Watched {
    title: String,
    pending: String,
    /// An escape sequence the last read ended inside of.
    unfinished: String,
    since: Instant,
    /// When the line `pending` ends inside of began; none when it ends
    /// a line.
    line_since: Option<Instant>,
    /// When the pane closed: what it wrote is written as it comes, all
    /// of it, and the pane forgotten [`CLOSED_LINGER`] after.
    closed: Option<Instant>,
}

/// `text` in rows of a chunk at most: each cut after its last line's end
/// within a chunk, else at a character's.
fn pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > CHUNK {
        let mut cut = CHUNK;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        if let Some(end) = rest[..cut].rfind('\n') {
            cut = end + 1;
        }
        let (piece, after) = rest.split_at(cut);
        pieces.push(piece);
        rest = after;
    }
    if !rest.is_empty() {
        pieces.push(rest);
    }
    pieces
}

/// When the archive writes what panes wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flush {
    /// What is due: a chunk's worth, or what waited past FLUSH.
    Due,
    /// Every whole line now (before a search): a line still being
    /// written waits, never cut between two chunks.
    Lines,
    /// All of it (the session ending).
    All,
}

/// How many events are kept between takings away of the old ones.
const PRUNE_EVERY: u32 = 500;

/// How much of `pending` to write now: up to its last line's end, so a
/// line is never cut between two chunks; all of it with [`Flush::All`],
/// or when it has grown past four chunks with no line ending.
fn to_write(pending: &str, flush: Flush) -> usize {
    if flush == Flush::All {
        return pending.len();
    }
    match pending.rfind('\n') {
        Some(at) => at + 1,
        None if pending.len() >= 4 * CHUNK => pending.len(),
        None => 0,
    }
}

/// The extension.
struct Store {
    session: Session,
    db: Surreal<Db>,
    runtime: tokio::runtime::Runtime,
    /// Text read from panes' output streams, by pane.
    text: mpsc::Receiver<(u32, String)>,
    feed: mpsc::Sender<(u32, String)>,
    watched: std::collections::BTreeMap<u32, Watched>,
    imux: PathBuf,
    target: Option<String>,
    /// The archive's cap, in chunks.
    cap: usize,
    /// The chunks archived, counted once and then kept: no count of the
    /// table at each write.
    archived: Option<usize>,
    /// How long metrics samples are kept, as SurrealQL takes it (`7d`).
    metrics_kept: String,
    /// How long events are kept (`30d`), and how many were kept since
    /// the old ones were last taken away.
    events_kept: String,
    events_since_pruned: u32,
}

impl Store {
    /// Runs SurrealQL `query` with `params` bound: its results, as JSON, a
    /// list a statement.
    fn query(&self, query: &str, params: Value) -> Result<Vec<Value>, String> {
        self.runtime.block_on(async {
            let mut request = self.db.query(query);
            if let Value::Object(params) = params {
                for (key, value) in params {
                    request = request.bind((key, value));
                }
            }
            let mut response = request.await.map_err(|err| err.to_string())?;
            let mut results = Vec::new();
            for at in 0..response.num_statements() {
                let found: surrealdb::types::Value =
                    response.take(at).map_err(|err| err.to_string())?;
                results.push(found.into_json_value());
            }
            Ok(results)
        })
    }

    /// The tables and indexes, defined when missing.
    fn define(&self) -> Result<(), String> {
        self.query(
            "DEFINE TABLE IF NOT EXISTS event SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS event_at ON event FIELDS at;
             DEFINE TABLE IF NOT EXISTS archive SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS archive_at ON archive FIELDS at;
             DEFINE TABLE IF NOT EXISTS dag_run SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS dag_task SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS metric SCHEMALESS;
             DEFINE FIELD IF NOT EXISTS at ON metric DEFAULT time::now();
             DEFINE INDEX IF NOT EXISTS metric_at ON metric FIELDS at;",
            Value::Null,
        )
        .map(drop)
    }

    /// Keeps event `topic` and what it does to the runs' graphs; begins
    /// archiving a plan task's or an agent's pane.
    fn keep(&mut self, topic: &str, data: &Value) {
        if topic == "metrics.sample" {
            // A series of its own, kept for a while: not an event.
            let _ = self.query(
                "CREATE metric CONTENT $data RETURN NONE;
                 DELETE metric WHERE at < time::now() - <duration>$kept;",
                json!({ "data": data, "kept": self.metrics_kept }),
            );
            return;
        }
        let _ = self.query(
            "CREATE event CONTENT { topic: $topic, data: $data, at: time::now() }",
            json!({ "topic": topic, "data": data }),
        );
        // Older than `event_days`: taken away, once every so many.
        self.events_since_pruned += 1;
        if self.events_since_pruned >= PRUNE_EVERY {
            self.events_since_pruned = 0;
            let _ = self.query(
                "DELETE event WHERE at < time::now() - <duration>$kept;",
                json!({ "kept": self.events_kept }),
            );
        }
        match topic {
            "dag.run" if data["tasks"].is_array() => self.run_graph(data),
            "dag.run" => {
                let _ = self.query(
                    "UPDATE type::record('dag_run', $run) MERGE { state: $state, ended: time::now() }",
                    json!({ "run": data["run"], "state": data["state"] }),
                );
            }
            "dag.task" => {
                let _ = self.query(
                    "UPDATE type::record('dag_task', [$run, $task]) MERGE { state: $state, pane: $pane, code: $code, at: time::now() }",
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
                    self.watch(pane, &title);
                }
            }
            "agent.spawned" => {
                if let Some(pane) = data["pane"]
                    .as_u64()
                    .and_then(|pane| u32::try_from(pane).ok())
                {
                    self.watch(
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
                    watched.closed.get_or_insert_with(Instant::now);
                    self.archive(Flush::Due);
                }
            }
            _ => {}
        }
    }

    /// A plan's run as a graph: the run, its tasks, `needs` and `pipe`
    /// edges.
    fn run_graph(&self, data: &Value) {
        let run = data["run"].clone();
        let _ = self.query(
            "CREATE type::record('dag_run', $run) CONTENT { plan: $plan, state: 'running', began: time::now() }",
            json!({ "run": run, "plan": data["plan"] }),
        );
        for task in data["tasks"].as_array().into_iter().flatten() {
            let _ = self.query(
                "CREATE type::record('dag_task', [$run, $task]) CONTENT { run: type::record('dag_run', $run), task: $task, command: $command, node: $node, state: 'waiting' }",
                json!({ "run": run, "task": task["task"], "command": task["run"], "node": task["node"] }),
            );
        }
        for task in data["tasks"].as_array().into_iter().flatten() {
            for need in task["needs"].as_array().into_iter().flatten() {
                let _ = self.query(
                    "RELATE (type::record('dag_task', [$run, $task]))->needs->(type::record('dag_task', [$run, $need]))",
                    json!({ "run": run, "task": task["task"], "need": need }),
                );
            }
        }
        for pipe in data["pipes"].as_array().into_iter().flatten() {
            let task = |end: &str| end.split_once('.').map(|(task, _)| task.to_owned());
            if let (Some(from), Some(to)) = (
                pipe["from"].as_str().and_then(task),
                pipe["to"].as_str().and_then(task),
            ) {
                let _ = self.query(
                    "RELATE (type::record('dag_task', [$run, $from]))->pipe->(type::record('dag_task', [$run, $to])) CONTENT { from: $from_end, to: $to_end }",
                    json!({ "run": run, "from": from, "to": to, "from_end": pipe["from"], "to_end": pipe["to"] }),
                );
            }
        }
    }

    /// Archives pane `pane`'s output from now on, under `title`.
    fn watch(&mut self, pane: u32, title: &str) {
        if self.watched.contains_key(&pane) {
            return;
        }
        let mut stream = Command::new(&self.imux);
        stream.arg("stream");
        if let Some(target) = &self.target {
            stream.args(["-t", target]);
        }
        let Ok(mut child) = stream
            .args(["-p", &pane.to_string(), "output"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let Some(mut out) = child.stdout.take() else {
            return;
        };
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
                let mut text = String::from_utf8_lossy(&shown.stdout).into_owned();
                text.truncate(text.trim_end().len());
                text.push('\n');
                if feed.send((pane, text)).is_err() {
                    return;
                }
            }
            let mut buf = vec![0; 16 * 1024];
            let mut carried = Vec::new();
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                carried.extend_from_slice(&buf[..n]);
                let text = take_utf8(&mut carried);
                if !text.is_empty() && feed.send((pane, text)).is_err() {
                    break;
                }
            }
            let _ = child.wait();
        });
        self.watched.insert(
            pane,
            Watched {
                title: title.to_owned(),
                pending: String::new(),
                unfinished: String::new(),
                since: Instant::now(),
                line_since: None,
                closed: None,
            },
        );
    }

    /// Writes what the watched panes wrote, a chunk at a time, and drops
    /// the oldest chunks past the cap.
    fn archive(&mut self, flush: Flush) {
        while let Ok((pane, text)) = self.text.try_recv() {
            if let Some(watched) = self.watched.get_mut(&pane) {
                let joined = std::mem::take(&mut watched.unfinished) + &text;
                let (whole, unfinished) = split_unfinished(&joined);
                let added = plain(whole);
                watched.pending.push_str(&added);
                unfinished.clone_into(&mut watched.unfinished);
                // When the line being written began: now, for one begun
                // by this text.
                if added.contains('\n') || watched.line_since.is_none() {
                    watched.line_since = (!watched.pending.is_empty()
                        && !watched.pending.ends_with('\n'))
                    .then(Instant::now);
                }
            }
        }
        let due: Vec<(u32, String, String)> = self
            .watched
            .iter_mut()
            .filter(|(_, watched)| {
                !watched.pending.is_empty()
                    && (flush != Flush::Due
                        || watched.closed.is_some()
                        || watched.pending.len() >= CHUNK
                        || watched.since.elapsed() >= FLUSH)
            })
            .filter_map(|(pane, watched)| {
                let mut upto = to_write(
                    &watched.pending,
                    if watched.closed.is_some() {
                        Flush::All
                    } else {
                        flush
                    },
                );
                // A line left unfinished that long (a prompt, a bar) is
                // not going to be finished: written as it is.
                if upto == 0
                    && watched
                        .line_since
                        .is_some_and(|since| since.elapsed() >= UNFINISHED)
                {
                    upto = watched.pending.len();
                }
                if upto == 0 {
                    return None;
                }
                watched.since = Instant::now();
                if upto == watched.pending.len() {
                    watched.line_since = None;
                }
                let rest = watched.pending.split_off(upto);
                let text = std::mem::replace(&mut watched.pending, rest);
                Some((*pane, watched.title.clone(), text))
            })
            .collect();
        // A pane closed a while (what was still on its way to here come
        // in and written), all it wrote taken: forgotten.
        self.watched.retain(|_, watched| {
            !watched.pending.is_empty()
                || watched
                    .closed
                    .is_none_or(|closed| closed.elapsed() < CLOSED_LINGER)
        });
        if due.is_empty() {
            return;
        }
        let mut archived = match self.archived {
            Some(archived) => archived,
            None => self
                .query("RETURN count(SELECT id FROM archive)", Value::Null)
                .ok()
                .and_then(|results| results.into_iter().next())
                .and_then(|count| count.as_u64())
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or(0),
        };
        // No row over a chunk, so that the cap, in chunks, holds the
        // archive to its megabytes.
        let due = due.into_iter().flat_map(|(pane, title, text)| {
            pieces(&text)
                .into_iter()
                .map(move |piece| (pane, title.clone(), piece.to_owned()))
                .collect::<Vec<_>>()
        });
        for (pane, title, text) in due {
            if self
                .query(
                    "CREATE archive CONTENT { pane: $pane, title: $title, text: $text, at: time::now() }",
                    json!({ "pane": pane, "title": title, "text": text }),
                )
                .is_ok()
            {
                archived += 1;
            }
        }
        if archived > self.cap {
            let _ = self.query(
                "DELETE (SELECT id, at FROM archive ORDER BY at ASC LIMIT $over)",
                json!({ "over": archived - self.cap }),
            );
            archived = self.cap;
        }
        self.archived = Some(archived);
    }

    /// Answers call `method` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value, role: Role) -> Result<Value, String> {
        let limit = params["limit"].as_u64().unwrap_or(50);
        let first = |results: Vec<Value>| results.into_iter().next().unwrap_or(Value::Null);
        match method {
            "store.search" => {
                self.archive(Flush::Lines);
                let text = params["text"].as_str().unwrap_or_default().to_lowercase();
                let words: Vec<&str> = text.split_whitespace().collect();
                if words.is_empty() {
                    return Err("store.search: what text?".to_owned());
                }
                // Every word, anywhere in a chunk, in any order.
                let (query, bound) = search_query(&words, limit);
                let found = first(self.query(&query, bound)?);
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
            "store.events" => Ok(first(self.query(
                "SELECT topic, data, at FROM event WHERE string::starts_with(topic, $topic) ORDER BY at DESC LIMIT $limit",
                json!({ "topic": params["topic"].as_str().unwrap_or_default(), "limit": limit }),
            )?)),
            "store.metrics" => Ok(first(self.query(
                "SELECT at, fps, frames, draw_us, input_to_frame_us, bytes_in, bytes_out, messages, clients, rss_kb, cpu_ms FROM metric WHERE at > time::now() - <duration>$since ORDER BY at DESC LIMIT $limit",
                json!({ "since": params["since"].as_str().unwrap_or("1h"), "limit": limit }),
            )?)),
            "store.runs" => Ok(first(self.query(
                "SELECT record::id(id) AS run, plan, state, began, ended FROM dag_run ORDER BY began DESC LIMIT $limit",
                json!({ "limit": limit }),
            )?)),
            "store.run" => {
                let run = params["run"].as_str().ok_or("store.run: which run?")?;
                Ok(first(self.query(
                    "SELECT task, command, node, state, code, ->needs->dag_task.task AS needs, ->pipe->dag_task.task AS pipes_to FROM dag_task WHERE run = type::record('dag_run', $run) ORDER BY task",
                    json!({ "run": run }),
                )?))
            }
            "store.watch" => {
                let pane = params["pane"]
                    .as_u64()
                    .and_then(|pane| u32::try_from(pane).ok())
                    .ok_or("store.watch: which pane?")?;
                let title = params["title"].as_str().map_or_else(|| format!("pane {pane}"), str::to_owned);
                self.watch(pane, &title);
                Ok(json!({ "pane": pane }))
            }
            "store.query" => {
                if role < Role::Admin {
                    return Err("store.query needs the admin role".to_owned());
                }
                let query = params["query"].as_str().ok_or("store.query: what query?")?;
                Ok(Value::Array(self.query(query, params["params"].clone())?))
            }
            "command.history" => {
                let text = params["args"].as_str().unwrap_or_default();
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

    /// Serves calls, keeps events and archives until the session ends.
    fn serve(&mut self) -> Result<(), String> {
        let methods = [
            "store.search",
            "store.events",
            "store.runs",
            "store.run",
            "store.watch",
            "store.metrics",
            "store.query",
            "command.history",
        ];
        self.session.send(&ToKernel::Provide {
            methods: methods.iter().map(|&method| method.to_owned()).collect(),
        })?;
        self.session.call(
            "command.register",
            json!({ "name": "history", "help": "searches the archive of panes' output: history TEXT" }),
        )?;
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
                        self.archive(Flush::All);
                        return Err("the session ended".to_owned());
                    }
                }
            }
            self.archive(Flush::Due);
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let run = || -> Result<(), String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let path = cli.db.clone().unwrap_or_else(default_db);
        std::fs::create_dir_all(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        let db = runtime.block_on(async {
            let db = Surreal::new::<SurrealKv>(path.display().to_string())
                .await
                .map_err(|err| format!("{}: {err}", path.display()))?;
            db.use_ns("imux")
                .use_db("imux")
                .await
                .map_err(|err| err.to_string())?;
            Ok::<_, String>(db)
        })?;
        let target = cli
            .session
            .clone()
            .or_else(|| std::env::var("IMUX_SESSION").ok());
        let imux = imux_program(cli.imux.clone());
        let session = Session::join(&imux, target.as_deref(), "store", &TOPICS)?;
        let (feed, text) = mpsc::channel();
        let mut store = Store {
            session,
            db,
            runtime,
            text,
            feed,
            watched: std::collections::BTreeMap::new(),
            imux,
            target,
            cap: cli.archive_mb * 1024 * 1024 / CHUNK,
            archived: None,
            metrics_kept: format!("{}d", cli.metrics_days),
            events_kept: format!("{}d", cli.event_days),
            events_since_pruned: 0,
        };
        store.define()?;
        store.serve()
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("imux-store: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_are_taken_out_of_archived_text() {
        assert_eq!(plain("\x1b[1;31mFAIL\x1b[0m test\r\n"), "FAIL test\n");
        assert_eq!(plain("\x1b]0;title\x07after"), "after");
        assert_eq!(plain("\x1b]8;;https://x\x1b\\link"), "link");
    }

    #[test]
    fn an_escape_cut_between_reads_is_finished_by_the_next() {
        let (whole, rest) = split_unfinished("ok \x1b[1;3");
        assert_eq!((whole, rest), ("ok ", "\x1b[1;3"));
        let joined = rest.to_owned() + "1mFAIL\x1b[0m";
        let (whole, rest) = split_unfinished(&joined);
        assert_eq!((plain(whole).as_str(), rest), ("FAIL", ""));
        assert_eq!(split_unfinished("title \x1b]0;x"), ("title ", "\x1b]0;x"));
        assert_eq!(split_unfinished("done\x1b[0m"), ("done\x1b[0m", ""));
    }

    #[test]
    fn a_character_cut_between_reads_is_finished_by_the_next() {
        let bytes = "née".as_bytes();
        let mut carried = bytes[..2].to_vec();
        assert_eq!(take_utf8(&mut carried), "n");
        carried.extend_from_slice(&bytes[2..]);
        assert_eq!(take_utf8(&mut carried), "ée");
        assert_eq!(carried, Vec::<u8>::new());
    }

    #[test]
    fn a_line_is_never_cut_between_chunks() {
        assert_eq!(to_write("one\ntwo\nthr", Flush::Due), "one\ntwo\n".len());
        assert_eq!(to_write("no end yet", Flush::Due), 0);
        assert_eq!(to_write("no end yet", Flush::All), "no end yet".len());
        let long = "x".repeat(4 * CHUNK);
        assert_eq!(to_write(&long, Flush::Due), long.len());
    }

    #[test]
    fn a_search_writes_whole_lines_and_leaves_the_one_being_written() {
        assert_eq!(to_write("one\ntwo\nthr", Flush::Lines), "one\ntwo\n".len());
        assert_eq!(to_write("no end yet", Flush::Lines), 0);
    }

    #[test]
    fn a_search_finds_every_word_in_any_order_each_bound() {
        let (query, bound) = search_query(&["cargo", "error"], 5);
        assert!(
            query.contains("$w0) AND string::contains(string::lowercase(text), $w1)"),
            "{query}"
        );
        assert_eq!(bound["w1"], "error");
        assert_eq!(bound["limit"], 5);
        let chunk = "compiling\nerror: cargo failed\nwarning: unused\ncargo build\nerror[E0308]";
        assert_eq!(
            matching_lines(chunk, "cargo error", &["cargo", "error"]),
            ["error: cargo failed", "cargo build", "error[E0308]"]
        );
    }

    #[test]
    fn a_character_set_sequence_leaves_nothing_behind() {
        assert_eq!(plain("\x1b(B\x1b[mhello\n"), "hello\n");
        assert_eq!(plain("\x1b#8x"), "x");
        assert_eq!(split_unfinished("ok\x1b("), ("ok", "\x1b("));
        assert_eq!(split_unfinished("ok\x1b(B"), ("ok\x1b(B", ""));
    }

    #[test]
    fn a_string_never_ended_stops_at_the_next_escape() {
        assert_eq!(plain("a\x1b]0;broken\x1b[1mb\x1b[0m"), "ab");
        assert_eq!(plain("a\x1b]0;t\x18b"), "ab");
        assert_eq!(plain("a\x1b]0;t\x1b\\b"), "ab");
        assert_eq!(plain("key \x1bOA up \x1bNx"), "key  up ");
        assert_eq!(plain("a\x1b\x1b[31mb"), "ab");
        assert_eq!(split_unfinished("ok\x1bO"), ("ok", "\x1bO"));
    }

    #[test]
    fn no_row_is_over_a_chunk() {
        let lines = "line of text\n".repeat(2 * CHUNK / 13 + 7);
        let cut = pieces(&lines);
        assert!(
            cut.iter()
                .all(|piece| piece.len() <= CHUNK && piece.ends_with('\n'))
        );
        assert_eq!(cut.concat(), lines);
        let wide = "é".repeat(CHUNK);
        let cut = pieces(&wide);
        assert!(cut.iter().all(|piece| piece.len() <= CHUNK));
        assert_eq!(cut.concat(), wide);
        assert_eq!(pieces("short"), ["short"]);
        assert_eq!(pieces(""), Vec::<&str>::new());
    }

    #[test]
    fn graphics_and_device_strings_are_skipped_however_long() {
        assert_eq!(plain("\x1b_Ga=T;AAAA\x1b\\ok"), "ok");
        assert_eq!(plain("\x1bPq#0;2;0;0;0\x1b\\ok"), "ok");
        // An image longer than is kept between reads: its start kept,
        // so the rest, in the next read, is skipped as well.
        let image = format!("text \x1b]1337;File=:{}", "A".repeat(5000));
        let (whole, rest) = split_unfinished(&image);
        assert_eq!((whole, rest), ("text ", "\x1b]"));
        let next = format!("{rest}{}\x07after", "A".repeat(100));
        let (whole, rest) = split_unfinished(&next);
        assert_eq!((plain(whole).as_str(), rest), ("after", ""));
    }

    #[test]
    fn a_bad_byte_does_not_lose_a_character_cut_at_the_end() {
        let mut bytes = vec![0xff, b'a', 0xc3];
        assert_eq!(take_utf8(&mut bytes), "\u{FFFD}a");
        assert_eq!(bytes, vec![0xc3], "the cut character kept");
        bytes.push(0xa9);
        assert_eq!(take_utf8(&mut bytes), "é");
        assert_eq!(bytes, Vec::<u8>::new());
    }
}
