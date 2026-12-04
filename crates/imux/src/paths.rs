//! Where sessions' sockets live: one a session, by name, in a folder only
//! its owner can open.

use std::io;
use std::path::{Path, PathBuf};

/// The session `imux` attaches to when none is named.
pub(crate) const DEFAULT_SESSION: &str = "0";

/// The folder of sockets: `$IMUX_DIR`, else `$XDG_RUNTIME_DIR/imux`, else
/// `/tmp/imux-$USER`; made, readable by its owner alone, when missing.
pub(crate) fn socket_dir() -> io::Result<PathBuf> {
    let dir = std::env::var_os("IMUX_DIR").map_or_else(
        || {
            std::env::var_os("XDG_RUNTIME_DIR").map_or_else(
                || {
                    let user = std::env::var("USER")
                        .or_else(|_| std::env::var("USERNAME"))
                        .unwrap_or_else(|_| "user".to_owned());
                    std::env::temp_dir().join(format!("imux-{user}"))
                },
                |runtime| PathBuf::from(runtime).join("imux"),
            )
        },
        PathBuf::from,
    );
    private_dir(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&dir)?.permissions().mode();
        if mode & 0o077 != 0 {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(dir)
}

/// The folder of saved layouts: `$XDG_STATE_HOME/imux`, else
/// `~/.local/state/imux`; made, its owner's alone, when missing.
pub(crate) fn state_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|_| cfg!(windows))
        })
        .or_else(|| home().map(|home| home.join(".local").join("state")))
        .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
    let dir = base.join("imux");
    private_dir(&dir)?;
    Ok(dir)
}

/// Makes folder `dir` when missing, its owner's alone (on Windows, a
/// user's own folders are already).
fn private_dir(dir: &Path) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// The person's home folder: `$HOME`, else (Windows) `%USERPROFILE%`.
pub(crate) fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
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
    dir.join(format!("{name}.log"))
}

/// The names of the sockets in `dir`, sorted: sessions, live or not.
pub(crate) fn sessions(dir: &Path) -> Vec<String> {
    with_suffix(dir, ".sock")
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
