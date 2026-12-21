//! A Miller-column browser over any tree: the level above, the level
//! here, and a preview of the node under the cursor, side by side (as
//! yazi and ranger lay a folder out).
//!
//! [`Miller`] is the model over a [`TreeSource`]: the path of the level
//! here, the cursor in each level (kept as you come back), the children
//! read so far. A [`Previewer`] says what the third column shows of a
//! leaf (a branch shows its children). [`MillerView`] draws the three
//! columns, a fifth, two fifths and two fifths wide; [`MillerWidget`] is
//! a pane part: `j` / `k`, `l` (or Enter) into a branch or opens a leaf
//! (its path said, and given to the app as a typed message by
//! [`MillerWidget::take_opened`]), `h` up, `gg` / `G`, `r` reads again.
//!
//! ```
//! use imux_widgets::miller::Miller;
//! use imux_widgets::tree::{Node, TreeSource};
//!
//! struct Two;
//! impl TreeSource for Two {
//!     fn children(&self, path: &[String]) -> Vec<Node> {
//!         match path.len() {
//!             0 => vec![Node::new("docs", "docs", true), Node::new("README", "README", false)],
//!             _ => vec![Node::new("guide", "guide", false)],
//!         }
//!     }
//! }
//!
//! let mut miller = Miller::new(Two);
//! assert!(miller.enter().is_none(), "into docs: a branch");
//! assert_eq!(miller.selected(), ["docs", "guide"]);
//! miller.up();
//! assert_eq!(miller.selected(), ["docs"], "back on docs");
//! ```

use std::collections::HashMap;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::Widget;

use crate::textview::{Document, Reader, ReaderView};
use crate::tree::{Node, TreeSource};

/// What the third column shows of a leaf.
pub trait Previewer {
    /// A preview of the leaf `node` at `path` (its path, its key last).
    fn preview(&self, path: &[String], node: &Node) -> Document;

    /// Draws the leaf's preview itself in `area` (an image), or not:
    /// whether it did. Not, by default: [`Previewer::preview`]'s text.
    fn draw(&self, path: &[String], node: &Node, area: Rect, buf: &mut Buffer) -> bool {
        let _ = (path, node, area, buf);
        false
    }
}

/// No preview: a leaf's label alone.
pub struct NoPreview;

impl Previewer for NoPreview {
    fn preview(&self, _path: &[String], node: &Node) -> Document {
        Document::plain(&node.label)
    }
}

/// A tree browsed a level at a time.
pub struct Miller<S> {
    source: S,
    path: Vec<String>,
    /// The cursor in each level visited, by its path.
    cursors: HashMap<Vec<String>, usize>,
    read: HashMap<Vec<String>, Vec<Node>>,
}

impl<S: TreeSource> Miller<S> {
    /// `source` from its root.
    #[must_use]
    pub fn new(source: S) -> Self {
        Self {
            source,
            path: Vec::new(),
            cursors: HashMap::new(),
            read: HashMap::new(),
        }
    }

    /// Its source.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }

    /// The level here's path.
    #[must_use]
    pub fn path(&self) -> &[String] {
        &self.path
    }

    /// The children of `path`, read once.
    pub fn children(&mut self, path: &[String]) -> Vec<Node> {
        if let Some(read) = self.read.get(path) {
            return read.clone();
        }
        let read = self.source.children(path);
        self.read.insert(path.to_vec(), read.clone());
        read
    }

    /// The cursor in the level at `path`, held to its children.
    fn cursor_in(&mut self, path: &[String]) -> usize {
        let count = self.children(path).len();
        let at = self.cursors.get(path).copied().unwrap_or(0);
        at.min(count.saturating_sub(1))
    }

    /// The cursor in the level here.
    pub fn cursor(&mut self) -> usize {
        let path = self.path.clone();
        self.cursor_in(&path)
    }

    /// The node under the cursor.
    pub fn node(&mut self) -> Option<Node> {
        let path = self.path.clone();
        let at = self.cursor_in(&path);
        self.children(&path).into_iter().nth(at)
    }

    /// The path of the node under the cursor.
    pub fn selected(&mut self) -> Vec<String> {
        let mut path = self.path.clone();
        if let Some(node) = self.node() {
            path.push(node.key);
        }
        path
    }

    /// Moves the cursor `by` nodes, held at the ends.
    pub fn step(&mut self, by: isize) {
        let path = self.path.clone();
        let count = self.children(&path).len();
        let at = self
            .cursor_in(&path)
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
        self.cursors.insert(path, at);
    }

    /// The first node, or the last.
    pub fn to_end(&mut self, first: bool) {
        let path = self.path.clone();
        let count = self.children(&path).len();
        self.cursors
            .insert(path, if first { 0 } else { count.saturating_sub(1) });
    }

    /// `l`: into the branch under the cursor (none given); a leaf, its
    /// path, to open.
    pub fn enter(&mut self) -> Option<Vec<String>> {
        let node = self.node()?;
        if node.branch {
            self.path.push(node.key);
            None
        } else {
            Some(self.selected())
        }
    }

    /// `h`: up a level, the cursor on the branch it came from.
    pub fn up(&mut self) {
        let Some(key) = self.path.pop() else {
            return;
        };
        let path = self.path.clone();
        if let Some(at) = self.children(&path).iter().position(|node| node.key == key) {
            self.cursors.insert(path, at);
        }
    }

    /// `r`: the level here and below read again.
    pub fn reload(&mut self) {
        let path = self.path.clone();
        self.read.retain(|read, _| !read.starts_with(&path));
    }
}

/// Draws a [`Miller`]: the level above, the level here, the preview.
pub struct MillerView<'a, S, P: ?Sized> {
    miller: &'a mut Miller<S>,
    previewer: &'a P,
    theme: &'a Theme,
    focused: bool,
}

impl<'a, S: TreeSource, P: Previewer + ?Sized> MillerView<'a, S, P> {
    /// `miller`, previewed by `previewer`, in `theme`.
    #[must_use]
    pub const fn new(miller: &'a mut Miller<S>, previewer: &'a P, theme: &'a Theme) -> Self {
        Self {
            miller,
            previewer,
            theme,
            focused: false,
        }
    }

    /// Focused: the level here's cursor reversed.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// One level's nodes in `area`, the cursor on `cursor`.
    fn column(
        &self,
        nodes: &[Node],
        cursor: Option<usize>,
        here: bool,
        area: Rect,
        buf: &mut Buffer,
    ) {
        let rows = usize::from(area.height);
        let top = cursor.map_or(0, |at| at.saturating_sub(rows.saturating_sub(1)));
        let width = usize::from(area.width);
        for (y, (at, node)) in (area.y..area.bottom()).zip(nodes.iter().enumerate().skip(top)) {
            let mut style = if node.branch {
                Theme::coloured(self.theme.heading.colour()).add_modifier(Modifier::BOLD)
            } else {
                self.theme.plain()
            };
            if cursor == Some(at) {
                style = if here && self.focused {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style.bg(self.theme.scope.colour())
                };
                buf.set_style(Rect::new(area.x, y, area.width, 1), style);
            }
            let label = if node.branch {
                format!(" {}/", node.label.trim_end_matches('/'))
            } else {
                format!(" {}", node.label)
            };
            buf.set_stringn(area.x, y, label, width, style);
        }
    }
}

impl<S: TreeSource, P: Previewer + ?Sized> Widget for MillerView<'_, S, P> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 12 || area.height == 0 {
            return;
        }
        let [above, here, preview] = Layout::horizontal([
            Constraint::Ratio(1, 5),
            Constraint::Ratio(2, 5),
            Constraint::Ratio(2, 5),
        ])
        .areas(area);
        let path = self.miller.path.clone();
        // The level above, the cursor on the branch here.
        if let Some((key, parent)) = path.split_last() {
            let nodes = self.miller.children(parent);
            let at = nodes.iter().position(|node| &node.key == key);
            self.column(&nodes, at, false, above, buf);
        }
        let nodes = self.miller.children(&path);
        let cursor = self.miller.cursor_in(&path);
        self.column(&nodes, Some(cursor), true, here, buf);
        // The preview: a branch's children, a leaf's preview.
        let Some(node) = nodes.get(cursor) else {
            return;
        };
        let mut at = path.clone();
        at.push(node.key.clone());
        let inside = Rect {
            x: preview.x + 1,
            width: preview.width.saturating_sub(1),
            ..preview
        };
        if node.branch {
            let children = self.miller.children(&at);
            self.column(&children, None, false, inside, buf);
        } else if !self.previewer.draw(&at, node, inside, buf) {
            let document = self.previewer.preview(&at, node);
            ReaderView::new(&Reader::new(document), self.theme).render(inside, buf);
        }
    }
}

/// A browser as a part of a pane, with its keys.
pub struct MillerWidget<S, A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    miller: Miller<S>,
    previewer: Box<dyn Previewer>,
    theme: Theme,
    opened: Option<Vec<String>>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<S: TreeSource + 'static, A: i3tui_tiles::App> MillerWidget<S, A> {
    /// A browser of `source`, its leaves previewed by `previewer`.
    #[must_use]
    pub fn new(source: S, previewer: impl Previewer + 'static, theme: Theme) -> Self {
        Self {
            miller: Miller::new(source),
            previewer: Box::new(previewer),
            theme,
            opened: None,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    /// Its browser.
    pub const fn miller(&mut self) -> &mut Miller<S> {
        &mut self.miller
    }

    /// The leaf last opened (`l` on it), taken.
    pub const fn take_opened(&mut self) -> Option<Vec<String>> {
        self.opened.take()
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("browser")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind_all(
                [
                    Bind::act("l", "enter", "into it; a leaf, opened"),
                    Bind::act("Enter", "enter", "into it; a leaf, opened"),
                    Bind::act("h", "out", "up a level"),
                    Bind::act("r", "reload", "read it again"),
                ],
                Self::moved,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let miller = &mut self.miller;
        if let Some(moved) = i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            match moved {
                i3tui_tiles::keymap::Move::By(by) => miller.step(by),
                i3tui_tiles::keymap::Move::First => miller.to_end(true),
                i3tui_tiles::keymap::Move::Last => miller.to_end(false),
                i3tui_tiles::keymap::Move::Row(n) => {
                    // To row n: the first, then n on.
                    miller.to_end(true);
                    let by = isize::try_from(n).unwrap_or(isize::MAX);
                    miller.step(by);
                }
            }
            return i3tui_tiles::Outcome::Handled;
        }
        match act.action.as_str() {
            "enter" => {
                if let Some(path) = miller.enter() {
                    pane.say(format!("opened {}", path.join("/")));
                    self.opened = Some(path);
                }
            }
            "out" => miller.up(),
            _ => {
                miller.reload();
                pane.say("read again");
            }
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<S: TreeSource + 'static, A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A>
    for MillerWidget<S, A>
{
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        MillerView::new(&mut self.miller, &*self.previewer, &self.theme)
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
        Some(format!("/{}", self.miller.path.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folders;

    impl TreeSource for Folders {
        fn children(&self, path: &[String]) -> Vec<Node> {
            match path {
                [] => vec![
                    Node::new("crates", "crates", true),
                    Node::new("docs", "docs", true),
                    Node::new("README.md", "README.md", false),
                ],
                [first] if first == "crates" => vec![
                    Node::new("ctm", "ctm", true),
                    Node::new("ctm-widgets", "ctm-widgets", true),
                ],
                _ => vec![Node::new("lib.rs", "lib.rs", false)],
            }
        }
    }

    #[test]
    fn each_level_keeps_its_cursor_and_up_lands_on_where_it_came_from() {
        let mut miller = Miller::new(Folders);
        miller.step(1);
        assert_eq!(miller.selected(), ["docs"]);
        miller.step(-1);
        miller.enter();
        miller.step(1);
        assert_eq!(miller.selected(), ["crates", "ctm-widgets"]);
        miller.up();
        assert_eq!(miller.selected(), ["crates"]);
        miller.enter();
        assert_eq!(
            miller.selected(),
            ["crates", "ctm-widgets"],
            "its cursor kept"
        );
        miller.enter();
        assert_eq!(
            miller.enter(),
            Some(vec!["crates".into(), "ctm-widgets".into(), "lib.rs".into()])
        );
    }

    #[test]
    fn three_columns_the_level_above_here_and_the_preview() {
        let theme = Theme::default();
        let mut miller = Miller::new(Folders);
        miller.enter();
        let mut buf = Buffer::empty(Rect::new(0, 0, 50, 3));
        MillerView::new(&mut miller, &NoPreview, &theme)
            .focused(true)
            .render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..50).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(row(0).starts_with(" crates/"), "{:?}", row(0));
        assert!(
            row(0).contains(" ctm/") && row(0).contains("lib.rs"),
            "{:?}",
            row(0)
        );
        assert!(row(1).contains("ctm-widgets/"), "{:?}", row(1));
        assert!(
            buf[(11, 0)].modifier.contains(Modifier::REVERSED),
            "the cursor here"
        );
    }

    #[test]
    fn every_key_does_something() {
        let actions = MillerWidget::<Folders, i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
