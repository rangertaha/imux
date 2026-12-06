//! What the model is asked: the pane and the workspace most likely to
//! follow, and what each level has learned.

use super::Manager;
use crate::app::App;
use crate::model::LevelStats;
use crate::scope::Focus;
use crate::tree::PaneId;

/// The share `p` as a whole percentage.
pub(super) fn percent(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

impl<A: App> Manager<A> {
    /// The pane most likely to follow from the focused node, with its
    /// probability: the highest transition probability to another pane.
    /// With nothing learned from here yet, the workspace's most used
    /// other pane (frecency), else its next in tree order, else any
    /// other pane; none when there is no other pane.
    #[must_use]
    pub fn predicted_pane(&self) -> Option<(PaneId, Option<f64>)> {
        let focused = self.tree.focused()?;
        let from = self.state_of(self.tree.scope()?);
        let others: Vec<PaneId> = self
            .tree
            .panes()
            .into_iter()
            .filter(|pane| *pane != focused)
            .collect();
        let learned = self.model.nodes.predict(&from, |state| {
            others.iter().any(|pane| format!("p{pane}") == state)
        });
        if let Some((state, p)) = learned {
            let pane = others.iter().find(|pane| format!("p{pane}") == state)?;
            return Some((*pane, Some(p)));
        }
        if let Some(used) = self.most_used_other() {
            return Some((used, None));
        }
        let here: Vec<PaneId> = self
            .tree
            .panes()
            .into_iter()
            .filter(|pane| self.tree.workspace_of(*pane) == Some(self.tree.current()))
            .collect();
        let at = here.iter().position(|pane| *pane == focused)?;
        let next = here
            .get((at + 1) % here.len())
            .copied()
            .filter(|pane| *pane != focused);
        next.or_else(|| others.first().copied())
            .map(|pane| (pane, None))
    }

    /// `focus predicted`.
    pub(super) fn focus_predicted(&mut self) {
        let Some((pane, learned)) = self.predicted_pane() else {
            self.message = Some("No other pane to go to".to_owned());
            return;
        };
        self.tree.set_focus(pane);
        let name = self.pane_name(pane);
        self.message = Some(match learned {
            Some(p) => format!("Predicted next pane: {name} ({})", percent(p)),
            None => format!("Next pane: {name} (nothing learned from here yet)"),
        });
    }

    /// The workspace most likely to follow the one showing, with its
    /// probability. With nothing learned from here yet, the one shown
    /// before, else the next in number; none when there is no other.
    #[must_use]
    pub fn predicted_workspace(&self) -> Option<(u16, Option<f64>)> {
        let current = self.tree.current();
        let others: Vec<u16> = self
            .tree
            .workspaces()
            .map(|(n, _)| n)
            .filter(|n| *n != current)
            .collect();
        let learned = self
            .model
            .workspaces
            .predict(&current.to_string(), |state| {
                others.iter().any(|n| n.to_string() == state)
            });
        if let Some((state, p)) = learned {
            return Some((state.parse().ok()?, Some(p)));
        }
        let next = self
            .tree
            .previous()
            .filter(|n| others.contains(n))
            .or_else(|| others.iter().copied().find(|n| *n > current))
            .or_else(|| others.first().copied())?;
        Some((next, None))
    }

    /// `workspace predicted`.
    pub(super) fn workspace_predicted(&mut self) {
        let Some((n, learned)) = self.predicted_workspace() else {
            self.message = Some("No other workspace to go to".to_owned());
            return;
        };
        self.tree.goto_workspace(n);
        self.message = Some(match learned {
            Some(p) => format!("Predicted next workspace: {n} ({})", percent(p)),
            None => format!("Workspace {n} (nothing learned from here yet)"),
        });
    }

    /// Viterbi over the node level: the most likely path of nodes, by
    /// name, for a sequence of `actions` (`focus`, `move`, `new`, …),
    /// among the nodes the tree has now.
    #[must_use]
    pub fn decode(&self, actions: &[&str]) -> Vec<String> {
        self.model
            .nodes
            .decode(&self.live_states(), actions)
            .iter()
            .map(|state| self.state_name(state))
            .collect()
    }

    /// Levels the host learns of its own (the input history's typing),
    /// shown after ctm's in `stats`.
    pub fn set_host_stats(&mut self, levels: Vec<LevelStats>) {
        self.host_stats = levels;
    }

    /// What each level of the model has learned, its states named: the
    /// nodes, the workspaces, the commands, the keys, and the component
    /// of the pane being worked in; then the host's. A pane that shows
    /// these figures reports on the tiled pane under it, not on itself.
    #[must_use]
    pub fn stats(&self) -> Vec<LevelStats> {
        let focused = self.tree.focused();
        let shows_stats = |pane: PaneId| self.pane_component(pane) == Some(crate::STATS);
        let (pane, node) = match focused {
            Some(pane) if shows_stats(pane) => {
                let under = self.tree.focused_tiled(self.tree.current());
                (under, under.map(|pane| format!("p{pane}")))
            }
            pane => (
                pane,
                self.tree.scope().map(|focus: Focus| self.state_of(focus)),
            ),
        };
        let current = self.tree.current().to_string();
        let model = &self.model;
        let mut levels = vec![
            model
                .nodes
                .stats("nodes", node.as_deref())
                .named(|state| self.state_name(state)),
            model
                .workspaces
                .stats("workspaces", Some(&current))
                .named(|n| format!("workspace {n}")),
            model
                .commands
                .stats("commands", model.commands.at.as_deref()),
            model
                .keys
                .stats("keys", model.keys.at.as_deref())
                .named(|keys| self.show_keys(keys)),
        ];
        if let Some(pane) = pane
            && let Some(own) = self.panes.get(&pane).map(|pane| &pane.model)
            && own.at.is_some()
        {
            let level = format!("component · {}", self.pane_name(pane));
            levels.push(own.stats(&level, own.at.as_deref()));
        }
        if self.operating() {
            levels.extend(model.operator.stats());
        }
        levels.extend(self.host_stats.iter().cloned());
        levels
    }
}
