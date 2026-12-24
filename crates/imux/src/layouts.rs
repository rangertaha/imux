//! Sessions' saved layouts. Each is named by the file it was before the
//! database ([`crate::kept`]): `NAME.json` in the state folder.
//!
//! In the database, a layout leaves `NAME.kept` in that folder: the
//! session's id and nothing of the layout. It says the layout is there
//! without the keychain asked (`imux ls`, a name's being taken), and that
//! the id's records (dag's, agents') are still needed, which other
//! programs look for ([`imux_kernel::kept::may_forget`]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use i3tui_tiles::persist::{self, Loaded};
use imux_kernel::kept::MARK;

use crate::kept::State;

/// The database's name for layouts.
#[cfg(feature = "store")]
const KIND: &str = "layout";

/// The mark of the layout at `path`.
fn mark(path: &Path) -> PathBuf {
    path.with_extension(MARK)
}

/// The database `path`'s layout is or would be in.
fn state(path: &Path) -> Result<Option<Arc<State>>, String> {
    path.parent().map_or(Ok(None), crate::kept::state)
}

/// Whether a layout is saved at `path`.
pub(crate) fn exists(path: &Path) -> bool {
    path.exists() || mark(path).exists()
}

/// The session's id the layout at `path` keeps, when it keeps one.
pub(crate) fn id(path: &Path) -> Option<String> {
    let mark = mark(path);
    let there = if path.exists() { path } else { &mark };
    id_in(&imux_kernel::dirs::read_kept(there).ok()?)
}

fn id_in(text: &str) -> Option<String> {
    let saved: serde_json::Value = serde_json::from_str(text).ok()?;
    saved["id"].as_str().map(str::to_owned)
}

/// The layout saved at `path`, one still a file moved to the database.
pub(crate) fn load(path: &Path) -> io::Result<Loaded> {
    // Asked for here, as a session starts: the one time it is waited for.
    let state = state(path);
    if path.exists() || !mark(path).exists() {
        let loaded = persist::load(path)?;
        if let (Loaded::Session(_), Ok(Some(state))) = (&loaded, &state)
            && let Err(why) = move_in(state, path)
        {
            eprintln!("imux: the layout stays a file: {why}");
        }
        return Ok(loaded);
    }
    let state = state.map_err(io::Error::other)?.ok_or_else(|| {
        io::Error::other("it is in imux's database, which this imux cannot open here")
    })?;
    read(&state, path)
}

#[cfg(feature = "store")]
fn name(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(feature = "store")]
fn read(state: &State, path: &Path) -> io::Result<Loaded> {
    match state.get(KIND, &name(path)).map_err(io::Error::other)? {
        None => Ok(Loaded::Missing),
        Some(kept) => i3tui_tiles::State::from_json(&kept.text)
            .map(|state| Loaded::Session(Box::new(state)))
            .map_err(|why| io::Error::other(format!("it does not read ({why:?})"))),
    }
}

/// The file at `path` kept in the database, read back the same, then set
/// aside.
#[cfg(feature = "store")]
fn move_in(state: &State, path: &Path) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
    put(state, path, &text)?;
    match state.get(KIND, &name(path))? {
        Some(kept) if kept.text == text => {
            crate::kept::set_aside(path).map_err(|err| err.to_string())
        }
        _ => Err("the database did not give it back as it was".to_owned()),
    }
}

/// `text` kept in the database as the layout at `path`, and its mark.
#[cfg(feature = "store")]
fn put(state: &State, path: &Path, text: &str) -> Result<(), String> {
    let now = crate::kept::millis(std::time::SystemTime::now());
    state.put(KIND, &name(path), text, now)?;
    let said = serde_json::json!({ "id": id_in(text) }).to_string();
    let mark = mark(path);
    if imux_kernel::dirs::read_kept(&mark).is_ok_and(|there| there == said) {
        return Ok(());
    }
    imux_kernel::dirs::write_whole(&mark, said.as_bytes())
        .map_err(|err| format!("{}: {err}", mark.display()))
}

/// `text` saved as the layout at `path`: why not, when it could not be.
pub(crate) fn save(path: &Path, text: &str) -> Result<(), String> {
    let file =
        || persist::save_text(path, text).map_err(|err| format!("{}: {err}", path.display()));
    match state(path) {
        Ok(None) => file(),
        Ok(Some(state)) => {
            put(&state, path, text)?;
            // A file from before: older than what is kept now.
            if path.exists() {
                crate::kept::set_aside(path).map_err(|err| format!("{}: {err}", path.display()))?;
            }
            Ok(())
        }
        // Still a file, so nothing in the database is left behind by it.
        Err(_) if path.exists() && !mark(path).exists() => file(),
        Err(why) => Err(why),
    }
}

/// The layout at `path` gone.
pub(crate) fn remove(path: &Path) -> Result<(), String> {
    let gone = |path: &Path| match std::fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            Err(format!("{}: {err}", path.display()))
        }
        _ => Ok(()),
    };
    gone(path)?;
    if mark(path).exists() {
        if let Some(state) = state(path)? {
            delete(&state, path)?;
        }
        gone(&mark(path))?;
    }
    Ok(())
}

#[cfg(feature = "store")]
fn delete(state: &State, path: &Path) -> Result<(), String> {
    state.delete(KIND, &name(path)).map(drop)
}

/// The layout at `from` moved to `to`, never over one there.
pub(crate) fn rename(from: &Path, to: &Path) -> Result<(), String> {
    if from.exists() || !mark(from).exists() {
        return crate::paths::move_new(from, to).map_err(|err| format!("{}: {err}", to.display()));
    }
    if exists(to) {
        return Err(format!("{}: there already", to.display()));
    }
    let state = state(from)?.ok_or("imux's database does not open here")?;
    copy(&state, from, to)?;
    remove(from)
}

#[cfg(feature = "store")]
fn copy(state: &State, from: &Path, to: &Path) -> Result<(), String> {
    match state.get(KIND, &name(from))? {
        Some(kept) => put(state, to, &kept.text),
        None => Ok(()),
    }
}

/// A build without the store never has a [`State`] to do these with.
#[cfg(not(feature = "store"))]
mod without {
    use super::{Loaded, Path, State, io};

    pub(super) fn read(state: &State, _: &Path) -> io::Result<Loaded> {
        match *state {}
    }
    pub(super) fn move_in(state: &State, _: &Path) -> Result<(), String> {
        match *state {}
    }
    pub(super) fn put(state: &State, _: &Path, _: &str) -> Result<(), String> {
        match *state {}
    }
    pub(super) fn delete(state: &State, _: &Path) -> Result<(), String> {
        match *state {}
    }
    pub(super) fn copy(state: &State, _: &Path, _: &Path) -> Result<(), String> {
        match *state {}
    }
}
#[cfg(not(feature = "store"))]
use without::{copy, delete, move_in, put, read};

#[cfg(all(test, feature = "store"))]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;

    fn folder(name: &str, keychain: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-layouts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let made = if keychain {
            dir.join("keychain")
        } else {
            dir.clone()
        };
        imux_kernel::dirs::private_dir(&made).unwrap();
        dir
    }

    fn layout(id: &str) -> String {
        const ONE_PANE: &str = r#"{"version":1,"tree":{"nodes":[{"value":null,"version":0},{"value":{"parent":null,"weight":1.0,"kind":{"container":{"layout":"splith","children":[{"idx":2,"version":1}],"focus":0,"label":null,"last_split":null}}},"version":1},{"value":{"parent":{"idx":1,"version":1},"weight":1.0,"kind":{"pane":1}},"version":1}],"workspaces":{"1":{"root":{"idx":1,"version":1},"name":"","fullscreen":null,"floating":[],"float_focus":null,"scope":null}},"current":1,"previous":null,"next_pane":2,"history":[1]},"panes":{"1":{"component":"terminal","label":null,"state":{"cwd":"/"},"model":{"start":{},"transitions":{},"emissions":{},"tried":0,"hit":0}}},"model":{"nodes":{"start":{},"transitions":{},"emissions":{},"tried":0,"hit":0},"workspaces":{"start":{},"transitions":{},"emissions":{},"tried":0,"hit":0},"commands":{"start":{},"transitions":{},"emissions":{},"tried":0,"hit":0},"keys":{"start":{},"transitions":{},"emissions":{},"tried":0,"hit":0},"steps":0},"id":"ID"}"#;
        ONE_PANE.replace("ID", id)
    }

    fn loaded(path: &Path) -> Option<String> {
        match load(path).unwrap() {
            Loaded::Session(state) => state.id,
            _ => None,
        }
    }

    #[test]
    fn a_layout_file_moves_to_the_database_and_is_kept_there() {
        let dir = folder("moves", true);
        let path = dir.join("a.b.json");
        std::fs::write(&path, layout("one")).unwrap();
        assert_eq!(loaded(&path).as_deref(), Some("one"));
        assert!(!path.exists() && exists(&path));
        assert!(dir.join("a.b.json.moved").exists(), "never deleted");
        assert_eq!(id(&path).as_deref(), Some("one"));
        assert!(!imux_kernel::kept::may_forget(&dir, "one", true));
        save(&path, &layout("two")).unwrap();
        assert_eq!(loaded(&path).as_deref(), Some("two"));
        assert_eq!(crate::paths::saved_sessions(&dir), ["a.b"]);

        let to = dir.join("c.json");
        rename(&path, &to).unwrap();
        assert!(!exists(&path));
        assert_eq!(loaded(&to).as_deref(), Some("two"));
        save(&path, &layout("three")).unwrap();
        assert!(rename(&path, &to).is_err(), "never over one there");
        remove(&to).unwrap();
        assert!(!exists(&to) && loaded(&to).is_none());
        assert!(imux_kernel::kept::may_forget(&dir, "two", true));
        crate::kept::close();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn with_no_keychain_a_layout_is_a_file() {
        let dir = folder("files", false);
        let path = dir.join("work.json");
        save(&path, &layout("one")).unwrap();
        assert!(path.exists() && !mark(&path).exists());
        assert_eq!(loaded(&path).as_deref(), Some("one"));
        assert!(path.exists());
        remove(&path).unwrap();
        assert!(!exists(&path));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_locked_keychain_never_loses_a_layout() {
        let dir = folder("locked", true);
        // Kept in the database before.
        std::fs::write(dir.join("keychain/LOCKED"), "").unwrap();
        std::fs::write(dir.join("kept.kept"), r#"{"id":"one"}"#).unwrap();
        let there = dir.join("kept.json");
        assert!(load(&there).is_err(), "not taken for none");
        assert!(save(&there, &layout("other")).is_err());
        assert!(!there.exists(), "nothing written in the open");
        assert!(remove(&there).is_err() && exists(&there));
        // Still a file: used and written as it is.
        let file = dir.join("file.json");
        std::fs::write(&file, layout("two")).unwrap();
        assert_eq!(loaded(&file).as_deref(), Some("two"));
        save(&file, &layout("three")).unwrap();
        assert_eq!(id(&file).as_deref(), Some("three"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
