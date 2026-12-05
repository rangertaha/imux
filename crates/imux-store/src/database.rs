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
        let database = Self { runtime, db };
        database.define()?;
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
             DEFINE TABLE IF NOT EXISTS dag_run SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS dag_task SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS metric SCHEMALESS;
             DEFINE FIELD IF NOT EXISTS at ON metric DEFAULT time::now();
             DEFINE INDEX IF NOT EXISTS metric_at ON metric FIELDS at;",
            Value::Null,
        )
        .map(drop)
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
        self.query(
            "CREATE archive CONTENT { pane: $pane, title: $title, text: $text, at: time::now() } RETURN NONE",
            json!({ "pane": pane, "title": title, "text": text }),
        )
        .map(drop)
    }

    /// The archive's `over` oldest rows, dropped.
    pub(crate) fn drop_oldest(&self, over: usize) -> Result<(), String> {
        self.query(
            "DELETE (SELECT id, at FROM archive ORDER BY at ASC LIMIT $over) RETURN NONE",
            json!({ "over": over }),
        )
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_archive_drops_its_oldest_rows_and_keeps_its_count() {
        let dir = std::env::temp_dir().join(format!("imux-store-db-{}", std::process::id()));
        let database = Database::open(&dir);
        let rows = database.as_ref().map_err(String::clone).map(|database| {
            for n in 0..5 {
                assert_eq!(database.add_row(1, "t", &format!("row {n}\n")), Ok(()));
                // Each its own time, for the oldest to be the first.
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(database.archive_rows(), Ok(5));
            assert_eq!(database.drop_oldest(2), Ok(()));
            let left = database
                .query(
                    "SELECT VALUE text FROM archive ORDER BY at ASC",
                    Value::Null,
                )
                .unwrap_or_default();
            (database.archive_rows(), left)
        });
        drop(database);
        let _ = std::fs::remove_dir_all(&dir);
        let (count, left) = rows.unwrap_or_else(|err| panic!("open: {err}"));
        assert_eq!(count, Ok(3));
        assert_eq!(left, [json!(["row 2\n", "row 3\n", "row 4\n"])]);
    }
}
