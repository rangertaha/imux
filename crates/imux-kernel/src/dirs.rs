//! The folders imux and its extensions keep things in, found one way
//! everywhere: as the XDG Base Directory spec says, a variable that is
//! empty or not an absolute path is as if unset, so that nothing is ever
//! read from, or written to, the folder a program happens to run in.

use std::ffi::OsString;
use std::path::PathBuf;

/// What an environment variable holds, by name.
type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// The person's home folder: `$HOME`, else (Windows) `%USERPROFILE%`.
#[must_use]
pub fn home() -> Option<PathBuf> {
    home_in(&system)
}

/// The config folder: `$XDG_CONFIG_HOME`, else (Windows) `%APPDATA%`,
/// else `~/.config`.
#[must_use]
pub fn config_home() -> Option<PathBuf> {
    config_home_in(&system)
}

/// The state folder: `$XDG_STATE_HOME`, else (Windows) `%LOCALAPPDATA%`,
/// else `~/.local/state`.
#[must_use]
pub fn state_home() -> Option<PathBuf> {
    state_home_in(&system)
}

/// The runtime folder (sockets): `$XDG_RUNTIME_DIR`.
#[must_use]
pub fn runtime_dir() -> Option<PathBuf> {
    folder_var("XDG_RUNTIME_DIR")
}

/// A folder environment variable `name` names (imux's own, `IMUX_DIR`;
/// Windows', `APPDATA`), by the same rule: none when it is unset, empty
/// or not absolute. The one way a folder is read from the environment
/// outside this module (a test fails on another).
#[must_use]
pub fn folder_var(name: &str) -> Option<PathBuf> {
    absolute(&system, name)
}

/// How [`private_file`] opens a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Private {
    /// A new file: an error when one is there (a key, a certificate).
    New,
    /// Written to its end, made when missing (a log).
    Append,
    /// Written over, made when missing (a list kept whole).
    Replace,
}

/// File `path`, opened as `how` says: made its owner's alone (0600),
/// and the folders above it it needs made so too (0700), those already
/// there left as they are (a folder the person named keeps its mode).
/// The one way a private file is written: no call site picks a mode.
pub fn private_file(path: &std::path::Path, how: Private) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        && !parent.exists()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    match how {
        Private::New => options.write(true).create_new(true),
        Private::Append => options.append(true).create(true),
        Private::Replace => options.write(true).create(true).truncate(true),
    };
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// `path` with a leading `~` (`~`, `~/x`) the home folder, as it is
/// otherwise: none when it has one and there is no home folder (never
/// `~/x` taken as a folder named `~` where the program runs).
#[must_use]
pub fn expand_home(path: &str) -> Option<PathBuf> {
    expand_home_in(path, &system)
}

/// Makes folder `dir` (and those above it it needs) when missing, its
/// owner's alone (0700), and checks one that is there: a folder, not a
/// link, made its owner's alone, which only its owner can, so a folder
/// someone else made first (in `/tmp`) is an error, never written to.
/// On Windows, a user's own folders are private already.
pub fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    if !dir.exists() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other(format!(
            "{}: not a folder (a link, a file)",
            dir.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|err| {
            std::io::Error::new(
                err.kind(),
                format!("{}: not this user's: {err}", dir.display()),
            )
        })?;
    }
    Ok(())
}

fn system(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

fn absolute(env: Env<'_>, name: &str) -> Option<PathBuf> {
    env(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn windows(env: Env<'_>, name: &str) -> Option<PathBuf> {
    absolute(env, name).filter(|_| cfg!(windows))
}

fn home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "HOME").or_else(|| windows(env, "USERPROFILE"))
}

fn config_home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "XDG_CONFIG_HOME")
        .or_else(|| windows(env, "APPDATA"))
        .or_else(|| home_in(env).map(|home| home.join(".config")))
}

fn state_home_in(env: Env<'_>) -> Option<PathBuf> {
    absolute(env, "XDG_STATE_HOME")
        .or_else(|| windows(env, "LOCALAPPDATA"))
        .or_else(|| home_in(env).map(|home| home.join(".local").join("state")))
}

fn expand_home_in(path: &str, env: Env<'_>) -> Option<PathBuf> {
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with('/') || rest.starts_with(std::path::MAIN_SEPARATOR) => {
            &rest[1..]
        }
        _ => return Some(PathBuf::from(path)),
    };
    let home = home_in(env)?;
    Some(if rest.is_empty() {
        home
    } else {
        home.join(rest)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs = pairs.to_vec();
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_variable_empty_or_relative_is_as_if_unset() {
        let set = env(&[("HOME", "/home/a"), ("XDG_CONFIG_HOME", "/cfg")]);
        assert_eq!(config_home_in(&set), Some(PathBuf::from("/cfg")));
        for bad in ["", "relative/cfg", "."] {
            let pairs = [
                ("HOME", "/home/a"),
                ("XDG_CONFIG_HOME", bad),
                ("XDG_STATE_HOME", bad),
            ];
            let set = env(&pairs);
            assert_eq!(
                config_home_in(&set),
                Some(PathBuf::from("/home/a/.config")),
                "{bad:?}"
            );
            assert_eq!(
                state_home_in(&set),
                Some(PathBuf::from("/home/a/.local/state")),
                "{bad:?}"
            );
        }
        let homeless = env(&[("HOME", ""), ("XDG_CONFIG_HOME", "x")]);
        assert_eq!(home_in(&homeless), None);
        assert_eq!(config_home_in(&homeless), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_leading_tilde_is_the_home_folder_and_nothing_else_is() {
        let set = env(&[("HOME", "/home/a")]);
        let expanded = |path| expand_home_in(path, &set);
        assert_eq!(expanded("~/src/x"), Some(PathBuf::from("/home/a/src/x")));
        assert_eq!(expanded("~"), Some(PathBuf::from("/home/a")));
        assert_eq!(expanded("~other/x"), Some(PathBuf::from("~other/x")));
        assert_eq!(expanded("/srv/~/x"), Some(PathBuf::from("/srv/~/x")));
        // No home: none, never `~/x` where the program runs.
        let homeless = env(&[("HOME", "relative")]);
        assert_eq!(expand_home_in("~/x", &homeless), None);
        assert_eq!(
            expand_home_in("/abs", &homeless),
            Some(PathBuf::from("/abs"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_its_owners_alone_and_so_are_the_folders_made_for_it() {
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("imux-private-{}", std::process::id()));
        let path = base.join("made/key");
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
        };
        assert!(private_file(&path, Private::New).is_ok());
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&base.join("made")), 0o700);
        assert!(
            private_file(&path, Private::New).is_err(),
            "a new file is new"
        );
        for how in [Private::Append, Private::Append] {
            let wrote = private_file(&path, how).and_then(|mut file| file.write_all(b"x"));
            assert!(wrote.is_ok());
        }
        assert_eq!(std::fs::read(&path).unwrap_or_default(), b"xx");
        let wrote = private_file(&path, Private::Replace).and_then(|mut file| file.write_all(b"y"));
        assert!(wrote.is_ok());
        assert_eq!(std::fs::read(&path).unwrap_or_default(), b"y");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_folder_is_made_owner_only_and_a_link_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("imux-dirs-{}", std::process::id()));
        let dir = base.join("a/b");
        assert!(private_dir(&dir).is_ok());
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).map_or(0, |meta| meta.permissions().mode() & 0o777)
        };
        assert_eq!(mode(&dir), 0o700);
        // One there, too open: made its owner's alone.
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
        assert!(private_dir(&dir).is_ok());
        assert_eq!(mode(&dir), 0o700);
        // A link (where someone else's folder would be): refused.
        let link = base.join("link");
        let _ = std::os::unix::fs::symlink(&dir, &link);
        assert!(private_dir(&link).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
