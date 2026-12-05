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

mod pane;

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

use pane::{CHUNK, Flush, Pane, pieces};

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
    imux_kernel::dirs::state_home()
        .unwrap_or_else(std::env::temp_dir)
        .join("imux/db")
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

/// How many events are kept between takings away of the old ones.
const PRUNE_EVERY: u32 = 500;

/// The extension.
struct Store {
    session: Session,
    db: Surreal<Db>,
    runtime: tokio::runtime::Runtime,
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
                let mut shown = shown.stdout;
                shown.truncate(shown.trim_ascii_end().len());
                shown.push(b'\n');
                if feed.send((pane, shown)).is_err() {
                    return;
                }
            }
            // The bytes as they come: the pane's parser makes them text.
            let mut buf = vec![0; 16 * 1024];
            while let Ok(n @ 1..) = out.read(&mut buf) {
                if feed.send((pane, buf[..n].to_vec())).is_err() {
                    break;
                }
            }
            let _ = child.wait();
        });
        self.watched.insert(pane, Pane::new(title, Instant::now()));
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
                let text = watched.take(flush, now)?;
                Some((*pane, watched.title.clone(), text))
            })
            .collect();
        self.watched.retain(|_, watched| !watched.done(now));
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
                let pane = imux_kernel::params::pane(params.get("pane"))?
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
}
