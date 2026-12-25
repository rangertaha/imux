//! Speculation: the work of the person's likely next action done while
//! they pause, from the operator's model ([`i3tui_tiles::Components::speculate`]),
//! and thrown away when they do something else.
//!
//! What is done early: a shell, started for a pane likely to open (`open`,
//! `workspace new`), so that the pane shows its prompt at once instead of
//! after the shell's start (its rc files: often a few hundred
//! milliseconds). One at most, let go after [`Warm::KEPT`] unused. When
//! the early shells keep going unused, none is started for a while
//! ([`Warm::HOLD`]). What it saves and wastes is counted ([`Stats`]),
//! for `operator.read` and `:stats`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::shell::Shell;
use crate::term::{Spawn, Terminal};

/// The actions a pane of the default terminal follows.
const OPENS_A_SHELL: [&str; 3] = ["open", "open terminal", "workspace new"];

/// What speculation did, for the session's reports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub(crate) struct Stats {
    /// Shells started early.
    pub(crate) started: u32,
    /// Of them, taken by a pane that opened.
    pub(crate) used: u32,
    /// Of them, let go unused (old, or the session's environment changed).
    pub(crate) wasted: u32,
    /// Milliseconds of shells' starts the person did not wait for.
    pub(crate) saved_ms: u64,
    /// Times none was started for a while, as too many went unused.
    pub(crate) held_off: u32,
    /// Times `find`'s lines were made early (the history, the panes that
    /// changed), as it was likely to open.
    pub(crate) finds_prefetched: u32,
    /// Times `find` opened, and the milliseconds they took.
    pub(crate) finds: u32,
    pub(crate) finds_ms: u64,
    /// Times `find` opened made early with nothing left to read.
    pub(crate) finds_ready: u32,
    /// Panes' lines (and the history, as one) taken as kept as `find`
    /// opened, and read again.
    pub(crate) lines_kept: u32,
    pub(crate) lines_read: u32,
    /// Tests built early after a build ([`crate::warmup`]), and of them
    /// those whose build ended well.
    pub(crate) tests_warmed: u32,
    pub(crate) tests_built: u32,
}

impl Stats {
    /// `find` opened in `ms`, `kept` of what it lists taken as kept and
    /// `read` read again, made early since it last opened or not.
    pub(crate) fn found(&mut self, kept: u32, read: u32, prefetched: bool, ms: u64) {
        self.finds += 1;
        self.finds_ms += ms;
        self.lines_kept += kept;
        self.lines_read += read;
        if prefetched && read == 0 {
            self.finds_ready += 1;
        }
    }
}

/// What a shell started early was started with: a pane opened later
/// takes it only when it would start the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Started {
    env: BTreeMap<String, String>,
    plain: bool,
    cwd: Option<PathBuf>,
}

impl Started {
    fn now(shell: &Shell) -> Self {
        Self {
            env: shell
                .env
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            plain: shell.plain_shells.load(Ordering::Relaxed),
            cwd: std::env::current_dir().ok(),
        }
    }
}

/// A shell started early, waiting for a pane.
struct Spare {
    pane: Terminal,
    born: Instant,
    born_ms: u64,
    started: Started,
    /// The folder it was told to start in.
    folder: Option<PathBuf>,
}

/// The shell started early, if one is, and how well they have paid off.
pub(crate) struct Warm {
    spare: Option<Spare>,
    /// How often an early shell was used lately: from 0 to 1, each one
    /// used or let go moving it a fifth of the way.
    score: f64,
    /// None is started until then.
    hold_until: Option<Instant>,
    /// The folder the last shell opened from a pane started in, where the
    /// next most likely does: an early one starts there.
    folder: Option<PathBuf>,
}

impl Default for Warm {
    fn default() -> Self {
        Self {
            spare: None,
            score: 0.5,
            hold_until: None,
            folder: None,
        }
    }
}

impl Warm {
    /// How long a shell started early waits for a pane.
    const KEPT: Duration = Duration::from_mins(1);
    /// How long none is started once they keep going unused.
    const HOLD: Duration = Duration::from_mins(10);
    /// The score under which none is started for a while.
    const LEAST_SCORE: f64 = 0.2;

    /// Whether `guesses` hold an action a terminal pane follows.
    pub(crate) fn wanted(guesses: &[(String, f64)]) -> bool {
        guesses
            .iter()
            .any(|(action, _)| OPENS_A_SHELL.contains(&action.as_str()))
    }

    /// A shell opens in `folder`: the next early one starts there.
    pub(crate) fn opened_in(&mut self, folder: PathBuf) {
        self.folder = Some(folder);
    }

    /// What an early shell is started as.
    fn plain(&self) -> Spawn {
        Spawn {
            cwd: self.folder.clone().filter(|folder| folder.is_dir()),
            ..Spawn::default()
        }
    }

    /// A shell started now, if the person will likely open a pane and
    /// none waits already.
    pub(crate) fn speculate(&mut self, guesses: &[(String, f64)], shell: &Arc<Shell>) {
        if self.spare.is_some() || !Self::wanted(guesses) {
            return;
        }
        if self.hold_until.is_some_and(|until| Instant::now() < until) {
            return;
        }
        self.hold_until = None;
        let _span = i3tui_tiles::trace::span("imux.speculate.shell");
        let started = Started::now(shell);
        if let Ok(pane) = Terminal::spawn(self.plain(), shell) {
            self.spare = Some(Spare {
                pane,
                born: Instant::now(),
                born_ms: crate::term::now_ms(),
                started,
                folder: self.folder.clone().filter(|folder| folder.is_dir()),
            });
            Self::count(shell, |stats| stats.started += 1);
        }
    }

    /// The shell started early, for a pane of `spawn` opening now: when
    /// it would start the same, is alive, and not old.
    pub(crate) fn take(&mut self, spawn: &Spawn, shell: &Arc<Shell>) -> Option<Terminal> {
        let plain = Spawn {
            cwd: None,
            ..spawn.clone()
        };
        if plain != Spawn::default() {
            return None;
        }
        let spare = self.spare.take()?;
        if spare.born.elapsed() >= Self::KEPT
            || spare.pane.exited()
            || spare.started != Started::now(shell)
            || spare.folder != spawn.cwd
        {
            self.let_go(shell);
            return None;
        }
        // What the person did not wait for: the shell's start, as far
        // as it got (its last output, its prompt, when it went quiet).
        let now = crate::term::now_ms();
        let ready = spare.pane.last_output_ms().unwrap_or(now).min(now);
        let saved = ready.saturating_sub(spare.born_ms);
        self.score = self.score * 0.8 + 0.2;
        Self::count(shell, |stats| {
            stats.used += 1;
            stats.saved_ms += saved;
        });
        Some(spare.pane)
    }

    /// The early shell let go when old.
    pub(crate) fn settle(&mut self, shell: &Arc<Shell>) {
        if self
            .spare
            .as_ref()
            .is_some_and(|spare| spare.born.elapsed() >= Self::KEPT || spare.pane.exited())
        {
            self.spare = None;
            self.let_go(shell);
        }
    }

    /// An early shell went unused: counted, and none for a while when
    /// too many have.
    fn let_go(&mut self, shell: &Arc<Shell>) {
        self.spare = None;
        self.score *= 0.8;
        let hold = self.score < Self::LEAST_SCORE;
        if hold {
            self.hold_until = Some(Instant::now() + Self::HOLD);
            self.score = 0.35;
        }
        Self::count(shell, |stats| {
            stats.wasted += 1;
            if hold {
                stats.held_off += 1;
            }
        });
    }

    fn count(shell: &Shell, change: impl FnOnce(&mut Stats)) {
        change(
            &mut shell
                .speculation
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_action_opening_a_terminal_wants_a_shell() {
        let guess = |action: &str| vec![(action.to_owned(), 0.5)];
        assert!(Warm::wanted(&guess("open")));
        assert!(Warm::wanted(&guess("workspace new")));
        assert!(!Warm::wanted(&guess("open chat")));
        assert!(!Warm::wanted(&guess("split v")));
        assert!(!Warm::wanted(&[]));
    }

    #[test]
    fn early_shells_going_unused_hold_off_for_a_while() {
        let shell = Arc::new(Shell::default());
        let mut warm = Warm::default();
        // 0.5, 0.4, 0.32, 0.256, 0.2048, then under 0.2: held off.
        for _ in 0..4 {
            warm.let_go(&shell);
            assert!(warm.hold_until.is_none());
        }
        warm.let_go(&shell);
        assert!(warm.hold_until.is_some());
        let stats = *shell
            .speculation
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        assert_eq!((stats.wasted, stats.held_off), (5, 1));
        // Held off: no shell started, however likely.
        warm.speculate(&[("open".to_owned(), 0.9)], &shell);
        assert!(warm.spare.is_none());
    }
}
