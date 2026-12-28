//! What imux itself keeps (sessions' layouts, notes, the mesh's, the
//! chat's and the agents' records), in an encrypted database of its own: `state.sqlite3` in a folder with its `key.id`,
//! beside the store's and apart from it. It is there with the store off,
//! and every session has it open at once; the store's is one's at a time.
//!
//! Texts by kind and name, each call done when it returns, on the disk;
//! and logs, only added to ([`State::log`]).

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use imux_kernel::keychain::Keychain;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection as _, Row as _, SqliteConnection};

/// The database's file, in its folder.
pub const FILE: &str = "state.sqlite3";

/// Held while the database is opened, so of two sessions starting at once
/// one makes it and its key, and the other finds both.
const LOCK: &str = "open.lock";

/// Held, shared, by whoever has the database open; alone, by a restore as
/// it puts another in its place.
const USED: &str = "used.lock";

/// How long another session's write is waited for.
const BUSY: Duration = Duration::from_secs(5);

/// What a database's file is, by how it begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not there, or empty.
    New,
    /// SQLite's own, as an older imux wrote it.
    Plain,
    /// Encrypted: its first bytes are `SQLCipher`'s salt.
    Encrypted,
}

impl Kind {
    /// What `file` is.
    pub fn of(file: &Path) -> Result<Self, String> {
        use std::io::Read as _;
        let mut begins = Vec::new();
        match std::fs::File::open(file) {
            Ok(file) => file.take(16).read_to_end(&mut begins),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::New),
            Err(err) => Err(err),
        }
        .map_err(|err| format!("{}: {err}", file.display()))?;
        Ok(match begins.as_slice() {
            [] => Self::New,
            b"SQLite format 3\0" => Self::Plain,
            _ => Self::Encrypted,
        })
    }
}

/// A text kept, and when (milliseconds since 1970, as its keeper said).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// What was kept.
    pub text: String,
    /// When, as its keeper said.
    pub at_ms: u64,
}

/// The database, open.
pub struct State {
    /// Taken only to be closed, as it is dropped.
    open: Mutex<Option<Open>>,
    /// Let go once it is closed.
    _used: std::fs::File,
}

/// The database in a folder, kept from being opened while this is.
#[derive(Debug)]
pub struct Unused {
    _held: std::fs::File,
}

impl Unused {
    /// The one in `folder`; none when a program has it open.
    pub fn hold(folder: &Path) -> Result<Option<Self>, String> {
        let path = folder.join(USED);
        let said = |err: std::io::Error| format!("{}: {err}", path.display());
        let held = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
            .map_err(said)?;
        match held.try_lock() {
            Ok(()) => Ok(Some(Self { _held: held })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(err)) => Err(said(err)),
        }
    }
}

/// The connection, and what waits on it.
struct Open {
    db: SqliteConnection,
    runtime: tokio::runtime::Runtime,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State").finish_non_exhaustive()
    }
}

impl State {
    /// The database in `folder`, made when there is none, its key kept in
    /// `keychain`, which is waited for as long as `wait`. With no keychain
    /// at all the error holds [`imux_kernel::keychain::NONE`].
    pub fn open(folder: &Path, keychain: &Keychain, wait: Duration) -> Result<Self, String> {
        apart(|| Self::opened(folder, keychain, wait))
    }

    fn opened(folder: &Path, keychain: &Keychain, wait: Duration) -> Result<Self, String> {
        imux_kernel::dirs::private_dir(folder)
            .map_err(|err| format!("{}: {err}", folder.display()))?;
        // Waits for a restore under way, and opens what it put here.
        let path = folder.join(USED);
        let used = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
            .and_then(|used| used.lock_shared().map(|()| used))
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let path = folder.join(LOCK);
        let lock = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::Append)
            .and_then(|lock| lock.lock().map(|()| lock))
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let file = folder.join(FILE);
        let encrypted = Kind::of(&file)? != Kind::New;
        let key = crate::key::key_in(keychain, wait, folder, encrypted)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        let options = SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true)
            .pragma("key", format!("\"{}\"", key.as_str()))
            .journal_mode(SqliteJournalMode::Wal)
            // A layout or a note said to be kept outlives a power cut.
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(BUSY);
        let db = runtime
            .block_on(async {
                let mut db = SqliteConnection::connect_with(&options).await?;
                sqlx::query(
                    "CREATE TABLE IF NOT EXISTS kept (kind TEXT NOT NULL, name TEXT NOT NULL, \
                     text TEXT NOT NULL, at_ms INTEGER NOT NULL, PRIMARY KEY (kind, name)) \
                     WITHOUT ROWID",
                )
                .execute(&mut db)
                .await?;
                sqlx::query(
                    "CREATE TABLE IF NOT EXISTS log (id INTEGER PRIMARY KEY AUTOINCREMENT, \
                     kind TEXT NOT NULL, text TEXT NOT NULL, at_ms INTEGER NOT NULL)",
                )
                .execute(&mut db)
                .await?;
                sqlx::query("CREATE INDEX IF NOT EXISTS log_kind ON log (kind, id)")
                    .execute(&mut db)
                    .await?;
                Ok::<_, sqlx::Error>(db)
            })
            .map_err(|err| format!("{}: {err}", file.display()))?;
        drop(lock);
        Ok(Self {
            open: Mutex::new(Some(Open { db, runtime })),
            _used: used,
        })
    }

    fn run<T: Send>(
        &self,
        work: impl AsyncFnOnce(&mut SqliteConnection) -> Result<T, sqlx::Error> + Send,
    ) -> Result<T, String> {
        apart(|| {
            let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            let Open { db, runtime } = open.as_mut().ok_or("imux's database is closed")?;
            runtime
                .block_on(work(db))
                .map_err(|err| format!("imux's database: {err}"))
        })
    }

    /// What is kept as `name` of `kind`.
    pub fn get(&self, kind: &str, name: &str) -> Result<Option<Kept>, String> {
        self.run(async |db| {
            sqlx::query("SELECT text, at_ms FROM kept WHERE kind = ? AND name = ?")
                .bind(kind)
                .bind(name)
                .fetch_optional(db)
                .await?
                .map(|row| {
                    Ok(Kept {
                        text: row.try_get(0)?,
                        at_ms: unsigned(row.try_get(1)?),
                    })
                })
                .transpose()
        })
    }

    /// `text` kept as `name` of `kind`, over what was.
    pub fn put(&self, kind: &str, name: &str, text: &str, at_ms: u64) -> Result<(), String> {
        self.run(async |db| {
            sqlx::query(
                "INSERT INTO kept VALUES (?, ?, ?, ?) ON CONFLICT (kind, name) \
                 DO UPDATE SET text = excluded.text, at_ms = excluded.at_ms",
            )
            .bind(kind)
            .bind(name)
            .bind(text)
            .bind(signed(at_ms))
            .execute(db)
            .await
            .map(drop)
        })
    }

    /// `text` kept as `name` of `kind` unless something is: whether it was.
    pub fn put_new(&self, kind: &str, name: &str, text: &str, at_ms: u64) -> Result<bool, String> {
        self.run(async |db| {
            sqlx::query("INSERT OR IGNORE INTO kept VALUES (?, ?, ?, ?)")
                .bind(kind)
                .bind(name)
                .bind(text)
                .bind(signed(at_ms))
                .execute(db)
                .await
                .map(|done| done.rows_affected() == 1)
        })
    }

    /// Nothing kept as `name` of `kind` any more: whether something was.
    pub fn delete(&self, kind: &str, name: &str) -> Result<bool, String> {
        self.run(async |db| {
            sqlx::query("DELETE FROM kept WHERE kind = ? AND name = ?")
                .bind(kind)
                .bind(name)
                .execute(db)
                .await
                .map(|done| done.rows_affected() == 1)
        })
    }

    /// The names kept of `kind`, sorted, and when each was.
    pub fn names(&self, kind: &str) -> Result<Vec<(String, u64)>, String> {
        self.run(async |db| {
            sqlx::query("SELECT name, at_ms FROM kept WHERE kind = ? ORDER BY name")
                .bind(kind)
                .fetch_all(db)
                .await?
                .iter()
                .map(|row| Ok((row.try_get(0)?, unsigned(row.try_get(1)?))))
                .collect()
        })
    }

    /// Every text kept of `kind`, by when each was, then by name.
    pub fn all(&self, kind: &str) -> Result<Vec<(String, Kept)>, String> {
        self.run(async |db| {
            sqlx::query("SELECT name, text, at_ms FROM kept WHERE kind = ? ORDER BY at_ms, name")
                .bind(kind)
                .fetch_all(db)
                .await?
                .iter()
                .map(|row| {
                    let (text, at_ms) = (row.try_get(1)?, unsigned(row.try_get(2)?));
                    Ok((row.try_get(0)?, Kept { text, at_ms }))
                })
                .collect()
        })
    }

    /// How many are kept of `kind`.
    pub fn count(&self, kind: &str) -> Result<u64, String> {
        self.run(async |db| {
            sqlx::query("SELECT COUNT(*) FROM kept WHERE kind = ?")
                .bind(kind)
                .fetch_one(db)
                .await?
                .try_get(0)
                .map(unsigned)
        })
    }

    /// Writes no longer waited for until they are on the disk, for a
    /// connection that only writes logs: after a power cut the last lines
    /// may be missing, never what was there before them.
    pub fn unhurried(&self) -> Result<(), String> {
        self.run(async |db| {
            sqlx::query("PRAGMA synchronous = NORMAL")
                .execute(db)
                .await
                .map(drop)
        })
    }

    /// `lines`, each a text and when it was, added to log `kind` in their
    /// order: all of them or, on an error, none.
    pub fn log(&self, kind: &str, lines: &[(String, u64)]) -> Result<(), String> {
        self.run(async |db| {
            let mut all = db.begin().await?;
            for (text, at_ms) in lines {
                sqlx::query("INSERT INTO log (kind, text, at_ms) VALUES (?, ?, ?)")
                    .bind(kind)
                    .bind(text)
                    .bind(signed(*at_ms))
                    .execute(&mut *all)
                    .await?;
            }
            all.commit().await
        })
    }

    /// Log `kind`'s last `most` lines, the oldest first.
    pub fn logged(&self, kind: &str, most: u32) -> Result<Vec<Kept>, String> {
        self.run(async |db| {
            sqlx::query(
                "SELECT text, at_ms FROM (SELECT id, text, at_ms FROM log WHERE kind = ? \
                 ORDER BY id DESC LIMIT ?) ORDER BY id",
            )
            .bind(kind)
            .bind(most)
            .fetch_all(db)
            .await?
            .iter()
            .map(|row| {
                Ok(Kept {
                    text: row.try_get(0)?,
                    at_ms: unsigned(row.try_get(1)?),
                })
            })
            .collect()
        })
    }

    /// Log `kind`'s oldest lines taken away until its last ones, `most`
    /// bytes of text or fewer, are left.
    pub fn trim_log(&self, kind: &str, most: u64) -> Result<(), String> {
        self.run(async |db| {
            sqlx::query(
                "DELETE FROM log WHERE kind = ?1 AND id <= (SELECT id FROM (SELECT id, \
                 SUM(LENGTH(CAST(text AS BLOB))) OVER (ORDER BY id DESC) AS size FROM log \
                 WHERE kind = ?1) WHERE size > ?2 ORDER BY id DESC LIMIT 1)",
            )
            .bind(kind)
            .bind(signed(most))
            .execute(db)
            .await
            .map(drop)
        })
    }
}

/// `work` done, on a thread of its own when this one runs async tasks (the
/// mesh's node): the database waits on a runtime, which panics there.
fn apart<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    if tokio::runtime::Handle::try_current().is_err() {
        return work();
    }
    std::thread::scope(|scope| scope.spawn(work).join())
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn signed(at_ms: u64) -> i64 {
    i64::try_from(at_ms).unwrap_or(i64::MAX)
}

fn unsigned(at_ms: i64) -> u64 {
    u64::try_from(at_ms).unwrap_or(0)
}

impl Drop for State {
    /// Closed, and waited for: so nothing is left unwritten.
    fn drop(&mut self) {
        let open = self.open.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(Open { db, runtime }) = open.take() {
            // The runtime too: it cannot be let go of in a task either.
            apart(move || {
                let _ = runtime.block_on(db.close());
            });
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn two_sessions_keep_and_read_the_same_texts_encrypted() {
        let dir = crate::scratch::Scratch::new("state");
        let folder = dir.path().join("state");
        let chain = Keychain::Folder(dir.path().join("keychain"));
        // Both at once, the first there makes it.
        let opened: Vec<State> = std::thread::scope(|scope| {
            let open = || State::open(&folder, &chain, WAIT).unwrap();
            let threads = [scope.spawn(open), scope.spawn(open)];
            threads.map(|thread| thread.join().unwrap()).into()
        });
        let [one, two] = opened.as_slice() else {
            panic!("two");
        };
        assert_eq!(one.get("layout", "work").unwrap(), None);
        one.put("layout", "work", "first", 1).unwrap();
        two.put("layout", "work", "plain words", 2).unwrap();
        assert!(!one.put_new("layout", "work", "third", 3).unwrap());
        assert!(one.put_new("note", "work", "another kind", 3).unwrap());
        let kept = one.get("layout", "work").unwrap().unwrap();
        assert_eq!((kept.text.as_str(), kept.at_ms), ("plain words", 2));
        assert_eq!(two.names("note").unwrap(), [("work".to_owned(), 3)]);
        assert!(two.delete("note", "work").unwrap());
        assert!(!one.delete("note", "work").unwrap());
        for entry in std::fs::read_dir(&folder).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(11).any(|at| at == b"plain words"));
        }
        drop(opened);
        let again = State::open(&folder, &chain, WAIT).unwrap();
        assert_eq!(again.names("layout").unwrap(), [("work".to_owned(), 2)]);
    }

    #[test]
    fn a_database_open_is_known_to_be_until_it_is_closed() {
        let dir = crate::scratch::Scratch::new("state-used");
        let folder = dir.path().join("state");
        let chain = Keychain::Folder(dir.path().join("keychain"));
        let state = State::open(&folder, &chain, WAIT).unwrap();
        assert!(Unused::hold(&folder).unwrap().is_none());
        drop(state);
        assert!(Unused::hold(&folder).unwrap().is_some());
        State::open(&folder, &chain, WAIT).unwrap();
    }

    #[test]
    fn an_async_task_keeps_and_reads_too() {
        let dir = crate::scratch::Scratch::new("state-async");
        let chain = Keychain::Folder(dir.path().join("keychain"));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(async {
            let state = State::open(&dir.path().join("state"), &chain, WAIT).unwrap();
            state.put("note", "1", "kept", 1).unwrap();
            assert_eq!(state.get("note", "1").unwrap().unwrap().text, "kept");
        });
    }

    #[test]
    fn a_keychain_locked_or_emptied_is_an_error_and_the_texts_stay() {
        let dir = crate::scratch::Scratch::new("state-locked");
        let folder = dir.path().join("state");
        let keys = dir.path().join("keychain");
        let chain = Keychain::Folder(keys.clone());
        let state = State::open(&folder, &chain, WAIT).unwrap();
        state.put("note", "1", "kept", 1).unwrap();
        drop(state);
        std::fs::write(keys.join("LOCKED"), "").unwrap();
        assert!(State::open(&folder, &chain, WAIT).is_err());
        let none = Keychain::Folder(dir.path().join("other"));
        assert!(State::open(&folder, &none, WAIT).is_err());
        std::fs::remove_file(keys.join("LOCKED")).unwrap();
        let state = State::open(&folder, &chain, WAIT).unwrap();
        assert_eq!(state.get("note", "1").unwrap().unwrap().text, "kept");
    }

    #[test]
    fn a_log_is_kept_in_order_and_loses_its_oldest_past_its_most() {
        let dir = crate::scratch::Scratch::new("state-log");
        let chain = Keychain::Folder(dir.path().join("keychain"));
        let state = State::open(&dir.path().join("state"), &chain, WAIT).unwrap();
        let texts = |most| -> Vec<String> {
            let kept = state.logged("a", most).unwrap();
            kept.into_iter().map(|kept| kept.text).collect()
        };
        let lines: Vec<(String, u64)> = (0..5).map(|n| (format!("line {n}"), n)).collect();
        state.log("a", &lines).unwrap();
        state.log("b", &[("other".to_owned(), 1)]).unwrap();
        assert_eq!(texts(2), ["line 3", "line 4"]);
        // Six bytes a line: three are within twenty.
        state.trim_log("a", 20).unwrap();
        assert_eq!(texts(9), ["line 2", "line 3", "line 4"]);
        state.trim_log("a", 20).unwrap();
        assert_eq!(texts(9).len(), 3);
        assert_eq!(state.logged("b", 9).unwrap().len(), 1);
    }
}
