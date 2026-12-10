//! The mesh's records in imux store's database (`store.mesh.*`): its
//! configuration, its revocations, its peers' state and its doors. The
//! files (`mesh.toml`, the state folder's `revoked` and `revocations`,
//! `audit.log`, the sockets' folder's `NAME.mesh`) are kept or read only
//! when no store answers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;

/// Whether a call's failure says no store runs (or none could be asked):
/// the files are used.
#[must_use]
pub fn absent(err: &str) -> bool {
    err.contains("no store extension is running") || err.contains("no method store.")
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
    let since = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if since.elapsed() < wait => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{method}: no session answered"));
            }
        }
    }
    let out = child.wait_with_output().map_err(|err| err.to_string())?;
    if out.status.success() {
        serde_json::from_slice(&out.stdout).map_err(|err| format!("{method}: {err}"))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// The configuration a shell command's own node takes: the store's, as a
/// session answers for it, else the file at `path`'s.
pub fn command_config(
    imux: &Path,
    session: Option<&str>,
    path: &Path,
) -> Result<Option<Config>, String> {
    match call(imux, session, "store.mesh.config", &json!({})) {
        Ok(answer) if answer["config"].is_object() => Config::from_value(&answer["config"])
            .map(Some)
            .map_err(|err| format!("the store's mesh configuration: {err}")),
        _ => Config::load(path),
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
