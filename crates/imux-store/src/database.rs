//! The store's database, the one way to it: every query and write goes
//! through here, so that no failure is dropped unseen (a write that
//! fails is told on stderr, and its caller told too), and the archive's
//! rows are added and dropped by tested calls.

use std::path::Path;

use serde_json::{Value, json};
use surrealdb::Surreal;
use surrealdb::engine::local::{Db, SurrealKv};

/// SurrealDB embedded, on SurrealKV, and the runtime it runs on.
pub(crate) struct Database {
    /// Held for the database's task, which runs on it, and stopped
    /// with the store.
    _runtime: tokio::runtime::Runtime,
    /// Every query and write, done in the order given by one task on
    /// the runtime: a write is queued and nobody waits for it (an
    /// event kept costs the store's thread no round trip), and a query
    /// waits only for what was queued before it, so it reads every
    /// write made before it was asked.
    jobs: tokio::sync::mpsc::Sender<Job>,
    /// The next archive row's place: rows are ordered by it, never by
    /// the clock (rows of one batch share a time; "the oldest" by time
    /// would be any of them).
    next_seq: std::sync::atomic::AtomicU64,
    /// When the database is next compacted: see [`Database::compact_due`].
    compaction: std::sync::Mutex<Compaction>,
}

/// SurrealKV keeps a deleted row's bytes on disk (in its log and its
/// tables) until it is compacted: rows taken away (the archive's oldest,
/// what is kept for a while) and nothing compacted, the folder grows
/// without end, through restarts, whatever the caps.
#[derive(Debug)]
struct Compaction {
    /// Rows taken away since the last compaction (or this run began: what
    /// a run before took away is compacted at the first turn).
    due: bool,
    /// When it was last compacted, this run.
    last: Option<std::time::Instant>,
    /// The least time between two compactions.
    every: std::time::Duration,
}

/// The least time between two compactions: rows are taken away often (the
/// archive's oldest at each write past its cap), and a compaction rewrites
/// the database's tables.
const COMPACT_EVERY: std::time::Duration = std::time::Duration::from_secs(3600);

/// The largest row kept in SurrealKV's tables rather than its value log:
/// more than any the store writes (an archive row is 8 KiB).
const KEPT_IN_TABLES: usize = 1024 * 1024;

/// How long a query a caller asks for may run (`TIMEOUT`, as SurrealQL
/// says it): one asked of a database grown large (a day of spans) fails,
/// rather than holding the store, and every other call, for minutes.
pub(crate) const ASKED_WITHIN: &str = "10s";
const ASKED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The write that keeps an input history `entry` of `session`: a row by
/// session, time and number, so that a command's end fills in its row.
/// Its time with its number: numbers start again with each run of a
/// session of the same name, and a run never takes an earlier one's rows.
pub(crate) fn typed_row(session: &Value, entry: &Value) -> (&'static str, Value) {
    (
        "UPSERT type::record('typed', [$sess, $at_ms, $id]) CONTENT { session: $sess, entry: $id, kind: $kind, text: $text, pane: $pane, status: $status, took_ms: $took_ms, at: time::from_millis($at_ms) } RETURN NONE",
        json!({
            "sess": session, "id": entry["id"], "kind": entry["kind"],
            "text": entry["text"], "pane": entry["pane"], "status": entry["status"],
            "took_ms": entry["took_ms"], "at_ms": entry["at_ms"],
        }),
    )
}

/// The write that keeps a note (`saved`) or takes it away.
pub(crate) fn note_row(saved: bool, note: &Value) -> (&'static str, Value) {
    let params = json!({
        "nid": note["id"], "title": note["title"], "text": note["text"], "at_ms": note["at_ms"],
    });
    if saved {
        (
            "UPSERT type::record('note', $nid) CONTENT { title: $title, text: $text, at: time::from_millis($at_ms) } RETURN NONE",
            params,
        )
    } else {
        ("DELETE type::record('note', $nid) RETURN NONE", params)
    }
}

/// The write that takes away every note but those `all` names (its
/// `ids`): one taken away while no store was running.
pub(crate) fn notes_only(all: &Value) -> (&'static str, Value) {
    (
        "DELETE note WHERE record::id(id) NOTINSIDE $ids RETURN NONE",
        json!({ "ids": all["ids"] }),
    )
}

/// A chat message as it is kept: one heard over the mesh from `peer`
/// under that peer, as imux shows it (its id and sender `peer:…`), so a
/// peer can neither write over another's message nor speak as them; its
/// time at most a minute past `now_ms` (the time it came, when it has
/// none), so it is let go of in its turn.
pub(crate) fn chat_message(message: &Value, peer: Option<&str>, now_ms: u64) -> Value {
    let mut message = message.clone();
    if let Some(peer) = peer {
        for field in ["id", "from"] {
            let own = message[field].as_str().unwrap_or_default().to_owned();
            message[field] = json!(format!("{peer}:{own}"));
        }
    }
    let latest = now_ms.saturating_add(60_000);
    let at = message["at_ms"]
        .as_u64()
        .map_or(now_ms, |at| at.min(latest));
    message["at_ms"] = json!(at);
    message
}

/// The write that keeps a chat message, by its id (heard twice, kept
/// once; one from the mesh under its peer, by [`chat_message`]).
pub(crate) fn chat_row(message: &Value) -> (&'static str, Value) {
    (
        "UPSERT type::record('chat', $mid) CONTENT { from: $from, name: $name, text: $text, me: $me, to: $to, agent: $agent, at: time::from_millis($at_ms) } RETURN NONE",
        json!({
            "mid": message["id"], "from": message["from"], "name": message["name"],
            "text": message["text"], "me": message["me"].as_bool().unwrap_or(false),
            "to": message["to"], "agent": message["agent"].as_bool().unwrap_or(false),
            "at_ms": message["at_ms"],
        }),
    )
}

/// The most words a search tests: past them, the rest of a text is not
/// searched for (as `imux search` reads its queries).
pub(crate) const MOST_WORDS: usize = 64;

/// The words of `text` searched for: lowercased, each once, the first
/// [`MOST_WORDS`] of them.
pub(crate) fn words(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.to_lowercase()
        .split_whitespace()
        .filter(|word| seen.insert(*word))
        .take(MOST_WORDS)
        .map(str::to_owned)
        .collect()
}

/// The condition that a row's `text` holds every word of `text` (case
/// ignored), its words bound as one list `$words`: one test however many
/// words (never one `AND` a word, which runs past SurrealDB's depth of
/// expressions). None when `text` has no words.
pub(crate) fn every_word(text: &str, bound: &mut serde_json::Map<String, Value>) -> Vec<String> {
    let words = words(text);
    if words.is_empty() {
        return Vec::new();
    }
    bound.insert("words".to_owned(), Value::from(words));
    vec![HOLDS_EVERY_WORD.to_owned()]
}

/// A row's `text` holds every one of `$words`, case ignored.
pub(crate) const HOLDS_EVERY_WORD: &str = "string::lowercase(text) CONTAINSALL $words";

/// What the database's task is given to do.
enum Job {
    /// Written; its failure told on stderr.
    Write { query: String, params: Value },
    /// Run, its results given back; stopped past `within`, if given.
    Query {
        query: String,
        params: Value,
        within: Option<std::time::Duration>,
        answer: tokio::sync::oneshot::Sender<Result<Vec<Value>, String>>,
    },
}

/// The most writes queued: a store that falls this far behind waits
/// for the database, never holds more.
const MOST_QUEUED: usize = 4096;

/// Runs SurrealQL `query` with `params` bound: its results, as JSON, a
/// list a statement.
async fn run(db: &Surreal<Db>, query: &str, params: Value) -> Result<Vec<Value>, String> {
    let mut request = db.query(query);
    if let Value::Object(params) = params {
        for (key, value) in params {
            request = request.bind((key, value));
        }
    }
    let mut response = request.await.map_err(|err| err.to_string())?;
    let mut results = Vec::new();
    for at in 0..response.num_statements() {
        let found: surrealdb::types::Value = response.take(at).map_err(|err| err.to_string())?;
        results.push(found.into_json_value());
    }
    Ok(results)
}

/// The database's task: each job in turn, until the store lets go.
async fn work(db: Surreal<Db>, mut jobs: tokio::sync::mpsc::Receiver<Job>) {
    while let Some(job) = jobs.recv().await {
        match job {
            Job::Write { query, params } => {
                if let Err(err) = run(&db, &query, params).await {
                    let what: Vec<&str> = query.split_whitespace().take(2).collect();
                    eprintln!("imux store: {}: {err}", what.join(" "));
                }
            }
            Job::Query {
                query,
                params,
                within: None,
                answer,
            } => {
                let _ = answer.send(run(&db, &query, params).await);
            }
            Job::Query {
                query,
                params,
                within: Some(within),
                answer,
            } => {
                // Dropped, the query stops where it is (it runs on this
                // task): the next job is not held behind it.
                let ran = tokio::time::timeout(within, run(&db, &query, params))
                    .await
                    .unwrap_or_else(|_| {
                        Err(format!("the query ran over {}s: stopped", within.as_secs()))
                    });
                let _ = answer.send(ran);
            }
        }
    }
}

impl Database {
    /// The database in folder `path`, its tables defined.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let db = runtime.block_on(async {
            // Every row kept in the tables a compaction rewrites, none in
            // the value log (which frees a file only once nothing older is
            // kept in any, so that one note, or a month of events, kept
            // every archive row written after them on disk).
            let config = surrealdb::opt::Config::new()
                .datastore_option("surrealkv_vlog_threshold", KEPT_IN_TABLES);
            let db = Surreal::new::<SurrealKv>((path.display().to_string(), config))
                .await
                .map_err(|err| format!("{}: {err}", path.display()))?;
            db.use_ns("imux")
                .use_db("imux")
                .await
                .map_err(|err| err.to_string())?;
            Ok::<_, String>(db)
        })?;
        let (jobs, queued) = tokio::sync::mpsc::channel(MOST_QUEUED);
        runtime.spawn(work(db, queued));
        let database = Self {
            _runtime: runtime,
            jobs,
            next_seq: std::sync::atomic::AtomicU64::new(0),
            compaction: std::sync::Mutex::new(Compaction {
                due: true,
                last: None,
                every: COMPACT_EVERY,
            }),
        };
        database.define()?;
        let last = database.last_seq()?;
        database.next_seq.store(
            last.map_or(0, |last| last + 1),
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(database)
    }

    /// Runs SurrealQL `query` with `params` bound, once what was queued
    /// before it is done: its results, as JSON, a list a statement.
    pub(crate) fn query(&self, query: &str, params: Value) -> Result<Vec<Value>, String> {
        self.query_within(query, params, None)
    }

    /// [`Database::query`] for a caller (a `store.*` or `perf.*` call,
    /// whatever its role): stopped, and an error, past ten seconds, so
    /// that no call holds the store from every other.
    pub(crate) fn ask(&self, query: &str, params: Value) -> Result<Vec<Value>, String> {
        self.query_within(query, params, Some(ASKED_TIMEOUT))
    }

    fn query_within(
        &self,
        query: &str,
        params: Value,
        within: Option<std::time::Duration>,
    ) -> Result<Vec<Value>, String> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        self.jobs
            .blocking_send(Job::Query {
                query: query.to_owned(),
                params,
                within,
                answer,
            })
            .map_err(|_| "the database stopped".to_owned())?;
        answered
            .blocking_recv()
            .map_err(|_| "the database stopped".to_owned())?
    }

    /// A write whose result nothing waits on (an event kept, a run's
    /// state): queued, done in its turn, its failure told on stderr.
    /// The notes holding every word of `text` (case ignored, in the
    /// title or anywhere in the text), the newest saved first: at most
    /// `limit`.
    pub(crate) fn notes(&self, text: &str, limit: usize) -> Result<Value, String> {
        let mut bound = serde_json::Map::new();
        let wheres = every_word(text, &mut bound);
        bound.insert("limit".to_owned(), Value::from(limit));
        let filter = if wheres.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", wheres.join(" AND "))
        };
        Ok(self
            .ask(
                &format!(
                    "SELECT record::id(id) AS id, title, text, at FROM note {filter} ORDER BY at DESC LIMIT $limit TIMEOUT {ASKED_WITHIN}"
                ),
                Value::Object(bound),
            )?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    /// The chat's messages holding every word of `text` (case ignored),
    /// the newest first: at most `limit`.
    pub(crate) fn chat(&self, text: &str, limit: usize) -> Result<Value, String> {
        let mut bound = serde_json::Map::new();
        let wheres = every_word(text, &mut bound);
        bound.insert("limit".to_owned(), Value::from(limit));
        let filter = if wheres.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", wheres.join(" AND "))
        };
        Ok(self
            .ask(
                &format!(
                    "SELECT record::id(id) AS id, from, name, text, me, to, agent, at FROM chat {filter} ORDER BY at DESC LIMIT $limit TIMEOUT {ASKED_WITHIN}"
                ),
                Value::Object(bound),
            )?
            .into_iter()
            .next()
            .unwrap_or_default())
    }

    /// The input history kept, the newest first: the entries holding
    /// every word of `text` (case ignored), of `kind` and `session` when
    /// given, each text once; at most `limit`.
    pub(crate) fn typed(
        &self,
        text: &str,
        kind: Option<&str>,
        session: Option<&str>,
        limit: usize,
    ) -> Result<Value, String> {
        let mut bound = serde_json::Map::new();
        let mut wheres = every_word(text, &mut bound);
        // `$session` is SurrealDB's own: bound as `$sess`.
        for (field, key, value) in [("kind", "kind", kind), ("session", "sess", session)] {
            if let Some(value) = value {
                bound.insert(key.to_owned(), Value::from(value));
                wheres.push(format!("{field} = ${key}"));
            }
        }
        // Fetched past the limit: the same text kept once comes out after,
        // and the limit is of the texts left.
        bound.insert(
            "most".to_owned(),
            Value::from(limit.saturating_mul(20).min(20_000)),
        );
        let filter = if wheres.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", wheres.join(" AND "))
        };
        let found = self
            .ask(
                &format!(
                    "SELECT session, entry AS id, kind, text, pane, status, took_ms, at FROM typed {filter} ORDER BY at DESC LIMIT $most TIMEOUT {ASKED_WITHIN}"
                ),
                Value::Object(bound),
            )?
            .into_iter()
            .next()
            .unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        Ok(Value::Array(
            found
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| seen.insert(row["text"].as_str().unwrap_or_default().to_owned()))
                .take(limit)
                .cloned()
                .collect(),
        ))
    }

    pub(crate) fn write(&self, query: &str, params: Value) {
        let job = Job::Write {
            query: query.to_owned(),
            params,
        };
        if self.jobs.blocking_send(job).is_err() {
            eprintln!("imux store: the database stopped: a write lost");
        }
    }

    /// The tables and indexes, defined when missing.
    fn define(&self) -> Result<(), String> {
        self.query(
            "DEFINE TABLE IF NOT EXISTS event SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS event_at ON event FIELDS at;
             DEFINE TABLE IF NOT EXISTS archive SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS archive_at ON archive FIELDS at;
             DEFINE INDEX IF NOT EXISTS archive_seq ON archive FIELDS seq;
             DEFINE TABLE IF NOT EXISTS dag_run SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS dag_task SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS note SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS typed SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS chat SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS chat_at ON chat FIELDS at;
             DEFINE INDEX IF NOT EXISTS typed_at ON typed FIELDS at;
             DEFINE TABLE IF NOT EXISTS metric SCHEMALESS;
             DEFINE FIELD IF NOT EXISTS at ON metric DEFAULT time::now();
             DEFINE INDEX IF NOT EXISTS metric_at ON metric FIELDS at;
             DEFINE TABLE IF NOT EXISTS span SCHEMALESS;
             DEFINE INDEX IF NOT EXISTS span_at ON span FIELDS at_us;
             DEFINE INDEX IF NOT EXISTS span_node ON span FIELDS node, at_us;
             DEFINE TABLE IF NOT EXISTS perf_node SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS perf_calls TYPE RELATION FROM perf_node TO perf_node;",
            Value::Null,
        )?;
        self.query(crate::mesh::TABLES, Value::Null).map(drop)
    }

    /// The last archive row's place, if any (rows from before places,
    /// with none, come first, as the oldest).
    fn last_seq(&self) -> Result<Option<u64>, String> {
        Ok(self
            .query(
                "RETURN math::max(SELECT VALUE seq FROM archive WHERE seq != NONE)",
                Value::Null,
            )?
            .into_iter()
            .next()
            .and_then(|last| last.as_u64()))
    }

    /// How many rows the archive holds.
    pub(crate) fn archive_rows(&self) -> Result<usize, String> {
        self.query("RETURN count(SELECT id FROM archive)", Value::Null)?
            .into_iter()
            .next()
            .and_then(|count| count.as_u64())
            .and_then(|count| usize::try_from(count).ok())
            .ok_or_else(|| "the archive's count: no number".to_owned())
    }

    /// Rows of what pane `pane` wrote, `texts` in order: all written in
    /// one transaction, one round trip, or none.
    /// Each row says its session: a pane's number is the session's own.
    pub(crate) fn add_rows(
        &self,
        session: &str,
        pane: u32,
        title: &str,
        texts: &[&str],
    ) -> Result<(), String> {
        if texts.is_empty() {
            return Ok(());
        }
        let first = self.next_seq.load(std::sync::atomic::Ordering::Relaxed);
        let rows: Vec<Value> = (first..)
            .zip(texts)
            .map(|(seq, text)| json!({ "seq": seq, "pane": pane, "title": title, "text": text }))
            .collect();
        self.query(
            "BEGIN TRANSACTION;
             FOR $row IN $rows {
                 CREATE archive CONTENT { seq: $row.seq, session: $sess, pane: $row.pane, title: $row.title, text: $row.text, at: time::now() } RETURN NONE;
             };
             COMMIT TRANSACTION;",
            json!({ "rows": rows, "sess": session }),
        )?;
        // Taken only once written: a failed batch leaves no gap.
        self.next_seq.store(
            first + texts.len() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(())
    }

    /// A plan's run as a graph, in one transaction (never half of one):
    /// the run, its `tasks` (`{task, command, node, needs}`), `needs`
    /// edges and `pipes` (`{from, to, from_end, to_end}`) edges.
    pub(crate) fn add_run(
        &self,
        run: &Value,
        plan: &Value,
        tasks: &[Value],
        pipes: &[Value],
    ) -> Result<(), String> {
        self.query(
            "BEGIN TRANSACTION;
             CREATE type::record('dag_run', $run) CONTENT { plan: $plan, state: 'running', began: time::now() } RETURN NONE;
             FOR $task IN $tasks {
                 CREATE type::record('dag_task', [$run, $task.task]) CONTENT { run: type::record('dag_run', $run), task: $task.task, command: $task.command, node: $task.node, state: 'waiting' } RETURN NONE;
             };
             FOR $task IN $tasks {
                 FOR $need IN $task.needs {
                     RELATE (type::record('dag_task', [$run, $task.task]))->needs->(type::record('dag_task', [$run, $need])) RETURN NONE;
                 };
             };
             FOR $pipe IN $pipes {
                 RELATE (type::record('dag_task', [$run, $pipe.from]))->pipe->(type::record('dag_task', [$run, $pipe.to])) CONTENT { from: $pipe.from_end, to: $pipe.to_end } RETURN NONE;
             };
             COMMIT TRANSACTION;",
            json!({ "run": run, "plan": plan, "tasks": tasks, "pipes": pipes }),
        )
        .map(drop)
    }

    /// A session's `spans` kept (each with its parent, node and path), and
    /// the architecture's graph grown by them: each node a `perf_node`,
    /// each parent's node to its child's a `perf_calls` edge counting the
    /// calls and their time (`edges`: `{ from, to, count, took_us }`).
    /// Their old are taken away by the clock, as every kept table's.
    pub(crate) fn add_spans(
        &self,
        session: &str,
        spans: &[Value],
        edges: &[Value],
    ) -> Result<(), String> {
        let nodes: std::collections::BTreeSet<&str> = spans
            .iter()
            .filter_map(|span| span["node"].as_str())
            .collect();
        self.query(
            "BEGIN TRANSACTION;
             INSERT INTO span (SELECT *, $of AS session FROM $spans) RETURN NONE;
             FOR $node IN $nodes {
                 UPSERT type::record('perf_node', $node) MERGE { name: $node, seen: time::now() } RETURN NONE;
             };
             FOR $edge IN $edges {
                 LET $id = type::record('perf_calls', [$edge.from, $edge.to]);
                 IF record::exists($id) {
                     UPDATE $id SET count += $edge.count, took_us += $edge.took_us, seen = time::now() RETURN NONE;
                 } ELSE {
                     RELATE (type::record('perf_node', $edge.from))->perf_calls->(type::record('perf_node', $edge.to))
                         CONTENT { id: $id, count: $edge.count, took_us: $edge.took_us, seen: time::now() } RETURN NONE;
                 };
             };
             COMMIT TRANSACTION;",
            json!({ "of": session, "spans": spans, "nodes": nodes, "edges": edges }),
        )
        .map(drop)
    }

    /// The archive's `over` oldest rows, dropped (their bytes freed at the
    /// next compaction).
    pub(crate) fn drop_oldest(&self, over: usize) -> Result<(), String> {
        self.query(
            "DELETE (SELECT id, seq FROM archive ORDER BY seq ASC LIMIT $over) RETURN NONE",
            json!({ "over": over }),
        )?;
        self.deleted();
        Ok(())
    }

    /// Told that rows were taken away: their bytes are freed on disk at
    /// the next compaction ([`Database::compact_due`]).
    pub(crate) fn deleted(&self) {
        if let Ok(mut compaction) = self.compaction.lock() {
            compaction.due = true;
        }
    }

    /// The database compacted, if rows were taken away since it last was
    /// (or this run began) and it was not compacted for an hour: what was
    /// taken away freed on disk, so the folder holds about what is kept.
    /// Queued as a write is: done in its turn, nobody waiting.
    pub(crate) fn compact_due(&self) {
        let Ok(mut compaction) = self.compaction.lock() else {
            return;
        };
        if compaction.due
            && compaction
                .last
                .is_none_or(|last| last.elapsed() >= compaction.every)
        {
            compaction.due = false;
            compaction.last = Some(std::time::Instant::now());
            drop(compaction);
            self.write("ALTER SYSTEM COMPACT", Value::Null);
        }
    }
}

impl Drop for Database {
    /// What was queued written before the runtime stops: a store let
    /// go loses no event it was told.
    fn drop(&mut self) {
        let _ = self.query("RETURN NONE", Value::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database in a folder of its own, given to `test`, then taken
    /// away.
    fn with_database(name: &str, test: impl FnOnce(&Path)) {
        let dir = crate::scratch::Scratch::new(name);
        test(dir.path());
    }

    fn texts(database: &Database) -> Value {
        database
            .query(
                "SELECT VALUE text FROM archive ORDER BY seq ASC",
                Value::Null,
            )
            .unwrap_or_default()
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    #[test]
    fn the_archive_drops_its_oldest_rows_by_place_not_by_clock() {
        with_database("drop", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            assert_eq!(database.last_seq(), Ok(None));
            // Written at once: one time, maybe, each its own place.
            let rows: Vec<String> = (0..5).map(|n| format!("row {n}\n")).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            assert_eq!(database.add_rows("s", 1, "t", &rows[..2]), Ok(()));
            assert_eq!(database.add_rows("s", 1, "t", &rows[2..]), Ok(()));
            assert_eq!(database.archive_rows(), Ok(5));
            assert_eq!(database.drop_oldest(2), Ok(()));
            assert_eq!(database.archive_rows(), Ok(3));
            assert_eq!(texts(&database), json!(["row 2\n", "row 3\n", "row 4\n"]));
            // What a database opened again goes on after.
            assert_eq!(database.last_seq(), Ok(Some(4)));
        });
    }

    #[test]
    fn the_input_history_is_kept_by_entry_its_end_filled_in_and_searched() {
        with_database("typed", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let entry = |id: u64, kind: &str, text: &str, at: u64, status: Value| json!({ "id": id, "kind": kind, "text": text, "pane": 1, "status": status, "took_ms": null, "at_ms": at });
            let keep = |session: &str, entry: &Value| {
                let (query, params) = typed_row(&json!(session), entry);
                database.write(query, params);
            };
            keep("s", &entry(1, "command", "make test", 1_000, Value::Null));
            keep("s", &entry(2, "paste", "cargo build", 2_000, Value::Null));
            keep("t", &entry(1, "command", "make test", 3_000, Value::Null));
            // Its end: the same row.
            keep("s", &entry(1, "command", "make test", 1_000, json!(2)));
            let found = database.typed("MAKE", None, Some("s"), 10);
            let found = found.unwrap_or_else(|err| panic!("typed: {err}"));
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(found[0]["status"], 2);
            let all = database.typed("", None, None, 10).unwrap_or_default();
            // make test once (the newest, t's), cargo build.
            assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
            assert_eq!(all[0]["session"], "t");
            let pastes = database
                .typed("", Some("paste"), None, 10)
                .unwrap_or_default();
            assert_eq!(pastes[0]["text"], "cargo build");
            // The session run again: its numbers start over, its rows
            // are new ones, the first run's kept.
            keep("s", &entry(1, "command", "ls -la", 9_000, Value::Null));
            let found = database
                .typed("make", None, Some("s"), 10)
                .unwrap_or_default();
            assert_eq!(
                found.as_array().map(Vec::len),
                Some(1),
                "the first run's: {found}"
            );
            // The limit is of the texts left once each is kept once.
            for n in 0..9 {
                keep("u", &entry(n + 1, "command", "ls", 10_000 + n, Value::Null));
            }
            let two = database.typed("", None, Some("u"), 2).unwrap_or_default();
            assert_eq!(two.as_array().map(Vec::len), Some(1), "only ls in u: {two}");
            let two = database.typed("", None, None, 2).unwrap_or_default();
            assert_eq!(two.as_array().map(Vec::len), Some(2), "{two}");
        });
    }

    #[test]
    fn notes_are_kept_written_over_found_and_taken_away() {
        with_database("notes", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let keep = |saved: bool, note: &Value| {
                let (query, params) = note_row(saved, note);
                database.write(query, params);
            };
            keep(
                true,
                &json!({ "id": "1", "title": "Deploy", "text": "Deploy\nssh prod", "at_ms": 1000 }),
            );
            keep(
                true,
                &json!({ "id": "2", "title": "Groceries", "text": "Groceries\nmilk", "at_ms": 2000 }),
            );
            keep(
                true,
                &json!({ "id": "1", "title": "Deploy", "text": "Deploy\nssh staging", "at_ms": 3000 }),
            );
            let found = database.notes("STAGING", 10).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(found[0]["id"], "1");
            assert_eq!(database.notes("prod", 10).unwrap_or_default(), json!([]));
            keep(false, &json!({ "id": "2" }));
            let all = database.notes("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
            // Taken away while no store ran: gone once every note there
            // is is told.
            keep(
                true,
                &json!({ "id": "3", "title": "Plans", "text": "Plans", "at_ms": 4000 }),
            );
            let (query, params) = notes_only(&json!({ "ids": ["3"] }));
            database.write(query, params);
            let all = database.notes("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
            assert_eq!(all[0]["id"], "3");
        });
    }

    #[test]
    fn a_message_from_the_mesh_is_kept_under_its_peer_and_its_time_bounded() {
        let said = json!({ "id": "k1-1", "from": "k1", "text": "hi", "at_ms": u64::MAX });
        let kept = chat_message(&said, Some("peerA"), 1_000);
        assert_eq!(kept["id"], "peerA:k1-1");
        assert_eq!(kept["from"], "peerA:k1");
        assert_eq!(kept["at_ms"], 61_000);
        let here = chat_message(&json!({ "id": "k1-2", "from": "k1" }), None, 5_000);
        assert_eq!(here["id"], "k1-2");
        assert_eq!(here["at_ms"], 5_000, "the time it came");
    }

    #[test]
    fn chat_messages_are_kept_once_and_found() {
        with_database("chat", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let say = |id: &str, text: &str, at_ms: u64| {
                let (query, params) = chat_row(&json!({
                    "id": id, "from": "k1", "name": "ann", "text": text,
                    "me": false, "to": null, "agent": false, "at_ms": at_ms,
                }));
                database.write(query, params);
            };
            say("k1-1000-1", "deploying to staging", 1000);
            say("k1-2000-2", "@bob lunch?", 2000);
            // Heard again (over the mesh and here): kept once.
            say("k1-2000-2", "@bob lunch?", 2000);
            let all = database.chat("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
            assert_eq!(all[0]["text"], "@bob lunch?");
            let found = database.chat("STAGING", 10).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(found[0]["id"], "k1-1000-1");
        });
    }

    #[test]
    fn a_run_is_kept_as_a_graph_whole() {
        with_database("graph", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let tasks = [
                json!({ "task": "a", "command": "make", "node": null, "needs": [] }),
                json!({ "task": "b", "command": "test", "node": null, "needs": ["a"] }),
            ];
            let pipes =
                [json!({ "from": "a", "to": "b", "from_end": "a.output", "to_end": "b.input" })];
            assert_eq!(
                database.add_run(&json!("r1"), &json!("plan"), &tasks, &pipes),
                Ok(())
            );
            let found = database
                .query(
                    "SELECT VALUE ->needs->dag_task.task FROM type::record('dag_task', ['r1', 'b']);
                     SELECT VALUE ->pipe->dag_task.task FROM type::record('dag_task', ['r1', 'a']);",
                    Value::Null,
                )
                .unwrap_or_default();
            assert_eq!(found, [json!([["a"]]), json!([["b"]])]);
        });
    }

    #[test]
    fn spans_are_kept_and_grow_the_architecture_s_graph() {
        with_database("spans", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let span = |id: u64, node: &str, parent: Option<&str>, at: u64| json!({ "sid": id, "node": node, "parent_node": parent, "path": node, "at_us": at, "took_us": 10 });
            let edge =
                json!([{ "from": "imux.draw", "to": "ctm.render", "count": 1, "took_us": 10 }]);
            let first = [
                span(1, "imux.draw", None, 100),
                span(2, "ctm.render", Some("imux.draw"), 101),
            ];
            assert_eq!(
                database.add_spans("s", &first, edge.as_array().map_or(&[][..], Vec::as_slice),),
                Ok(())
            );
            // Again: the same edge counts twice.
            let again = [span(3, "ctm.render", Some("imux.draw"), 200)];
            assert_eq!(
                database.add_spans("s", &again, edge.as_array().map_or(&[][..], Vec::as_slice),),
                Ok(())
            );
            let found = database
                .query(
                    "SELECT VALUE sid FROM span ORDER BY at_us;
                     SELECT VALUE ->perf_calls->perf_node.name FROM type::record('perf_node', 'imux.draw');
                     SELECT VALUE count FROM type::record('perf_calls', ['imux.draw', 'ctm.render']);
                     SELECT VALUE session FROM span LIMIT 1;",
                    Value::Null,
                )
                .unwrap_or_else(|err| panic!("{err}"));
            assert_eq!(found.len(), 4, "{found:?}");
            assert_eq!(found[0].as_array().map(Vec::len), Some(3), "{found:?}");
            assert_eq!(found[1], json!([["ctm.render"]]), "{found:?}");
            assert_eq!(found[2], json!([2]), "{found:?}");
            assert_eq!(found[3], json!(["s"]), "{found:?}");
        });
    }

    /// The bytes of the files under `dir`.
    fn size_on_disk(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| match entry.file_type() {
                Ok(kind) if kind.is_dir() => size_on_disk(&entry.path()),
                _ => entry.metadata().map_or(0, |meta| meta.len()),
            })
            .sum()
    }

    #[test]
    fn the_archive_capped_and_filled_again_stays_near_its_cap_on_disk() {
        with_database("compact", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            // As the store does, its turns an hour apart made none apart.
            if let Ok(mut compaction) = database.compaction.lock() {
                compaction.every = std::time::Duration::ZERO;
            }
            let chunk = "x".repeat(8 * 1024 - 1) + "\n";
            let cap = 750;
            let rows: Vec<&str> = std::iter::repeat_n(chunk.as_str(), 50).collect();
            let live = (cap * chunk.len()) as u64;
            for _ in 0..8 {
                for _ in 0..cap / rows.len() {
                    assert_eq!(database.add_rows("s", 1, "t", &rows), Ok(()));
                }
                let over = database
                    .archive_rows()
                    .unwrap_or_default()
                    .saturating_sub(cap);
                assert_eq!(database.drop_oldest(over), Ok(()));
                database.compact_due();
            }
            // What was queued done.
            assert!(database.query("RETURN NONE", Value::Null).is_ok());
            assert_eq!(database.archive_rows(), Ok(cap));
            let size = size_on_disk(dir);
            assert!(
                size < 4 * live,
                "{size} bytes on disk for {live} kept: what was dropped is still there"
            );
        });
    }

    #[test]
    fn a_compaction_is_due_once_rows_were_taken_away_and_not_too_often() {
        with_database("due", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let due = |database: &Database| {
                database
                    .compaction
                    .lock()
                    .is_ok_and(|compaction| compaction.due)
            };
            // What a run before took away, compacted at the first turn.
            assert!(due(&database));
            database.compact_due();
            assert!(!due(&database));
            // Taken away again: due, but not within the hour.
            assert_eq!(database.drop_oldest(1), Ok(()));
            assert!(due(&database));
            database.compact_due();
            assert!(due(&database), "an hour has not passed");
        });
    }

    #[test]
    fn a_query_asked_stops_past_its_time_and_holds_no_other() {
        with_database("timeout", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let began = std::time::Instant::now();
            let stopped = database.query_within(
                "SLEEP 5s; RETURN 1",
                Value::Null,
                Some(std::time::Duration::from_millis(200)),
            );
            assert!(stopped.is_err(), "{stopped:?}");
            assert_eq!(database.query("RETURN 2", Value::Null), Ok(vec![json!(2)]));
            assert!(began.elapsed() < std::time::Duration::from_secs(3));
            // The statements a caller asks for are timed by SurrealDB too.
            assert!(ASKED_WITHIN.ends_with('s'));
        });
    }

    #[test]
    fn a_search_of_many_words_is_one_test_and_answers() {
        with_database("words", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            let many: Vec<String> = (0..200).map(|n| format!("w{n}")).collect();
            // Every word bound, none dropped: still one expression.
            let found = database.query(
                &format!("SELECT * FROM note WHERE {HOLDS_EVERY_WORD}"),
                json!({ "words": many }),
            );
            assert_eq!(found, Ok(vec![json!([])]));
            let text = many[..130].join(" ");
            assert_eq!(database.notes(&text, 5), Ok(json!([])));
            assert_eq!(database.chat(&text, 5), Ok(json!([])));
            assert_eq!(database.typed(&text, None, None, 5), Ok(json!([])));
            assert_eq!(words(&text).len(), MOST_WORDS);
            // Every word, any case: found.
            let (query, params) = note_row(
                true,
                &json!({ "id": "1", "title": "t", "text": "Deploy to Staging", "at_ms": 1 }),
            );
            database.write(query, params);
            let found = database.notes("staging DEPLOY", 5).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(database.notes("staging prod", 5), Ok(json!([])));
        });
    }

    #[test]
    fn a_run_heard_of_late_is_kept_as_its_state_comes() {
        with_database("upsert", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            database.write(
                "UPSERT type::record('dag_run', $run) MERGE { state: $state }",
                json!({ "run": "r1", "state": "done" }),
            );
            let state = database
                .query(
                    "SELECT VALUE state FROM type::record('dag_run', 'r1')",
                    Value::Null,
                )
                .unwrap_or_default();
            assert_eq!(state, [json!(["done"])]);
        });
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test -p imux store --release -- --ignored --nocapture
    /// search_costs`: what a search of a full archive costs, each way.
    #[test]
    #[ignore = "a benchmark"]
    fn search_costs() {
        let scratch = crate::scratch::Scratch::new("bench");
        let dir = scratch.path();
        let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
        let line = "INFO 2026-12-05 request served path=/api/items status=200 took=12ms\n";
        let chunk = line.repeat(8 * 1024 / line.len());
        let rows: Vec<String> = (0..5000)
            .map(|n| format!("{chunk}build {n} done\n"))
            .collect();
        let began = std::time::Instant::now();
        for batch in rows.chunks(100) {
            let batch: Vec<&str> = batch.iter().map(String::as_str).collect();
            database
                .add_rows("s", 1, "t", &batch)
                .unwrap_or_else(|err| panic!("{err}"));
        }
        println!("filled 5000 rows in {:?}", began.elapsed());
        database
            .query(
                "UPDATE archive SET lower = string::lowercase(text)",
                Value::Null,
            )
            .unwrap_or_else(|err| panic!("{err}"));
        for (name, query) in [
            (
                "lowercase each row",
                "SELECT pane, seq FROM archive WHERE string::contains(string::lowercase(text), $w) ORDER BY seq DESC LIMIT 5",
            ),
            (
                "lower kept",
                "SELECT pane, seq FROM archive WHERE string::contains(lower, $w) ORDER BY seq DESC LIMIT 5",
            ),
            (
                "page by seq",
                "SELECT pane, seq, text FROM archive WHERE seq >= $from ORDER BY seq DESC",
            ),
        ] {
            for word in ["build 4999", "build 10 "] {
                let began = std::time::Instant::now();
                let found = if name == "page by seq" {
                    // Newest first, 500 rows a page, until 5 are found.
                    let mut found = 0;
                    let mut top = 5000u64;
                    while found < 5 && top > 0 {
                        let from = top.saturating_sub(500);
                        let page = database
                            .query(query, json!({ "from": from }))
                            .unwrap_or_default();
                        let rows = page.into_iter().next().unwrap_or_default();
                        found += rows
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|row| {
                                row["seq"].as_u64().is_some_and(|seq| seq < top)
                                    && row["text"]
                                        .as_str()
                                        .is_some_and(|text| text.to_lowercase().contains(word))
                            })
                            .count();
                        top = from;
                    }
                    found
                } else {
                    database
                        .query(query, json!({ "w": word }))
                        .unwrap_or_default()
                        .into_iter()
                        .next()
                        .and_then(|rows| rows.as_array().map(Vec::len))
                        .unwrap_or_default()
                };
                println!("{name:<20} {word:<12} found {found}: {:?}", began.elapsed());
            }
        }
    }
}
