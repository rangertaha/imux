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

/// `path` with a leading `~` (`~`, `~/x`) the home folder; as it is
/// otherwise, and when there is no home folder.
#[must_use]
pub fn expand_home(path: &str) -> PathBuf {
    expand_home_in(path, &system)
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

fn expand_home_in(path: &str, env: Env<'_>) -> PathBuf {
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with('/') || rest.starts_with(std::path::MAIN_SEPARATOR) => {
            &rest[1..]
        }
        _ => return PathBuf::from(path),
    };
    match home_in(env) {
        Some(home) if rest.is_empty() => home,
        Some(home) => home.join(rest),
        None => PathBuf::from(path),
    }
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
        assert_eq!(
            expand_home_in("~/src/x", &set),
            PathBuf::from("/home/a/src/x")
        );
        assert_eq!(expand_home_in("~", &set), PathBuf::from("/home/a"));
        assert_eq!(expand_home_in("~other/x", &set), PathBuf::from("~other/x"));
        assert_eq!(expand_home_in("/srv/~/x", &set), PathBuf::from("/srv/~/x"));
        let homeless = env(&[("HOME", "relative")]);
        assert_eq!(expand_home_in("~/x", &homeless), PathBuf::from("~/x"));
    }
}
