//! `:mesh`: the mesh as a tree in a feed pane, for hundreds of nodes.
//! Peers grouped by their first tag, each with whether it is connected
//! and its role here; a node opened shows its panes (asked of it only
//! then), and a pane opened is watched here, in a pane of its own.
//!
//! Keys: j/k (or the arrows) move, Enter or l opens, h closes (or goes up),
//! g/G go to the top and the end, r asks again, q closes the tree.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Child, Command, Stdio};

use serde_json::Value;

/// A line of the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Group(String),
    Node(String),
    Pane(String, u64),
}

/// What a key asks of the extension.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Nothing more than drawing again.
    Draw,
    /// Ask `node` for its panes.
    Fetch(String),
    /// Watch pane `pane` of `node` here.
    Watch(String, u64),
    /// Ask every open node for its panes again.
    Again,
    /// Close the tree.
    Close,
}

/// The tree, open in a feed pane.
pub(crate) struct Tree {
    /// Its pane.
    pub(crate) pane: u64,
    /// `imux stream --send … feed`: what is written to it is drawn.
    feed: Child,
    selected: usize,
    /// Nodes open, their panes shown.
    open: HashSet<String>,
    /// Groups folded.
    folded: HashSet<String>,
    /// Each open node's panes, as it answered.
    pub(crate) panes: HashMap<String, Result<Value, String>>,
    lines: Vec<Line>,
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = self.feed.kill();
        let _ = self.feed.wait();
    }
}

impl Tree {
    /// The tree in feed pane `pane` of session `session`.
    pub(crate) fn new(imux: &std::path::Path, session: &str, pane: u64) -> Result<Self, String> {
        let feed = Command::new(imux)
            .args([
                "stream",
                "--send",
                "-t",
                session,
                "-p",
                &pane.to_string(),
                "feed",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|err| format!("{}: {err}", imux.display()))?;
        Ok(Self {
            pane,
            feed,
            selected: 0,
            open: HashSet::new(),
            folded: HashSet::new(),
            panes: HashMap::new(),
            lines: Vec::new(),
        })
    }

    /// The nodes open, to ask again.
    pub(crate) fn open_nodes(&self) -> Vec<String> {
        self.open.iter().cloned().collect()
    }

    /// Draws `peers` (`mesh.peers`' answer) in `rows` by `cols`.
    pub(crate) fn draw(&mut self, peers: &Value, rows: usize, cols: usize) -> Result<(), String> {
        let text = self.render(peers, rows, cols);
        let stdin = self.feed.stdin.as_mut().ok_or("the tree's pane is gone")?;
        stdin
            .write_all(text.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|err| format!("the tree's pane: {err}"))
    }

    /// The screen: a header, then the lines that fit around the one
    /// selected.
    fn render(&mut self, peers: &Value, rows: usize, cols: usize) -> String {
        let mut groups: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
        for peer in peers["peers"].as_array().into_iter().flatten() {
            let group = peer["tags"][0].as_str().unwrap_or("untagged").to_owned();
            groups.entry(group).or_default().push(peer);
        }
        let mut lines = Vec::new();
        let mut shown = Vec::new();
        for (group, members) in &groups {
            let connected = members
                .iter()
                .filter(|peer| peer["connected"] == true)
                .count();
            let folded = self.folded.contains(group);
            lines.push(Line::Group(group.clone()));
            shown.push(format!(
                "{} {}  ({} nodes, {connected} connected)",
                if folded { "▸" } else { "▾" },
                plain(group),
                members.len()
            ));
            if folded {
                continue;
            }
            for peer in members {
                let name = peer["peer"].as_str().unwrap_or("?").to_owned();
                let open = self.open.contains(&name);
                shown.push(format!(
                    "  {} {} {}  {}",
                    if open { "▾" } else { "▸" },
                    if peer["connected"] == true {
                        "\x1b[32m●\x1b[0m"
                    } else {
                        "\x1b[2m○\x1b[0m"
                    },
                    plain(&name),
                    plain(peer["role"].as_str().unwrap_or("?"))
                ));
                lines.push(Line::Node(name.clone()));
                if !open {
                    continue;
                }
                match self.panes.get(&name) {
                    None => {
                        shown.push("      …".to_owned());
                        lines.push(Line::Node(name.clone()));
                    }
                    Some(Err(why)) => {
                        shown.push(format!("      \x1b[31m{}\x1b[0m", plain(why)));
                        lines.push(Line::Node(name.clone()));
                    }
                    Some(Ok(panes)) => {
                        for pane in panes.as_array().into_iter().flatten() {
                            let number = pane["pane"].as_u64().unwrap_or_default();
                            let doing = pane["status"]["running"].as_str().unwrap_or(
                                if pane["status"]["exited"] == true {
                                    "exited"
                                } else {
                                    ""
                                },
                            );
                            shown.push(format!(
                                "      {number:>3}  {}  {}",
                                plain(pane["title"].as_str().unwrap_or_default()),
                                plain(doing)
                            ));
                            lines.push(Line::Pane(name.clone(), number));
                        }
                    }
                }
            }
        }
        self.lines = lines;
        self.selected = self.selected.min(self.lines.len().saturating_sub(1));
        let room = rows.saturating_sub(2).max(1);
        let top = self.selected.saturating_sub(room - 1);
        let mut screen = format!(
            "\x1b[2J\x1b[H\x1b[1m mesh\x1b[0m {}  \x1b[2mj/k move, Enter opens, h closes, r again, q quits\x1b[0m\r\n",
            peers["id"].as_str().map_or_else(
                || "off".to_owned(),
                |id| plain(id.get(id.len().saturating_sub(8)..).unwrap_or(id))
            )
        );
        for (at, line) in shown.iter().enumerate().skip(top).take(room) {
            let line: String = clip(line, cols);
            let _ = if at == self.selected {
                write!(screen, "\r\n\x1b[7m{line}\x1b[0m")
            } else {
                write!(screen, "\r\n{line}")
            };
        }
        screen
    }

    /// Takes key `key`.
    pub(crate) fn key(&mut self, key: &str) -> Option<Action> {
        let last = self.lines.len().saturating_sub(1);
        let line = self.lines.get(self.selected).cloned();
        match (key, line) {
            ("j" | "Down", _) => self.selected = (self.selected + 1).min(last),
            ("k" | "Up", _) => self.selected = self.selected.saturating_sub(1),
            ("g" | "Home", _) => self.selected = 0,
            ("G" | "End", _) => self.selected = last,
            ("q", _) => return Some(Action::Close),
            ("r", _) => {
                self.panes.clear();
                return Some(Action::Again);
            }
            ("Return" | "l" | "Right", Some(Line::Group(group))) => {
                self.folded.remove(&group);
            }
            ("h" | "Left", Some(Line::Group(group))) => {
                self.folded.insert(group);
            }
            ("Return" | "l" | "Right", Some(Line::Node(node))) => {
                if self.open.insert(node.clone()) {
                    return Some(Action::Fetch(node));
                }
                self.open.remove(&node);
            }
            ("h" | "Left", Some(Line::Node(node))) => {
                if !self.open.remove(&node) {
                    // Up to its group.
                    while self.selected > 0 && !matches!(self.lines[self.selected], Line::Group(_))
                    {
                        self.selected -= 1;
                    }
                }
            }
            ("Return" | "l" | "Right" | "o", Some(Line::Pane(node, pane))) => {
                return Some(Action::Watch(node, pane));
            }
            ("h" | "Left", Some(Line::Pane(node, _))) => {
                while self.selected > 0 && self.lines[self.selected] != Line::Node(node.clone()) {
                    self.selected -= 1;
                }
            }
            _ => return None,
        }
        Some(Action::Draw)
    }
}

/// `text` from a peer (its name, tags, role, panes' titles and what
/// they run, an error), made plain: every control character (C0, DEL
/// and C1, so ESC and CSI) dropped, so nothing a peer names can move the
/// cursor, clear the tree, set the window's title or colour what
/// follows. Every string from a peer passes through this before it is
/// drawn; the tree's own escapes are added after.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// `line` cut to `cols` characters (escapes not counted).
fn clip(line: &str, cols: usize) -> String {
    let (mut out, mut shown, mut escape) = (String::new(), 0, false);
    for c in line.chars() {
        if c == '\x1b' {
            escape = true;
        }
        if !escape {
            if shown >= cols {
                break;
            }
            shown += 1;
        }
        out.push(c);
        if escape && c == 'm' {
            escape = false;
        }
    }
    out.push_str("\x1b[0m");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tree() -> Tree {
        Tree {
            pane: 1,
            feed: Command::new("true")
                .stdin(Stdio::piped())
                .spawn()
                .unwrap_or_else(|err| panic!("{err}")),
            selected: 0,
            open: HashSet::new(),
            folded: HashSet::new(),
            panes: HashMap::new(),
            lines: Vec::new(),
        }
    }

    #[test]
    fn peers_group_by_tag_and_open_to_their_panes() {
        let peers = json!({"id": "12D3KooWabcdefgh", "peers": [
            {"peer": "web1", "tags": ["prod"], "connected": true, "role": "viewer"},
            {"peer": "web2", "tags": ["prod"], "connected": false, "role": "viewer"},
            {"peer": "ci", "tags": [], "connected": true, "role": "operator"},
        ]});
        let mut tree = tree();
        let screen = tree.render(&peers, 20, 80);
        assert!(screen.contains("prod  (2 nodes, 1 connected)"), "{screen}");
        assert!(
            screen.contains("untagged  (1 nodes, 1 connected)"),
            "{screen}"
        );
        assert_eq!(tree.lines.len(), 5);
        // Down to web1 (prod, web1, web2, untagged, ci).
        tree.key("j");
        assert_eq!(tree.key("Return"), Some(Action::Fetch("web1".into())));
        tree.panes.insert(
            "web1".into(),
            Ok(json!([{"pane": 4, "title": "htop", "status": {}}])),
        );
        let screen = tree.render(&peers, 20, 80);
        assert!(screen.contains("htop"), "{screen}");
        tree.key("j");
        assert_eq!(tree.key("Return"), Some(Action::Watch("web1".into(), 4)));
        // Up to the node, closed; then the group folded.
        tree.key("h");
        tree.key("h");
        tree.render(&peers, 20, 80);
        tree.key("h");
        tree.key("h");
        let screen = tree.render(&peers, 20, 80);
        assert!(screen.contains("▸ prod"), "{screen}");
        assert_eq!(tree.key("q"), Some(Action::Close));
    }

    #[test]
    fn nothing_a_peer_names_reaches_the_terminal_as_an_escape() {
        let evil = "x\x1b]0;PWNED\x07\x1b[2J\x1b[31mFAKE\u{9b}2J\x7f\r\n";
        let peers = json!({"id": "12D3KooWabcdefgh", "peers": [
            {"peer": evil, "tags": [evil], "connected": true, "role": evil},
        ]});
        let mut tree = tree();
        tree.open.insert(evil.to_owned());
        tree.panes.insert(
            evil.to_owned(),
            Ok(json!([{"pane": 4, "title": evil, "status": {"running": evil}}])),
        );
        let screen = tree.render(&peers, 20, 200);
        assert!(screen.contains("x]0;PWNED[2J[31mFAKE2J"), "{screen:?}");
        // The one clear is the tree's own, at its start.
        assert_eq!(screen.matches("\x1b[2J").count(), 1, "{screen:?}");
        assert!(!screen.contains("\x1b]"), "{screen:?}");
        assert!(
            !screen.contains('\u{9b}') && !screen.contains('\x07'),
            "{screen:?}"
        );
        assert!(!screen.contains("\x1b[31mFAKE"), "{screen:?}");
        // An error told by the node: the same.
        tree.panes.insert(evil.to_owned(), Err(evil.to_owned()));
        let screen = tree.render(&peers, 20, 200);
        assert!(!screen.contains("\x1b]"), "{screen:?}");
        assert_eq!(screen.matches("\x1b[2J").count(), 1, "{screen:?}");
        // Opened and acted on by its own name still.
        tree.selected = 1;
        assert_eq!(tree.key("h"), Some(Action::Draw));
        assert!(tree.open.is_empty());
    }

    #[test]
    fn hundreds_of_nodes_scroll_to_the_one_selected() {
        let peers: Vec<Value> = (0..300)
            .map(|n| json!({"peer": format!("n{n:03}"), "tags": ["fleet"], "connected": true, "role": "viewer"}))
            .collect();
        let peers = json!({"id": "x", "peers": peers});
        let mut tree = tree();
        tree.render(&peers, 10, 40);
        tree.key("G");
        let screen = tree.render(&peers, 10, 40);
        assert!(screen.contains("n299"), "{screen}");
        assert!(!screen.contains("n000"), "{screen}");
        assert!(screen.lines().count() <= 10);
    }
}
