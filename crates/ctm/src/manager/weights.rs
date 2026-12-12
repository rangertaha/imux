//! The tree weighed by signals: a pane weighs the failures of what it
//! runs since it was last cleared ([`crate::Component::failures`]), the
//! warnings and errors told about it not yet seen (with the failures, its
//! danger: [`Manager::pane_danger`]) and its lines matching the watch
//! since it was last seen ([`crate::Component::matches`], `:/ ERROR`);
//! a container the sum of
//! the panes under it, a workspace the sum of its panes, floating ones
//! too. The weights colour the containers' lines and the workspaces'
//! numbers (failures from the warning's colour to the danger's, matches
//! in the info colour), so a signal is seen from anywhere and followed
//! down to its pane (`errors next`, the leader's `e n`); `errors clear`
//! (`e c`) clears it, and a
//! pane's matches are seen once it is focused.

use super::Manager;
use crate::app::App;
use crate::command::ErrorsArg;
use crate::tree::{NodeId, PaneId};

/// The weight at which a line is wholly the danger's colour.
pub(crate) const FULL: u64 = 4;

/// What weighs on the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// Failures: a command that exited non-zero.
    Errors,
    /// Lines matching the watch, not yet seen.
    Matches,
    /// Warnings and errors told (`notify`, a program's escape), not yet
    /// seen.
    Notices,
}

impl<A: App> Manager<A> {
    /// Pane `id`'s weight of `signal`.
    #[must_use]
    pub fn pane_weight(&self, id: PaneId, signal: Signal) -> u64 {
        match signal {
            Signal::Errors => self.pane_errors(id),
            Signal::Matches => self.pane_matches(id),
            Signal::Notices => self.pane_notices(id),
        }
    }

    /// Node `id`'s weight of `signal`: the sum of its panes'.
    #[must_use]
    pub fn node_weight(&self, id: NodeId, signal: Signal) -> u64 {
        self.tree
            .panes_under(id)
            .into_iter()
            .map(|pane| self.pane_weight(pane, signal))
            .sum()
    }

    /// Workspace `n`'s weight of `signal`: the sum of its panes',
    /// floating too, a pane shown there by a place its pane's.
    #[must_use]
    pub fn workspace_weight(&self, n: u16, signal: Signal) -> u64 {
        self.shown_on(Some(n))
            .into_iter()
            .map(|id| self.pane_weight(id, signal))
            .sum()
    }

    /// What this view's tree shows on workspace `n` (none: on any), as
    /// the tree has them: each pane once, by the first of its own id and
    /// its places shown there. The one list a sum or a visit over a
    /// workspace reads, so a pane shown by a place is in it (its own id
    /// shown in another view, or nowhere) and one shown twice counts once.
    pub(crate) fn shown_on(&self, n: Option<u16>) -> Vec<PaneId> {
        let mut seen = std::collections::HashSet::new();
        self.tree
            .panes()
            .into_iter()
            .filter(|id| {
                self.tree
                    .workspace_of(*id)
                    .is_some_and(|ws| n.is_none_or(|n| n == ws))
            })
            .filter(|id| seen.insert((self.tree.workspace_of(*id), self.panes.pane_of(*id))))
            .collect()
    }

    /// Pane `id`'s weight of danger: its failures not cleared and the
    /// warnings and errors told about it not seen, together. The one
    /// weight everything that colours, paces or follows danger reads:
    /// the lines, the frames, the bar's numbers, `errors next|previous`.
    #[must_use]
    pub fn pane_danger(&self, id: PaneId) -> u64 {
        self.pane_errors(id) + self.pane_notices(id)
    }

    /// Node `id`'s weight of danger: the sum of its panes'.
    #[must_use]
    pub fn node_danger(&self, id: NodeId) -> u64 {
        self.node_weight(id, Signal::Errors) + self.node_weight(id, Signal::Notices)
    }

    /// Workspace `n`'s weight of danger: the sum of its panes'.
    #[must_use]
    pub fn workspace_danger(&self, n: u16) -> u64 {
        self.workspace_weight(n, Signal::Errors) + self.workspace_weight(n, Signal::Notices)
    }

    /// Whether anything weighs on pane `id`: danger or matches.
    #[must_use]
    pub fn pane_weighed(&self, id: PaneId) -> bool {
        self.pane_danger(id) + self.pane_matches(id) > 0
    }

    /// Pane `id`'s matches of the watch since it was last seen.
    #[must_use]
    pub fn pane_matches(&self, id: PaneId) -> u64 {
        self.panes.get(&id).map_or(0, |pane| {
            pane.instance.matches().saturating_sub(pane.seen_matches)
        })
    }

    /// Whether pane `id` is looked at: focused, and someone there (not
    /// away). The one test of "seen" for notices and matches: a frame
    /// drawn while no one looks sees nothing.
    pub(crate) fn looked_at(&self, id: PaneId) -> bool {
        self.away.is_none() && self.tree.focused() == Some(id)
    }

    /// The focused pane's matches seen: looked at, they weigh no more.
    pub(crate) fn see_matches(&mut self) {
        self.note_failures();
        if let Some(id) = self.tree.focused().filter(|id| self.looked_at(*id)) {
            if let Some(pane) = self.panes.get_mut(&id) {
                pane.seen_matches = pane.instance.matches();
            }
            self.see_notices(id);
        }
    }

    /// `watch <pattern>` / `watch off`: every pane's output watched for
    /// `pattern` from now on, or for nothing.
    pub(crate) fn set_watch(&mut self, pattern: Option<String>) {
        for pane in self.panes.values_mut() {
            pane.instance.watch(pattern.as_deref());
            pane.seen_matches = pane.instance.matches();
        }
        // The keys said as they are bound, never as the defaults have them.
        let next = self
            .key_of(&crate::command::Command::Matches(true))
            .unwrap_or_else(|| ":matches next".to_owned());
        self.message = Some(match &pattern {
            Some(pattern) => format!(
                "watching every pane for /{pattern}/ · a match out of sight marks its workspace ◆ · {next} goes there · :/ alone stops"
            ),
            None => "nothing watched".to_owned(),
        });
        self.watch = pattern;
    }

    /// `matches next|previous`: to the next pane with matches not seen.
    pub(crate) fn go_to_matches(&mut self, next: bool) {
        let Some(id) = self.step_to(Signal::Matches, next) else {
            self.message = Some(match &self.watch {
                Some(pattern) => format!("no unseen match of /{pattern}/"),
                None => "nothing watched: :/ PATTERN watches every pane".to_owned(),
            });
            return;
        };
        let matches = self.pane_matches(id);
        self.focus_pane(id);
        self.see_matches();
        self.message = Some(format!(
            "{}: {matches} line{} matching /{}/",
            self.pane_caption(id),
            if matches == 1 { "" } else { "s" },
            self.watch.as_deref().unwrap_or_default()
        ));
    }

    /// The pane `]` (`next`) or `[` goes to among those weighed by
    /// `signal`, from the focused one.
    fn step_to(&self, signal: Signal, next: bool) -> Option<PaneId> {
        let panes = self.panes_weighed(signal);
        let count = panes.len();
        if count == 0 {
            return None;
        }
        let at = self
            .tree
            .focused()
            .and_then(|focused| panes.iter().position(|id| *id == focused));
        let to = match (next, at) {
            (true, Some(at)) => (at + 1) % count,
            (false, Some(at)) => (at + count - 1) % count,
            (false, None) => count - 1,
            (true, None) => 0,
        };
        Some(panes[to])
    }

    /// The panes weighed by `signal` in this view, in the order `errors next` and
    /// `]m` visit them: by workspace, then as the tree has them. Errors
    /// are danger's: a pane weighed by a notice is gone to as one
    /// weighed by a failure, as its lines show it.
    #[must_use]
    pub fn panes_weighed(&self, signal: Signal) -> Vec<PaneId> {
        let weight = |id: PaneId| match signal {
            Signal::Errors => self.pane_danger(id),
            signal => self.pane_weight(id, signal),
        };
        // In this view's tree: one shown only elsewhere is not gone to; one
        // shown by a place is gone to there.
        let mut panes: Vec<(u16, usize, PaneId)> = self
            .shown_on(None)
            .into_iter()
            .enumerate()
            .filter(|(_, id)| weight(*id) > 0)
            .filter_map(|(at, id)| Some((self.tree.workspace_of(id)?, at, id)))
            .collect();
        panes.sort_unstable();
        panes.into_iter().map(|(.., id)| id).collect()
    }

    /// Pane `id`'s weight: its failures since it was last cleared.
    #[must_use]
    pub fn pane_errors(&self, id: PaneId) -> u64 {
        self.panes.get(&id).map_or(0, |pane| {
            pane.instance.failures().saturating_sub(pane.cleared)
        })
    }

    /// Node `id`'s weight of failures.
    #[must_use]
    pub fn node_errors(&self, id: NodeId) -> u64 {
        self.node_weight(id, Signal::Errors)
    }

    /// Workspace `n`'s weight of failures.
    #[must_use]
    pub fn workspace_errors(&self, n: u16) -> u64 {
        self.workspace_weight(n, Signal::Errors)
    }

    /// The panes with errors in this view, in the order `errors next` visits them.
    #[must_use]
    pub fn panes_with_errors(&self) -> Vec<PaneId> {
        self.panes_weighed(Signal::Errors)
    }

    /// Clears pane `id`'s errors, and its matches with them: its weight
    /// off the tree. How many errors it had.
    pub fn clear_pane_errors(&mut self, id: PaneId) -> u64 {
        let had = self.pane_errors(id);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.cleared = pane.instance.failures();
            pane.seen_matches = pane.instance.matches();
        }
        self.see_notices(id);
        had
    }

    /// `errors next|previous|clear`.
    pub(crate) fn errors(&mut self, arg: ErrorsArg) {
        match arg {
            ErrorsArg::Clear => {
                let Some(id) = self.tree.focused() else {
                    return;
                };
                let told = self.pane_notices(id) > 0;
                let matched = self.pane_matches(id) > 0;
                let had = self.clear_pane_errors(id);
                // What it cleared, said as it was: failures, notices and
                // matches seen.
                let mut said = Vec::new();
                if had > 0 {
                    said.push(format!(
                        "{had} error{} cleared",
                        if had == 1 { "" } else { "s" }
                    ));
                }
                if told {
                    said.push("its notices seen".to_owned());
                }
                if matched {
                    said.push("its matches seen".to_owned());
                }
                let cleared = (!said.is_empty()).then(|| said.join(", "));
                self.message = Some(match cleared {
                    None => "nothing weighs here".to_owned(),
                    Some(cleared) => {
                        // The panes `errors next` goes to: weighed by danger.
                        let left = self.panes_with_errors().len();
                        if left == 0 {
                            cleared
                        } else {
                            let next = self
                                .key_of(&crate::command::Command::Errors(ErrorsArg::Next))
                                .unwrap_or_else(|| ":errors next".to_owned());
                            format!(
                                "{cleared} · {next} goes to {left} pane{} more",
                                if left == 1 { "" } else { "s" }
                            )
                        }
                    }
                });
            }
            ErrorsArg::Next | ErrorsArg::Previous => {
                let Some(id) = self.step_to(Signal::Errors, arg == ErrorsArg::Next) else {
                    self.message = Some("no pane has errors".to_owned());
                    return;
                };
                // What weighs on it, said before focusing sees its notices.
                let errors = self.pane_errors(id);
                let told = self
                    .notices
                    .iter()
                    .rev()
                    .find(|notice| !notice.seen && notice.weight() > 0 && notice.pane == Some(id))
                    .map(|notice| notice.text.clone());
                self.focus_pane(id);
                let clear = self
                    .key_of(&crate::command::Command::Errors(ErrorsArg::Clear))
                    .unwrap_or_else(|| ":errors clear".to_owned());
                self.message = Some(match (errors, told) {
                    (0, Some(told)) => format!("{}: {told}", self.pane_caption(id)),
                    _ => format!(
                        "{}: {errors} error{} · {clear} clears",
                        self.pane_caption(id),
                        if errors == 1 { "" } else { "s" }
                    ),
                });
            }
        }
    }
}
