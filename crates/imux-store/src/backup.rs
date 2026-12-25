//! The database as a backup takes it: a copy of its own, whole as of one
//! moment, made while a store may be writing; and what only the database
//! knows of the secrets kept outside it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::database::{FILE, Kind, LOCK};

/// The folder the store's database is in, unless told otherwise.
#[must_use]
pub fn folder() -> Option<PathBuf> {
    crate::cli::default_db()
}

/// What a copy of the database came with.
#[derive(Debug, Default)]
pub struct Copied {
    /// The keychain's entry its key is, none for a plain database (an
    /// older imux's, encrypted when next opened).
    pub key: Option<String>,
    /// The mesh's configuration as the database holds it, in JSON.
    pub mesh: Option<String>,
}

/// The database in `folder` copied to the new file `to`, encrypted with
/// the same key; none when there is no database.
pub fn copy(folder: &Path, to: &Path) -> Result<Option<Copied>, String> {
    copy_of(folder, FILE, to)
}

/// imux's own database ([`imux_state::state`]) in `folder` copied as [`copy`]
/// copies the store's.
pub fn copy_state(folder: &Path, to: &Path) -> Result<Option<Copied>, String> {
    copy_of(folder, imux_state::state::FILE, to)
}

fn copy_of(folder: &Path, name: &str, to: &Path) -> Result<Option<Copied>, String> {
    let file = folder.join(name);
    let kind = Kind::of(&file)?;
    let (key, entry) = match kind {
        Kind::New => return Ok(None),
        Kind::Plain => (None, None),
        Kind::Encrypted => (
            Some(crate::key::key(folder, true)?),
            crate::key::entry(folder)?,
        ),
    };
    // Its owner's alone, as the database is: filled in below.
    imux_kernel::dirs::private_file(to, imux_kernel::dirs::Private::New)
        .map_err(|err| format!("{}: {err}", to.display()))?;
    let mesh = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?
        .block_on(vacuum_into(&file, key.as_ref(), to))
        .map_err(|err| format!("{}: copying it: {err}", file.display()))?;
    // Never a plain copy of an encrypted database.
    if Kind::of(to)? != kind {
        let _ = std::fs::remove_file(to);
        return Err(format!("{}: its copy is not encrypted", file.display()));
    }
    Ok(Some(Copied { key: entry, mesh }))
}

async fn vacuum_into(
    file: &Path,
    key: Option<&crate::key::Key>,
    to: &Path,
) -> Result<Option<String>, sqlx::Error> {
    use sqlx::{Connection as _, Row as _, sqlite::SqliteConnectOptions};
    let mut options = SqliteConnectOptions::new()
        .filename(file)
        .busy_timeout(Duration::from_secs(5));
    if let Some(key) = key {
        options = options.pragma("key", format!("\"{}\"", key.as_str()));
    }
    let mut db = sqlx::SqliteConnection::connect_with(&options).await?;
    let copied = async {
        sqlx::query("VACUUM INTO ?")
            .bind(to.display().to_string())
            .execute(&mut db)
            .await?;
        let kept = sqlx::query("SELECT 1 FROM sqlite_schema WHERE name = 'mesh_config'")
            .fetch_optional(&mut db)
            .await?;
        if kept.is_none() {
            return Ok(None);
        }
        sqlx::query("SELECT CAST(config AS TEXT) FROM mesh_config LIMIT 1")
            .fetch_optional(&mut db)
            .await?
            .map(|row| row.try_get(0))
            .transpose()
    }
    .await;
    // Waited for, as the store's own is: see `Database`'s drop.
    db.close().await?;
    copied
}

/// Whether a store has the database in `folder` open.
pub fn in_use(folder: &Path) -> Result<bool, String> {
    let path = folder.join(LOCK);
    let lock = match std::fs::File::open(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        opened => opened.map_err(|err| format!("{}: {err}", path.display()))?,
    };
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(err)) => Err(format!("{}: {err}", path.display())),
    }
}

/// The database's file in its folder, and the names beside it that are
/// its own (its log, a copy half made) or an older one's (`.plain`).
pub const DATABASE: &str = FILE;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;
    use crate::database::Database;
    use serde_json::json;

    #[test]
    fn a_database_being_written_is_copied_encrypted_and_opens_with_its_key() {
        let dir = crate::scratch::Scratch::new("backup");
        let from = dir.path().join("from");
        assert!(copy(&from, &dir.path().join("none")).unwrap().is_none());
        let db = Database::open(&from).unwrap();
        db.keep_event("work", "agent.done", &json!({ "said": "kept words" }));
        db.configure_mesh(&json!({ "pnet": "keychain:network-1" }))
            .unwrap();
        db.settled().unwrap();
        assert!(in_use(&from).unwrap());
        let to = dir.path().join("to");
        imux_kernel::dirs::private_dir(&to).unwrap();
        let copied = copy(&from, &to.join(FILE)).unwrap().unwrap();
        assert!(copied.mesh.unwrap().contains("keychain:network-1"));
        assert!(copied.key.unwrap().starts_with("store/"));
        let bytes = std::fs::read(to.join(FILE)).unwrap();
        assert!(!bytes.windows(10).any(|at| at == b"kept words"));
        drop(db);
        assert!(!in_use(&from).unwrap());

        // Its key's name and the (test's) keychain, as a restore brings.
        std::fs::copy(from.join("key.id"), to.join("key.id")).unwrap();
        std::fs::rename(from.join("keychain"), to.join("keychain")).unwrap();
        let db = Database::open(&to).unwrap();
        let rows = db.query("SELECT data FROM event", &[]).unwrap();
        assert!(rows[0]["data"].to_string().contains("kept words"));
    }
}
