//! The map: the trees of every workspace as one list.
//!
//! A workspace after the other, each container with its layout, each
//! pane, the floating ones last. Typing finds nodes in every workspace;
//! the list becomes the matches, the best first, each with where it is.
//!
//! **The selection is the focus.** The node selected is the focused node
//! on screen behind the map, on whichever workspace it is. Enter closes
//! the map and stays on the node; Escape closes it and puts the focus
//! back where it was when the map opened, or after the last move made in
//! it. The model learns nothing from the selection moving.
//!
//! The selected node moves by the same keys and rules as on screen
//! (`$mod+Shift+j k l Right` or arrows, `$mod+Shift+1…0`: COMMAND's moves,
//! as `$mod` keys are from any mode), the map staying open and following
//! it.

use ratatui::buffer::Buffer;
use ratatui::layout::Position;

use super::list::Row;
use super::telescope::{self, Listed, Look, Order, Preview};
use super::{Flow, Overlay, Query, fuzzy};
use crate::app::App;
use crate::command::Command;
use crate::config::DEFAULT_MODE;
use crate::keys::{Chord, Key};
use crate::layout::Screen;
use crate::manager::Manager;
use crate::theme::Theme;
use crate::tree::{FocusState, Kind, NodeId, PaneId, Tree};

/// A node the map lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapNode {
    /// A node of a workspace's tree.
    Node(NodeId),
    /// A floating pane.
    Float(PaneId),
}

/// A row of the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapRow {
    /// The node.
    pub node: MapNode,
    /// The workspace it is on.
    pub workspace: u16,
    /// How deep it is in its workspace's tree: 0 for the root.
    pub depth: usize,
    /// Its name.
    pub name: String,
    /// What it is: `pane · table`, `split horizontal · 2`.
    pub what: String,
    /// Whether it is the pane that has the focus.
    pub focused: bool,
}

/// Every node of every workspace, a workspace after the other.
pub(crate) fn rows<A: App>(manager: &Manager<A>) -> Vec<MapRow> {
    let tree = manager.tree();
    let mut out = Vec::new();
    for (n, ws) in tree.workspaces() {
        walk(manager, tree, ws.root, n, 0, &mut out);
        for float in &ws.floating {
            out.push(MapRow {
                node: MapNode::Float(float.pane),
                workspace: n,
                depth: 1,
                name: format!("floating {}", manager.pane_name(float.pane)),
                what: format!("{} · floating", what_pane(manager, float.pane)),
                focused: n == tree.current() && tree.focused() == Some(float.pane),
            });
        }
    }
    out
}

fn what_pane<A: App>(manager: &Manager<A>, pane: PaneId) -> String {
    format!(
        "pane · {}",
        manager.pane_title(pane).unwrap_or_default().to_lowercase()
    )
}

fn walk<A: App>(
    manager: &Manager<A>,
    tree: &Tree,
    id: NodeId,
    n: u16,
    depth: usize,
    out: &mut Vec<MapRow>,
) {
    let (name, what, focused) = match tree.node(id).map(|node| &node.kind) {
        Some(Kind::Pane(pane)) => (
            manager.pane_name(*pane),
            what_pane(manager, *pane),
            n == tree.current() && tree.focused() == Some(*pane),
        ),
        Some(Kind::Container(con)) => {
            let name = con.label.clone().unwrap_or_else(|| {
                if depth > 0 {
                    return "container".to_owned();
                }
                let name = tree
                    .workspace(n)
                    .map(|ws| ws.name.as_str())
                    .unwrap_or_default();
                format!("workspace {n} {name}").trim_end().to_owned()
            });
            (
                name,
                format!("{} · {}", con.layout.long_name(), con.children.len()),
                false,
            )
        }
        None => return,
    };
    out.push(MapRow {
        node: MapNode::Node(id),
        workspace: n,
        depth,
        name,
        what,
        focused,
    });
    for child in tree
        .container(id)
        .map(|con| con.children.clone())
        .unwrap_or_default()
    {
        walk(manager, tree, child, n, depth + 1, out);
    }
}

/// The map overlay.
pub(crate) struct Map {
    query: Query,
    /// The row selected.
    on: usize,
    /// Where the focus was when the map opened, or after the last move
    /// made in it: where Escape puts it back.
    origin: FocusState,
    /// What the last move said.
    note: Option<String>,
    /// Where its rows were drawn: what a click picks.
    listed: Option<Listed>,
    /// The pane the row on is, by number: previewed as it draws.
    pane_on: Option<u32>,
    /// Whether Enter kept where the browsing went: closed any other way
    /// (Esc, the way out, another overlay opened), the focus goes back.
    kept: bool,
}

impl Map {
    /// The map, opened where the focus is. The workspace showing stays
    /// listed while the map is open, even when it is empty.
    pub(crate) fn open<A: App>(manager: &mut Manager<A>) -> Self {
        let origin = manager.tree().focus_state();
        let current = manager.tree().current();
        manager.tree_mut().pin(Some(current));
        let mut map = Self {
            query: Query::new("map"),
            on: 0,
            origin,
            note: None,
            listed: None,
            pane_on: None,
            kept: false,
        };
        map.on = Self::row_of_focus(manager, &map.matches(manager));
        map.pane_on = map.pane_now(manager);
        map
    }

    /// The rows for what is typed, with the characters matched: the whole
    /// map as a tree, or the matches, the best first.
    fn matches<A: App>(&self, manager: &Manager<A>) -> Vec<(MapRow, Vec<usize>)> {
        let all = rows(manager);
        let query = self.query.text().trim();
        if query.is_empty() {
            return all.into_iter().map(|row| (row, Vec::new())).collect();
        }
        let texts: Vec<(MapRow, String)> = all
            .into_iter()
            .map(|row| {
                let text = format!("{} {} workspace {}", row.name, row.what, row.workspace);
                (row, text)
            })
            .collect();
        let boost = self.query.boost(manager);
        fuzzy::filter_by(query, texts, |(_, text)| text, |(row, _)| boost(&row.name))
            .into_iter()
            .map(|((row, _), found)| (row, found.hits))
            .collect()
    }

    /// The row of the focused node: where the map opens.
    fn row_of_focus<A: App>(manager: &Manager<A>, rows: &[(MapRow, Vec<usize>)]) -> usize {
        let tree = manager.tree();
        let focus = match tree.scope() {
            Some(crate::scope::Focus::Floating(pane)) => Some(MapNode::Float(pane)),
            Some(crate::scope::Focus::Node(node)) => Some(MapNode::Node(node)),
            None => tree.current_workspace().map(|ws| MapNode::Node(ws.root)),
        };
        rows.iter()
            .position(|(row, _)| Some(row.node) == focus)
            .unwrap_or(0)
    }

    /// Focuses `node` on screen, as a unit.
    fn focus<A: App>(manager: &mut Manager<A>, node: MapNode) {
        match node {
            MapNode::Node(id) => drop(manager.tree_mut().focus_node(id)),
            MapNode::Float(pane) => drop(manager.tree_mut().set_focus(pane)),
        }
        manager.tree_mut().tidy();
    }

    /// Makes the selected row the focused node, and follows it should
    /// the rows have changed under it.
    fn select<A: App>(&mut self, manager: &mut Manager<A>) {
        let rows = self.matches(manager);
        let Some((row, _)) = rows.get(self.on.min(rows.len().saturating_sub(1))) else {
            return;
        };
        let node = row.node;
        Self::focus(manager, node);
        self.follow(manager, node);
    }

    /// Selects the row of `node`, wherever it is now.
    fn follow<A: App>(&mut self, manager: &Manager<A>, node: MapNode) {
        if let Some(at) = self
            .matches(manager)
            .iter()
            .position(|(row, _)| row.node == node)
        {
            self.on = at;
        }
    }

    /// The move a `$mod` key makes on screen (COMMAND's binding of it,
    /// or of the key without `$mod`, as from any mode), if it is one.
    fn move_of<A: App>(chord: Chord, manager: &Manager<A>) -> Option<Command> {
        if !chord.modifier {
            return None;
        }
        match manager.config().mode_binding(DEFAULT_MODE, &chord)? {
            command @ (Command::Move(_) | Command::MoveToWorkspace(_)) => Some(command.clone()),
            _ => None,
        }
    }

    /// What `row`, a container or a workspace, is and holds: its
    /// preview.
    fn holds<A: App>(manager: &Manager<A>, row: &MapRow) -> (String, Vec<String>) {
        let all = self::rows(manager);
        let mut lines = vec![
            format!("  {}", row.what),
            format!("  workspace {}", row.workspace),
            String::new(),
        ];
        if let Some(at) = all.iter().position(|listed| listed.node == row.node) {
            lines.extend(
                all[at + 1..]
                    .iter()
                    .take_while(|below| below.depth > row.depth)
                    .map(|below| {
                        format!(
                            "  {}{} · {}",
                            "  ".repeat(below.depth - row.depth - 1),
                            below.name,
                            below.what
                        )
                    }),
            );
        }
        (row.name.clone(), lines)
    }

    /// The `$mod` keys that send a node to a workspace, as bound:
    /// `Alt+Shift+1…0`.
    fn send_keys<A: App>(manager: &Manager<A>) -> Option<String> {
        let key = |n: u16| manager.mod_key_of(&Command::MoveToWorkspace(n));
        let first = key(1)?;
        Some(match key(10) {
            Some(last) => format!("{first}…{}", last.rsplit('+').next().unwrap_or(&last)),
            None => first,
        })
    }

    /// Moves the selected node as it moves on screen, and stays on it.
    fn move_selected<A: App>(&mut self, manager: &mut Manager<A>, command: &Command) {
        let rows = self.matches(manager);
        let Some((row, _)) = rows.get(self.on) else {
            return;
        };
        let node = row.node;
        Self::focus(manager, node);
        manager.act("move");
        manager.run(command);
        manager.after();
        self.follow(manager, node);
        Self::focus(manager, node);
        self.origin = manager.tree().focus_state();
        self.note = manager.message().map(str::to_owned);
    }

    /// The pane the row on is, by number, as the rows are now.
    fn pane_now<A: App>(&self, manager: &Manager<A>) -> Option<u32> {
        let rows = self.matches(manager);
        match rows.get(self.on.min(rows.len().saturating_sub(1)))?.0.node {
            MapNode::Float(pane) => Some(pane.get()),
            MapNode::Node(node) => manager.tree().pane_at(node).map(PaneId::get),
        }
    }

    /// A key, before the pane on is worked out again.
    fn take_key<A: App>(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        if let Some(command) = Self::move_of(chord, manager) {
            self.move_selected(manager, &command);
            return Flow::Stay;
        }
        if chord.modifier {
            return Flow::Stay;
        }
        let len = self.matches(manager).len();
        match chord.key {
            Key::Esc => return Flow::Close,
            Key::Enter => {
                let rows = self.matches(manager);
                match rows.get(self.on.min(rows.len().saturating_sub(1))) {
                    // Picked by a search: ranked higher in the next.
                    Some((row, _)) if !self.query.is_empty() => {
                        self.query.picked(manager, &row.name);
                    }
                    Some(_) => self.query.remember(manager),
                    // Nothing matches: closed as Esc closes it, the
                    // browsing undone, as every finder closes on it.
                    None => {
                        self.query.remember(manager);
                        return Flow::Close;
                    }
                }
                self.select(manager);
                let (from, before) = (self.origin.current(), self.origin.previous());
                let tree = manager.tree_mut();
                tree.set_previous(if tree.current() == from {
                    before
                } else {
                    Some(from)
                });
                self.kept = true;
                return Flow::Close;
            }
            _ => {}
        }
        let page = self.listed.map_or(1, |listed| listed.page());
        if let Some(on) =
            telescope::nav(chord, Order::Down).and_then(|nav| nav.moved(self.on, len, page))
        {
            self.on = on;
        } else if self.query.key(chord, manager) {
            self.on = 0;
        } else {
            return Flow::Stay;
        }
        self.note = None;
        self.select(manager);
        Flow::Stay
    }
}

impl<A: App> Overlay<A> for Map {
    fn kind(&self) -> &'static str {
        "map"
    }

    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        let flow = self.take_key(chord, manager);
        self.pane_on = self.pane_now(manager);
        flow
    }

    fn preview_pane(&mut self) -> Option<u32> {
        self.pane_on
    }

    /// A click on a row goes there, as Enter on it; one outside is Esc.
    fn click(&mut self, at: Position, manager: &mut Manager<A>) -> Flow {
        match telescope::Click::of(self.listed, at) {
            telescope::Click::Row(row) => {
                self.on = row;
                self.key(Chord::plain(Key::Enter), manager)
            }
            telescope::Click::Inside => Flow::Stay,
            telescope::Click::Outside => self.key(Chord::plain(Key::Esc), manager),
        }
    }

    fn draw(
        &mut self,
        manager: &Manager<A>,
        screen: &Screen,
        theme: &Theme,
        buf: &mut Buffer,
    ) -> Option<Position> {
        let matches = self.matches(manager);
        let on = self.on.min(matches.len().saturating_sub(1));
        self.on = on;
        let finding = !self.query.text().trim().is_empty();
        self.pane_on = self.pane_now(manager);
        let shot = manager
            .shot
            .as_ref()
            .zip(matches.get(on))
            .filter(|_| self.pane_on.is_some())
            .map(|(shot, (row, _))| (row.name.clone(), shot));
        // A container or a workspace: what it holds, so the box keeps
        // its width as the selection moves.
        let held = matches
            .get(on)
            .filter(|_| self.pane_on.is_none())
            .map(|(row, _)| Self::holds(manager, row));
        let rows: Vec<Row> = matches
            .into_iter()
            .map(|(row, hits)| {
                let focused = if row.focused { " ◂ focused" } else { "" };
                if finding {
                    return Row {
                        label: row.name,
                        hits,
                        note: format!("{} · workspace {}{focused}", row.what, row.workspace),
                    };
                }
                let branch = if row.depth > 0 { "└ " } else { "" };
                Row::new(
                    format!("{}{branch}{}", "  ".repeat(row.depth), row.name),
                    format!("{}{focused}", row.what),
                )
            })
            .collect();
        let send =
            Self::send_keys(manager).map_or_else(String::new, |keys| format!(" · {keys} send"));
        let keys = format!(
            "↑↓ · {} move{send} · Enter stays · Esc back",
            manager.move_keys()
        );
        let foot = self.note.clone().unwrap_or(keys);
        let total = self::rows(manager).len();
        let look = Look {
            title: "Map · every workspace",
            rows: &rows,
            on,
            query: &self.query,
            hint: "find a pane, a container or a workspace",
            total,
            tabs: &[],
            tab: 0,
            preview: match (shot, held) {
                (Some((name, shot)), _) => Preview::Shot(name, shot),
                (None, Some((name, lines))) => Preview::Lines(name, lines),
                (None, None) => Preview::None,
            },
            order: Order::Down,
            foot: Some(&foot),
        };
        let (cursor, listed) = telescope::draw(&look, screen, theme, buf);
        self.listed = listed;
        Some(cursor)
    }

    fn closed(&mut self, manager: &mut Manager<A>) {
        if self.kept {
            manager.tree_mut().pin(None);
        } else {
            Overlay::<A>::settle(self, manager.tree_mut());
        }
    }

    fn settle(&self, tree: &mut crate::tree::Tree) {
        tree.restore_focus(&self.origin);
        tree.pin(None);
        tree.tidy();
    }
}
