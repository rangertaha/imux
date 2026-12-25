//! The mesh's records in imux store's database (`store.mesh.*`): its
//! configuration, its revocations, its peers' state and its doors. The
//! machine's own (the state folder's copy of the configuration, and
//! [`crate::records`]) are kept all the same, never older than
//! the store, and read when no store answers (mesh.toml too); the sockets' folder's `NAME.mesh` is
//! looked for then.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;
use crate::records::Records;
use crate::trust::Trust;

/// Whether a call's failure says no store runs (or none could be asked):
/// the files are used.
#[must_use]
pub fn absent(err: &str) -> bool {
    imux_kernel::client::store_absent(err)
}

/// How long a shell command waits for a session to answer for its store.
const ASK_WAIT: Duration = Duration::from_secs(3);

/// Calls `method` of session `session` (none: imux's own choice) through
/// the imux program: for a shell command, which has no session of its
/// own to ask with.
pub fn call(
    imux: &Path,
    session: Option<&str>,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    call_waiting(imux, session, method, params, ASK_WAIT)
}

/// [`call`], waiting `wait` for the answer. The parameters go on the
/// call's stdin, never its command line: what they hold (a network's key)
/// is no one else's to read with `ps`.
pub fn call_waiting(
    imux: &Path,
    session: Option<&str>,
    method: &str,
    params: &Value,
    wait: Duration,
) -> Result<Value, String> {
    use std::io::Write as _;
    let mut command = std::process::Command::new(imux);
    command.arg("call");
    if let Some(session) = session {
        command.args(["-t", session]);
    }
    let mut child = command
        .args([method, "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| format!("{}: {err}", imux.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Dropped once written: the call reads to its end.
        let _ = stdin.write_all(params.to_string().as_bytes());
    }
    // Read as it writes: an answer past what a pipe holds (64 KiB) would
    // otherwise keep the call from ending, and be taken for none.
    let read_all = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = read_all(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = read_all(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let since = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if since.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{method}: no session answered"));
            }
        }
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if status.success() {
        serde_json::from_slice(&stdout).map_err(|err| format!("{method}: {err}"))
    } else {
        Err(String::from_utf8_lossy(&stderr).trim().to_owned())
    }
}

/// The configuration a shell command's own node takes: the store's, as a
/// session answers for it, else what a node takes without one
/// ([`fallback`]).
pub fn command_config(
    imux: &Path,
    session: Option<&str>,
    path: &Path,
) -> Result<Option<Config>, String> {
    match call(imux, session, "store.mesh.config", &json!({})) {
        Ok(answer) if answer["config"].is_object() => Config::from_value(&answer["config"])
            .map(Some)
            .map_err(|err| format!("the store's mesh configuration: {err}")),
        _ => fallback(path, crate::config::state_dir().as_deref())?
            .map(|value| Config::from_value(&value))
            .transpose(),
    }
}

/// The revocations a shell command's own node holds: this machine's own
/// ([`Records`], never older than the store), joined to the store's when a session
/// answers for one; refused when either cannot be read, never taken for
/// fewer.
pub fn command_trust(imux: &Path, session: Option<&str>) -> Result<Trust, String> {
    let mut trust = match Records::here() {
        Some(records) => records.trust()?,
        None => Trust::default(),
    };
    match call(imux, session, "store.mesh.trust", &json!({})) {
        Ok(kept) => trust.join(Trust::from_value(&kept)?),
        // No store to ask (none runs, or no session): this machine's alone.
        Err(err) if absent(&err) || no_session(&err) => {}
        // One that is there but did not answer (in time, or at all): its
        // revocations unknown, so none taken for fewer.
        Err(err) => return Err(format!("the store's revocations: {err}")),
    }
    Ok(trust)
}

/// Whether `err` says no session runs to ask (imux's own words for it).
fn no_session(err: &str) -> bool {
    err.contains("no session ") && err.contains("`imux ls` lists them")
}

/// The store's configuration's copy in the mesh's state folder: the
/// store's word, kept where only imux writes, for when no store answers.
const COPY: &str = "config.json";

/// mesh.toml at `path`, read as written: what it names is checked as the
/// node takes it (reload, start), so a change (a leave) can be made to a
/// file that no longer checks.
pub fn file_config(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Config::unchecked_value_of(&text)
            .map(Some)
            .map_err(|err| format!("{}: {err}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("{}: {err}", path.display())),
    }
}

/// Configuration `config`, as the store holds it, copied into the state
/// folder `dir`, with what mesh.toml at `path` said then: a node that
/// finds no store takes the copy ([`fallback`]), never an older file.
pub fn keep_copy(config: &Value, path: &Path, dir: &Path) -> Result<(), String> {
    let copy = json!({
        "config": config,
        "path": path.display().to_string(),
        "file": file_config(path).ok().flatten(),
    });
    if read_copy(dir).as_ref() == Some(&copy) {
        return Ok(());
    }
    imux_kernel::dirs::private_dir(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let at = dir.join(COPY);
    imux_kernel::dirs::write_whole(&at, copy.to_string().as_bytes())
        .map_err(|err| format!("{}: {err}", at.display()))
}

/// Configuration `value` kept: its copy in the state folder `dir` first,
/// then in the store (`store`); when the store does not take it, the copy
/// put back as it was, so it never names what the store does not hold
/// (a join's new secrets' files, deleted as it fails).
pub fn keep_stored(
    value: &Value,
    path: &Path,
    dir: &Path,
    store: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<(), String> {
    let at = dir.join(COPY);
    let before =
        imux_kernel::dirs::read_kept(&at).map_err(|err| format!("{}: {err}", at.display()))?;
    keep_copy(value, path, dir)?;
    if let Err(err) = store(value) {
        let put_back = if before.is_empty() {
            std::fs::remove_file(&at).or_else(|err| match err.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(err),
            })
        } else {
            imux_kernel::dirs::write_whole(&at, before.as_bytes())
        };
        if let Err(not) = put_back {
            return Err(format!(
                "{err} (and its copy, {}, not put back: {not})",
                at.display()
            ));
        }
        return Err(err);
    }
    Ok(())
}

/// What a node takes when the store answers with configuration `store`.
#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    /// The store's.
    Store(Value),
    /// mesh.toml's, changed while no store answered (the store's
    /// unchanged since): to be kept in the store, in place of its own.
    Files(Value),
}

/// Said when mesh.toml and the store both changed while apart.
const BOTH_CHANGED: &str =
    "changed while no store answered, and the store's configuration changed too";

/// Whether a failure says mesh.toml and the store both changed.
#[must_use]
pub fn both_changed(err: &str) -> bool {
    err.contains(BOTH_CHANGED)
}

/// The store's configuration `store` weighed against mesh.toml at `path`
/// and the copy in the state folder `dir` ([`keep_copy`]): the store's,
/// unless mesh.toml changed since the copy was made (edited while no
/// store answered, a peer taken away, a role lowered), when mesh.toml's
/// is the newer word, kept in the store. When the store's changed since
/// the copy too, neither is taken: either could let back in a peer the
/// other took away.
pub fn settle(store: &Value, path: &Path, dir: Option<&Path>) -> Result<Settled, String> {
    let file = file_config(path)?;
    let copy = dir
        .and_then(read_copy)
        .filter(|copy| copy["config"].is_object() && copy["path"] == path.display().to_string());
    let (Some(copy), Some(file)) = (copy, file) else {
        return Ok(Settled::Store(store.clone()));
    };
    if copy["file"] == file || file == *store {
        Ok(Settled::Store(store.clone()))
    } else if copy["config"] == *store {
        Ok(Settled::Files(file))
    } else {
        Err(format!(
            "{} {BOTH_CHANGED}: neither is taken, either could let back in a peer the other took away; `imux mesh config import FILE` keeps the one to keep (`imux call store.mesh.config` shows the store's)",
            path.display()
        ))
    }
}

fn read_copy(dir: &Path) -> Option<Value> {
    let text = imux_kernel::dirs::read_kept(&dir.join(COPY)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The configuration a node takes when no store answers: the store's
/// last word, copied into the state folder `dir` ([`keep_copy`]), while
/// mesh.toml at `path` says what it said then; mesh.toml once it has
/// been changed since (by the person, or with no store running): theirs
/// is the configuration then.
pub fn fallback(path: &Path, dir: Option<&Path>) -> Result<Option<Value>, String> {
    let file = file_config(path)?;
    let copy = dir.and_then(read_copy);
    match copy {
        Some(copy)
            if copy["config"].is_object()
                && copy["path"] == path.display().to_string()
                && copy["file"] == file.clone().unwrap_or(Value::Null) =>
        {
            Ok(Some(copy["config"].clone()))
        }
        _ => Ok(file),
    }
}

/// The doors the store knows of for key `id`: only those in the sockets'
/// folder (which only its owner can open), never a path elsewhere.
#[must_use]
pub fn doors(imux: &Path, session: Option<&str>, id: &str) -> Vec<PathBuf> {
    let Ok(dir) = imux_kernel::dirs::socket_dir() else {
        return Vec::new();
    };
    let Ok(answer) = call(imux, session, "store.mesh.doors", &json!({ "id": id })) else {
        return Vec::new();
    };
    answer
        .as_array()
        .into_iter()
        .flatten()
        .filter(|door| session.is_none_or(|session| door["session"] == session))
        .filter_map(|door| door["path"].as_str().map(PathBuf::from))
        .filter(|path| {
            path.parent() == Some(dir.as_path())
                && path
                    .extension()
                    .is_some_and(|extension| extension == "mesh")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer bigger than a pipe holds (chunks found for a big file)
    /// comes back whole, not taken for no session.
    #[cfg(unix)]
    #[test]
    fn an_answer_past_what_a_pipe_holds_comes_back_whole() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("imux-stored-big-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = imux_kernel::dirs::private_dir(&dir);
        // A stand-in for imux call: the params read, 200 kB of JSON said.
        let imux = dir.join("imux");
        let script = "#!/bin/sh\ncat >/dev/null\nprintf '\"'\nhead -c 200000 /dev/zero | tr '\\0' a\nprintf '\"'\n";
        assert!(std::fs::write(&imux, script).is_ok());
        assert!(std::fs::set_permissions(&imux, std::fs::Permissions::from_mode(0o700)).is_ok());
        let answer = call_waiting(
            &imux,
            None,
            "store.chunks.find",
            &json!({}),
            Duration::from_secs(10),
        );
        assert_eq!(
            answer
                .as_ref()
                .map(|said| said.as_str().map_or(0, str::len)),
            Ok(200_000),
            "{:?}",
            answer.as_ref().err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_no_store_the_store_s_last_word_is_taken_until_mesh_toml_changes() {
        let dir = std::env::temp_dir().join(format!("imux-stored-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (path, state) = (dir.join("mesh.toml"), dir.join("state"));
        let _ = imux_kernel::dirs::private_dir(&dir);
        let write = |text: &str| imux_kernel::dirs::write_whole(&path, text.as_bytes());
        assert!(write("[peer.bob]\nid = \"x\"\n").is_ok());
        assert_eq!(
            fallback(&path, Some(&state))
                .ok()
                .flatten()
                .map(|c| c["peer"]["bob"]["id"].clone()),
            Some(json!("x"))
        );
        // The store took bob away: its copy is taken, not mesh.toml.
        let store = json!({ "peer": { "dash": { "id": "y" } } });
        assert!(keep_copy(&store, &path, &state).is_ok());
        assert_eq!(fallback(&path, Some(&state)).ok().flatten(), Some(store));
        // mesh.toml changed since: the person's word.
        assert!(write("[peer.eve]\nid = \"z\"\n").is_ok());
        let taken = fallback(&path, Some(&state))
            .ok()
            .flatten()
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(taken["peer"]["eve"]["id"], "z");
    }

    #[test]
    fn mesh_toml_changed_with_no_store_is_kept_when_it_comes_back_never_lost() {
        let dir = std::env::temp_dir().join(format!("imux-stored-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (path, state) = (dir.join("mesh.toml"), dir.join("state"));
        let _ = imux_kernel::dirs::private_dir(&dir);
        let write = |text: &str| imux_kernel::dirs::write_whole(&path, text.as_bytes());
        let both = "[peer.bob]\nid = \"b\"\n[peer.dash]\nid = \"d\"\n";
        assert!(write(both).is_ok());
        let store = file_config(&path).ok().flatten().unwrap_or_default();
        assert!(keep_copy(&store, &path, &state).is_ok());
        // Nothing changed: the store's.
        assert_eq!(
            settle(&store, &path, Some(&state)),
            Ok(Settled::Store(store.clone()))
        );
        // dash taken away while no store answered: mesh.toml's, to keep.
        assert!(write("[peer.bob]\nid = \"b\"\n").is_ok());
        let file = file_config(&path).ok().flatten().unwrap_or_default();
        assert_eq!(
            settle(&store, &path, Some(&state)),
            Ok(Settled::Files(file.clone()))
        );
        // The store changed too (another session, an admin): neither.
        let other = json!({ "peer": { "bob": { "id": "b" }, "dash": { "id": "d" }, "eve": { "id": "e" } } });
        let refused = settle(&other, &path, Some(&state));
        assert!(
            refused.as_ref().is_err_and(|err| both_changed(err)),
            "{refused:?}"
        );
        // Both the same: no matter.
        assert_eq!(
            settle(&file, &path, Some(&state)),
            Ok(Settled::Store(file.clone()))
        );
        // No copy (none ever made): the store's.
        let _ = std::fs::remove_dir_all(&state);
        assert_eq!(
            settle(&other, &path, Some(&state)),
            Ok(Settled::Store(other.clone()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_the_store_did_not_take_is_put_back() {
        let dir = std::env::temp_dir().join(format!("imux-stored-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (path, state) = (dir.join("mesh.toml"), dir.join("state"));
        let old = json!({ "pnet": "network-1.pnet" });
        let new = json!({ "pnet": "network-2.pnet" });
        // None before: none after.
        let failed = keep_stored(&new, &path, &state, |_| Err("the store failed".to_owned()));
        assert_eq!(failed, Err("the store failed".to_owned()));
        assert_eq!(read_copy(&state), None);
        assert_eq!(keep_stored(&old, &path, &state, |_| Ok(())), Ok(()));
        let failed = keep_stored(&new, &path, &state, |_| Err("the store failed".to_owned()));
        assert!(failed.is_err());
        let kept = read_copy(&state).map(|copy| copy["config"].clone());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, Some(old), "the copy names what the store holds");
    }
}
