//! A tree view: nodes in levels, opened and closed, their children read
//! only when first opened.
//!
//! A [`TreeSource`] gives a node's children by its path (the keys from
//! the root down); [`Tree`] is the model: which nodes are open, the
//! children read so far, the cursor among the lines showing. It is pure
//! apart from its source, so it is tested over a source in memory.
//! [`TreeView`] draws it, a level's indent and `▸` / `▾` before each node
//! with children; [`TreeWidget`] is a pane part with its keys: `j` / `k`,
//! `l` (or Enter) opens or goes into, `h` closes or goes up, `gg` / `G`,
//! `zM` closes all, `r` reads the cursor's children again.
//!
//! ```
//! use imux_widgets::tree::{Node, Tree, TreeSource};
//!
//! struct Numbers;
//! impl TreeSource for Numbers {
//!     fn children(&self, path: &[String]) -> Vec<Node> {
//!         if path.len() >= 2 {
//!             return Vec::new();
//!         }
//!         (1..=2)
//!             .map(|n| Node::new(&n.to_string(), &format!("item {n}"), path.len() < 1))
//!             .collect()
//!     }
//! }
//!
//! let mut tree = Tree::new(Numbers);
//! assert_eq!(tree.shown().len(), 2);
//! tree.open();
//! assert_eq!(tree.shown().len(), 4, "the first node's two children");
//! tree.step(1);
//! assert_eq!(tree.path(), ["1", "1"]);
//! ```

use std::collections::{HashMap, HashSet};

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;

/// A node: its key among its siblings, its label, whether it may have
/// children (they are read when it opens).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Its key among its siblings: a part of a path.
    pub key: String,
    /// What it shows.
    pub label: String,
    /// Whether it may have children.
    pub branch: bool,
}

impl Node {
    /// A node `key`, showing `label`, a branch or a leaf.
    #[must_use]
    pub fn new(key: &str, label: &str, branch: bool) -> Self {
        Self {
            key: key.to_owned(),
            label: label.to_owned(),
            branch,
        }
    }
}

/// Where a tree's nodes come from.
pub trait TreeSource {
    /// The children of the node at `path` (the keys from the root down;
    /// empty: the root's), in order.
    fn children(&self, path: &[String]) -> Vec<Node>;
}

/// One line showing: a node, its level, its path, whether it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The node.
    pub node: Node,
    /// Its level: 0 for the root's children.
    pub depth: usize,
    /// Its path.
    pub path: Vec<String>,
    /// Whether it is open.
    pub open: bool,
}

/// A tree over a source: what is open, what was read, the cursor.
pub struct Tree<S> {
    source: S,
    /// Each node's children as read, by its path.
    read: HashMap<Vec<String>, Vec<Node>>,
    open: HashSet<Vec<String>>,
    cursor: usize,
}

impl<S: TreeSource> Tree<S> {
    /// The tree of `source`, the root's children showing.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self {
            source,
            read: HashMap::new(),
            open: HashSet::new(),
            cursor: 0,
        }
    }

    /// Its source.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// The children of `path`, read once.
    fn children(&mut self, path: &[String]) -> Vec<Node> {
        if let Some(read) = self.read.get(path) {
            return read.clone();
        }
        let read = self.source.children(path);
        self.read.insert(path.to_vec(), read.clone());
        read
    }

    /// The lines showing, top to bottom: each open node's children under
    /// it.
    pub fn shown(&mut self) -> Vec<Shown> {
        let mut lines = Vec::new();
        self.walk(&[], 0, &mut lines);
        self.cursor = self.cursor.min(lines.len().saturating_sub(1));
        lines
    }

    fn walk(&mut self, path: &[String], depth: usize, lines: &mut Vec<Shown>) {
        for node in self.children(path) {
            let mut at = path.to_vec();
            at.push(node.key.clone());
            let open = node.branch && self.open.contains(&at);
            lines.push(Shown {
                node,
                depth,
                path: at.clone(),
                open,
            });
            if open {
                self.walk(&at, depth + 1, lines);
            }
        }
    }

    /// The cursor's line.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// The cursor's node's path.
    pub fn path(&mut self) -> Vec<String> {
        let at = self.cursor;
        self.shown()
            .get(at)
            .map(|line| line.path.clone())
            .unwrap_or_default()
    }

    /// Moves the cursor `by` lines, held at the ends.
    pub fn step(&mut self, by: isize) {
        let count = self.shown().len();
        self.cursor = self
            .cursor
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
    }

    /// The cursor to the first line, or the last.
    pub fn to_end(&mut self, first: bool) {
        let count = self.shown().len();
        self.cursor = if first { 0 } else { count.saturating_sub(1) };
    }

    /// `l`: opens the cursor's node; open already, into its first child.
    /// Whether anything moved.
    pub fn open(&mut self) -> bool {
        let lines = self.shown();
        let Some(line) = lines.get(self.cursor) else {
            return false;
        };
        if !line.node.branch {
            return false;
        }
        if line.open {
            let has = lines
                .get(self.cursor + 1)
                .is_some_and(|next| next.depth > line.depth);
            if has {
                self.cursor += 1;
            }
            return has;
        }
        self.open.insert(line.path.clone());
        true
    }

    /// `h`: closes the cursor's node; closed (or a leaf), up to its
    /// parent. Whether anything moved.
    pub fn close(&mut self) -> bool {
        let lines = self.shown();
        let Some(line) = lines.get(self.cursor) else {
            return false;
        };
        if line.open {
            self.open.remove(&line.path);
            return true;
        }
        let parent = &line.path[..line.path.len().saturating_sub(1)];
        if parent.is_empty() {
            return false;
        }
        if let Some(at) = lines.iter().position(|other| other.path == parent) {
            self.cursor = at;
            return true;
        }
        false
    }

    /// `zM`: every node closed, the cursor on its top-level node.
    pub fn close_all(&mut self) {
        let path = self.path();
        self.open.clear();
        let top = path.first().cloned();
        let lines = self.shown();
        self.cursor = lines
            .iter()
            .position(|line| line.depth == 0 && Some(&line.node.key) == top.as_ref())
            .unwrap_or(0);
    }

    /// `r`: the cursor's node's children read again (the root's when it
    /// is a leaf at the top), on their next showing.
    pub fn reload(&mut self) {
        let path = self.path();
        self.read.retain(|read, _| !read.starts_with(&path));
        if path.len() <= 1 {
            self.read.remove(&Vec::new());
        }
    }
}

/// Draws a [`Tree`]'s lines, from `top`, kept so the cursor is in sight.
pub struct TreeView<'a> {
    lines: &'a [Shown],
    cursor: usize,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> TreeView<'a> {
    /// `lines` (a tree's [`Tree::shown`]), the cursor on `cursor`, in
    /// `theme`.
    #[must_use]
    pub const fn new(lines: &'a [Shown], cursor: usize, theme: &'a Theme) -> Self {
        Self {
            lines,
            cursor,
            theme,
            focused: false,
        }
    }

    /// Focused: the cursor's line reversed.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for TreeView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let ascii = self.theme.glyphs.cursor.is_ascii();
        let rows = usize::from(area.height);
        let top = self.cursor.saturating_sub(rows.saturating_sub(1));
        let width = usize::from(area.width);
        for (y, (at, line)) in (area.y..area.bottom()).zip(self.lines.iter().enumerate().skip(top))
        {
            let mark = match (line.node.branch, line.open, ascii) {
                (false, _, _) => " ",
                (true, true, false) => "▾",
                (true, false, false) => "▸",
                (true, true, true) => "v",
                (true, false, true) => ">",
            };
            let text = format!("{}{mark} {}", "  ".repeat(line.depth), line.node.label);
            let style = if self.focused && at == self.cursor {
                self.theme.plain().add_modifier(Modifier::REVERSED)
            } else if line.node.branch {
                Theme::coloured(self.theme.heading.colour())
            } else {
                self.theme.plain()
            };
            if self.focused && at == self.cursor {
                buf.set_style(Rect::new(area.x, y, area.width, 1), style);
            }
            buf.set_stringn(area.x, y, text, width, style);
        }
    }
}

/// A tree as a part of a pane, with its keys.
pub struct TreeWidget<S, A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    tree: Tree<S>,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<S: TreeSource + 'static, A: i3tui_tiles::App> TreeWidget<S, A> {
    /// The tree of `source`, in `theme`.
    #[must_use]
    pub fn new(source: S, theme: Theme) -> Self {
        Self {
            tree: Tree::new(source),
            theme,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    /// Its tree.
    pub const fn tree(&mut self) -> &mut Tree<S> {
        &mut self.tree
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("tree")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind_all(
                [
                    Bind::act("l", "open", "open it, or into it"),
                    Bind::act("Enter", "open", "open it, or into it"),
                    Bind::act("h", "close", "close it, or up to its parent"),
                    Bind::act("zM", "close-all", "close every node"),
                    Bind::act("r", "reload", "read its children again"),
                ],
                Self::opened,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            Some(i3tui_tiles::keymap::Move::By(by)) => self.tree.step(by),
            Some(i3tui_tiles::keymap::Move::First) => self.tree.to_end(true),
            Some(i3tui_tiles::keymap::Move::Last) => self.tree.to_end(false),
            Some(i3tui_tiles::keymap::Move::Row(n)) => {
                // To row n: the first, then n on.
                self.tree.to_end(true);
                let by = isize::try_from(n).unwrap_or(isize::MAX);
                self.tree.step(by);
            }
            None => return i3tui_tiles::Outcome::Ignored,
        }
        i3tui_tiles::Outcome::Handled
    }

    fn opened(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match act.action.as_str() {
            "open" => {
                self.tree.open();
            }
            "close" => {
                self.tree.close();
            }
            "close-all" => self.tree.close_all(),
            _ => {
                self.tree.reload();
                pane.say("read again");
            }
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<S: TreeSource + 'static, A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A>
    for TreeWidget<S, A>
{
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        let lines = self.tree.shown();
        TreeView::new(&lines, self.tree.cursor(), &self.theme)
            .focused(view.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn status(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Two levels of two branches over leaves, counting its reads.
    struct Counted {
        reads: Cell<usize>,
    }

    impl TreeSource for Counted {
        fn children(&self, path: &[String]) -> Vec<Node> {
            self.reads.set(self.reads.get() + 1);
            match path.len() {
                0 => vec![Node::new("a", "A", true), Node::new("b", "B", true)],
                1 => vec![Node::new("x", "x", true), Node::new("y", "y", false)],
                2 => vec![Node::new("leaf", "leaf", false)],
                _ => Vec::new(),
            }
        }
    }

    fn tree() -> Tree<Counted> {
        Tree::new(Counted {
            reads: Cell::new(0),
        })
    }

    #[test]
    fn children_are_read_once_when_first_opened_and_again_on_reload() {
        let mut tree = tree();
        let _ = tree.shown();
        assert_eq!(tree.source().reads.get(), 1, "the root's, only");
        tree.open();
        let _ = tree.shown();
        let _ = tree.shown();
        assert_eq!(tree.source().reads.get(), 2, "a's, once");
        tree.reload();
        let _ = tree.shown();
        assert_eq!(tree.source().reads.get(), 4, "a's and the root's again");
    }

    #[test]
    fn l_opens_then_goes_in_and_h_closes_then_goes_up() {
        let mut tree = tree();
        tree.open();
        tree.open();
        assert_eq!(tree.path(), ["a", "x"], "into its first child");
        tree.open();
        tree.open();
        assert_eq!(tree.path(), ["a", "x", "leaf"]);
        assert!(!tree.open(), "a leaf opens nothing");
        tree.close();
        assert_eq!(tree.path(), ["a", "x"], "up to its parent");
        tree.close();
        assert_eq!(tree.shown().len(), 4, "x closed: A, x, y, B");
        tree.close_all();
        assert_eq!(tree.shown().len(), 2);
        assert_eq!(tree.path(), ["a"], "on its top-level node");
    }

    #[test]
    fn lines_are_indented_marked_and_the_cursor_reversed() {
        let mut tree = tree();
        tree.open();
        let lines = tree.shown();
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 4));
        TreeView::new(&lines, 1, &theme)
            .focused(true)
            .render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..10).map(|x| buf[(x, y)].symbol()).collect() };
        assert_eq!(row(0), "▾ A       ");
        assert_eq!(row(1), "  ▸ x     ");
        assert_eq!(row(2), "    y     ");
        assert!(
            buf[(5, 1)].modifier.contains(Modifier::REVERSED),
            "the cursor's whole line"
        );
    }

    #[test]
    fn every_key_does_something() {
        let actions = TreeWidget::<Counted, i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
