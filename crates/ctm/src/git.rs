//! What git says of a pane's directory, for its status line: the branch,
//! read from the repository's `HEAD` as it is asked, and the changes,
//! counted by `git status` on a thread of their own every few seconds
//! (a frame never waits on git).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// A repository's branch and the files changed in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Git {
    /// The branch, or the commit's first seven characters when none is
    /// checked out.
    pub(crate) branch: String,
    /// New files, untracked ones too.
    pub(crate) added: usize,
    /// Files changed.
    pub(crate) changed: usize,
    /// Files deleted.
    pub(crate) deleted: usize,
}

/// How long changes counted are taken as they are.
const FRESH: Duration = Duration::from_secs(3);

/// A repository's changes as last counted, and when.
#[derive(Default)]
struct Counted {
    at: Option<Instant>,
    counts: (usize, usize, usize),
    counting: bool,
}

fn counted() -> &'static Mutex<HashMap<PathBuf, Counted>> {
    static COUNTED: OnceLock<Mutex<HashMap<PathBuf, Counted>>> = OnceLock::new();
    COUNTED.get_or_init(Mutex::default)
}

/// The repository `dir` is in: its top directory and its git directory.
fn repository(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for top in dir.ancestors() {
        let dot = top.join(".git");
        if dot.is_dir() {
            return Some((top.to_owned(), dot));
        }
        // A worktree's or a submodule's: `gitdir: <path>`.
        if let Ok(text) = std::fs::read_to_string(&dot)
            && let Some(path) = text.trim().strip_prefix("gitdir: ")
        {
            return Some((top.to_owned(), top.join(path)));
        }
    }
    None
}

/// The branch `HEAD` names, else its commit, short.
fn branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: ") {
        Some(name) => name.strip_prefix("refs/heads/").unwrap_or(name).to_owned(),
        None => head.chars().take(7).collect(),
    })
}

/// Added, changed and deleted, as `git status --porcelain` lists them.
fn count(top: &Path) -> Option<(usize, usize, usize)> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(top)
        .args(["status", "--porcelain=v1", "--no-renames"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    Some(tally(&String::from_utf8_lossy(&out.stdout)))
}

/// Counts `git status --porcelain` lines: untracked or added, deleted,
/// the rest changed.
fn tally(listed: &str) -> (usize, usize, usize) {
    listed
        .lines()
        .fold((0, 0, 0), |(added, changed, deleted), line| {
            let status = line.get(..2).unwrap_or("");
            if status == "??" || status.starts_with('A') {
                (added + 1, changed, deleted)
            } else if status.contains('D') {
                (added, changed, deleted + 1)
            } else if status.trim().is_empty() {
                (added, changed, deleted)
            } else {
                (added, changed + 1, deleted)
            }
        })
}

/// What git says of `dir`: none when it is in no repository. The changes
/// are as last counted, a count started when they are stale.
pub(crate) fn of(dir: &Path) -> Option<Git> {
    let (top, git_dir) = repository(dir)?;
    let branch = branch(&git_dir)?;
    let mut all = counted().lock().unwrap_or_else(PoisonError::into_inner);
    let entry = all.entry(top.clone()).or_default();
    let stale = entry.at.is_none_or(|at| at.elapsed() > FRESH);
    if stale && !entry.counting {
        entry.counting = true;
        let spawned = std::thread::Builder::new()
            .name("ctm-git".to_owned())
            .spawn(move || {
                let counts = count(&top);
                let mut all = counted().lock().unwrap_or_else(PoisonError::into_inner);
                let entry = all.entry(top).or_default();
                entry.counting = false;
                entry.at = Some(Instant::now());
                entry.counts = counts.unwrap_or_default();
            });
        if spawned.is_err() {
            entry.counting = false;
        }
    }
    let (added, changed, deleted) = entry.counts;
    Some(Git {
        branch,
        added,
        changed,
        deleted,
    })
}

/// `path`, home as `~`.
pub(crate) fn short_path(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if !home.as_os_str().is_empty() => match path.strip_prefix(&home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        _ => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_lines_are_counted_by_their_status() {
        let listed = " M a.rs\nM  b.rs\n?? new.rs\nA  added.rs\n D gone.rs\nMM both.rs\n";
        assert_eq!(tally(listed), (2, 3, 1));
    }

    #[test]
    fn head_names_its_branch_or_its_commit() {
        let dir = std::env::temp_dir().join(format!("ctm-git-{}", std::process::id()));
        std::fs::create_dir_all(&dir).ok();
        std::fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").ok();
        assert_eq!(branch(&dir).as_deref(), Some("main"));
        std::fs::write(dir.join("HEAD"), "0123456789abcdef\n").ok();
        assert_eq!(branch(&dir).as_deref(), Some("0123456"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
