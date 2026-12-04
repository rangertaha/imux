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
    /// The imux program [default: beside this one, else imux on PATH]
    #[arg(long, env = "IMUX_BIN")]
    imux: Option<PathBuf>,
}

/// The database's folder by default.
fn default_db() -> PathBuf {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .unwrap_or_else(std::env::temp_dir)
        .join("imux/db")
}

/// `text` without its terminal escapes, its carriage returns and bells.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: to its final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: to BEL or ST.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.peek() == Some(&'\\')) {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' | '\x07' | '\x08' => {}
            c => out.push(c),
        }
    }
    out
}

/// A pane being archived: its text so far, waiting to be written.
struct Watched {
    title: String,
    pending: String,
    since: Instant,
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
    /// How long metrics samples are kept, as SurrealQL takes it (`7d`).
    metrics_kept: String,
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
            while let Ok(n) = out.read(&mut buf) {
                if n == 0
                    || feed
                        .send((pane, String::from_utf8_lossy(&buf[..n]).into_owned()))
                        .is_err()
                {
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
                since: Instant::now(),
            },
        );
    }

    /// Writes what the watched panes wrote, a chunk at a time, and drops
    /// the oldest chunks past the cap.
    fn archive(&mut self, all: bool) {
        while let Ok((pane, text)) = self.text.try_recv() {
            if let Some(watched) = self.watched.get_mut(&pane) {
                watched.pending.push_str(&plain(&text));
            }
        }
        let due: Vec<(u32, String, String)> = self
            .watched
            .iter_mut()
            .filter(|(_, watched)| {
                !watched.pending.is_empty()
                    && (all || watched.pending.len() >= CHUNK || watched.since.elapsed() >= FLUSH)
            })
            .map(|(pane, watched)| {
                watched.since = Instant::now();
                (
                    *pane,
                    watched.title.clone(),
                    std::mem::take(&mut watched.pending),
                )
            })
            .collect();
        if due.is_empty() {
            return;
        }
        for (pane, title, text) in due {
            let _ = self.query(
                "CREATE archive CONTENT { pane: $pane, title: $title, text: $text, at: time::now() }",
                json!({ "pane": pane, "title": title, "text": text }),
            );
        }
        let _ = self.query(
            "LET $count = count(SELECT id FROM archive);
             IF $count > $cap { DELETE (SELECT id, at FROM archive ORDER BY at ASC LIMIT $count - $cap) };",
            json!({ "cap": self.cap }),
        );
    }

    /// Answers call `method` from a caller of `role`.
    fn call(&mut self, method: &str, params: &Value, role: Role) -> Result<Value, String> {
        let limit = params["limit"].as_u64().unwrap_or(50);
        let first = |results: Vec<Value>| results.into_iter().next().unwrap_or(Value::Null);
        match method {
            "store.search" => {
                self.archive(true);
                let text = params["text"].as_str().unwrap_or_default().to_lowercase();
                if text.is_empty() {
                    return Err("store.search: what text?".to_owned());
                }
                let found = first(self.query(
                    "SELECT pane, title, at, text FROM archive WHERE string::contains(string::lowercase(text), $text) ORDER BY at DESC LIMIT $limit",
                    json!({ "text": text, "limit": limit }),
                )?);
                // Each chunk cut to its lines that hold the text.
                let hits: Vec<Value> = found
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|chunk| {
                        let lines: Vec<&str> = chunk["text"]
                            .as_str()
                            .unwrap_or_default()
                            .lines()
                            .filter(|line| line.to_lowercase().contains(&text))
                            .collect();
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
                        self.archive(true);
                        return Err("the session ended".to_owned());
                    }
                }
            }
            self.archive(false);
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
            metrics_kept: format!("{}d", cli.metrics_days),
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
}
