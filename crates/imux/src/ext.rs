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
//! imux's own extensions are part of it (`imux mesh`, `imux store`,
//! `imux fleet`, `imux dag`, `imux agents`, `imux search`): each is
//! known without a manifest, off until `imux NAME enable` (a manifest of
//! `autostart = true`, its command and role imux's own) or `imux NAME
//! start` (this session, until it stops). A manifest of one of those
//! names that gives a command runs that instead.
//!
//! A session starts every extension whose manifest says `autostart`,
//! starts it again when it ends (waiting longer each time), and gives it
//! `IMUX_EXTENSION` (its name) and `IMUX_EXTENSION_TOKEN`: joining with
//! that token (`imux service` sends it) gives it its manifest's role; its
//! output goes to `SESSION+NAME.log` beside the session's socket.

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

/// A manifest as written: imux's own extensions need neither command
/// nor role.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    command: Option<Words>,
    #[serde(default)]
    description: String,
    role: Option<Role>,
    #[serde(default = "yes")]
    autostart: bool,
}

/// One of imux's own extensions: run as `imux NAME ARGS…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BuiltIn {
    /// Its name: `imux NAME`.
    pub(crate) name: &'static str,
    /// What follows its name when a session runs it.
    pub(crate) args: &'static [&'static str],
    /// The role it joins with.
    pub(crate) role: Role,
    /// What it does.
    pub(crate) description: &'static str,
    /// Whether this imux was built with it (`mesh` and `store` are
    /// features: a build for the BSDs leaves them out).
    pub(crate) built: bool,
}

/// imux's own extensions, part of the imux program.
pub(crate) const OWN: [BuiltIn; 6] = [
    BuiltIn {
        name: "mesh",
        args: &[],
        role: Role::Admin,
        description: "the mesh: this session on many machines, over WireGuard",
        built: cfg!(feature = "mesh"),
    },
    BuiltIn {
        name: "store",
        args: &[],
        role: Role::Operator,
        description: "the session's history, kept in a database: events, runs, output, the mesh's records",
        built: cfg!(feature = "store"),
    },
    BuiltIn {
        name: "fleet",
        args: &[],
        role: Role::Operator,
        description: "machines in panes: ssh, Kubernetes, Docker and mesh nodes",
        built: true,
    },
    BuiltIn {
        name: "dag",
        args: &["--serve"],
        role: Role::Operator,
        description: "plans of tasks run in panes, as a DAG (:dag PLAN)",
        built: true,
    },
    BuiltIn {
        name: "agents",
        args: &[],
        role: Role::Operator,
        description: "AI agent CLIs in panes, each in a worktree of its own",
        built: true,
    },
    BuiltIn {
        name: "search",
        args: &[],
        role: Role::Operator,
        description: "what panes show, found by meaning",
        built: true,
    },
];

/// imux's own extension `name`, if it is one.
pub(crate) fn own(name: &str) -> Option<BuiltIn> {
    OWN.into_iter().find(|own| own.name == name)
}

impl BuiltIn {
    /// The command a session runs it with, as it is shown: this imux
    /// program, its name, its arguments ([`runnable`] makes it the very
    /// binary running).
    pub(crate) fn command(&self) -> Vec<String> {
        let imux = imux_kernel::process::program_path()
            .map_or_else(|_| "imux".to_owned(), |path| path.display().to_string());
        [imux, self.name.to_owned()]
            .into_iter()
            .chain(self.args.iter().map(|&arg| arg.to_owned()))
            .collect()
    }

    /// Its manifest when none is written: known, not started.
    pub(crate) fn manifest(&self) -> Manifest {
        Manifest {
            name: self.name.to_owned(),
            command: self.command(),
            description: self.description.to_owned(),
            role: self.role,
            autostart: false,
            line: false,
        }
    }
}

/// `command` as a session starts it: one that runs this imux program (its
/// path as found at startup) runs the very binary the session runs
/// (`/proc/self/exe` on Linux), never the file installed there since:
/// an extension started after an upgrade speaks the session's protocol,
/// not the new build's.
pub(crate) fn runnable(mut command: Vec<String>) -> Vec<String> {
    let path = imux_kernel::process::program_path().ok();
    if let (Some(first), Some(path), Ok(this)) = (
        command.first_mut(),
        path,
        imux_kernel::process::this_program(),
    ) && Path::new(first.as_str()) == path
    {
        *first = this.display().to_string();
    }
    command
}

/// `manifests` (those written), and imux's own extensions none of them
/// names: every extension there is, one a name.
pub(crate) fn with_own(mut manifests: Vec<Manifest>) -> Vec<Manifest> {
    for own in OWN.into_iter().filter(|own| own.built) {
        if !manifests.iter().any(|manifest| manifest.name == own.name) {
            manifests.push(own.manifest());
        }
    }
    manifests
}

/// A manifest of imux's own extension `name` written when there is none
/// (`autostart = false`, the rest imux's own), so it can be switched.
pub(crate) fn write_own(folder: &Path, name: &str) -> Result<(), String> {
    if own(name).is_none() {
        return Ok(());
    }
    // One there, even one that cannot be read or does not parse, is the
    // person's: never written over.
    let path = folder.join(format!("{name}.toml"));
    match std::fs::symlink_metadata(&path) {
        Ok(_) => return manifest_of(folder, name).map(drop),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("{}: {err}", path.display())),
    }
    // The folder is the person's, as their config's is: made 0700 when
    // missing (by the write), else taken as it is, as reading the
    // manifests in it ([`load`]) and switching one ([`set_autostart`])
    // take it: one rule for the folder, never one for writing alone.
    let text = format!(
        "# imux's own: `imux {name} enable` starts it with every session\nautostart = false\n"
    );
    imux_kernel::dirs::write_whole(&path, text.as_bytes())
        .map_err(|err| format!("{}: {err}", path.display()))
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
    /// Whether a config's `exec-service` line says it (switched in the
    /// config, never by a manifest).
    #[serde(skip)]
    pub(crate) line: bool,
}

impl Manifest {
    /// Whether `other` is the same program run the same way: whether it
    /// starts with a session and what it says it does aside, which
    /// change nothing in one running (never started again for them).
    pub(crate) fn runs_as(&self, other: &Self) -> bool {
        Self {
            autostart: other.autostart,
            description: other.description.clone(),
            ..self.clone()
        } == *other
    }
}

impl Manifest {
    /// Reads manifest `text`, named `name`.
    pub(crate) fn read(name: &str, text: &str) -> Result<Self, String> {
        let written: Written = toml::from_str(text).map_err(|err| err.to_string())?;
        let builtin = own(name);
        let command = match (written.command, builtin) {
            (Some(Words::Line(line)), _) => line.split_whitespace().map(str::to_owned).collect(),
            (Some(Words::List(words)), _) => words,
            (None, Some(builtin)) => builtin.command(),
            (None, None) => return Err("no command".to_owned()),
        };
        // A manifest written for the program it was before it was part of
        // imux (`imux-dag --serve`): imux's own now, its arguments with it.
        let command = match (builtin, command.split_first()) {
            (Some(builtin), Some((program, args)))
                if Path::new(program)
                    .file_name()
                    .is_some_and(|file| file == format!("imux-{name}").as_str()) =>
            {
                let mut own = builtin.command();
                own.truncate(2);
                own.extend(args.iter().cloned());
                own
            }
            _ => command,
        };
        if command.is_empty() {
            return Err("command is empty".to_owned());
        }
        let description = match (written.description.is_empty(), builtin) {
            (true, Some(builtin)) => builtin.description.to_owned(),
            _ => written.description,
        };
        Ok(Self {
            name: name.to_owned(),
            command,
            description,
            role: written
                .role
                .or(builtin.map(|builtin| builtin.role))
                .unwrap_or_else(operator),
            autostart: written.autostart,
            line: false,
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
            line: true,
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
            // imux's own, not built into this imux: never started (it
            // would only fail, again and again), said once.
            Ok(_) if own(name).is_some_and(|own| !own.built) => errors.push(format!(
                "{}: {name} is not built into this imux (its default features)",
                path.display()
            )),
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
                let (key, value) = current.split_once('=').unwrap_or((current, ""));
                let after = value.trim_start().trim_start_matches(char::is_alphabetic);
                format!("{key}= {on}{after}")
            } else {
                current.to_owned()
            }
        })
        .collect();
    if !found {
        lines.push(format!("autostart = {on}"));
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

/// The logs of session `session`'s extensions in sockets' folder `dir`
/// (`SESSION+NAME.log`, and `.log.1` rotated beside it), whatever
/// extension wrote them: a session's name holds no `+`, so none is
/// another session's.
pub(crate) fn logs_of(dir: &Path, session: &str) -> Vec<PathBuf> {
    let prefix = format!("{session}+");
    let mut logs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix(&prefix)
                        .and_then(|rest| {
                            rest.strip_suffix(".log")
                                .or_else(|| rest.strip_suffix(".log.1"))
                        })
                        .is_some_and(|extension| !extension.is_empty())
                })
        })
        .collect();
    logs.sort();
    logs
}

/// What is one process's alone, never inherited
/// ([`imux_kernel::process::OWN_ENV`]): taken out of every environment a
/// session starts a process with, panes' through `term::environment`,
/// every other program's through [`imux_kernel::process::command`].
pub(crate) const OWN_ENV: [&str; 4] = imux_kernel::process::OWN_ENV;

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

    #[cfg(unix)]
    #[test]
    fn an_own_manifest_is_written_where_manifests_are_read() {
        use std::os::unix::fs::PermissionsExt as _;
        let base = std::env::temp_dir().join(format!("imux-ext-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // Missing: made, its owner's alone.
        let fresh = base.join("made");
        assert_eq!(write_own(&fresh, "dag"), Ok(()));
        let mode = std::fs::metadata(&fresh).map_or(0, |meta| meta.permissions().mode() & 0o777);
        // One the person made, open to their group: read, so written.
        let open = base.join("open");
        let _ = std::fs::create_dir_all(&open);
        let _ = std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o775));
        let _ = std::fs::write(open.join("watcher.toml"), "command = \"x\"\n");
        let read = load(&open).0.len();
        let written = write_own(&open, "dag");
        let found = load(&open).0.len();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(mode, 0o700);
        assert_eq!(read, 1);
        assert_eq!(written, Ok(()));
        assert_eq!(found, 2);
    }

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
    fn a_built_in_runs_this_very_binary_and_a_description_restarts_nothing() {
        let command = runnable(own("dag").map(|dag| dag.command()).unwrap_or_default());
        if cfg!(target_os = "linux") {
            assert_eq!(command[0], "/proc/self/exe");
        }
        assert_eq!(command[1..], ["dag", "--serve"]);
        // Another program's is as written.
        assert_eq!(runnable(vec!["x".to_owned()]), ["x"]);
        let was = Manifest::from_line("x", vec!["x".to_owned()]);
        let reworded = Manifest {
            description: "other words".to_owned(),
            autostart: false,
            ..was.clone()
        };
        assert!(was.runs_as(&reworded));
        let moved = Manifest {
            command: vec!["y".to_owned()],
            ..was.clone()
        };
        assert!(!was.runs_as(&moved));
    }

    #[test]
    fn a_session_s_logs_are_its_own_extensions_only() {
        let dir = std::env::temp_dir().join(format!("imux-ext-logs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for name in [
            "a+dag.log",
            "a+dag.log.1",
            "a.log",
            "ab+dag.log",
            "a+.log",
            "b+x.log",
        ] {
            let _ = std::fs::write(dir.join(name), b"");
        }
        let names: Vec<String> = logs_of(&dir, "a")
            .iter()
            .filter_map(|path| path.file_name()?.to_str().map(str::to_owned))
            .collect();
        assert_eq!(names, ["a+dag.log", "a+dag.log.1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifests_read_with_their_defaults() {
        let read = Manifest::read(
            "dag",
            "command = \"my-dag --serve\"\ndescription = \"plans\"\n",
        );
        assert_eq!(
            read,
            Ok(Manifest {
                name: "dag".to_owned(),
                command: vec!["my-dag".to_owned(), "--serve".to_owned()],
                description: "plans".to_owned(),
                role: Role::Operator,
                autostart: true,
                line: false,
            })
        );
        // The program it was before it was part of imux: imux's own now.
        let was = Manifest::read("dag", "command = \"/usr/bin/imux-dag --serve\"\n");
        assert_eq!(
            was.map(|manifest| manifest.command[1..].to_vec()),
            Ok(vec!["dag".to_owned(), "--serve".to_owned()])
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
        // What is said beside it stays.
        let _ = std::fs::write(&path, "command = \"imux-dag\"\nautostart = true  # plans\n");
        assert_eq!(set_autostart(&folder, "dag", false), Ok(()));
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(text, "command = \"imux-dag\"\nautostart = false  # plans\n");
        // A description's line that looks like the key is left as written.
        let tricky = "command = \"imux-dag\"\ndescription = \"\"\"\nautostart = true is the default\n\"\"\"\nautostart = true\n";
        let _ = std::fs::write(&path, tricky);
        assert!(set_autostart(&folder, "dag", false).is_err());
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some(tricky));
        let _ = std::fs::remove_dir_all(folder);
    }
}
