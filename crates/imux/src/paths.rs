//! Where sessions' sockets live: one a session, by name, in a folder only
//! its owner can open.

use std::io;
use std::path::{Path, PathBuf};

/// The session `imux` attaches to when none is named.
pub(crate) const DEFAULT_SESSION: &str = "0";

/// The folder of sockets: `$IMUX_DIR`, else `$XDG_RUNTIME_DIR/imux`, else
/// (as tmux's) `/tmp/imux-$USER`. Each by the XDG rule (one empty or
/// relative is as if unset). The person's `IMUX_DIR` is theirs: kept as
/// it is, refused unless it is theirs alone. imux's own is made, and
/// kept, its owner's alone: one someone else made first is refused.
pub(crate) fn socket_dir() -> io::Result<PathBuf> {
    if let Some(named) = imux_kernel::dirs::folder_var("IMUX_DIR") {
        imux_kernel::dirs::own_dir(&named)?;
        return Ok(named);
    }
    let dir = imux_kernel::dirs::runtime_dir().map_or_else(
        || {
            let user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "user".to_owned());
            std::env::temp_dir().join(format!("imux-{user}"))
        },
        |runtime| runtime.join("imux"),
    );
    imux_kernel::dirs::private_dir(&dir)?;
    Ok(dir)
}

/// The folder of saved layouts: `$XDG_STATE_HOME/imux`, else
/// `~/.local/state/imux`; made, its owner's alone, when missing.
pub(crate) fn state_dir() -> io::Result<PathBuf> {
    let base = imux_kernel::dirs::state_home()
        .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
    let dir = base.join("imux");
    imux_kernel::dirs::private_dir(&dir)?;
    Ok(dir)
}

/// The person's home folder: `$HOME`, else (Windows) `%USERPROFILE%`.
pub(crate) fn home() -> Option<PathBuf> {
    imux_kernel::dirs::home()
}

/// Session `name`'s saved layout.
pub(crate) fn saved(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

/// The sessions with a saved layout in `dir`, sorted.
pub(crate) fn saved_sessions(dir: &Path) -> Vec<String> {
    with_suffix(dir, ".json")
}

/// Whether `name` can name a session: a file name's worth of letters,
/// digits, `-`, `_` and `.`, not starting with `.`.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The socket of session `name`.
pub(crate) fn socket(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

/// The log of session `name`'s server: what it says once it has no
/// terminal.
pub(crate) fn log(dir: &Path, name: &str) -> PathBuf {
    log_of(&socket(dir, name))
}

/// The log of the session whose socket is `socket`: the one way a log's
/// name is made.
pub(crate) fn log_of(socket: &Path) -> PathBuf {
    socket.with_extension("log")
}

/// The log of extension `extension` of session `session`: named with a
/// `+`, which no session's name holds, so no session's own log is ever
/// an extension's (`a.b`'s log is not `a`'s extension `b`'s).
pub(crate) fn extension_log(dir: &Path, session: &str, extension: &str) -> PathBuf {
    dir.join(format!("{session}+{extension}.log"))
}

/// The files session `name` owns, by name: its socket, its server's log
/// and its saved layout (none with no state folder). A name is free when
/// none is there; one moved to a new name goes whole, never over another's.
pub(crate) struct Owned {
    pub(crate) socket: PathBuf,
    pub(crate) log: PathBuf,
    pub(crate) saved: Option<PathBuf>,
}

impl Owned {
    /// Session `name`'s, its socket in `dir`, its layout in `state`.
    pub(crate) fn of(dir: &Path, state: Option<&Path>, name: &str) -> Self {
        Self {
            socket: socket(dir, name),
            log: log(dir, name),
            saved: state.map(|state| saved(state, name)),
        }
    }

    /// Why name `name` (these its files) is taken, if it is. A socket
    /// no session answers at (its server killed) is no session: it is
    /// taken over, as a new session's bind takes it.
    pub(crate) fn taken(&self, name: &str) -> Option<String> {
        if crate::transport::answers(&self.socket) {
            return Some(format!("there is a session {name} already"));
        }
        if self.socket.exists() && std::fs::remove_file(&self.socket).is_err() {
            return Some(format!(
                "{}: left by a session gone, and kept",
                self.socket.display()
            ));
        }
        // An ended session's log takes no name: a session started or
        // renamed to it writes over it.
        self.saved
            .as_ref()
            .is_some_and(|saved| saved.exists())
            .then(|| format!("there is a saved session {name} (imux new -s {name} restores it)"))
    }
}

/// Moves file `from` to `to`, never over a file there (linked, then the
/// old name removed): the check that `to` is free and the move cannot
/// disagree. `from` missing is no error.
pub(crate) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Err(err) if err.kind() == io::ErrorKind::NotFound && !from.exists() => Ok(()),
        Err(err) => Err(err),
        Ok(()) => std::fs::remove_file(from),
    }
}

/// The names of the sockets in `dir`, sorted: sessions, live or not.
pub(crate) fn sessions(dir: &Path) -> Vec<String> {
    with_suffix(dir, ".sock")
}

/// The first number no session has, running (its socket in `dir`) or
/// saved: a session started with no name never takes a saved one's
/// layout.
pub(crate) fn free_name(dir: &Path) -> String {
    let mut taken = sessions(dir);
    if let Ok(state) = state_dir() {
        taken.extend(saved_sessions(&state));
    }
    (0..10_000u32)
        .map(|n| n.to_string())
        .find(|name| !taken.contains(name))
        .unwrap_or_else(|| DEFAULT_SESSION.to_owned())
}

/// The names of the files in `dir` ending in `suffix`, sorted.
fn with_suffix(dir: &Path, suffix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|file| file.strip_suffix(suffix))
                .filter(|name| valid_name(name))
                .map(str::to_owned)
        })
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_file_names() {
        assert!(valid_name("work"));
        assert!(valid_name("0"));
        assert!(valid_name("a.b-c_d"));
        assert!(!valid_name(""));
        assert!(!valid_name(".hidden"));
        assert!(!valid_name("a/b"));
        assert!(!valid_name("a b"));
    }
}
