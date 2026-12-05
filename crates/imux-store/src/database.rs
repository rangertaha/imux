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
    runtime: tokio::runtime::Runtime,
    db: Surreal<Db>,
    /// The next archive row's place: rows are ordered by it, never by
    /// the clock (rows of one batch share a time; "the oldest" by time
    /// would be any of them).
    next_seq: std::sync::atomic::AtomicU64,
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
            let db = Surreal::new::<SurrealKv>(path.display().to_string())
                .await
                .map_err(|err| format!("{}: {err}", path.display()))?;
            db.use_ns("imux")
                .use_db("imux")
                .await
                .map_err(|err| err.to_string())?;
            Ok::<_, String>(db)
        })?;
        let database = Self {
            runtime,
            db,
            next_seq: std::sync::atomic::AtomicU64::new(0),
        };
        database.define()?;
        let last = database.last_seq()?;
        database.next_seq.store(
            last.map_or(0, |last| last + 1),
            std::sync::atomic::Ordering::Relaxed,
        );
        Ok(database)
    }

    /// Runs SurrealQL `query` with `params` bound: its results, as JSON,
    /// a list a statement.
    pub(crate) fn query(&self, query: &str, params: Value) -> Result<Vec<Value>, String> {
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

    /// A write whose result nothing waits on (an event kept, a run's
    /// state): whether it was written, its failure told on stderr.
    pub(crate) fn write(&self, query: &str, params: Value) -> bool {
        match self.query(query, params) {
            Ok(_) => true,
            Err(err) => {
                let what: Vec<&str> = query.split_whitespace().take(2).collect();
                eprintln!("imux-store: {}: {err}", what.join(" "));
                false
            }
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
             DEFINE TABLE IF NOT EXISTS metric SCHEMALESS;
             DEFINE FIELD IF NOT EXISTS at ON metric DEFAULT time::now();
             DEFINE INDEX IF NOT EXISTS metric_at ON metric FIELDS at;",
            Value::Null,
        )
        .map(drop)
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
    pub(crate) fn add_rows(&self, pane: u32, title: &str, texts: &[&str]) -> Result<(), String> {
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
                 CREATE archive CONTENT { seq: $row.seq, pane: $row.pane, title: $row.title, text: $row.text, at: time::now() } RETURN NONE;
             };
             COMMIT TRANSACTION;",
            json!({ "rows": rows }),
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

    /// The archive's `over` oldest rows, dropped.
    pub(crate) fn drop_oldest(&self, over: usize) -> Result<(), String> {
        self.query(
            "DELETE (SELECT id, seq FROM archive ORDER BY seq ASC LIMIT $over) RETURN NONE",
            json!({ "over": over }),
        )
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A database in a folder of its own, given to `test`, then taken
    /// away.
    fn with_database(name: &str, test: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!("imux-store-{name}-{}", std::process::id()));
        test(&dir);
        let _ = std::fs::remove_dir_all(&dir);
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
            assert_eq!(database.add_rows(1, "t", &rows[..2]), Ok(()));
            assert_eq!(database.add_rows(1, "t", &rows[2..]), Ok(()));
            assert_eq!(database.archive_rows(), Ok(5));
            assert_eq!(database.drop_oldest(2), Ok(()));
            assert_eq!(database.archive_rows(), Ok(3));
            assert_eq!(texts(&database), json!(["row 2\n", "row 3\n", "row 4\n"]));
            // What a database opened again goes on after.
            assert_eq!(database.last_seq(), Ok(Some(4)));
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
    fn a_run_heard_of_late_is_kept_as_its_state_comes() {
        with_database("upsert", |dir| {
            let database = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
            assert!(database.write(
                "UPSERT type::record('dag_run', $run) MERGE { state: $state }",
                json!({ "run": "r1", "state": "done" }),
            ));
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
