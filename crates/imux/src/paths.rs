//! Where sessions' sockets live: one a session, by name, in a folder only
//! its owner can open.

use std::io;
use std::path::{Path, PathBuf};

/// The session `imux` attaches to when none is named.
pub(crate) const DEFAULT_SESSION: &str = "0";

/// The folder of sockets ([`imux_kernel::dirs::socket_dir`]).
pub(crate) fn socket_dir() -> io::Result<PathBuf> {
    imux_kernel::dirs::socket_dir()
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
    let mut names = with_suffix(dir, ".json");
    names.extend(with_suffix(dir, &format!(".{}", imux_kernel::kept::MARK)));
    names.sort();
    names.dedup();
    names
}

/// The most bytes a session's name may have.
pub(crate) const LONGEST_NAME: usize = 64;

/// Whether `name` can name a session: a file name's worth of letters,
/// digits, `-`, `_` and `.`, not starting with `.`.
pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= LONGEST_NAME
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The socket of session `name`.
pub(crate) fn socket(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

/// Where session id `id` says its socket is now
/// (`$XDG_STATE_HOME/imux/ids/ID.socket`): written as it starts and as it
/// is renamed, which never changes its id, so a program finds its own
/// session by the id it was given (`IMUX_SESSION_ID`), never another
/// that took the name since. None for a word that is not plainly an id.
pub(crate) fn id_socket(id: &str) -> Option<PathBuf> {
    let plain = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric());
    if !plain {
        return None;
    }
    imux_kernel::dirs::state_home().map(|home| home.join("imux/ids").join(format!("{id}.socket")))
}

/// The socket session id `id` said it is at ([`id_socket`]), if it said.
pub(crate) fn socket_of_id(id: &str) -> Option<PathBuf> {
    let text = imux_kernel::dirs::read_kept(&id_socket(id)?).ok()?;
    let text = text.trim_end_matches('\n');
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// The most bytes a Unix socket's path may hold: it is kept in a field
/// of a fixed size (108 bytes on Linux, 104 on macOS and the BSDs), its
/// last byte the NUL that ends it.
#[cfg(unix)]
const SOCKET_PATH_MOST: usize = if cfg!(any(target_os = "linux", target_os = "android")) {
    107
} else {
    103
};

/// Whether session `name`'s socket, `socket`, can be made: a path too
/// long for a Unix socket cannot be bound or reached (no limit where
/// the socket is a file, on Windows). Checked before a session is
/// started or renamed to the name, never found out after.
#[cfg_attr(
    not(unix),
    expect(clippy::unnecessary_wraps, reason = "refused only on unix")
)]
pub(crate) fn socket_fits(socket: &Path, name: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let len = socket.as_os_str().as_bytes().len();
        if len > SOCKET_PATH_MOST {
            return Err(format!(
                "session {name}'s socket, {}, is {len} bytes, past the {SOCKET_PATH_MOST} a socket's path may be: a shorter name, or a shorter IMUX_DIR",
                socket.display()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = (socket, name);
    Ok(())
}

/// The log of session `name`'s server: what it says once it has no
/// terminal.
pub(crate) fn log(dir: &Path, name: &str) -> PathBuf {
    log_of(&socket(dir, name))
}

/// The log of one attempt to start session `name`, by the program with
/// process `starter`: what the server says until it is the session's
/// (then moved to [`log`]), so a start that loses a race to another
/// never writes in, or empties, the winner's log.
pub(crate) fn starting_log(dir: &Path, name: &str, starter: u32) -> PathBuf {
    dir.join(format!("{name}.log.{starter}"))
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
        if self.socket.exists() && crate::transport::remove_dead(&self.socket).is_err() {
            return Some(format!(
                "{}: left by a session gone, and kept",
                self.socket.display()
            ));
        }
        // An ended session's log takes no name: a session started or
        // renamed to it writes over it.
        self.saved
            .as_ref()
            .is_some_and(|saved| crate::layouts::exists(saved))
            .then(|| {
                format!("there is a saved session {name} (imux new --session={name} restores it)")
            })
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

    #[cfg(unix)]
    #[test]
    fn a_socket_path_too_long_to_bind_does_not_fit() {
        let dir = Path::new("/tmp/imux-someone");
        assert!(socket_fits(&socket(dir, "work"), "work").is_ok());
        let long = "a".repeat(64);
        let deep = Path::new("/tmp").join("d".repeat(40));
        let too_long = socket(&deep, &long);
        let why = socket_fits(&too_long, &long);
        assert!(why.is_err_and(|why| why.contains("shorter name")));
        // The limit is the one binding has: one byte under it binds.
        let at = |len: usize| {
            let base = Path::new("/tmp");
            let room = len - "/tmp/.sock".len();
            socket(base, &"b".repeat(room))
        };
        let fits = at(SOCKET_PATH_MOST);
        assert!(socket_fits(&fits, "b").is_ok());
        let bound = std::os::unix::net::UnixListener::bind(&fits);
        let _ = std::fs::remove_file(&fits);
        assert!(bound.is_ok(), "{bound:?}");
        let past = at(SOCKET_PATH_MOST + 1);
        assert!(socket_fits(&past, "b").is_err());
        assert!(std::os::unix::net::UnixListener::bind(&past).is_err());
    }
}
