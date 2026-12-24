//! What imux itself keeps (sessions' layouts, notes), in an encrypted
//! database of its own: `state.sqlite3` in a folder with its `key.id`,
//! beside the store's and apart from it. It is there with the store off,
//! and every session has it open at once; the store's is one's at a time.
//!
//! Texts by kind and name, nothing else. Each call is done when it
//! returns, on the disk.

use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use imux_kernel::keychain::Keychain;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection as _, Row as _, SqliteConnection};

use crate::database::Kind;

/// The database's file, in its folder.
pub const FILE: &str = "state.sqlite3";

/// Held while the database is opened, so of two sessions starting at once
/// one makes it and its key, and the other finds both.
const LOCK: &str = "open.lock";

/// How long another session's write is waited for.
const BUSY: Duration = Duration::from_secs(5);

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
    db: Mutex<Option<SqliteConnection>>,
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
        imux_kernel::dirs::private_dir(folder)
            .map_err(|err| format!("{}: {err}", folder.display()))?;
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
                Ok::<_, sqlx::Error>(db)
            })
            .map_err(|err| format!("{}: {err}", file.display()))?;
        drop(lock);
        Ok(Self {
            db: Mutex::new(Some(db)),
            runtime,
        })
    }

    fn run<T>(
        &self,
        work: impl AsyncFnOnce(&mut SqliteConnection) -> Result<T, sqlx::Error>,
    ) -> Result<T, String> {
        let mut db = self.db.lock().unwrap_or_else(PoisonError::into_inner);
        let db = db.as_mut().ok_or("imux's database is closed")?;
        self.runtime
            .block_on(work(db))
            .map_err(|err| format!("imux's database: {err}"))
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
}

fn signed(at_ms: u64) -> i64 {
    i64::try_from(at_ms).unwrap_or(i64::MAX)
}

fn unsigned(at_ms: i64) -> u64 {
    u64::try_from(at_ms).unwrap_or(0)
}

impl Drop for State {
    /// Closed, and waited for: as [`crate::database::Database`]'s is.
    fn drop(&mut self) {
        let db = self.db.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(db) = db.take() {
            let _ = self.runtime.block_on(db.close());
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
}
