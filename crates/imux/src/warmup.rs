//! Tests warmed after a build: when a build ends well in a pane and the
//! person has mostly run the tests next after that same build, the tests
//! are built in the background meanwhile (`cargo test --no-run`, `go test
//! -run ^$`), so the run they type next only runs them. Part of
//! speculation ([`crate::speculate`]): off with it (`speculate off`).
//!
//! It only builds: nothing it starts runs a test, and its output goes
//! nowhere. One a folder at once, at a low priority, and its work is the
//! build tool's own cache, which the person's run then finds.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};

use crate::shell::Shell;

/// Builds seen before their history is trusted.
const LEAST_SEEN: u32 = 3;

/// The build tool's words the warm-up keeps from the build: what picks
/// the packages and how they are built, each with its value.
const CARGO_KEPT: [(&str, bool); 9] = [
    ("-p", true),
    ("--package", true),
    ("--workspace", false),
    ("--all-features", false),
    ("--no-default-features", false),
    ("-F", true),
    ("--features", true),
    ("--release", false),
    ("--target", true),
];

/// What warms the tests a build is followed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Warmup {
    /// The command that builds them, and runs none.
    pub(crate) command: Vec<String>,
    /// Which tool's tests: what a line running them starts with.
    tool: Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Cargo,
    Go,
}

impl Warmup {
    /// What warms the tests after `line`, a build: none for any other
    /// line (`cargo build -p imux` warms `cargo test --no-run -p imux`;
    /// `go build ./cmd/...`, `go test -run ^$ ./cmd/...`).
    pub(crate) fn of(line: &str) -> Option<Self> {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["cargo", "build" | "b" | "check" | "c", rest @ ..] => {
                let mut command =
                    vec!["cargo".to_owned(), "test".to_owned(), "--no-run".to_owned()];
                let mut rest = rest.iter();
                while let Some(word) = rest.next() {
                    // `--features=x` as `--features x`.
                    let (name, joined) = word.split_once('=').unwrap_or((word, ""));
                    let Some((_, valued)) = CARGO_KEPT.iter().find(|(kept, _)| *kept == name)
                    else {
                        continue;
                    };
                    command.push((*word).to_owned());
                    if *valued && joined.is_empty() {
                        command.extend(rest.next().map(|value| (*value).to_owned()));
                    }
                }
                Some(Self {
                    command,
                    tool: Tool::Cargo,
                })
            }
            ["go", "build", rest @ ..] => {
                let packages: Vec<String> = rest
                    .iter()
                    .filter(|word| !word.starts_with('-'))
                    .map(|word| (*word).to_owned())
                    .collect();
                let mut command = vec![
                    "go".to_owned(),
                    "test".to_owned(),
                    "-run".to_owned(),
                    "^$".to_owned(),
                ];
                if packages.is_empty() {
                    command.push("./...".to_owned());
                } else {
                    command.extend(packages);
                }
                Some(Self {
                    command,
                    tool: Tool::Go,
                })
            }
            _ => None,
        }
    }

    /// Whether `line` runs this tool's tests.
    pub(crate) fn runs_tests(&self, line: &str) -> bool {
        let words: Vec<&str> = line.split_whitespace().take(2).collect();
        matches!(
            (self.tool, words.as_slice()),
            (Tool::Cargo, ["cargo", "test" | "t" | "nextest"]) | (Tool::Go, ["go", "test"])
        )
    }
}

/// Whether a build followed `seen` times by its tests `followed` times is
/// to be warmed after: seen enough, and tested next at least half of the
/// time.
pub(crate) const fn trusted(seen: u32, followed: u32) -> bool {
    seen >= LEAST_SEEN && followed * 2 >= seen
}

/// The folders whose tests are being built now.
static WARMING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Builds the tests `warmup` names in `cwd` on a thread of its own, unless
/// some are being built there already: counted in the session's
/// speculation, started and how it ended. Whether it started.
pub(crate) fn start(warmup: &Warmup, cwd: &Path, shell: &std::sync::Arc<Shell>) -> bool {
    if !WARMING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(cwd.to_owned())
    {
        return false;
    }
    let (command, folder, shell) = (
        warmup.command.clone(),
        cwd.to_owned(),
        std::sync::Arc::clone(shell),
    );
    let started = std::thread::Builder::new()
        .name("imux-warmup".to_owned())
        .spawn(move || {
            count(&shell, |stats| stats.tests_warmed += 1);
            let built = low(&command)
                .current_dir(&folder)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success());
            if built {
                count(&shell, |stats| stats.tests_built += 1);
            }
            WARMING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&folder);
        });
    if started.is_err() {
        WARMING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(cwd);
    }
    started.is_ok()
}

/// `command`, at a low priority where there is `nice`: the person's own
/// work goes first.
fn low(command: &[String]) -> Command {
    let mut built;
    if cfg!(unix) && Path::new("/usr/bin/nice").exists() {
        built = imux_kernel::process::command("/usr/bin/nice");
        built.args(["-n", "10"]).args(command);
    } else {
        built = imux_kernel::process::command(&command[0]);
        built.args(&command[1..]);
    }
    built
}

fn count(shell: &Shell, change: impl FnOnce(&mut crate::speculate::Stats)) {
    change(
        &mut shell
            .speculation
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_warms_its_own_packages_tests_and_nothing_else_does() {
        let warm = |line: &str| Warmup::of(line).map(|warmup| warmup.command.join(" "));
        assert_eq!(
            warm("cargo build -p imux --release").as_deref(),
            Some("cargo test --no-run -p imux --release")
        );
        assert_eq!(
            warm("cargo check --workspace --features=x --all-targets -j 4").as_deref(),
            Some("cargo test --no-run --workspace --features=x")
        );
        assert_eq!(warm("cargo b").as_deref(), Some("cargo test --no-run"));
        assert_eq!(warm("go build").as_deref(), Some("go test -run ^$ ./..."));
        assert_eq!(
            warm("go build -v ./cmd/...").as_deref(),
            Some("go test -run ^$ ./cmd/...")
        );
        assert_eq!(warm("cargo test"), None);
        assert_eq!(warm("make"), None);
        assert_eq!(warm("cargo"), None);
    }

    #[test]
    fn a_tools_tests_are_known_by_their_line() {
        let (Some(cargo), Some(go)) = (Warmup::of("cargo build"), Warmup::of("go build")) else {
            panic!("builds");
        };
        assert!(cargo.runs_tests("cargo test -p imux"));
        assert!(cargo.runs_tests("cargo t"));
        assert!(cargo.runs_tests("cargo nextest run"));
        assert!(!cargo.runs_tests("cargo build"));
        assert!(!cargo.runs_tests("go test ./..."));
        assert!(go.runs_tests("go test ./..."));
        assert!(!go.runs_tests("cargo test"));
    }

    #[test]
    fn a_build_is_warmed_after_once_seen_and_mostly_tested_next() {
        assert!(!trusted(2, 2), "seen too few times");
        assert!(trusted(3, 2));
        assert!(trusted(4, 2));
        assert!(!trusted(5, 2));
    }
}
