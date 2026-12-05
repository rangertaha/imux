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

    /// A row of what pane `pane` wrote.
    pub(crate) fn add_row(&self, pane: u32, title: &str, text: &str) -> Result<(), String> {
        let seq = self.next_seq.load(std::sync::atomic::Ordering::Relaxed);
        self.query(
            "CREATE archive CONTENT { seq: $seq, pane: $pane, title: $title, text: $text, at: time::now() } RETURN NONE",
            json!({ "seq": seq, "pane": pane, "title": title, "text": text }),
        )?;
        // Taken only once written: a failed row leaves no gap.
        self.next_seq
            .store(seq + 1, std::sync::atomic::Ordering::Relaxed);
        Ok(())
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
            for n in 0..5 {
                assert_eq!(database.add_row(1, "t", &format!("row {n}\n")), Ok(()));
            }
            assert_eq!(database.archive_rows(), Ok(5));
            assert_eq!(database.drop_oldest(2), Ok(()));
            assert_eq!(database.archive_rows(), Ok(3));
            assert_eq!(texts(&database), json!(["row 2\n", "row 3\n", "row 4\n"]));
            // What a database opened again goes on after.
            assert_eq!(database.last_seq(), Ok(Some(4)));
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
