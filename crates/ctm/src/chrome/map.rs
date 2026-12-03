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
//! (`$mod+Shift+h/j/k/l`, `$mod+Shift+1…0`), the map staying open and
//! following it.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::list::{self, Row};
use super::{Flow, Input, Overlay, fuzzy, moved, step_of};
use crate::app::App;
use crate::command::Command;
use crate::keys::{Chord, Key};
use crate::layout::{self, Screen};
use crate::manager::Manager;
use crate::text::cells;
use crate::theme::Theme;
use crate::tree::{Direction, FocusState, Kind, NodeId, PaneId, Tree};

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
    query: Input,
    /// The row selected.
    on: usize,
    /// Where the focus was when the map opened, or after the last move
    /// made in it: where Escape puts it back.
    origin: FocusState,
    /// What the last move said.
    note: Option<String>,
}

impl Map {
    /// How many rows it shows at most.
    const ROWS: u16 = 18;

    /// The map, opened where the focus is. The workspace showing stays
    /// listed while the map is open, even when it is empty.
    pub(crate) fn open<A: App>(manager: &mut Manager<A>) -> Self {
        let origin = manager.tree().focus_state();
        let current = manager.tree().current();
        manager.tree_mut().pin(Some(current));
        let mut map = Self {
            query: Input::default(),
            on: 0,
            origin,
            note: None,
        };
        map.on = Self::row_of_focus(manager, &map.matches(manager));
        map
    }

    /// The rows for what is typed, with the characters matched: the whole
    /// map as a tree, or the matches, the best first.
    fn matches<A: App>(&self, manager: &Manager<A>) -> Vec<(MapRow, Vec<usize>)> {
        let all = rows(manager);
        let query = self.query.text.trim();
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
        fuzzy::filter(query, texts, |(_, text)| text)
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

    /// The command a `$mod+Shift` key moves the selected node by.
    fn move_of(chord: Chord) -> Option<Command> {
        if !(chord.modifier && chord.shift) {
            return None;
        }
        let direction = match chord.key {
            Key::Char('h') | Key::Left => Direction::Left,
            Key::Char('j') | Key::Down => Direction::Down,
            Key::Char('k') | Key::Up => Direction::Up,
            Key::Char('l') | Key::Right => Direction::Right,
            Key::Char(digit @ '0'..='9') => {
                let n = digit.to_digit(10).and_then(|n| u16::try_from(n).ok())?;
                return Some(Command::MoveToWorkspace(if n == 0 { 10 } else { n }));
            }
            _ => return None,
        };
        Some(Command::Move(direction))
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
}

impl<A: App> Overlay<A> for Map {
    fn key(&mut self, chord: Chord, manager: &mut Manager<A>) -> Flow {
        if let Some(command) = Self::move_of(chord) {
            self.move_selected(manager, &command);
            return Flow::Stay;
        }
        if chord.modifier {
            return Flow::Stay;
        }
        let len = self.matches(manager).len();
        match chord.key {
            Key::Esc => {
                manager.tree_mut().restore_focus(&self.origin);
                return Flow::Close;
            }
            Key::Enter => {
                self.select(manager);
                let (from, before) = (self.origin.current(), self.origin.previous());
                let tree = manager.tree_mut();
                tree.set_previous(if tree.current() == from {
                    before
                } else {
                    Some(from)
                });
                return Flow::Close;
            }
            _ => {}
        }
        if let Some(step) = step_of(chord) {
            self.on = moved(self.on, step, len);
        } else if self.query.key(chord) {
            self.on = 0;
        } else {
            return Flow::Stay;
        }
        self.note = None;
        self.select(manager);
        Flow::Stay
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
        let finding = !self.query.text.trim().is_empty();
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
        let extra = 3 + u16::from(self.note.is_some());
        let area = layout::overlay(
            screen.tiling,
            76,
            cells(rows.len().max(1)).min(Self::ROWS) + extra + 2,
        );
        let modkey = manager.config().modkey.name();
        let inner = list::frame("Map · every workspace", area, theme, buf);
        let keys = format!(
            " ↑↓ · {modkey}+Shift+hjkl move · {modkey}+Shift+1-9 send · Enter stays · Esc back"
        );
        list::line(&keys, inner, theme.dim(), buf);
        let cursor = list::input(
            "> ",
            &self.query.text,
            "find a pane, a container or a workspace",
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
            theme,
            buf,
        );
        let note_rows = u16::from(self.note.is_some());
        let body = Rect::new(
            inner.x,
            inner.y + 2,
            inner.width,
            inner.height.saturating_sub(2 + note_rows),
        );
        if rows.is_empty() {
            list::line(" Nothing matches", body, theme.dim(), buf);
        } else {
            list::draw(&rows, Some(on), body, theme, buf);
        }
        if let Some(note) = &self.note {
            let last = Rect::new(
                inner.x,
                inner.y + inner.height.saturating_sub(1),
                inner.width,
                1,
            );
            list::line(&format!(" {note}"), last, theme.dim(), buf);
        }
        Some(cursor)
    }

    fn closed(&mut self, manager: &mut Manager<A>) {
        manager.tree_mut().pin(None);
    }
}
