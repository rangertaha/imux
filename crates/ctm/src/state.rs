//! [`State`]: a session as it is stored, to restore later.
//!
//! The tree (its arena as it is, so a node keeps its id), each pane's
//! component, label, saved state and model, and the session's model.
//! One JSON document. Nothing is migrated: a document of another version,
//! one that does not read, or one whose tree fails [`Tree::check`] is
//! refused whole, and the host sets the file aside.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{Model, Table};
use crate::tree::{Invalid, PaneId, Tree};

/// The version of the stored form this build writes and reads.
pub const VERSION: u32 = 1;

/// A pane, as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaneState {
    /// The name of its component.
    pub component: String,
    /// The label the person gave it.
    pub label: Option<String>,
    /// What it is for, as it was described (`describe`): never shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its startup script (`startup`): run in it each time it loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<String>,
    /// What its component saved.
    pub state: serde_json::Value,
    /// Its own model.
    pub model: Table,
    /// Its status bar pinned shown or hidden (`zS`); none: as the
    /// `statusbars` setting says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar: Option<bool>,
    /// Its line numbers turned on or off (`:numbers`); none: as the
    /// config says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numbers: Option<bool>,
    /// The context channel it is on (`fdc3.join`), by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// How much it has been used: visits, time focused, keys typed.
    #[serde(default, skip_serializing_if = "is_unused")]
    pub usage: ctm_core::usage::Usage,
}

fn is_unused(usage: &ctm_core::usage::Usage) -> bool {
    *usage == ctm_core::usage::Usage::default()
}

/// A session, as stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    /// The version of the stored form.
    pub version: u32,
    /// The tree.
    pub tree: Tree,
    /// The panes.
    pub panes: BTreeMap<PaneId, PaneState>,
    /// The model.
    pub model: Model,
    /// The lines run in panes' command boxes, by the panes' kind, the
    /// newest last.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub histories: BTreeMap<String, Vec<String>>,
    /// The name of the view `tree` is, where a host keeps several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    /// The view an attach naming none comes to, where a host keeps
    /// several: its starter's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// The other views' arrangements, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub views: BTreeMap<String, Tree>,
    /// The places that show a pane again (the map's put): each place's
    /// id, the pane it shows.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub places: BTreeMap<PaneId, PaneId>,
    /// The panes open that no view shows.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unshown: BTreeSet<PaneId>,
    /// What `delete` took out and no `put` placed yet, each node in its
    /// shape: its panes run on unshown, and a put after a restore places
    /// them. An older build stored one node alone.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "one_or_many"
    )]
    pub deleted: Vec<crate::ops::Shape>,
    /// The host's own id for the session stored, where it keeps one (a
    /// session brought back is the same session to what keeps records
    /// by it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// Shapes stored as a list, or one alone (as an older build stored what
/// was deleted).
fn one_or_many<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Vec<crate::ops::Shape>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Many(Vec<crate::ops::Shape>),
        One(crate::ops::Shape),
    }
    Ok(match Stored::deserialize(reader)? {
        Stored::Many(shapes) => shapes,
        Stored::One(shape) => vec![shape],
    })
}

/// `shapes`, each kept to the panes `keep` lets through; a shape left
/// with none goes.
pub fn keeping_shapes(
    shapes: Vec<crate::ops::Shape>,
    keep: &mut impl FnMut(PaneId) -> bool,
) -> Vec<crate::ops::Shape> {
    shapes
        .into_iter()
        .filter_map(|shape| shape.map(&mut |pane| keep(pane).then_some(pane)))
        .collect()
}

/// Why a stored session is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// The document does not read as a session: where reading stopped.
    Unreadable {
        /// The line.
        line: usize,
        /// The column.
        column: usize,
    },
    /// It is of another version of the stored form.
    Version(u32),
    /// Its tree is not one ctm could have made.
    Tree(Invalid),
    /// Its panes are not the tree's panes.
    Panes,
    /// It names a component the host does not have.
    Component(String),
    /// It needs more workspaces than are free: how many, and how many
    /// are.
    Workspaces(usize, usize),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { line, column } => {
                write!(f, "the state does not read at line {line}, column {column}")
            }
            Self::Version(version) => {
                write!(
                    f,
                    "the state is of version {version}, and this build reads {VERSION}"
                )
            }
            Self::Tree(invalid) => invalid.fmt(f),
            Self::Panes => f.write_str("the state's panes are not its tree's panes"),
            Self::Component(name) => {
                write!(f, "the state names a component that is not here: {name}")
            }
            Self::Workspaces(needs, free) => {
                write!(f, "it needs {needs} workspaces and {free} are free")
            }
        }
    }
}

impl std::error::Error for StateError {}

impl State {
    /// Reads a session from its JSON document and checks it.
    ///
    /// # Errors
    ///
    /// Why the document is refused.
    pub fn from_json(text: &str) -> Result<Self, StateError> {
        // Only where reading stopped: the error's own text can quote the
        // document, which holds whatever a component saved.
        let mut state: Self =
            serde_json::from_str(text).map_err(|stopped| StateError::Unreadable {
                line: stopped.line(),
                column: stopped.column(),
            })?;
        // Small enough to walk before anything walks it (the upgrade, the
        // check): a tree nested thousands deep is refused, not followed.
        // serde_json's own depth limit kept the reading itself shallow.
        for tree in std::iter::once(&state.tree).chain(state.views.values()) {
            tree.check_size().map_err(StateError::Tree)?;
        }
        // What an older build stored is made what this one would store
        // first: a rule added to the tree's check never strands a file.
        state.tree.upgrade();
        for tree in state.views.values_mut() {
            tree.upgrade();
        }
        let placed: BTreeSet<PaneId> = std::iter::once(&state.tree)
            .chain(state.views.values())
            .flat_map(Tree::panes)
            .collect();
        // What was deleted is kept only where no view shows it again (one
        // that does has it as its own), and only what there is: a pane
        // stored, or a place of one. A pane a place still shows, and a
        // place deleted, are kept, as a restore from memory keeps them.
        let (stored, pointers) = (&state.panes, &state.places);
        state.deleted = keeping_shapes(std::mem::take(&mut state.deleted), &mut |pane| {
            !placed.contains(&pane) && (stored.contains_key(&pane) || pointers.contains_key(&pane))
        });
        // A place nothing reaches (no view shows it, nor was it deleted),
        // as an older build could leave one, is left out.
        let reached: BTreeSet<PaneId> = state
            .places
            .keys()
            .copied()
            .filter(|place| state.reaches(&placed, *place))
            .collect();
        state.places.retain(|place, _| reached.contains(place));
        state.check()?;
        Ok(state)
    }

    /// The session as a JSON document; none if a component saved a value
    /// JSON cannot hold.
    #[must_use]
    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }

    /// Whether the session is one ctm could have stored.
    ///
    /// # Errors
    ///
    /// The first thing wrong with it.
    pub fn check(&self) -> Result<(), StateError> {
        if self.version != VERSION {
            return Err(StateError::Version(self.version));
        }
        self.tree.check().map_err(StateError::Tree)?;
        let mut shown: BTreeSet<PaneId> = self.tree.panes().into_iter().collect();
        for tree in self.views.values() {
            tree.check().map_err(StateError::Tree)?;
            shown.extend(tree.panes());
        }
        let stored: BTreeSet<PaneId> = self.panes.keys().copied().collect();
        // A place shows a stored pane, and is no pane itself.
        if self
            .places
            .iter()
            .any(|(place, pane)| !stored.contains(pane) || stored.contains(place))
        {
            return Err(StateError::Panes);
        }
        let placed = shown.clone();
        // What views show, a place read as the pane it shows.
        let shown: BTreeSet<PaneId> = shown
            .into_iter()
            .map(|id| self.places.get(&id).copied().unwrap_or(id))
            .collect();
        // Every pane a view shows is stored; every pane stored is shown
        // somewhere, or kept unshown.
        let accounted: BTreeSet<PaneId> = shown.union(&self.unshown).copied().collect();
        if !shown.is_subset(&stored) || stored != accounted {
            return Err(StateError::Panes);
        }
        // What was deleted is stored (a pane, or a place showing one),
        // and in no view.
        if self.deleted.iter().any(|shape| {
            shape.panes().iter().any(|pane| {
                !(stored.contains(pane) || self.places.contains_key(pane)) || placed.contains(pane)
            })
        }) {
            return Err(StateError::Panes);
        }
        // A place is somewhere: a view shows it, or it was deleted, to be
        // put. One nowhere is a place nothing can reach.
        if !self
            .places
            .keys()
            .all(|place| self.reaches(&placed, *place))
        {
            return Err(StateError::Panes);
        }
        Ok(())
    }

    /// Whether place `place` is shown by a view (one of `placed`) or
    /// held by what was deleted.
    fn reaches(&self, placed: &BTreeSet<PaneId>, place: PaneId) -> bool {
        placed.contains(&place)
            || self
                .deleted
                .iter()
                .any(|shape| shape.panes().contains(&place))
    }
}
