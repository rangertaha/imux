//! Extensions: programs a session starts and keeps running, each joining
//! its kernel as a service with the role its manifest gives it.
//!
//! A manifest is `~/.config/imux/extensions/NAME.toml`:
//!
//! ```toml
//! description = "Runs DAG plans"
//! command = ["my-extension", "--serve"]   # or one string, split on spaces
//! role = "operator"                        # viewer, operator (default), admin
//! autostart = true                         # default
//! ```
//!
//! A session starts every extension whose manifest says `autostart`,
//! starts it again when it ends (waiting longer each time), and gives it
//! `IMUX_EXTENSION` (its name) and `IMUX_EXTENSION_TOKEN`: joining with
//! that token (`imux service` sends it) gives it its manifest's role; its
//! output goes to `NAME.log` beside the session's socket.

use std::path::{Path, PathBuf};

use imux_kernel::Role;
use serde::Deserialize;

/// The built-in features a config can switch off (`service finder off`),
/// so an extension can take their place.
pub(crate) const BUILT_INS: [&str; 4] = ["finder", "panes", "sessions", "shell-integration"];

/// A command as a manifest writes it: words, or one line split on spaces.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum Words {
    Line(String),
    List(Vec<String>),
}

const fn yes() -> bool {
    true
}

const fn operator() -> Role {
    Role::Operator
}

/// A manifest as written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    command: Words,
    #[serde(default)]
    description: String,
    #[serde(default = "operator")]
    role: Role,
    #[serde(default = "yes")]
    autostart: bool,
}

/// An extension, as its manifest (or an `exec-service` line) says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Manifest {
    /// Its name: its manifest's file name.
    pub(crate) name: String,
    /// The program and its arguments.
    pub(crate) command: Vec<String>,
    /// What it does.
    pub(crate) description: String,
    /// The role it joins with.
    pub(crate) role: Role,
    /// Whether a session starts it.
    pub(crate) autostart: bool,
}

impl Manifest {
    /// Reads manifest `text`, named `name`.
    pub(crate) fn read(name: &str, text: &str) -> Result<Self, String> {
        let written: Written = toml::from_str(text).map_err(|err| err.to_string())?;
        let command = match written.command {
            Words::Line(line) => line.split_whitespace().map(str::to_owned).collect(),
            Words::List(words) => words,
        };
        if command.is_empty() {
            return Err("command is empty".to_owned());
        }
        Ok(Self {
            name: name.to_owned(),
            command,
            description: written.description,
            role: written.role,
            autostart: written.autostart,
        })
    }

    /// An extension from a config's `exec-service NAME CMD…` line: an
    /// admin, started with the session.
    pub(crate) fn from_line(name: &str, command: Vec<String>) -> Self {
        Self {
            name: name.to_owned(),
            command,
            description: "an exec-service line".to_owned(),
            role: Role::Admin,
            autostart: true,
        }
    }
}

/// The folder of manifests in config folder `config`.
pub(crate) fn folder(config: &Path) -> PathBuf {
    config.join("extensions")
}

/// The manifests in `folder`, by name; what does not read, said.
pub(crate) fn load(folder: &Path) -> (Vec<Manifest>, Vec<String>) {
    let mut manifests = Vec::new();
    let mut errors = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return (manifests, errors);
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !crate::paths::valid_name(name) {
            errors.push(format!("{}: names no extension", path.display()));
            continue;
        }
        match std::fs::read_to_string(&path)
            .map_err(|err| err.to_string())
            .and_then(|text| Manifest::read(name, &text))
        {
            Ok(manifest) => manifests.push(manifest),
            Err(err) => errors.push(format!("{}: {err}", path.display())),
        }
    }
    (manifests, errors)
}

/// Extension `name`'s manifest in `folder`: its path and text, or why
/// there is none (a name that is not a file's own is none).
pub(crate) fn manifest_of(folder: &Path, name: &str) -> Result<(PathBuf, String), String> {
    if !crate::paths::valid_name(name) {
        return Err(format!("no extension {name}: not a name"));
    }
    let path = folder.join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("no extension {name} ({}): {err}", path.display()))?;
    Ok((path, text))
}

/// Sets extension `name`'s `autostart` in its manifest in `folder`,
/// keeping the rest of the file as it is.
pub(crate) fn set_autostart(folder: &Path, name: &str, on: bool) -> Result<(), String> {
    let (path, text) = manifest_of(folder, name)?;
    let read = text.clone();
    let was = Manifest::read(name, &text)?;
    let line = format!("autostart = {on}");
    // The key's own line: `autostart` before its `=`, never a word of a
    // description that starts so.
    let is_key = |current: &str| {
        current
            .split_once('=')
            .is_some_and(|(key, _)| key.trim() == "autostart")
    };
    let mut found = false;
    let mut lines: Vec<String> = text
        .lines()
        .map(|current| {
            if !found && is_key(current) {
                found = true;
                line.clone()
            } else {
                current.to_owned()
            }
        })
        .collect();
    if !found {
        lines.push(line);
    }
    let mut text = lines.join("\n");
    text.push('\n');
    // Written only when it reads as it did but for `autostart` (a line
    // inside a string looks like a key): never a manifest changed else.
    if Manifest::read(name, &text)
        != Ok(Manifest {
            autostart: on,
            ..was
        })
    {
        return Err(format!(
            "{}: autostart not set in place: set it in the file",
            path.display()
        ));
    }
    // Whole or not at all (written beside, moved over), so a crash never
    // leaves it cut short; into the file a link points at (dotfiles), its
    // mode the person's as it was; changed since it was read: refused.
    imux_kernel::dirs::edit_theirs(&path, |now| (now == read).then_some(text))
        .map_err(|err| format!("{}: {err}", path.display()))
        .and_then(|written| {
            written
                .then_some(())
                .ok_or_else(|| format!("{}: changed while it was set: try again", path.display()))
        })
}

/// A secret for extension `name` to join with: never guessed.
pub(crate) fn token(name: &str) -> String {
    use std::fmt::Write as _;
    use std::hash::{BuildHasher, Hasher};
    let mut token = String::new();
    for n in 0..2u64 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write(name.as_bytes());
        hasher.write_u64(n);
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos()),
        );
        let _ = write!(token, "{:016x}", hasher.finish());
    }
    token
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_is_found_only_by_its_own_name() {
        let folder = std::env::temp_dir().join(format!("imux-ext-of-{}", std::process::id()));
        let inside = folder.join("extensions");
        std::fs::create_dir_all(&inside).unwrap_or_default();
        std::fs::write(folder.join("outside.toml"), "command = \"x\"\n").unwrap_or_default();
        std::fs::write(inside.join("dag.toml"), "command = \"x\"\n").unwrap_or_default();
        assert!(manifest_of(&inside, "dag").is_ok());
        let missing = manifest_of(&inside, "nope").err().unwrap_or_default();
        assert!(missing.starts_with("no extension nope"), "{missing}");
        let out = manifest_of(&inside, "../outside").err().unwrap_or_default();
        assert!(out.starts_with("no extension ../outside"), "{out}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn manifests_read_with_their_defaults() {
        let read = Manifest::read(
            "dag",
            "command = \"imux-dag --serve\"\ndescription = \"plans\"\n",
        );
        assert_eq!(
            read,
            Ok(Manifest {
                name: "dag".to_owned(),
                command: vec!["imux-dag".to_owned(), "--serve".to_owned()],
                description: "plans".to_owned(),
                role: Role::Operator,
                autostart: true,
            })
        );
        let listed = Manifest::read(
            "x",
            "command = [\"a b\", \"c\"]\nrole = \"viewer\"\nautostart = false\n",
        );
        assert_eq!(
            listed
                .as_ref()
                .map(|m| (m.command.len(), m.role, m.autostart)),
            Ok((2, Role::Viewer, false))
        );
        assert!(Manifest::read("x", "command = \"\"").is_err());
        assert!(Manifest::read("x", "command = \"a\"\nrole = \"root\"").is_err());
        assert!(
            Manifest::read("x", "command = \"a\"\nauto = true").is_err(),
            "unknown fields"
        );
    }

    #[test]
    fn autostart_is_switched_in_place() {
        let folder = std::env::temp_dir().join(format!("imux-ext-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&folder);
        let path = folder.join("dag.toml");
        let _ = std::fs::write(&path, "# plans\ncommand = \"imux-dag\"\n");
        assert_eq!(set_autostart(&folder, "dag", false), Ok(()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(text, "# plans\ncommand = \"imux-dag\"\nautostart = false\n");
        assert_eq!(set_autostart(&folder, "dag", true), Ok(()));
        let (manifests, errors) = load(&folder);
        assert_eq!(errors, Vec::<String>::new());
        assert!(manifests[0].autostart);
        assert!(set_autostart(&folder, "nope", true).is_err());
        // A description's line that looks like the key is left as written.
        let tricky = "command = \"imux-dag\"\ndescription = \"\"\"\nautostart = true is the default\n\"\"\"\nautostart = true\n";
        let _ = std::fs::write(&path, tricky);
        assert!(set_autostart(&folder, "dag", false).is_err());
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some(tricky));
        let _ = std::fs::remove_dir_all(folder);
    }
}
