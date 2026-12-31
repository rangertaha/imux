//! The store's database, the one way to it: SQLite, its tables `SeaORM`
//! entities (`entity.rs`). Every query and write goes through here, so
//! that no failure is dropped unseen (a write that fails is told on
//! stderr, and its caller told too), and the archive's rows are added and
//! dropped by tested calls.
//!
//! One connection, one task: a write is queued and nobody waits for it
//! (an event kept costs the store's thread no round trip), and a query
//! waits only for what was queued before it, so it reads every write made
//! before it was asked.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use sea_orm::sea_query::{Expr, Index, OnConflict};
use sea_orm::{
    ActiveValue::{NotSet, Set},
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Schema, TransactionTrait,
};
use serde_json::{Value, json};

pub(crate) use imux_state::state::Kind;

use crate::entity::{
    archive, chat, dag_need, dag_pipe, dag_run, dag_task, event, fdc3_channel, file_chunk,
    fleet_inventory, mesh_config, mesh_door, mesh_key, mesh_peer, mesh_trust, metric, note,
    perf_call, perf_node, span, typed,
};

/// The database's file, in the folder it is given.
pub(crate) const FILE: &str = "store.sqlite3";

/// The file held while a store has the database open: one store opens it
/// at a time (another session's waits, `open_waiting`).
pub(crate) const LOCK: &str = "store.lock";

/// How long a query a caller asks for may run: one asked of a database
/// grown large (a day of spans) fails, rather than holding the store,
/// and every other call, for minutes.
pub(crate) const ASKED_TIMEOUT: Duration = Duration::from_secs(10);

/// The most writes queued: a store that falls this far behind waits
/// for the database, never holds more.
const MOST_QUEUED: usize = 4096;

/// The least time between two compactions (`PRAGMA incremental_vacuum`):
/// rows are taken away often (the archive's oldest at each write past its
/// cap), and a compaction moves the database's pages.
const COMPACT_EVERY: Duration = Duration::from_secs(3600);

/// The fields of a metrics sample `store.metrics` answers with.
const METRIC_FIELDS: [&str; 10] = [
    "fps",
    "frames",
    "draw_us",
    "input_to_frame_us",
    "bytes_in",
    "bytes_out",
    "messages",
    "clients",
    "rss_kb",
    "cpu_ms",
];

/// The most rows one `INSERT` carries: SQLite's bound values are capped
/// (32766), and a span has eleven.
const ROWS_A_STATEMENT: usize = 1000;

/// The most words a search tests: past them, the rest of a text is not
/// searched for (as `imux search` reads its queries).
pub(crate) const MOST_WORDS: usize = 64;

/// A job of the database's task: it runs on the connection, in turn.
type Job = Box<dyn FnOnce(Conn) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>;

/// The connection, and the deadline the query running on it is held to
/// (milliseconds since 1970; 0 for none), read by SQLite's progress
/// handler, which interrupts it once past.
#[derive(Clone)]
pub(crate) struct Conn {
    pub(crate) db: DatabaseConnection,
    deadline: Arc<AtomicU64>,
}

/// SQLite, its one connection, and the runtime it runs on.
pub(crate) struct Database {
    /// Held for the database's task, which runs on it, and stopped
    /// with the store.
    _runtime: tokio::runtime::Runtime,
    jobs: tokio::sync::mpsc::Sender<Job>,
    /// The next archive row's place: rows are ordered by it, never by
    /// the clock (rows of one batch share a time; "the oldest" by time
    /// would be any of them).
    next_seq: AtomicU64,
    /// When the database is next compacted: see [`Database::compact_due`].
    compaction: std::sync::Mutex<Compaction>,
    /// Held locked while it is open: see [`LOCK`].
    _lock: std::fs::File,
}

/// SQLite keeps a deleted row's pages in its file, free for its next
/// rows, until it is compacted: rows taken away and nothing compacted,
/// the file never shrinks, whatever the caps.
#[derive(Debug)]
struct Compaction {
    /// Rows taken away since the last compaction (or this run began: what
    /// a run before took away is compacted at the first turn).
    due: bool,
    /// When it was last compacted, this run.
    last: Option<std::time::Instant>,
    /// The least time between two compactions.
    every: Duration,
}

/// Milliseconds since 1970, by this clock.
fn now_ms() -> u64 {
    u64::try_from(Utc::now().timestamp_millis()).unwrap_or(0)
}

/// A time as the store says it: RFC 3339, in UTC.
pub(crate) fn said(at: DateTime<Utc>) -> Value {
    Value::from(at.to_rfc3339_opts(SecondsFormat::AutoSi, true))
}

/// `value`, unless it is null.
fn given(value: &Value) -> Option<Value> {
    (!value.is_null()).then(|| value.clone())
}

/// A number given as JSON, as SQLite keeps it.
fn whole(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_u64().map(|n| i64::try_from(n).unwrap_or(i64::MAX)))
        .unwrap_or(0)
}

/// `at_ms` (milliseconds since 1970) as a time; now when it is none.
fn at_ms(value: &Value) -> DateTime<Utc> {
    value
        .as_i64()
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or_else(Utc::now)
}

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

/// The condition that column `lower` (a text lowercased as Rust does it)
/// holds every one of `words`: each its own bound value, never written
/// into the query.
pub(crate) fn holds_every_word(lower: impl ColumnTrait, words: &[String]) -> Condition {
    words.iter().fold(Condition::all(), |all, word| {
        all.add(Expr::cust_with_values(
            format!("instr(\"{}\", ?) > 0", lower.as_str()),
            [word.clone()],
        ))
    })
}

/// `text` (`90s`, `10m`, `2h`, `1d`; a number alone is seconds) as a
/// duration.
pub(crate) fn duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (number, unit) = text
        .find(|c: char| !c.is_ascii_digit())
        .map_or((text, "s"), |at| text.split_at(at));
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text:?} is no duration: 90s, 10m, 2h, 1d"))?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return Err(format!("{text:?} is no duration: 90s, 10m, 2h, 1d")),
    };
    Ok(Duration::from_secs(number.saturating_mul(seconds)))
}

/// The rows `query` (SQL, its `?` bound to `values` in order) answers,
/// as JSON objects: each value as SQLite holds it (an integer, a real,
/// text, null; bytes as hex), computed columns too.
/// Whether `query` is at most one statement: no `;` outside its quoted
/// text, names and comments, as SQLite reads them (`'…'`, `"…"`, `` `…` ``,
/// `[…]`, `-- …` and `/* … */`).
fn one_statement(query: &str) -> bool {
    let mut chars = query.chars().peekable();
    while let Some(c) = chars.next() {
        let end = match c {
            ';' => return false,
            '\'' | '"' | '`' => Some(c),
            '[' => Some(']'),
            '-' if chars.peek() == Some(&'-') => Some('\n'),
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut star = false;
                let mut closed = false;
                for c in chars.by_ref() {
                    if star && c == '/' {
                        closed = true;
                        break;
                    }
                    star = c == '*';
                }
                // Never closed, it would hide what is put after the
                // query (its row limit): refused.
                if !closed {
                    return false;
                }
                None
            }
            _ => None,
        };
        // A doubled quote inside is the quote itself, read as two texts
        // one after the other: the same.
        if let Some(end) = end {
            for c in chars.by_ref() {
                if c == end {
                    break;
                }
            }
        }
    }
    true
}

pub(crate) async fn rows(
    db: &DatabaseConnection,
    query: &str,
    values: &[Value],
) -> Result<Vec<Value>, DbErr> {
    rows_within(db, query, values, usize::MAX).await
}

/// [`rows`], an error once they come to more than `most` bytes: read a
/// row at a time, so never more than that is held.
async fn rows_within(
    db: &DatabaseConnection,
    query: &str,
    values: &[Value],
    most: usize,
) -> Result<Vec<Value>, DbErr> {
    use futures::TryStreamExt as _;
    use sqlx::{Column as _, Row as _, TypeInfo as _, ValueRef as _};
    // The query is the caller's: a store method's own, or an admin's (`store.query`).
    let mut statement = sqlx::query(sqlx::AssertSqlSafe(query.to_owned()));
    for value in values {
        statement = match value {
            Value::Null => statement.bind(None::<String>),
            Value::Bool(yes) => statement.bind(*yes),
            Value::Number(n) => match n.as_i64() {
                Some(n) => statement.bind(n),
                None => statement.bind(n.as_f64()),
            },
            Value::String(text) => statement.bind(text.clone()),
            other => statement.bind(other.to_string()),
        };
    }
    let mut coming = statement.fetch(db.get_sqlite_connection_pool());
    let value = |row: &sqlx::sqlite::SqliteRow, at: usize| -> Value {
        let Ok(raw) = row.try_get_raw(at) else {
            return Value::Null;
        };
        if raw.is_null() {
            return Value::Null;
        }
        match raw.type_info().name() {
            "INTEGER" => row.try_get::<i64, _>(at).map_or(Value::Null, Value::from),
            "REAL" => row.try_get::<f64, _>(at).map_or(Value::Null, Value::from),
            "BLOB" => row.try_get::<Vec<u8>, _>(at).map_or(Value::Null, |bytes| {
                Value::from(bytes.iter().fold(String::new(), |mut hex, byte| {
                    use std::fmt::Write as _;
                    let _ = write!(hex, "{byte:02x}");
                    hex
                }))
            }),
            _ => row
                .try_get::<String, _>(at)
                .map_or(Value::Null, Value::from),
        }
    };
    let mut found = Vec::new();
    let mut held = 0;
    while let Some(row) = coming
        .try_next()
        .await
        .map_err(|err| DbErr::Custom(err.to_string()))?
    {
        let mut named = serde_json::Map::new();
        for (at, column) in row.columns().iter().enumerate() {
            let value = value(&row, at);
            held += column.name().len() + value.as_str().map_or(0, str::len);
            named.insert(column.name().to_owned(), value);
        }
        if held > most {
            return Err(DbErr::Custom(format!(
                "the rows come to more than {} MiB: ask for fewer, or fewer columns",
                most >> 20
            )));
        }
        found.push(Value::Object(named));
    }
    Ok(found)
}

/// A table whose rows are kept for a while, and the clock they are timed
/// by: taken away by [`Database::prune`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kept {
    Event,
    Metric,
    Typed,
    Chat,
    /// Timed in microseconds since 1970, as i3tui times spans.
    Span,
}

/// The job's error said: an interrupted query as having run past its time.
fn told(err: &DbErr, within: Option<Duration>) -> String {
    let said = err.to_string();
    match within {
        Some(within) if said.contains("interrupt") => {
            format!("the query ran over {}s: stopped", within.as_secs())
        }
        _ => said,
    }
}

impl Database {
    /// The database in folder `path`, its tables made when missing.
    /// Refused, saying it is locked, while another store has it open.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        imux_kernel::dirs::private_dir(path).map_err(|err| format!("{}: {err}", path.display()))?;
        // Made when missing, never emptied: only its lock is of use.
        let lock =
            imux_kernel::dirs::private_file(&path.join(LOCK), imux_kernel::dirs::Private::Append)
                .map_err(|err| format!("{}: {err}", path.join(LOCK).display()))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!("{}: locked", path.display()));
            }
            Err(std::fs::TryLockError::Error(err)) => {
                return Err(format!("{}: {err}", path.join(LOCK).display()));
            }
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let deadline = Arc::new(AtomicU64::new(0));
        let file = path.join(FILE);
        let was = Kind::of(&file)?;
        let key = crate::key::key(path, was == Kind::Encrypted)?;
        if was == Kind::Plain {
            runtime.block_on(encrypt(&file, &key))?;
        }
        let conn = runtime.block_on(connect(&file, &key, Arc::clone(&deadline)))?;
        let (jobs, mut queued) = tokio::sync::mpsc::channel::<Job>(MOST_QUEUED);
        let worker = Conn { db: conn, deadline };
        runtime.spawn(async move {
            while let Some(job) = queued.recv().await {
                job(worker.clone()).await;
            }
        });
        let database = Self {
            _runtime: runtime,
            jobs,
            next_seq: AtomicU64::new(0),
            compaction: std::sync::Mutex::new(Compaction {
                due: true,
                last: None,
                every: COMPACT_EVERY,
            }),
            _lock: lock,
        };
        database.run(None, |conn| async move { define(&conn.db).await })?;
        let last = database.last_seq()?;
        database
            .next_seq
            .store(last.map_or(0, |last| last + 1), Ordering::Relaxed);
        Ok(database)
    }

    /// `work` run on the connection once what was queued before it is
    /// done: its answer. Held to `within`, if given: SQLite interrupts it
    /// past then, and it is an error.
    pub(crate) fn run<T, F, Fut>(&self, within: Option<Duration>, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(Conn) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, DbErr>> + Send + 'static,
    {
        let (answer, answered) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move |conn: Conn| {
            Box::pin(async move {
                let deadline = Arc::clone(&conn.deadline);
                if let Some(within) = within {
                    let ms = u64::try_from(within.as_millis()).unwrap_or(u64::MAX);
                    deadline.store(now_ms().saturating_add(ms), Ordering::Relaxed);
                }
                let done = work(conn).await;
                deadline.store(0, Ordering::Relaxed);
                let _ = answer.send(done.map_err(|err| told(&err, within)));
            })
        });
        self.jobs
            .blocking_send(job)
            .map_err(|_| "the database stopped".to_owned())?;
        answered
            .blocking_recv()
            .map_err(|_| "the database stopped".to_owned())?
    }

    /// [`Database::run`] for a caller (a `store.*` or `perf.*` call,
    /// whatever its role): stopped, and an error, past ten seconds, so
    /// that no call holds the store from every other.
    pub(crate) fn ask<T, F, Fut>(&self, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(Conn) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, DbErr>> + Send + 'static,
    {
        self.run(Some(ASKED_TIMEOUT), work)
    }

    /// A write whose result nothing waits on (an event kept, a run's
    /// state): queued, done in its turn, its failure told on stderr as
    /// `what`.
    pub(crate) fn write<F, Fut>(&self, what: &'static str, work: F)
    where
        F: FnOnce(Conn) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), DbErr>> + Send + 'static,
    {
        let job: Job = Box::new(move |conn: Conn| {
            Box::pin(async move {
                if let Err(err) = work(conn).await {
                    imux_kernel::complain!("imux store: {what}: {err}");
                }
            })
        });
        if self.jobs.blocking_send(job).is_err() {
            imux_kernel::complain!("imux store: the database stopped: a write lost");
        }
    }

    /// `query` (SQL, its `?` bound to `params` in order) answered as JSON
    /// rows: one SELECT, read only, whoever asks (`store.query`, for an
    /// admin), held to the time any call is, its first [`QUERY_ROWS`].
    pub(crate) fn query(&self, query: &str, params: &[Value]) -> Result<Vec<Value>, String> {
        // One SELECT (a WITH's too), as a table read from: any other
        // statement, or a second after it, is not SQL there, so a PRAGMA
        // cannot undo the guard below nor a BEGIN leave the store's one
        // connection in a transaction. At most QUERY_ROWS rows. The
        // brackets alone do not hold it to one: a query can close them
        // itself, and every statement given is run, so a `;` outside its
        // text and comments is refused.
        let query = query.trim().trim_end_matches(';');
        // A NUL ends the text SQLite reads, and the driver then prepares
        // what follows it again and again, never moving on: the store's
        // one connection held for good, its deadline never reached.
        if query.contains('\0') {
            return Err("store.query: no NUL character in a query".to_owned());
        }
        if !one_statement(query) {
            return Err("store.query: one SELECT, no ; between statements".to_owned());
        }
        // On lines of their own: a `--` comment ending the query ends
        // with its line, never hiding the limit.
        let query = format!("SELECT * FROM (\n{query}\n) LIMIT {QUERY_ROWS}");
        let params = params.to_vec();
        self.ask(move |conn| async move {
            conn.db.execute_unprepared("PRAGMA query_only = ON").await?;
            let most = imux_kernel::read::MOST_LINE;
            let found = rows_within(&conn.db, &query, &params, most).await;
            conn.db
                .execute_unprepared("PRAGMA query_only = OFF")
                .await?;
            found
        })
    }

    /// Every write queued before this, done.
    pub(crate) fn settled(&self) -> Result<(), String> {
        self.run(None, |_| async { Ok(()) })
    }

    /// Event `topic` of `session` kept.
    pub(crate) fn keep_event(&self, session: &str, topic: &str, data: &Value) {
        let row = event::ActiveModel {
            id: NotSet,
            session: Set(session.to_owned()),
            topic: Set(topic.to_owned()),
            data: Set(data.clone()),
            at: Set(Utc::now()),
        };
        self.write("event", |conn| async move {
            event::Entity::insert(row)
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// A metrics sample of `session` kept.
    pub(crate) fn keep_metric(&self, session: &str, sample: &Value) {
        let row = metric::ActiveModel {
            id: NotSet,
            session: Set(session.to_owned()),
            sample: Set(sample.clone()),
            at: Set(Utc::now()),
        };
        self.write("metric", |conn| async move {
            metric::Entity::insert(row)
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// An input history `entry` of `session` kept: a row by session, time
    /// and number, so that a command's end fills in its row. Its time
    /// with its number: numbers start again with each run of a session of
    /// the same name, and a run never takes an earlier one's rows.
    pub(crate) fn keep_typed(&self, session: &Value, entry: &Value) {
        let text = entry["text"].as_str().unwrap_or_default().to_owned();
        let row = typed::ActiveModel {
            session: Set(session.as_str().unwrap_or_default().to_owned()),
            at_ms: Set(whole(&entry["at_ms"])),
            entry: Set(whole(&entry["id"])),
            kind: Set(entry["kind"].as_str().map(str::to_owned)),
            lower: Set(text.to_lowercase()),
            text: Set(text),
            pane: Set(given(&entry["pane"])),
            status: Set(given(&entry["status"])),
            took_ms: Set(given(&entry["took_ms"])),
            at: Set(at_ms(&entry["at_ms"])),
        };
        self.write("typed", |conn| async move {
            typed::Entity::insert(row)
                .on_conflict(
                    OnConflict::columns([
                        typed::Column::Session,
                        typed::Column::AtMs,
                        typed::Column::Entry,
                    ])
                    .update_columns([
                        typed::Column::Kind,
                        typed::Column::Text,
                        typed::Column::Lower,
                        typed::Column::Pane,
                        typed::Column::Status,
                        typed::Column::TookMs,
                        typed::Column::At,
                    ])
                    .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// A note kept (`saved`), or taken away.
    pub(crate) fn keep_note(&self, saved: bool, note: &Value) {
        let id = note["id"]
            .as_str()
            .map_or_else(|| note["id"].to_string(), str::to_owned);
        if !saved {
            self.write("note", |conn| async move {
                note::Entity::delete_by_id(id)
                    .exec(&conn.db)
                    .await
                    .map(drop)
            });
            return;
        }
        let text = note["text"].as_str().unwrap_or_default().to_owned();
        let title = given(&note["title"]);
        let lower = format!(
            "{}\n{}",
            title.as_ref().and_then(Value::as_str).unwrap_or_default(),
            text
        )
        .to_lowercase();
        let row = note::ActiveModel {
            id: Set(id),
            title: Set(title),
            text: Set(text),
            lower: Set(lower),
            at: Set(at_ms(&note["at_ms"])),
        };
        self.write("note", |conn| async move {
            note::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(note::Column::Id)
                        .update_columns([
                            note::Column::Title,
                            note::Column::Text,
                            note::Column::Lower,
                            note::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// The context channels kept, in place of those kept before (none:
    /// none kept, the config's seeding them again): `{"channels": [{id,
    /// name, colour, description}]}`. One transaction: never half a list.
    pub(crate) fn keep_channels(&self, data: &Value) {
        let rows: Vec<fdc3_channel::ActiveModel> = data["channels"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .take(MOST_CHANNELS)
            .zip(0..)
            .filter_map(|(channel, place)| {
                let text = |key: &str| channel[key].as_str().unwrap_or_default().to_owned();
                let id = text("id");
                (!id.is_empty()).then(|| fdc3_channel::ActiveModel {
                    place: Set(place),
                    id: Set(id),
                    name: Set(text("name")),
                    colour: Set(text("colour")),
                    description: Set(text("description")),
                })
            })
            .collect();
        self.write("fdc3 channels", |conn| async move {
            let txn = conn.db.begin().await?;
            fdc3_channel::Entity::delete_many().exec(&txn).await?;
            if !rows.is_empty() {
                fdc3_channel::Entity::insert_many(rows)
                    .exec_without_returning(&txn)
                    .await?;
            }
            txn.commit().await
        });
    }

    /// The context channels kept, in their order: none when none are.
    pub(crate) fn channels(&self) -> Result<Value, String> {
        let kept = self.ask(|conn| async move {
            fdc3_channel::Entity::find()
                .order_by_asc(fdc3_channel::Column::Place)
                .all(&conn.db)
                .await
        })?;
        Ok(kept
            .into_iter()
            .map(|channel| {
                json!({
                    "id": channel.id, "name": channel.name,
                    "colour": channel.colour, "description": channel.description,
                })
            })
            .collect())
    }

    /// Every note but those `ids` names taken away: one taken away while
    /// no store was running.
    pub(crate) fn notes_only(&self, ids: Vec<String>) {
        self.write("notes", |conn| async move {
            // Bound as one JSON list, not a variable each: SQLite takes
            // 32,766 at most, and a store of more notes than that is kept
            // in step all the same.
            let kept = Value::from(ids).to_string();
            note::Entity::delete_many()
                .filter(sea_orm::sea_query::Expr::cust_with_values(
                    "id NOT IN (SELECT value FROM json_each(?))",
                    [kept],
                ))
                .exec(&conn.db)
                .await
                .map(drop)
        });
    }

    /// A chat message kept, by its id (heard twice, kept once; one from
    /// the mesh under its peer, by [`chat_message`]).
    pub(crate) fn keep_chat(&self, message: &Value) {
        let text = message["text"].as_str().unwrap_or_default().to_owned();
        let row = chat::ActiveModel {
            id: Set(message["id"]
                .as_str()
                .map_or_else(|| message["id"].to_string(), str::to_owned)),
            from: Set(given(&message["from"])),
            name: Set(given(&message["name"])),
            lower: Set(text.to_lowercase()),
            text: Set(text),
            me: Set(message["me"].as_bool().unwrap_or(false)),
            to: Set(given(&message["to"])),
            agent: Set(message["agent"].as_bool().unwrap_or(false)),
            at: Set(at_ms(&message["at_ms"])),
        };
        self.write("chat", |conn| async move {
            chat::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(chat::Column::Id)
                        .update_columns([
                            chat::Column::From,
                            chat::Column::Name,
                            chat::Column::Text,
                            chat::Column::Lower,
                            chat::Column::Me,
                            chat::Column::To,
                            chat::Column::Agent,
                            chat::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// Run `run`'s state, as `dag.run` says it as it ends: kept even when
    /// its start was never heard.
    pub(crate) fn run_state(&self, run: &Value, state: &Value) {
        let row = dag_run::ActiveModel {
            run: Set(run.as_str().map_or_else(|| run.to_string(), str::to_owned)),
            plan: NotSet,
            state: Set(given(state)),
            began: NotSet,
            ended: Set(Some(Utc::now())),
        };
        self.write("dag run", |conn| async move {
            dag_run::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(dag_run::Column::Run)
                        .update_columns([dag_run::Column::State, dag_run::Column::Ended])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// Task `task` of run `run`'s state, as `dag.task` says it.
    pub(crate) fn task_state(&self, data: &Value) {
        let text = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        };
        let row = dag_task::ActiveModel {
            run: Set(text(&data["run"])),
            task: Set(text(&data["task"])),
            command: NotSet,
            node: NotSet,
            state: Set(given(&data["state"])),
            pane: Set(given(&data["pane"])),
            code: Set(given(&data["code"])),
            at: Set(Some(Utc::now())),
        };
        self.write("dag task", |conn| async move {
            dag_task::Entity::insert(row)
                .on_conflict(
                    OnConflict::columns([dag_task::Column::Run, dag_task::Column::Task])
                        .update_columns([
                            dag_task::Column::State,
                            dag_task::Column::Pane,
                            dag_task::Column::Code,
                            dag_task::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// Takes away the rows of `table` older than `kept`.
    pub(crate) fn prune(&self, table: Kept, kept: Duration) {
        let cut = ago(kept);
        self.write("prune", move |conn| async move {
            let db = &conn.db;
            match table {
                Kept::Event => event::Entity::delete_many()
                    .filter(event::Column::At.lt(cut))
                    .exec(db)
                    .await
                    .map(drop),
                Kept::Metric => metric::Entity::delete_many()
                    .filter(metric::Column::At.lt(cut))
                    .exec(db)
                    .await
                    .map(drop),
                Kept::Typed => typed::Entity::delete_many()
                    .filter(typed::Column::At.lt(cut))
                    .exec(db)
                    .await
                    .map(drop),
                Kept::Chat => chat::Entity::delete_many()
                    .filter(chat::Column::At.lt(cut))
                    .exec(db)
                    .await
                    .map(drop),
                Kept::Span => span::Entity::delete_many()
                    .filter(span::Column::AtUs.lt(cut.timestamp_micros()))
                    .exec(db)
                    .await
                    .map(drop),
            }
        });
        // Their pages freed on disk in time, as the archive's are.
        self.deleted();
    }

    /// The notes holding every word of `text` (case ignored, in the
    /// title or anywhere in the text), the newest saved first: at most
    /// `limit`.
    pub(crate) fn notes(&self, text: &str, limit: usize) -> Result<Value, String> {
        let words = words(text);
        let found = self.ask(move |conn| async move {
            note::Entity::find()
                .filter(holds_every_word(note::Column::Lower, &words))
                .order_by_desc(note::Column::At)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|note| json!({ "id": note.id, "title": note.title, "text": note.text, "at": said(note.at) }))
            .collect())
    }

    /// The chat's messages holding every word of `text` (case ignored),
    /// the newest first: at most `limit`.
    /// Those for one person (`/msg`) only when `private`.
    pub(crate) fn chat(&self, text: &str, private: bool, limit: usize) -> Result<Value, String> {
        let words = words(text);
        let found = self.ask(move |conn| async move {
            let mut find =
                chat::Entity::find().filter(holds_every_word(chat::Column::Lower, &words));
            if !private {
                find = find.filter(chat::Column::To.is_null());
            }
            find.order_by_desc(chat::Column::At)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|message| {
                json!({
                    "id": message.id, "from": message.from, "name": message.name,
                    "text": message.text, "me": message.me, "to": message.to,
                    "agent": message.agent, "at": said(message.at),
                })
            })
            .collect())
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
        let mut filter = holds_every_word(typed::Column::Lower, &words(text));
        if let Some(kind) = kind {
            filter = filter.add(typed::Column::Kind.eq(kind));
        }
        if let Some(session) = session {
            filter = filter.add(typed::Column::Session.eq(session));
        }
        // Read a page at a time, newest first, until `limit` texts are
        // found or none are left: the same text kept once, however often
        // it was typed (a command run thousands of times never hides the
        // ones before it). Bounded by what is kept (its days).
        let found = self.ask(move |conn| async move {
            const PAGE: u64 = 2_000;
            let mut seen = std::collections::HashSet::new();
            let mut found = Vec::new();
            let mut from = 0;
            while found.len() < limit {
                let page = typed::Entity::find()
                    .filter(filter.clone())
                    .order_by_desc(typed::Column::At)
                    // Of one millisecond, the one kept last first.
                    .order_by_desc(typed::Column::Entry)
                    .offset(from)
                    .limit(PAGE)
                    .all(&conn.db)
                    .await?;
                let last = (page.len() as u64) < PAGE;
                from += PAGE;
                for row in page {
                    if found.len() < limit && seen.insert(row.text.clone()) {
                        found.push(row);
                    }
                }
                if last {
                    break;
                }
            }
            Ok(found)
        })?;
        Ok(found
            .into_iter()
            .map(|row| {
                json!({
                    "session": row.session, "id": row.entry, "kind": row.kind, "text": row.text,
                    "pane": row.pane, "status": row.status, "took_ms": row.took_ms, "at": said(row.at),
                })
            })
            .collect())
    }

    /// The newest chunks of `session`'s archive holding every one of
    /// `words`: at most `limit`, each `{pane, title, at, text, seq}`.
    pub(crate) fn search(
        &self,
        words: Vec<String>,
        session: &str,
        limit: usize,
    ) -> Result<Vec<Value>, String> {
        let session = session.to_owned();
        let found = self.ask(move |conn| async move {
            archive::Entity::find()
                .filter(holds_every_word(archive::Column::Lower, &words))
                .filter(archive::Column::Session.eq(session))
                .order_by_desc(archive::Column::Seq)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|row| json!({ "pane": row.pane, "title": row.title, "at": said(row.at), "text": row.text, "seq": row.seq }))
            .collect())
    }

    /// `session`'s events whose topic begins with `topic`, the newest
    /// first: at most `limit`.
    pub(crate) fn events(&self, session: &str, topic: &str, limit: usize) -> Result<Value, String> {
        let (session, topic) = (session.to_owned(), topic.to_owned());
        let found = self.ask(move |conn| async move {
            event::Entity::find()
                .filter(event::Column::Session.eq(session))
                .filter(Expr::cust_with_values(
                    "substr(\"topic\", 1, length(?)) = ?",
                    [topic.clone(), topic],
                ))
                .order_by_desc(event::Column::At)
                // Of one millisecond, the one kept last first.
                .order_by_desc(event::Column::Id)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|row| json!({ "topic": row.topic, "data": row.data, "at": said(row.at) }))
            .collect())
    }

    /// `session`'s metrics samples of the last `since`, the newest first:
    /// at most `limit`.
    pub(crate) fn metrics(
        &self,
        session: &str,
        since: Duration,
        limit: usize,
    ) -> Result<Value, String> {
        let session = session.to_owned();
        let from = ago(since);
        let found = self.ask(move |conn| async move {
            metric::Entity::find()
                .filter(metric::Column::Session.eq(session))
                .filter(metric::Column::At.gt(from))
                .order_by_desc(metric::Column::At)
                // Of one millisecond, the one kept last first.
                .order_by_desc(metric::Column::Id)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|row| {
                let mut sample: serde_json::Map<String, Value> = METRIC_FIELDS
                    .iter()
                    .map(|field| ((*field).to_owned(), row.sample[*field].clone()))
                    .collect();
                sample.insert("at".to_owned(), said(row.at));
                Value::Object(sample)
            })
            .collect())
    }

    /// The plans' runs, the newest begun first: at most `limit`.
    pub(crate) fn runs(&self, limit: usize) -> Result<Value, String> {
        let found = self.ask(move |conn| async move {
            dag_run::Entity::find()
                .order_by_desc(dag_run::Column::Began)
                .limit(limit as u64)
                .all(&conn.db)
                .await
        })?;
        Ok(found
            .into_iter()
            .map(|run| {
                json!({
                    "run": run.run, "plan": run.plan, "state": run.state,
                    "began": run.began.map(said), "ended": run.ended.map(said),
                })
            })
            .collect())
    }

    /// Run `run`'s tasks, by name, each with the tasks it needs and those
    /// it pipes to.
    pub(crate) fn run_tasks(&self, run: &str) -> Result<Value, String> {
        let run = run.to_owned();
        let (tasks, needs, pipes) = self.ask(move |conn| async move {
            let tasks = dag_task::Entity::find()
                .filter(dag_task::Column::Run.eq(run.clone()))
                .order_by_asc(dag_task::Column::Task)
                .all(&conn.db)
                .await?;
            let needs = dag_need::Entity::find()
                .filter(dag_need::Column::Run.eq(run.clone()))
                .all(&conn.db)
                .await?;
            let pipes = dag_pipe::Entity::find()
                .filter(dag_pipe::Column::Run.eq(run))
                .all(&conn.db)
                .await?;
            Ok((tasks, needs, pipes))
        })?;
        Ok(tasks
            .into_iter()
            .map(|task| {
                let needs: Vec<&str> = needs
                    .iter()
                    .filter(|need| need.task == task.task)
                    .map(|need| need.need.as_str())
                    .collect();
                let pipes_to: Vec<&str> = pipes
                    .iter()
                    .filter(|pipe| pipe.from_task == task.task)
                    .map(|pipe| pipe.to_task.as_str())
                    .collect();
                json!({
                    "task": task.task, "command": task.command, "node": task.node,
                    "state": task.state, "code": task.code, "needs": needs, "pipes_to": pipes_to,
                })
            })
            .collect())
    }

    /// The last archive row's place, if any.
    fn last_seq(&self) -> Result<Option<u64>, String> {
        let last = self.run(None, |conn| async move {
            archive::Entity::find()
                .order_by_desc(archive::Column::Seq)
                .one(&conn.db)
                .await
        })?;
        Ok(last.and_then(|row| u64::try_from(row.seq).ok()))
    }

    /// How many rows the archive holds.
    pub(crate) fn archive_rows(&self) -> Result<usize, String> {
        use sea_orm::PaginatorTrait as _;
        let count = self.run(None, |conn| async move {
            archive::Entity::find().count(&conn.db).await
        })?;
        usize::try_from(count).map_err(|err| err.to_string())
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
        let first = self.next_seq.load(Ordering::Relaxed);
        let at = Utc::now();
        let rows: Vec<archive::ActiveModel> = (first..)
            .zip(texts)
            .map(|(seq, text)| archive::ActiveModel {
                seq: Set(i64::try_from(seq).unwrap_or(i64::MAX)),
                session: Set(session.to_owned()),
                pane: Set(i64::from(pane)),
                title: Set(title.to_owned()),
                text: Set((*text).to_owned()),
                lower: Set(text.to_lowercase()),
                at: Set(at),
            })
            .collect();
        self.run(None, |conn| async move {
            let txn = conn.db.begin().await?;
            for rows in rows.chunks(ROWS_A_STATEMENT) {
                archive::Entity::insert_many(rows.to_vec())
                    .exec_without_returning(&txn)
                    .await?;
            }
            txn.commit().await
        })?;
        // Taken only once written: a failed batch leaves no gap.
        self.next_seq
            .store(first + texts.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    /// A plan's run as a graph, in one transaction (never half of one):
    /// the run, its `tasks` (`{task, command, node, needs}`), the tasks
    /// each needs and `pipes` (`{from, to, from_end, to_end}`) between
    /// them.
    pub(crate) fn add_run(
        &self,
        run: &Value,
        plan: &Value,
        tasks: &[Value],
        pipes: &[Value],
    ) -> Result<(), String> {
        let text = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        };
        let id = text(run);
        let run = dag_run::ActiveModel {
            run: Set(id.clone()),
            plan: Set(given(plan)),
            state: Set(Some(json!("running"))),
            began: Set(Some(Utc::now())),
            ended: Set(None),
        };
        let mut rows = Vec::new();
        let mut needs = Vec::new();
        for task in tasks {
            let name = text(&task["task"]);
            for need in task["needs"].as_array().into_iter().flatten() {
                needs.push(dag_need::ActiveModel {
                    run: Set(id.clone()),
                    task: Set(name.clone()),
                    need: Set(text(need)),
                });
            }
            rows.push(dag_task::ActiveModel {
                run: Set(id.clone()),
                task: Set(name),
                command: Set(given(&task["command"])),
                node: Set(given(&task["node"])),
                state: Set(Some(json!("waiting"))),
                pane: Set(None),
                code: Set(None),
                at: Set(None),
            });
        }
        let pipes: Vec<dag_pipe::ActiveModel> = pipes
            .iter()
            .map(|pipe| dag_pipe::ActiveModel {
                run: Set(id.clone()),
                from_task: Set(text(&pipe["from"])),
                to_task: Set(text(&pipe["to"])),
                from_end: Set(given(&pipe["from_end"])),
                to_end: Set(given(&pipe["to_end"])),
            })
            .collect();
        self.run(None, |conn| async move {
            let txn = conn.db.begin().await?;
            dag_run::Entity::insert(run)
                .exec_without_returning(&txn)
                .await?;
            for rows in rows.chunks(ROWS_A_STATEMENT) {
                dag_task::Entity::insert_many(rows.to_vec())
                    .exec_without_returning(&txn)
                    .await?;
            }
            // A need named twice is one edge.
            for needs in needs.chunks(ROWS_A_STATEMENT) {
                dag_need::Entity::insert_many(needs.to_vec())
                    .on_conflict(
                        OnConflict::columns([
                            dag_need::Column::Run,
                            dag_need::Column::Task,
                            dag_need::Column::Need,
                        ])
                        .do_nothing()
                        .to_owned(),
                    )
                    .exec_without_returning(&txn)
                    .await?;
            }
            for pipes in pipes.chunks(ROWS_A_STATEMENT) {
                dag_pipe::Entity::insert_many(pipes.to_vec())
                    .on_conflict(
                        OnConflict::columns([
                            dag_pipe::Column::Run,
                            dag_pipe::Column::FromTask,
                            dag_pipe::Column::ToTask,
                        ])
                        .do_nothing()
                        .to_owned(),
                    )
                    .exec_without_returning(&txn)
                    .await?;
            }
            txn.commit().await
        })
    }

    /// A session's `spans` kept (each with its parent, node and path), and
    /// the architecture's graph grown by them: each node a `perf_node`,
    /// each parent's node to its child's a `perf_call` counting the calls
    /// and their time (`edges`: `{ from, to, count, took_us }`).
    /// Their old are taken away by the clock, as every kept table's.
    pub(crate) fn add_spans(
        &self,
        session: &str,
        spans: &[Value],
        edges: &[Value],
    ) -> Result<(), String> {
        let now = Utc::now();
        let nodes: std::collections::BTreeSet<String> = spans
            .iter()
            .filter_map(|span| span["node"].as_str().map(str::to_owned))
            .collect();
        let spans: Vec<span::ActiveModel> = spans
            .iter()
            .filter_map(|span| {
                Some(span::ActiveModel {
                    id: NotSet,
                    session: Set(session.to_owned()),
                    sid: Set(given(&span["sid"])),
                    parent: Set(given(&span["parent"])),
                    node: Set(span["node"].as_str()?.to_owned()),
                    parent_node: Set(span["parent_node"].as_str().map(str::to_owned)),
                    path: Set(given(&span["path"])),
                    detail: Set(given(&span["detail"])),
                    at_us: Set(whole(&span["at_us"])),
                    took_us: Set(whole(&span["took_us"])),
                    thread: Set(given(&span["thread"])),
                })
            })
            .collect();
        let nodes: Vec<perf_node::ActiveModel> = nodes
            .into_iter()
            .map(|name| perf_node::ActiveModel {
                name: Set(name),
                seen: Set(now),
            })
            .collect();
        let edges: Vec<perf_call::ActiveModel> = edges
            .iter()
            .filter_map(|edge| {
                Some(perf_call::ActiveModel {
                    from: Set(edge["from"].as_str()?.to_owned()),
                    to: Set(edge["to"].as_str()?.to_owned()),
                    count: Set(whole(&edge["count"])),
                    took_us: Set(whole(&edge["took_us"])),
                    seen: Set(now),
                })
            })
            .collect();
        self.run(None, |conn| async move {
            let txn = conn.db.begin().await?;
            for spans in spans.chunks(ROWS_A_STATEMENT) {
                span::Entity::insert_many(spans.to_vec())
                    .exec_without_returning(&txn)
                    .await?;
            }
            for nodes in nodes.chunks(ROWS_A_STATEMENT) {
                perf_node::Entity::insert_many(nodes.to_vec())
                    .on_conflict(
                        OnConflict::column(perf_node::Column::Name)
                            .update_column(perf_node::Column::Seen)
                            .to_owned(),
                    )
                    .exec_without_returning(&txn)
                    .await?;
            }
            // Counted on: the same edge seen again adds its calls.
            for edges in edges.chunks(ROWS_A_STATEMENT) {
                perf_call::Entity::insert_many(edges.to_vec())
                    .on_conflict(
                        OnConflict::columns([perf_call::Column::From, perf_call::Column::To])
                            .value(
                                perf_call::Column::Count,
                                Expr::cust("\"count\" + excluded.\"count\""),
                            )
                            .value(
                                perf_call::Column::TookUs,
                                Expr::cust("\"took_us\" + excluded.\"took_us\""),
                            )
                            .update_column(perf_call::Column::Seen)
                            .to_owned(),
                    )
                    .exec_without_returning(&txn)
                    .await?;
            }
            txn.commit().await
        })
    }

    /// The archive's `over` oldest rows, dropped (their pages freed at the
    /// next compaction).
    pub(crate) fn drop_oldest(&self, over: usize) -> Result<(), String> {
        self.run(None, move |conn| async move {
            let last = archive::Entity::find()
                .order_by_asc(archive::Column::Seq)
                .offset(over.saturating_sub(1) as u64)
                .one(&conn.db)
                .await?;
            if let (Some(last), true) = (last, over > 0) {
                archive::Entity::delete_many()
                    .filter(archive::Column::Seq.lte(last.seq))
                    .exec(&conn.db)
                    .await?;
            }
            Ok(())
        })?;
        self.deleted();
        Ok(())
    }

    /// Told that rows were taken away: their pages are freed on disk at
    /// the next compaction ([`Database::compact_due`]).
    pub(crate) fn deleted(&self) {
        if let Ok(mut compaction) = self.compaction.lock() {
            compaction.due = true;
        }
    }

    /// The database compacted, if rows were taken away since it last was
    /// (or this run began) and it was not compacted for an hour: the pages
    /// what was taken away held given back, so the file holds about what
    /// is kept. Queued as a write is: done in its turn, nobody waiting.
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
            self.write("compaction", |conn| async move {
                conn.db
                    .execute_unprepared("PRAGMA incremental_vacuum")
                    .await?;
                conn.db
                    .execute_unprepared("PRAGMA wal_checkpoint(TRUNCATE)")
                    .await
                    .map(drop)
            });
        }
    }

    /// The fleet's inventory kept, and when: none while it was never
    /// changed from imux (or was reset).
    pub(crate) fn fleet(&self) -> Result<Option<(String, DateTime<Utc>)>, String> {
        let row = self.run(None, |conn| async move {
            fleet_inventory::Entity::find_by_id("machine".to_owned())
                .one(&conn.db)
                .await
        })?;
        Ok(row.map(|row| (row.text, row.at)))
    }

    /// The fleet's inventory `text` kept, over what was.
    pub(crate) fn keep_fleet(&self, text: &str) -> Result<(), String> {
        let row = fleet_inventory::ActiveModel {
            id: Set("machine".to_owned()),
            text: Set(text.to_owned()),
            at: Set(Utc::now()),
        };
        self.run(None, |conn| async move {
            fleet_inventory::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(fleet_inventory::Column::Id)
                        .update_columns([
                            fleet_inventory::Column::Text,
                            fleet_inventory::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        })
    }

    /// Where each of `hashes` (hex) was last kept ([`Self::keep_chunks`]):
    /// one place a hash, the newest.
    pub(crate) fn find_chunks(
        &self,
        hashes: Vec<String>,
    ) -> Result<Vec<file_chunk::Model>, String> {
        self.run(None, |conn| async move {
            let mut rows = Vec::new();
            // SQLite's most variables a statement: a batch at a time.
            for batch in hashes.chunks(1000) {
                let found = file_chunk::Entity::find()
                    .filter(file_chunk::Column::Hash.is_in(batch))
                    .order_by_desc(file_chunk::Column::AtMs)
                    .all(&conn.db)
                    .await?;
                rows.extend(found);
            }
            let mut seen = std::collections::HashSet::new();
            Ok(rows
                .into_iter()
                .filter(|row| seen.insert(row.hash.clone()))
                .collect())
        })
    }

    /// File `path`'s chunks `rows` kept, in place of what it had; past
    /// `most` rows in all, the oldest let go.
    pub(crate) fn keep_chunks(
        &self,
        path: String,
        rows: Vec<file_chunk::Model>,
        most: u64,
    ) -> Result<(), String> {
        use sea_orm::PaginatorTrait as _;
        self.run(None, move |conn| async move {
            let txn = conn.db.begin().await?;
            file_chunk::Entity::delete_many()
                .filter(file_chunk::Column::Path.eq(path))
                .exec(&txn)
                .await?;
            // SQLite's most variables a statement: a batch at a time.
            for batch in rows.chunks(1000) {
                let models: Vec<file_chunk::ActiveModel> = batch
                    .iter()
                    .cloned()
                    .map(sea_orm::IntoActiveModel::into_active_model)
                    .collect();
                file_chunk::Entity::insert_many(models)
                    .on_conflict(
                        OnConflict::columns([file_chunk::Column::Hash, file_chunk::Column::Path])
                            .update_columns([
                                file_chunk::Column::Offset,
                                file_chunk::Column::Len,
                                file_chunk::Column::Size,
                                file_chunk::Column::MtimeNs,
                                file_chunk::Column::Inode,
                                file_chunk::Column::AtMs,
                            ])
                            .to_owned(),
                    )
                    .exec_without_returning(&txn)
                    .await?;
            }
            let count = file_chunk::Entity::find().count(&txn).await?;
            if count > most {
                let over = count - most;
                let oldest: Vec<(String, String)> = file_chunk::Entity::find()
                    .select_only()
                    .column(file_chunk::Column::Hash)
                    .column(file_chunk::Column::Path)
                    .order_by_asc(file_chunk::Column::AtMs)
                    .limit(over)
                    .into_tuple()
                    .all(&txn)
                    .await?;
                for (hash, path) in oldest {
                    file_chunk::Entity::delete_by_id((hash, path))
                        .exec(&txn)
                        .await?;
                }
            }
            txn.commit().await
        })
    }

    /// The fleet's inventory forgotten: `fleet.toml` again.
    pub(crate) fn forget_fleet(&self) -> Result<(), String> {
        self.run(None, |conn| async move {
            fleet_inventory::Entity::delete_by_id("machine".to_owned())
                .exec(&conn.db)
                .await
                .map(drop)
        })
    }

    /// The mesh's machine-wide configuration, and when it was kept.
    pub(crate) fn mesh_config(&self) -> Result<Option<mesh_config::Model>, String> {
        self.run(None, |conn| async move {
            mesh_config::Entity::find_by_id("machine".to_owned())
                .one(&conn.db)
                .await
        })
    }

    /// The mesh's machine-wide configuration kept, over what was.
    pub(crate) fn configure_mesh(&self, config: &Value) -> Result<(), String> {
        let row = mesh_config::ActiveModel {
            id: Set("machine".to_owned()),
            config: Set(config.clone()),
            at: Set(Utc::now()),
        };
        self.run(None, |conn| async move {
            mesh_config::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(mesh_config::Column::Id)
                        .update_columns([mesh_config::Column::Config, mesh_config::Column::At])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        })
    }

    /// The peers revoked here and the revocation lists taken.
    pub(crate) fn mesh_trust(&self) -> Result<Option<mesh_trust::Model>, String> {
        self.run(None, |conn| async move {
            mesh_trust::Entity::find_by_id("machine".to_owned())
                .one(&conn.db)
                .await
        })
    }

    /// `revoked`, `revocations` and `handovers` added to what is kept,
    /// never in place of it: what another write knew stays. Read and
    /// written in one transaction.
    pub(crate) fn add_trust(
        &self,
        revoked: Vec<String>,
        revocations: Vec<String>,
        handovers: Vec<String>,
    ) -> Result<(), String> {
        self.run(None, |conn| async move {
            let txn = conn.db.begin().await?;
            let kept = mesh_trust::Entity::find_by_id("machine".to_owned())
                .one(&txn)
                .await?;
            let union = |was: Option<&Value>, added: Vec<String>| {
                let mut all: Vec<Value> =
                    was.and_then(Value::as_array).cloned().unwrap_or_default();
                for item in added {
                    let item = Value::from(item);
                    if !all.contains(&item) {
                        all.push(item);
                    }
                }
                Value::Array(all)
            };
            let row = mesh_trust::ActiveModel {
                id: Set("machine".to_owned()),
                revoked: Set(union(kept.as_ref().map(|kept| &kept.revoked), revoked)),
                revocations: Set(union(
                    kept.as_ref().map(|kept| &kept.revocations),
                    revocations,
                )),
                handovers: Set(Some(union(
                    kept.as_ref().and_then(|kept| kept.handovers.as_ref()),
                    handovers,
                ))),
                at: Set(Utc::now()),
            };
            mesh_trust::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(mesh_trust::Column::Id)
                        .update_columns([
                            mesh_trust::Column::Revoked,
                            mesh_trust::Column::Revocations,
                            mesh_trust::Column::Handovers,
                            mesh_trust::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&txn)
                .await?;
            txn.commit().await
        })
    }

    /// The nodes' word on their peers, of session `of` if given.
    pub(crate) fn mesh_peers(&self, of: Option<String>) -> Result<Vec<mesh_peer::Model>, String> {
        self.ask(move |conn| async move {
            let mut find = mesh_peer::Entity::find();
            if let Some(of) = of {
                find = find.filter(mesh_peer::Column::Session.eq(of));
            }
            find.order_by_asc(mesh_peer::Column::Session)
                .order_by_asc(mesh_peer::Column::Name)
                .all(&conn.db)
                .await
        })
    }

    /// A node's word on peer `row` kept, over its last.
    pub(crate) fn keep_peer(&self, row: mesh_peer::ActiveModel) {
        self.write("mesh peer", |conn| async move {
            mesh_peer::Entity::insert(row)
                .on_conflict(
                    OnConflict::columns([mesh_peer::Column::Session, mesh_peer::Column::Peer])
                        .update_columns([
                            mesh_peer::Column::Name,
                            mesh_peer::Column::Connected,
                            mesh_peer::Column::Addr,
                            mesh_peer::Column::Until,
                            mesh_peer::Column::AtMs,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        });
    }

    /// Everything kept of session `from` is session `to`'s: it was renamed.
    /// Its nodes' doors are not: they are shut as it is.
    pub(crate) fn rename_session(&self, from: &str, to: &str) {
        use sea_orm::{ConnectionTrait as _, Statement};
        let (from, to) = (from.to_owned(), to.to_owned());
        self.write("renamed session", |conn| async move {
            let txn = conn.db.begin().await?;
            for table in ["archive", "event", "metric", "typed", "span"] {
                // An entry kept by both names (ended as the session was
                // renamed) is one.
                txn.execute_raw(Statement::from_sql_and_values(
                    sea_orm::DbBackend::Sqlite,
                    format!("UPDATE OR REPLACE {table} SET session = ? WHERE session = ?"),
                    [to.clone().into(), from.clone().into()],
                ))
                .await?;
            }
            mesh_door::Entity::delete_many()
                .filter(mesh_door::Column::Session.eq(from))
                .exec(&txn)
                .await?;
            txn.commit().await
        });
    }

    /// Session `session`'s nodes' word on their peers forgotten.
    pub(crate) fn forget_peers(&self, session: &str) {
        let session = session.to_owned();
        self.write("mesh peers", |conn| async move {
            mesh_peer::Entity::delete_many()
                .filter(mesh_peer::Column::Session.eq(session))
                .exec(&conn.db)
                .await
                .map(drop)
        });
    }

    /// The mesh's keys, by name.
    pub(crate) fn mesh_keys(&self) -> Result<Vec<mesh_key::Model>, String> {
        self.ask(|conn| async move {
            mesh_key::Entity::find()
                .order_by_asc(mesh_key::Column::Name)
                .all(&conn.db)
                .await
        })
    }

    /// Mesh key `name`, sealed as it was kept.
    pub(crate) fn mesh_key(&self, name: String) -> Result<Option<mesh_key::Model>, String> {
        self.run(None, |conn| async move {
            mesh_key::Entity::find_by_id(name).one(&conn.db).await
        })
    }

    /// Mesh key `row` kept, over the one of its name.
    pub(crate) fn keep_mesh_key(&self, row: mesh_key::ActiveModel) -> Result<(), String> {
        self.run(None, |conn| async move {
            mesh_key::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(mesh_key::Column::Name)
                        .update_columns([
                            mesh_key::Column::Kind,
                            mesh_key::Column::Public,
                            mesh_key::Column::Sealed,
                            mesh_key::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        })
    }

    /// Mesh key `name` forgotten: whether there was one.
    pub(crate) fn forget_mesh_key(&self, name: String) -> Result<bool, String> {
        self.run(None, |conn| async move {
            mesh_key::Entity::delete_by_id(name)
                .exec(&conn.db)
                .await
                .map(|done| done.rows_affected > 0)
        })
    }

    /// The doors, of peer `id` if given.
    pub(crate) fn mesh_doors(&self, id: Option<String>) -> Result<Vec<mesh_door::Model>, String> {
        self.ask(move |conn| async move {
            let mut find = mesh_door::Entity::find();
            if let Some(id) = id {
                find = find.filter(mesh_door::Column::Peer.eq(id));
            }
            find.order_by_asc(mesh_door::Column::Session)
                .all(&conn.db)
                .await
        })
    }

    /// Session `session`'s door at `path` kept as peer `id`'s (`open`),
    /// or taken away.
    pub(crate) fn mesh_door(
        &self,
        session: String,
        path: String,
        id: String,
        open: bool,
    ) -> Result<(), String> {
        self.run(None, move |conn| async move {
            if !open {
                return mesh_door::Entity::delete_many()
                    .filter(mesh_door::Column::Session.eq(session))
                    .filter(mesh_door::Column::Path.eq(path))
                    .exec(&conn.db)
                    .await
                    .map(drop);
            }
            let row = mesh_door::ActiveModel {
                session: Set(session),
                path: Set(path),
                peer: Set(id),
                at: Set(Utc::now()),
            };
            mesh_door::Entity::insert(row)
                .on_conflict(
                    OnConflict::column(mesh_door::Column::Session)
                        .update_columns([
                            mesh_door::Column::Path,
                            mesh_door::Column::Peer,
                            mesh_door::Column::At,
                        ])
                        .to_owned(),
                )
                .exec_without_returning(&conn.db)
                .await
                .map(drop)
        })
    }
}

/// The plain database `file` an older imux left, encrypted with `key` in
/// its place; the plain one kept beside it (`.plain`), the person's to
/// delete. Copied and checked first, then put in place in one step: cut
/// off anywhere, `file` is whole, one or the other.
async fn encrypt(file: &Path, key: &crate::key::Key) -> Result<(), String> {
    use sqlx::{AssertSqlSafe, Connection as _, Row as _, sqlite::SqliteConnectOptions};
    let said = |err: sqlx::Error| format!("{}: encrypting it: {err}", file.display());
    let beside = |end: &str| {
        let mut name = file.as_os_str().to_owned();
        name.push(end);
        std::path::PathBuf::from(name)
    };
    let (next, plain) = (beside(".next"), beside(".plain"));
    // One left half made.
    let _ = std::fs::remove_file(&next);
    // Free to create, as the copy it attaches is a new file.
    let options = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true)
        .busy_timeout(Duration::from_secs(5));
    let mut db = sqlx::SqliteConnection::connect_with(&options)
        .await
        .map_err(said)?;
    let run = async {
        // The log (WAL) written into the file and taken away, which only
        // a connection alone on it may do: "locked", with another. One
        // left beside the encrypted file would be read as its own.
        let mode: String = sqlx::query("PRAGMA main.journal_mode = DELETE")
            .fetch_one(&mut db)
            .await?
            .try_get(0)?;
        if mode != "delete" {
            return Err(sqlx::Error::Protocol("database is locked".to_owned()));
        }
        sqlx::query("ATTACH DATABASE ? AS next KEY ?")
            .bind(next.display().to_string())
            .bind(key.as_str())
            .execute(&mut db)
            .await?;
        for step in [
            "PRAGMA next.auto_vacuum = INCREMENTAL",
            "SELECT sqlcipher_export('next')",
        ] {
            sqlx::query(step).fetch_all(&mut db).await?;
        }
        let tables = sqlx::query("SELECT name FROM main.sqlite_schema WHERE type = 'table'")
            .fetch_all(&mut db)
            .await?;
        for table in tables {
            let table = table.try_get::<String, _>(0)?.replace('"', "\"\"");
            let mut rows = [0_i64; 2];
            for (rows, of) in rows.iter_mut().zip(["main", "next"]) {
                *rows = sqlx::query(AssertSqlSafe(format!(
                    "SELECT count(*) FROM {of}.\"{table}\""
                )))
                .fetch_one(&mut db)
                .await?
                .try_get(0)?;
            }
            if rows[0] != rows[1] {
                return Err(sqlx::Error::Protocol(format!(
                    "{table}: {} rows of {}",
                    rows[1], rows[0]
                )));
            }
        }
        sqlx::query("DETACH DATABASE next").execute(&mut db).await?;
        Ok(())
    };
    let copied: Result<(), sqlx::Error> = run.await;
    db.close().await.map_err(said)?;
    copied.map_err(said)?;
    let moved = std::fs::File::open(&next)
        .and_then(|next| next.sync_all())
        .and_then(|()| match std::fs::remove_file(&plain) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        })
        .and_then(|()| std::fs::hard_link(file, &plain))
        .and_then(|()| std::fs::rename(&next, file));
    moved.map_err(|err| {
        format!(
            "{}: putting the encrypted one in place: {err}",
            file.display()
        )
    })?;
    imux_kernel::complain!(
        "imux store: the database is encrypted now, its key in the system keychain; the old one, still readable, is {}: delete it once you have seen your history",
        plain.display()
    );
    Ok(())
}

/// The one connection to the database file at `file`, made when missing:
/// written ahead (WAL), its free pages given back on asking (incremental
/// vacuum), and interrupted past `deadline`.
async fn connect(
    file: &Path,
    key: &crate::key::Key,
    deadline: Arc<AtomicU64>,
) -> Result<DatabaseConnection, String> {
    use sqlx::sqlite::{
        SqliteAutoVacuum, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    };
    let options = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true)
        .pragma("key", format!("\"{}\"", key.as_str()))
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .auto_vacuum(SqliteAutoVacuum::Incremental)
        .busy_timeout(Duration::from_secs(5));
    let pool = SqlitePoolOptions::new()
        // One: every job in turn, on one connection kept for good (its
        // progress handler with it).
        .min_connections(1)
        .max_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .after_connect(move |conn, _| {
            let deadline = Arc::clone(&deadline);
            Box::pin(async move {
                conn.lock_handle()
                    .await?
                    .set_progress_handler(10_000, move || {
                        let at = deadline.load(Ordering::Relaxed);
                        at == 0 || now_ms() < at
                    });
                Ok(())
            })
        })
        .connect_with(options)
        .await
        .map_err(|err| format!("{}: {err}", file.display()))?;
    Ok(sea_orm::SqlxSqliteConnector::from_sqlx_sqlite_pool(pool))
}

/// The columns entity `E` has that its table, made by a store before
/// them, lacks: added, so a database file outlives a column added to its
/// entities (`CREATE TABLE IF NOT EXISTS` leaves a table made as it is).
/// Only ever added: a column a store no longer has is left be. One added
/// must take NULL or have a default, as SQLite's `ADD COLUMN` needs.
async fn add_missing_columns<E: EntityTrait + Default>(
    db: &DatabaseConnection,
    schema: &Schema,
) -> Result<(), DbErr> {
    use sea_orm::{IdenStatic as _, Iterable as _, Statement};
    use std::collections::HashSet;
    let table = E::default().table_name().to_owned();
    let have: HashSet<String> = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT name FROM pragma_table_info(?)",
            [table.clone().into()],
        ))
        .await?
        .iter()
        .filter_map(|row| row.try_get::<String>("", "name").ok())
        .collect();
    for column in E::Column::iter() {
        if have.contains(column.as_str()) {
            continue;
        }
        let mut def = schema.get_column_def::<E>(column);
        db.execute(
            &sea_orm::sea_query::Table::alter()
                .table(E::default())
                .add_column(&mut def)
                .to_owned(),
        )
        .await
        .map_err(|err| DbErr::Custom(format!("{table}: adding {}: {err}", column.as_str())))?;
    }
    Ok(())
}

/// The most context channels kept (as many as a session has).
const MOST_CHANNELS: usize = 256;

/// The tables and their indexes, made when missing.
async fn define(db: &DatabaseConnection) -> Result<(), DbErr> {
    let schema = Schema::new(DbBackend::Sqlite);
    macro_rules! table {
        ($($entity:path),* $(,)?) => {$(
            db.execute(&schema.create_table_from_entity($entity).if_not_exists().to_owned()).await?;
            add_missing_columns::<$entity>(db, &schema).await?;
            for mut index in schema.create_index_from_entity($entity) {
                db.execute(&index.if_not_exists().to_owned()).await?;
            }
        )*};
    }
    table!(
        event::Entity,
        archive::Entity,
        dag_run::Entity,
        dag_task::Entity,
        dag_need::Entity,
        dag_pipe::Entity,
        note::Entity,
        fdc3_channel::Entity,
        typed::Entity,
        chat::Entity,
        metric::Entity,
        span::Entity,
        perf_node::Entity,
        perf_call::Entity,
        mesh_config::Entity,
        fleet_inventory::Entity,
        file_chunk::Entity,
        mesh_trust::Entity,
        mesh_peer::Entity,
        mesh_door::Entity,
        mesh_key::Entity,
    );
    // What is asked by more than one column: a session's events and
    // archive, newest first; a session's spans in a window.
    for index in [
        Index::create()
            .if_not_exists()
            .name("event_session_at")
            .table(event::Entity)
            .col(event::Column::Session)
            .col(event::Column::At)
            .to_owned(),
        Index::create()
            .if_not_exists()
            .name("archive_session_seq")
            .table(archive::Entity)
            .col(archive::Column::Session)
            .col(archive::Column::Seq)
            .to_owned(),
        Index::create()
            .if_not_exists()
            .name("metric_session_at")
            .table(metric::Entity)
            .col(metric::Column::Session)
            .col(metric::Column::At)
            .to_owned(),
        Index::create()
            .if_not_exists()
            .name("span_session_at")
            .table(span::Entity)
            .col(span::Column::Session)
            .col(span::Column::AtUs)
            .to_owned(),
    ] {
        db.execute(&index).await?;
    }
    Ok(())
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

impl Drop for Database {
    /// What was queued written before the runtime stops: a store let
    /// go loses no event it was told. Then the file closed, and waited
    /// for: its thread still at it as the program ends uses what
    /// `SQLCipher` frees then, and crashes.
    fn drop(&mut self) {
        let _ = self.settled();
        let _ = self.run(None, |conn| async move { conn.db.close().await });
    }
}

/// The rows `store.query` answers with at most: its first, as asked.
pub(crate) const QUERY_ROWS: usize = 10_000;

/// The time `back` before now: the earliest a time can be when that is
/// further back than it (a window or a retention of years past count, as
/// "all of it" or "keep them forever" is asked), never a panic.
fn ago(back: Duration) -> chrono::DateTime<Utc> {
    chrono::Duration::from_std(back)
        .ok()
        .and_then(|back| Utc::now().checked_sub_signed(back))
        .unwrap_or(chrono::DateTime::<Utc>::MIN_UTC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_s_rows_are_read_no_further_than_a_message_holds() {
        let scratch = crate::scratch::Scratch::new("wide");
        let database = open(scratch.path());
        let wide = |rows: usize| {
            let query = format!(
                "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < {rows}) \
                 SELECT hex(zeroblob(524288)) AS t FROM n"
            );
            database.query(&query, &[])
        };
        assert_eq!(wide(3).map(|rows| rows.len()), Ok(3));
        let err = wide(9000).err().unwrap_or_default();
        assert!(err.contains("more than 16 MiB"), "{err}");
        // Its one connection goes on answering.
        assert_eq!(wide(1).map(|rows| rows.len()), Ok(1));
    }

    #[test]
    fn a_column_its_table_was_made_without_is_added_as_the_file_opens() {
        let scratch = crate::scratch::Scratch::new("columns");
        let dir = scratch.path();
        {
            // A file a store made before notes had titles.
            let database = open(dir);
            let dropped = database.ask(|conn| async move {
                conn.db
                    .execute_unprepared("ALTER TABLE note DROP COLUMN title")
                    .await
            });
            assert!(dropped.is_ok(), "{dropped:?}");
        }
        let database = open(dir);
        database.keep_note(
            true,
            &json!({ "id": "1", "title": "Plans", "text": "Plans\nmore", "at_ms": 1000 }),
        );
        let found = database.notes("plans", 10).unwrap_or_default();
        assert_eq!(found[0]["title"], "Plans", "{found}");
    }

    #[test]
    fn a_renamed_session_s_rows_go_with_it_an_entry_kept_twice_too() {
        with_database("renamed", |dir| {
            let database = open(dir);
            database.keep_event("a", "pane.opened", &json!({ "pane": 1 }));
            let entry = json!({ "id": 1, "at_ms": 5, "kind": "command", "text": "make" });
            for session in ["a", "b"] {
                database.keep_typed(&json!(session), &entry);
            }
            database.rename_session("a", "b");
            let rows = |found: Result<Value, String>| {
                found.map(|found| found.as_array().map_or(0, Vec::len))
            };
            assert_eq!(rows(database.events("b", "", 10)), Ok(1));
            assert_eq!(rows(database.events("a", "", 10)), Ok(0));
            assert_eq!(rows(database.typed("make", None, Some("b"), 10)), Ok(1));
            assert_eq!(rows(database.typed("make", None, Some("a"), 10)), Ok(0));
        });
    }

    #[test]
    fn chunks_are_found_newest_first_and_the_oldest_let_go_past_the_most() {
        with_database("chunks", |dir| {
            let database = open(dir);
            let row = |hash: char, path: &str, at_ms: i64| file_chunk::Model {
                hash: hash.to_string().repeat(64),
                path: path.to_owned(),
                offset: 0,
                len: 10,
                size: 10,
                mtime_ns: 1,
                inode: 2,
                at_ms,
            };
            let kept = database.keep_chunks(
                "/a".to_owned(),
                vec![row('a', "/a", 1), row('b', "/a", 1)],
                10,
            );
            assert!(kept.is_ok(), "{kept:?}");
            let kept = database.keep_chunks("/b".to_owned(), vec![row('a', "/b", 2)], 10);
            assert!(kept.is_ok(), "{kept:?}");
            let found = database
                .find_chunks(vec!["a".repeat(64), "b".repeat(64), "c".repeat(64)])
                .unwrap_or_default();
            assert_eq!(found.len(), 2, "{found:?}");
            let a = found.iter().find(|row| row.hash.starts_with('a'));
            assert_eq!(
                a.map(|row| row.path.as_str()),
                Some("/b"),
                "the newest place"
            );
            // More than one statement may ask for.
            let mut many: Vec<String> = (0..40_000).map(|at| format!("{at:064x}")).collect();
            many.push("a".repeat(64));
            let found = database.find_chunks(many);
            assert!(found.is_ok_and(|found| found.len() == 1));
            // A file kept again: its old places gone.
            let kept = database.keep_chunks("/a".to_owned(), vec![row('c', "/a", 3)], 10);
            assert!(kept.is_ok(), "{kept:?}");
            let gone = database
                .find_chunks(vec!["b".repeat(64)])
                .unwrap_or_default();
            assert_eq!(gone, Vec::new());
            // Past the most: the oldest let go.
            let kept = database.keep_chunks("/d".to_owned(), vec![row('d', "/d", 4)], 2);
            assert!(kept.is_ok(), "{kept:?}");
            let left = database
                .find_chunks(["a", "c", "d"].map(|h| h.repeat(64)).to_vec())
                .unwrap_or_default();
            let paths: Vec<&str> = left.iter().map(|row| row.path.as_str()).collect();
            assert_eq!(left.len(), 2, "{paths:?}");
            assert!(!paths.contains(&"/b"), "the oldest let go: {paths:?}");
        });
    }

    #[test]
    fn a_window_further_back_than_time_goes_is_all_of_it_not_a_panic() {
        let far = Duration::from_hours(2_400_000_000);
        assert_eq!(ago(far), chrono::DateTime::<Utc>::MIN_UTC);
        assert_eq!(ago(Duration::MAX), chrono::DateTime::<Utc>::MIN_UTC);
        let hour = Utc::now() - ago(Duration::from_secs(3600));
        assert!((3599..=3601).contains(&hour.num_seconds()), "{hour}");
    }

    /// A database in a folder of its own, given to `test`, then taken
    /// away.
    fn with_database(name: &str, test: impl FnOnce(&Path)) {
        let dir = crate::scratch::Scratch::new(name);
        test(dir.path());
    }

    fn open(dir: &Path) -> Database {
        Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"))
    }

    fn texts(database: &Database) -> Vec<Value> {
        database
            .query("SELECT text FROM archive ORDER BY seq ASC", &[])
            .unwrap_or_default()
            .into_iter()
            .map(|row| row["text"].clone())
            .collect()
    }

    #[test]
    fn the_archive_drops_its_oldest_rows_by_place_not_by_clock() {
        with_database("drop", |dir| {
            let database = open(dir);
            assert_eq!(database.last_seq(), Ok(None));
            // Written at once: one time, each its own place.
            let rows: Vec<String> = (0..5).map(|n| format!("row {n}\n")).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            assert_eq!(database.add_rows("s", 1, "t", &rows[..2]), Ok(()));
            assert_eq!(database.add_rows("s", 1, "t", &rows[2..]), Ok(()));
            assert_eq!(database.archive_rows(), Ok(5));
            assert_eq!(database.drop_oldest(2), Ok(()));
            assert_eq!(database.drop_oldest(0), Ok(()));
            assert_eq!(database.archive_rows(), Ok(3));
            assert_eq!(
                texts(&database),
                [json!("row 2\n"), json!("row 3\n"), json!("row 4\n")]
            );
            // What a database opened again goes on after.
            assert_eq!(database.last_seq(), Ok(Some(4)));
        });
    }

    #[test]
    fn the_channels_kept_replace_those_before_in_their_order() {
        with_database("channels", |dir| {
            let database = open(dir);
            assert_eq!(database.channels(), Ok(json!([])), "none kept");
            let red = json!({"id": "red", "name": "Red", "colour": "#ff0000", "description": "", "panes": [3]});
            let desk =
                json!({"id": "desk", "name": "Desk", "colour": "#123456", "description": "rates"});
            database.keep_channels(&json!({ "channels": [desk, red] }));
            let kept = database.channels().unwrap_or_default();
            assert_eq!(kept[0]["id"], "desk");
            assert_eq!(
                kept[1],
                json!({"id": "red", "name": "Red", "colour": "#ff0000", "description": ""})
            );
            database.keep_channels(&json!({ "channels": [{"id": "blue"}, {"name": "no id"}] }));
            assert_eq!(
                database
                    .channels()
                    .map(|kept| kept.as_array().map_or(0, Vec::len)),
                Ok(1),
                "in place of those before; one with no id left out"
            );
            database.keep_channels(&json!({ "channels": [] }));
            assert_eq!(database.channels(), Ok(json!([])), "the config's again");
        });
    }

    #[test]
    fn the_file_is_unreadable_without_its_key_and_a_lost_key_is_an_error() {
        let scratch = crate::scratch::Scratch::new("sealed");
        let dir = scratch.path();
        let word = "correct-horse-battery";
        let db = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
        let line = format!("CREATE TABLE t AS SELECT '{word}' AS a");
        db.run(None, move |conn| async move {
            conn.db.execute_unprepared(&line).await.map(drop)
        })
        .unwrap_or_else(|err| panic!("{err}"));
        drop(db);
        // Closed by then, not left to a thread: its log (WAL) is gone.
        assert!(!dir.join("store.sqlite3-wal").exists());
        let holds = |name: &str| {
            std::fs::read(dir.join(name))
                .is_ok_and(|all| all.windows(word.len()).any(|at| at == word.as_bytes()))
        };
        assert_eq!(Kind::of(&dir.join(FILE)), Ok(Kind::Encrypted));
        assert!(!holds(FILE) && !holds("store.sqlite3-wal"));
        let db = Database::open(dir).unwrap_or_else(|err| panic!("again: {err}"));
        let found = db.query("SELECT a FROM t", &[]);
        assert_eq!(found, Ok(vec![json!({ "a": word })]));
        drop(db);
        let _ = std::fs::rename(dir.join("keychain"), dir.join("away"));
        let refused = Database::open(dir).err().unwrap_or_default();
        assert!(refused.contains("no longer holds the key"), "{refused}");
        let _ = std::fs::rename(dir.join("away"), dir.join("keychain"));
        let db = Database::open(dir).unwrap_or_else(|err| panic!("key back: {err}"));
        let found = db.query("SELECT a FROM t", &[]);
        assert_eq!(found, Ok(vec![json!({ "a": word })]), "all there still");
    }

    #[test]
    fn an_older_imux_s_plain_database_is_encrypted_with_all_it_holds() {
        let scratch = crate::scratch::Scratch::new("plain");
        let dir = scratch.path();
        assert!(imux_kernel::dirs::private_dir(dir).is_ok());
        let (file, live) = (dir.join(FILE), dir.join("live"));
        let made = tokio::runtime::Runtime::new().map(|runtime| {
            runtime.block_on(async {
                use sqlx::Connection as _;
                let options = sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&live)
                    .create_if_missing(true)
                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
                let mut db = sqlx::SqliteConnection::connect_with(&options).await?;
                sqlx::query("CREATE TABLE old (a INTEGER PRIMARY KEY, b TEXT)")
                    .execute(&mut db)
                    .await?;
                sqlx::query("CREATE INDEX by_b ON old (b)")
                    .execute(&mut db)
                    .await?;
                for n in 0..500 {
                    sqlx::query("INSERT INTO old (b) VALUES (?)")
                        .bind(format!("row-{n}"))
                        .execute(&mut db)
                        .await?;
                }
                // As a store cut off leaves it: rows in the log alone.
                std::fs::copy(&live, &file)?;
                std::fs::copy(dir.join("live-wal"), dir.join("store.sqlite3-wal"))?;
                db.close().await?;
                // Open in another program: left alone.
                let mut held =
                    sqlx::SqliteConnection::connect_with(&options.filename(&file)).await?;
                sqlx::query("SELECT count(*) FROM old")
                    .fetch_one(&mut held)
                    .await?;
                let folder = dir.to_owned();
                let refused = tokio::task::spawn_blocking(move || Database::open(&folder).err())
                    .await
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                assert!(refused.contains("locked"), "{refused}");
                assert_eq!(Kind::of(&file), Ok(Kind::Plain));
                held.close().await
            })
        });
        assert!(matches!(made, Ok(Ok(()))), "{made:?}");
        assert_eq!(Kind::of(&file), Ok(Kind::Plain));
        // One half made by a run cut off.
        assert!(std::fs::write(dir.join("store.sqlite3.next"), "half").is_ok());
        let db = Database::open(dir).unwrap_or_else(|err| panic!("open: {err}"));
        let found = db.query("SELECT count(*) AS n, max(b) AS b FROM old", &[]);
        assert_eq!(found, Ok(vec![json!({ "n": 500, "b": "row-99" })]));
        let vacuum = db.query("SELECT * FROM pragma_auto_vacuum", &[]);
        assert_eq!(
            vacuum,
            Ok(vec![json!({ "auto_vacuum": 2 })]),
            "given back when freed"
        );
        drop(db);
        assert_eq!(Kind::of(&file), Ok(Kind::Encrypted));
        assert_eq!(Kind::of(&dir.join("store.sqlite3.plain")), Ok(Kind::Plain));
        assert!(!dir.join("store.sqlite3.next").exists());
        assert!(Database::open(dir).is_ok(), "once: opened as it is now");
    }

    #[test]
    fn one_store_opens_a_database_at_a_time() {
        with_database("lock", |dir| {
            let first = open(dir);
            let second = Database::open(dir).err().unwrap_or_default();
            assert!(second.contains("locked"), "{second}");
            drop(first);
            assert!(Database::open(dir).is_ok(), "free once the first let go");
        });
    }

    #[test]
    fn the_input_history_is_kept_by_entry_its_end_filled_in_and_searched() {
        with_database("typed", |dir| {
            let database = open(dir);
            let entry = |id: u64, kind: &str, text: &str, at: u64, status: Value| json!({ "id": id, "kind": kind, "text": text, "pane": 1, "status": status, "took_ms": null, "at_ms": at });
            let keep = |session: &str, entry: &Value| database.keep_typed(&json!(session), entry);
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
            let database = open(dir);
            database.keep_note(
                true,
                &json!({ "id": "1", "title": "Deploy", "text": "Deploy\nssh prod", "at_ms": 1000 }),
            );
            database.keep_note(true, &json!({ "id": "2", "title": "Groceries", "text": "Groceries\nmilk", "at_ms": 2000 }));
            database.keep_note(true, &json!({ "id": "1", "title": "Deploy", "text": "Deploy\nssh staging", "at_ms": 3000 }));
            let found = database.notes("STAGING", 10).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(found[0]["id"], "1");
            assert_eq!(database.notes("prod", 10).unwrap_or_default(), json!([]));
            database.keep_note(false, &json!({ "id": "2" }));
            let all = database.notes("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
            // Taken away while no store ran: gone once every note there
            // is is told.
            database.keep_note(
                true,
                &json!({ "id": "3", "title": "Plans", "text": "Plans", "at_ms": 4000 }),
            );
            database.notes_only(vec!["3".to_owned()]);
            let all = database.notes("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
            assert_eq!(all[0]["id"], "3");
            // More notes told than SQLite takes variables: kept all the same.
            let mut many: Vec<String> = (0..40_000).map(|n| format!("x{n}")).collect();
            many.push("3".to_owned());
            database.notes_only(many);
            assert!(database.settled().is_ok());
            let all = database.notes("", 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
            database.notes_only(vec!["x1".to_owned()]);
            assert!(database.settled().is_ok());
            assert_eq!(database.notes("", 10).unwrap_or_default(), json!([]));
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
            let database = open(dir);
            let say = |id: &str, text: &str, at_ms: u64| {
                database.keep_chat(&json!({
                    "id": id, "from": "k1", "name": "ann", "text": text,
                    "me": false, "to": null, "agent": false, "at_ms": at_ms,
                }));
            };
            say("k1-1000-1", "deploying to staging", 1000);
            say("k1-2000-2", "@bob lunch?", 2000);
            // Heard again (over the mesh and here): kept once.
            say("k1-2000-2", "@bob lunch?", 2000);
            let all = database.chat("", true, 10).unwrap_or_default();
            assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
            assert_eq!(all[0]["text"], "@bob lunch?");
            let found = database.chat("STAGING", true, 10).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(found[0]["id"], "k1-1000-1");
            // One for a person alone is no viewer's to find.
            database.keep_chat(&json!({
                "id": "k1-3000-3", "from": "k1", "name": "ann", "text": "for bob",
                "me": false, "to": "bob", "agent": false, "at_ms": 3000,
            }));
            let count = |private| {
                let all = database.chat("", private, 10).unwrap_or_default();
                all.as_array().map(Vec::len)
            };
            assert_eq!((count(true), count(false)), (Some(3), Some(2)));
        });
    }

    #[test]
    fn a_run_is_kept_as_a_graph_whole_and_its_state_as_it_comes() {
        with_database("graph", |dir| {
            let database = open(dir);
            let tasks = [
                json!({ "task": "a", "command": "make", "node": null, "needs": [] }),
                json!({ "task": "b", "command": "test", "node": null, "needs": ["a", "a"] }),
            ];
            let pipes =
                [json!({ "from": "a", "to": "b", "from_end": "a.output", "to_end": "b.input" })];
            assert_eq!(
                database.add_run(&json!("r1"), &json!("plan"), &tasks, &pipes),
                Ok(())
            );
            database.task_state(
                &json!({ "run": "r1", "task": "b", "state": "done", "pane": 4, "code": 0 }),
            );
            let found = database.run_tasks("r1").unwrap_or_default();
            assert_eq!(found[0]["pipes_to"], json!(["b"]), "{found}");
            assert_eq!(
                found[1]["needs"],
                json!(["a"]),
                "a need named twice, one: {found}"
            );
            assert_eq!(found[1]["state"], "done");
            assert_eq!(
                found[1]["command"], "test",
                "a state keeps what the run said"
            );
            // A run heard of only as it ended: kept as it comes.
            database.run_state(&json!("r2"), &json!("done"));
            let runs = database.runs(10).unwrap_or_default();
            assert_eq!(runs.as_array().map(Vec::len), Some(2), "{runs}");
            assert!(
                runs.as_array()
                    .into_iter()
                    .flatten()
                    .any(|run| run["run"] == "r2" && run["state"] == "done"),
                "{runs}"
            );
        });
    }

    #[test]
    fn spans_are_kept_and_grow_the_architecture_s_graph() {
        with_database("spans", |dir| {
            let database = open(dir);
            let span = |id: u64, node: &str, parent: Option<&str>, at: u64| json!({ "sid": id, "node": node, "parent_node": parent, "path": node, "at_us": at, "took_us": 10 });
            let edge =
                [json!({ "from": "imux.draw", "to": "i3tui.render", "count": 1, "took_us": 10 })];
            let first = [
                span(1, "imux.draw", None, 100),
                span(2, "i3tui.render", Some("imux.draw"), 101),
            ];
            assert_eq!(database.add_spans("s", &first, &edge), Ok(()));
            // Again: the same edge counts twice.
            let again = [span(3, "i3tui.render", Some("imux.draw"), 200)];
            assert_eq!(database.add_spans("s", &again, &edge), Ok(()));
            let rows = |query: &str| {
                database
                    .query(query, &[])
                    .unwrap_or_else(|err| panic!("{err}"))
            };
            assert_eq!(rows("SELECT sid FROM span").len(), 3);
            assert_eq!(
                rows("SELECT name FROM perf_node ORDER BY name"),
                [
                    json!({ "name": "i3tui.render" }),
                    json!({ "name": "imux.draw" })
                ]
            );
            assert_eq!(
                rows(
                    "SELECT \"to\", \"count\", took_us FROM perf_call WHERE \"from\" = 'imux.draw'"
                ),
                [json!({ "to": "i3tui.render", "count": 2, "took_us": 20 })]
            );
            assert_eq!(
                rows("SELECT DISTINCT session FROM span"),
                [json!({ "session": "s" })]
            );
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
            let database = open(dir);
            // As the store does, its turns an hour apart made none apart.
            if let Ok(mut compaction) = database.compaction.lock() {
                compaction.every = Duration::ZERO;
            }
            let chunk = "x".repeat(8 * 1024 - 1) + "\n";
            let cap = 750;
            let rows: Vec<&str> = std::iter::repeat_n(chunk.as_str(), 50).collect();
            // Kept twice a row: its text, and lowercased.
            let live = (2 * cap * chunk.len()) as u64;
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
            assert_eq!(database.settled(), Ok(()));
            assert_eq!(database.archive_rows(), Ok(cap));
            let size = size_on_disk(dir);
            assert!(
                size < 3 * live,
                "{size} bytes on disk for {live} kept: what was dropped is still there"
            );
        });
    }

    #[test]
    fn a_compaction_is_due_once_rows_were_taken_away_and_not_too_often() {
        with_database("due", |dir| {
            let database = open(dir);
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
            let database = open(dir);
            let began = std::time::Instant::now();
            // Never ends of itself: interrupted by SQLite at its time.
            let forever = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n";
            let stopped = database.run(Some(Duration::from_millis(200)), move |conn| async move {
                rows(&conn.db, forever, &[]).await
            });
            assert!(
                stopped.as_ref().is_err_and(|err| err.contains("stopped")),
                "{stopped:?}"
            );
            assert_eq!(
                database.query("SELECT 2 AS n", &[]),
                Ok(vec![json!({ "n": 2 })])
            );
            assert!(began.elapsed() < Duration::from_secs(3));
        });
    }

    #[test]
    fn a_query_with_a_nul_is_refused_and_the_store_answers_after() {
        with_database("nul", |dir| {
            let database = open(dir);
            // A whole statement before the NUL: the driver would prepare
            // what follows it forever.
            let refused = database.query("SELECT 1)\u{0}", &[]);
            assert!(
                refused.as_ref().is_err_and(|why| why.contains("NUL")),
                "{refused:?}"
            );
            assert_eq!(
                database.query("SELECT 2 AS n", &[]),
                Ok(vec![json!({ "n": 2 })])
            );
        });
    }

    #[test]
    fn an_admin_s_query_reads_and_never_writes() {
        with_database("query", |dir| {
            let database = open(dir);
            database.keep_chat(&json!({ "id": "1", "text": "hi", "at_ms": 1 }));
            assert_eq!(
                database.query("SELECT text FROM chat WHERE id = ?", &[json!("1")]),
                Ok(vec![json!({ "text": "hi" })])
            );
            assert!(database.query("DELETE FROM chat", &[]).is_err());
            // Its brackets closed by the query itself, a second statement
            // after: refused, never run.
            assert!(
                database
                    .query(
                        "SELECT 1); PRAGMA query_only = OFF; DELETE FROM chat; SELECT (1",
                        &[]
                    )
                    .is_err()
            );
            assert_eq!(
                database
                    .chat("", true, 5)
                    .map(|all| all.as_array().map(Vec::len)),
                Ok(Some(1))
            );
            // A ; in its text, a name or a comment is no second statement.
            assert_eq!(
                database.query(
                    "SELECT 'a;b' AS \"x;\" /* ; */ -- ;\n FROM chat WHERE id = ?;",
                    &[json!("1")]
                ),
                Ok(vec![json!({ "x;": "a;b" })])
            );
            // Read only for that query alone: the store writes on.
            database.keep_chat(&json!({ "id": "2", "text": "again", "at_ms": 2 }));
            assert_eq!(
                database
                    .chat("", true, 5)
                    .map(|all| all.as_array().map(Vec::len)),
                Ok(Some(2))
            );
        });
    }

    #[test]
    fn an_admin_s_query_never_comments_its_row_limit_away() {
        with_database("query-limit", |dir| {
            let database = open(dir);
            let counted = "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n \
                           WHERE x < 20000) SELECT x FROM n";
            for ending in [" --", " -- all of it"] {
                let found = database.query(&format!("{counted}{ending}"), &[]);
                assert_eq!(found.map(|rows| rows.len()), Ok(QUERY_ROWS), "{ending}");
            }
            // A comment never closed would hide it: refused.
            assert!(database.query(&format!("{counted} /*"), &[]).is_err());
        });
    }

    #[test]
    fn a_text_typed_thousands_of_times_never_hides_the_ones_before() {
        with_database("typed-many", |dir| {
            let database = open(dir);
            let entry = |id: u64, text: &str| json!({ "id": id, "kind": "command", "text": text, "pane": 1, "status": null, "took_ms": null, "at_ms": id });
            database.keep_typed(&json!("s"), &entry(1, "make"));
            for n in 2..2_100 {
                database.keep_typed(&json!("s"), &entry(n, "ls"));
            }
            let found = database
                .typed("", Some("command"), None, 2)
                .unwrap_or_default();
            let texts: Vec<&Value> = found
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| &row["text"])
                .collect();
            assert_eq!(texts, [&json!("ls"), &json!("make")]);
        });
    }

    #[test]
    fn a_search_of_many_words_is_bound_and_answers() {
        with_database("words", |dir| {
            let database = open(dir);
            let many: Vec<String> = (0..200).map(|n| format!("w{n}")).collect();
            let text = many[..130].join(" ");
            assert_eq!(database.notes(&text, 5), Ok(json!([])));
            assert_eq!(database.chat(&text, true, 5), Ok(json!([])));
            assert_eq!(database.typed(&text, None, None, 5), Ok(json!([])));
            assert_eq!(words(&text).len(), MOST_WORDS);
            // Every word, any case: found; a word with SQL in it is text.
            database.keep_note(
                true,
                &json!({ "id": "1", "title": "t", "text": "Deploy to Staging", "at_ms": 1 }),
            );
            let found = database.notes("staging DEPLOY", 5).unwrap_or_default();
            assert_eq!(found.as_array().map(Vec::len), Some(1), "{found}");
            assert_eq!(database.notes("staging prod", 5), Ok(json!([])));
            assert_eq!(database.notes("') OR 1=1 --", 5), Ok(json!([])));
        });
    }

    #[test]
    fn durations_read_as_said() {
        assert_eq!(duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(duration("1h"), Ok(Duration::from_secs(3600)));
        assert_eq!(duration("7"), Ok(Duration::from_secs(7)));
        assert!(duration("soon").is_err());
    }
}
