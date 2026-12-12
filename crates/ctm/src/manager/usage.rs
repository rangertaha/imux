//! The panes ranked by use, as frecency ([`ctm_core::usage`]): a visit
//! counts when the focus leaves a pane it stayed on, with the time it
//! stayed; a key typed into it counts a little. The ranking walks with
//! `rank more|less` (on the workspace, or the session's), orders the pane
//! search, tints the titles, paces the drawing of the little used, and
//! answers `focus predicted` where the model has learned nothing.

use super::Manager;
use crate::app::App;
use crate::tree::PaneId;
use ctm_core::usage::now_ms;

/// How long the focus stays on a pane for it to count as a visit: less
/// is passing through.
const DWELL: std::time::Duration = std::time::Duration::from_millis(500);

/// How long after a step `rank more|less` walks the same ranking.
const WALK: std::time::Duration = std::time::Duration::from_secs(3);

/// The share of its workspace's most used pane's score under which a
/// pane is little used: drawn less often while out of focus.
pub(crate) const LITTLE: f64 = 0.25;

impl<A: App> Manager<A> {
    /// Counts the visit of the pane the focus has left, when it stayed
    /// long enough, and notes where it is now.
    pub(crate) fn count_visit(&mut self) {
        if self.away.is_some() {
            return;
        }
        let focused = self.tree.focused();
        if self.focus_since.map(|(id, _)| id) == focused {
            return;
        }
        if let Some((left, since)) = self.focus_since.take()
            && since.elapsed() >= DWELL
            && let Some(pane) = self.panes.get_mut(&left)
        {
            let dwell = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
            pane.usage.visited(dwell, now_ms());
        }
        self.focus_since = focused.map(|id| (id, std::time::Instant::now()));
        if let Some(id) = focused {
            self.operator_focused(id);
        }
    }

    /// Whether anyone is there to use the panes (a client attached whose
    /// terminal has the focus): the visit on when they go is counted to
    /// then, and the next begins when they come back, so a pane left
    /// focused overnight does not gain the night.
    pub fn set_away(&mut self, away: bool) {
        if away == self.away.is_some() {
            return;
        }
        if away {
            // The focus "leaves": the visit counted to now.
            if let Some((left, since)) = self.focus_since.take()
                && since.elapsed() >= DWELL
                && let Some(pane) = self.panes.get_mut(&left)
            {
                let dwell = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
                pane.usage.visited(dwell, now_ms());
            }
            self.away = Some(std::time::Instant::now());
        } else {
            self.away = None;
            self.count_visit();
        }
    }

    /// Pane `id`'s use now: its score, with the visit it is on counted.
    #[must_use]
    pub fn pane_usage(&self, id: PaneId) -> f64 {
        let Some(pane) = self.panes.get(&id) else {
            return 0.0;
        };
        let mut usage = pane.usage;
        if let Some((on, since)) = self.focus_since
            && on == id
            && since.elapsed() >= DWELL
        {
            let dwell = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
            usage.visited(dwell, now_ms());
        }
        usage.score_at(now_ms())
    }

    /// The panes of this view's tree by use, the most used first (of
    /// equals, as the tree has them): workspace `n`'s, or all.
    #[must_use]
    pub fn ranked(&self, n: Option<u16>) -> Vec<PaneId> {
        let mut panes: Vec<(f64, usize, PaneId)> = self
            .all_panes()
            .into_iter()
            .enumerate()
            .filter(|(_, id)| {
                self.tree
                    .workspace_of(*id)
                    .is_some_and(|ws| n.is_none_or(|n| n == ws))
            })
            .map(|(at, id)| (self.pane_usage(id), at, id))
            .collect();
        panes.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        panes.into_iter().map(|(.., id)| id).collect()
    }

    /// Pane `id`'s use as a share of its workspace's most used pane's,
    /// 0 to 1: its heat.
    #[must_use]
    pub fn pane_heat(&self, id: PaneId) -> f64 {
        let Some(n) = self.tree.workspace_of(id) else {
            return 0.0;
        };
        let most = self
            .panes
            .keys()
            .filter(|other| self.tree.workspace_of(**other) == Some(n))
            .map(|other| self.pane_usage(*other))
            .fold(0.0, f64::max);
        if most <= 0.0 {
            return 0.0;
        }
        (self.pane_usage(id) / most).clamp(0.0, 1.0)
    }

    /// The most used pane of the workspace showing, but the focused one.
    #[must_use]
    pub fn most_used_other(&self) -> Option<PaneId> {
        let focused = self.tree.focused();
        self.ranked(Some(self.tree.current()))
            .into_iter()
            .find(|id| Some(*id) != focused && self.pane_usage(*id) > 0.0)
    }

    /// `rank more|less [session]`: to the pane next more (or less) used
    /// than the focused one, on this workspace or in the session, round
    /// from the end to the start.
    pub(crate) fn rank_step(&mut self, more: bool, session: bool) {
        let fresh = || {
            if session {
                self.ranked(None)
            } else {
                self.ranked(Some(self.tree.current()))
            }
        };
        let ranking = match &self.walk {
            Some((was_session, ranking, at))
                if *was_session == session
                    && at.elapsed() < WALK
                    // A pane closed since: the ranking is stale, never a
                    // step to a pane that is gone.
                    && ranking
                        .iter()
                        .all(|id| self.panes.contains_key(id) && self.tree.leaf(*id).is_some())
                    && self
                        .tree
                        .focused()
                        .is_some_and(|focused| ranking.contains(&focused)) =>
            {
                ranking.clone()
            }
            _ => fresh(),
        };
        let count = ranking.len();
        let at = self
            .tree
            .focused()
            .and_then(|focused| ranking.iter().position(|id| *id == focused));
        let (Some(at), true) = (at, count > 1) else {
            self.message = Some(if session {
                "no other pane to rank".to_owned()
            } else {
                "no other pane on this workspace".to_owned()
            });
            return;
        };
        let to = if more {
            (at + count - 1) % count
        } else {
            (at + 1) % count
        };
        let id = ranking[to];
        if !self.focus_pane(id) {
            self.walk = None;
            self.fail(format!("pane {id} is gone"));
            return;
        }
        self.message = Some(format!(
            "{}: #{} of {} most used{}",
            self.pane_caption(id),
            to + 1,
            count,
            if session { " in the session" } else { " here" }
        ));
        self.walk = Some((session, ranking, std::time::Instant::now()));
    }

    /// Each pane's use, for a host to publish (`usage.panes`): number,
    /// workspace, score, visits, time focused, keys typed, the most used
    /// first.
    #[must_use]
    pub fn usage_report(&self) -> serde_json::Value {
        let panes: Vec<serde_json::Value> = self
            .ranked(None)
            .into_iter()
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                Some(serde_json::json!({
                    "pane": id.get(),
                    "name": self.pane_name(id),
                    "workspace": self.tree.workspace_of(id),
                    "score": (self.pane_usage(id) * 1000.0).round() / 1000.0,
                    "visits": pane.usage.uses,
                    "focus_ms": pane.usage.focus_ms,
                    "keys": pane.usage.keys,
                }))
            })
            .collect();
        let now = now_ms();
        let top = |book: &ctm_core::usage::Book| -> Vec<serde_json::Value> {
            book.ranked(now)
                .into_iter()
                .take(50)
                .map(|(name, score, uses)| {
                    serde_json::json!({
                        "name": name,
                        "score": (score * 1000.0).round() / 1000.0,
                        "uses": uses,
                    })
                })
                .collect()
        };
        serde_json::json!({
            "panes": panes,
            "keys": top(&self.model.key_use),
            "commands": top(&self.model.command_use),
        })
    }
}
