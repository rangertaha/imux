//! An inspector: any JSON value (or any serde value, made one) as a
//! tree, objects and arrays opened and closed, the cursor's path and
//! value copied.
//!
//! [`Inspector`] is the model: the value, which of its objects and
//! arrays are open (by path), the cursor among the lines showing. Each
//! line is a key (or an index) and a value, a closed container's as
//! `{3}` / `[5]`, a scalar's coloured by its kind. [`InspectorWidget`] is
//! a pane part: `j` / `k`, `l` opens, `h` closes or goes up, `zR` opens
//! all, `zM` closes all, `y` copies the value as JSON, `Y` its path
//! (`stories[2].entities[0]`).
//!
//! ```
//! use imux_widgets::inspector::Inspector;
//! use serde_json::json;
//!
//! let mut inspector = Inspector::new(json!({"story": {"title": "Port deal", "sources": [6, 7]}}));
//! inspector.open_all();
//! inspector.step(3);
//! assert_eq!(inspector.path_text(), "story.sources");
//! inspector.step(1);
//! assert_eq!(inspector.path_text(), "story.sources[0]");
//! assert_eq!(inspector.value_text(), "6");
//! ```

use std::collections::HashSet;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use serde_json::Value;

/// A part of a path: an object's key or an array's index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Step {
    /// An object's key.
    Key(String),
    /// An array's index.
    Index(usize),
}

/// One line showing: its path, its level, what it is called, its value.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// Its path from the root.
    pub path: Vec<Step>,
    /// Its level: 0 for the root.
    pub depth: usize,
    /// Its key or index, as shown (`title`, `[2]`); the root's empty.
    pub name: String,
    /// Whether it is an object or an array, open or not.
    pub container: Option<bool>,
}

/// A value inspected: what is open, the cursor.
#[derive(Debug, Clone)]
pub struct Inspector {
    value: Value,
    open: HashSet<Vec<Step>>,
    cursor: usize,
}

/// `path` as text: `a.b[2].c`.
#[must_use]
pub fn path_text(path: &[Step]) -> String {
    let mut text = String::new();
    for step in path {
        match step {
            Step::Key(key) => {
                if !text.is_empty() {
                    text.push('.');
                }
                text.push_str(key);
            }
            Step::Index(at) => {
                use std::fmt::Write as _;
                let _ = write!(text, "[{at}]");
            }
        }
    }
    text
}

impl Inspector {
    /// `value`, its root open.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self {
            value,
            open: HashSet::from([Vec::new()]),
            cursor: 0,
        }
    }

    /// Any serde value, as JSON.
    ///
    /// # Errors
    ///
    /// Why it cannot be one (a map with keys not text).
    pub fn of<T: serde::Serialize>(value: &T) -> Result<Self, serde_json::Error> {
        Ok(Self::new(serde_json::to_value(value)?))
    }

    /// The value at `path`.
    #[must_use]
    pub fn at(&self, path: &[Step]) -> Option<&Value> {
        path.iter().try_fold(&self.value, |value, step| match step {
            Step::Key(key) => value.get(key),
            Step::Index(at) => value.get(at),
        })
    }

    /// The lines showing: each open container's members under it.
    #[must_use]
    pub fn shown(&self) -> Vec<Shown> {
        let mut lines = Vec::new();
        self.walk(&self.value, &[], String::new(), 0, &mut lines);
        lines
    }

    fn walk(
        &self,
        value: &Value,
        path: &[Step],
        name: String,
        depth: usize,
        lines: &mut Vec<Shown>,
    ) {
        let container = matches!(value, Value::Object(_) | Value::Array(_));
        let open = container && self.open.contains(path);
        lines.push(Shown {
            path: path.to_vec(),
            depth,
            name,
            container: container.then_some(open),
        });
        if !open {
            return;
        }
        match value {
            Value::Object(map) => {
                for (key, member) in map {
                    let mut at = path.to_vec();
                    at.push(Step::Key(key.clone()));
                    self.walk(member, &at, key.clone(), depth + 1, lines);
                }
            }
            Value::Array(items) => {
                for (index, member) in items.iter().enumerate() {
                    let mut at = path.to_vec();
                    at.push(Step::Index(index));
                    self.walk(member, &at, format!("[{index}]"), depth + 1, lines);
                }
            }
            _ => {}
        }
    }

    /// The cursor's line.
    #[must_use]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// The cursor's path.
    #[must_use]
    pub fn path(&self) -> Vec<Step> {
        self.shown()
            .get(self.cursor)
            .map(|line| line.path.clone())
            .unwrap_or_default()
    }

    /// The cursor's path as text.
    #[must_use]
    pub fn path_text(&self) -> String {
        path_text(&self.path())
    }

    /// The cursor's value as JSON (pretty for a container).
    #[must_use]
    pub fn value_text(&self) -> String {
        match self.at(&self.path()) {
            Some(value @ (Value::Object(_) | Value::Array(_))) => {
                serde_json::to_string_pretty(value).unwrap_or_default()
            }
            Some(value) => value.to_string(),
            None => String::new(),
        }
    }

    /// Moves the cursor `by` lines, held at the ends.
    pub fn step(&mut self, by: isize) {
        let count = self.shown().len();
        self.cursor = self
            .cursor
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
    }

    /// The first line, or the last.
    pub fn to_end(&mut self, first: bool) {
        self.cursor = if first {
            0
        } else {
            self.shown().len().saturating_sub(1)
        };
    }

    /// `l`: the cursor's container opened. Whether it was closed.
    pub fn open(&mut self) -> bool {
        let path = self.path();
        let container = matches!(self.at(&path), Some(Value::Object(_) | Value::Array(_)));
        container && self.open.insert(path)
    }

    /// `h`: the cursor's container closed; closed (or a scalar), the
    /// cursor up to its parent.
    pub fn close(&mut self) {
        let path = self.path();
        if self.open.remove(&path) {
            return;
        }
        if let Some((_, parent)) = path.split_last() {
            let lines = self.shown();
            if let Some(at) = lines.iter().position(|line| line.path == parent) {
                self.cursor = at;
            }
        }
    }

    /// `zR`: every container open.
    pub fn open_all(&mut self) {
        let mut stack = vec![(Vec::new(), &self.value)];
        while let Some((path, value)) = stack.pop() {
            match value {
                Value::Object(map) => {
                    for (key, member) in map {
                        let mut at = path.clone();
                        at.push(Step::Key(key.clone()));
                        stack.push((at, member));
                    }
                }
                Value::Array(items) => {
                    for (index, member) in items.iter().enumerate() {
                        let mut at = path.clone();
                        at.push(Step::Index(index));
                        stack.push((at, member));
                    }
                }
                _ => continue,
            }
            self.open.insert(path);
        }
    }

    /// `zM`: every container closed but the root, the cursor on its top
    /// member.
    pub fn close_all(&mut self) {
        let top = self.path().into_iter().next();
        self.open.retain(Vec::is_empty);
        self.cursor = self
            .shown()
            .iter()
            .position(|line| line.path.first() == top.as_ref() && line.depth <= 1)
            .unwrap_or(0);
    }
}

/// A scalar as shown, and its style; a container closed as its count.
fn preview(value: &Value, open: Option<bool>, theme: &Theme) -> (String, Style) {
    match (value, open) {
        (Value::Object(map), Some(false)) => (format!("{{{}}}", map.len()), theme.dim()),
        (Value::Array(items), Some(false)) => (format!("[{}]", items.len()), theme.dim()),
        (Value::Object(_) | Value::Array(_), _) => (String::new(), theme.dim()),
        (Value::String(text), _) => (format!("\"{text}\""), Theme::coloured(theme.ok)),
        (Value::Number(n), _) => (n.to_string(), Theme::coloured(theme.info)),
        (Value::Bool(b), _) => (b.to_string(), Theme::coloured(theme.warning)),
        (Value::Null, _) => ("null".to_owned(), theme.dim()),
    }
}

/// Draws an [`Inspector`]'s lines, the cursor's in sight.
pub struct InspectorView<'a> {
    inspector: &'a Inspector,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> InspectorView<'a> {
    /// `inspector` in `theme`.
    #[must_use]
    pub const fn new(inspector: &'a Inspector, theme: &'a Theme) -> Self {
        Self {
            inspector,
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

impl Widget for InspectorView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let lines = self.inspector.shown();
        let cursor = self.inspector.cursor;
        let rows = usize::from(area.height);
        let top = cursor.saturating_sub(rows.saturating_sub(1));
        let width = usize::from(area.width);
        let ascii = self.theme.glyphs.cursor.is_ascii();
        for (y, (at, line)) in (area.y..area.bottom()).zip(lines.iter().enumerate().skip(top)) {
            let Some(value) = self.inspector.at(&line.path) else {
                continue;
            };
            let mark = match (line.container, ascii) {
                (Some(true), false) => "▾ ",
                (Some(false), false) => "▸ ",
                (Some(true), true) => "v ",
                (Some(false), true) => "> ",
                (None, _) => "  ",
            };
            let name = if line.name.is_empty() {
                String::new()
            } else {
                format!("{}: ", line.name)
            };
            let head = format!("{}{mark}{name}", "  ".repeat(line.depth));
            let (shown, style) = preview(value, line.container, self.theme);
            let on = self.focused && at == cursor;
            if on {
                buf.set_style(
                    Rect::new(area.x, y, area.width, 1),
                    self.theme.plain().add_modifier(Modifier::REVERSED),
                );
            }
            let head_style = if on {
                self.theme.plain().add_modifier(Modifier::REVERSED)
            } else {
                Theme::coloured(self.theme.heading.colour())
            };
            buf.set_stringn(area.x, y, &head, width, head_style);
            let used = unicode_width::UnicodeWidthStr::width(head.as_str());
            if used < width {
                let style = if on {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style
                };
                buf.set_stringn(
                    area.x + u16::try_from(used).unwrap_or(0),
                    y,
                    shown,
                    width - used,
                    style,
                );
            }
        }
    }
}

/// An inspector as a part of a pane, with its keys.
pub struct InspectorWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    inspector: Inspector,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<A: i3tui_tiles::App> InspectorWidget<A> {
    /// `inspector` in `theme`.
    #[must_use]
    pub fn new(inspector: Inspector, theme: Theme) -> Self {
        Self {
            inspector,
            theme,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("inspector")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::moved)
            .bind_all(
                [
                    Bind::act("l", "open", "open it"),
                    Bind::act("Enter", "open", "open it"),
                    Bind::act("h", "close", "close it, or up to its parent"),
                    Bind::act("zR", "open-all", "open everything"),
                    Bind::act("zM", "close-all", "close everything"),
                ],
                Self::moved,
            )
            .bind_all(
                [
                    Bind::act("y", "copy-value", "copy its value as JSON"),
                    Bind::act("Y", "copy-path", "copy its path"),
                ],
                Self::copied,
            )
    }

    fn moved(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let inspector = &mut self.inspector;
        if let Some(moved) = i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            match moved {
                i3tui_tiles::keymap::Move::By(by) => inspector.step(by),
                i3tui_tiles::keymap::Move::First => inspector.to_end(true),
                i3tui_tiles::keymap::Move::Last => inspector.to_end(false),
                i3tui_tiles::keymap::Move::Row(n) => {
                    // To row n: the first, then n on.
                    inspector.to_end(true);
                    let by = isize::try_from(n).unwrap_or(isize::MAX);
                    inspector.step(by);
                }
            }
            return i3tui_tiles::Outcome::Handled;
        }
        match act.action.as_str() {
            "open" => {
                inspector.open();
            }
            "close" => inspector.close(),
            "open-all" => inspector.open_all(),
            _ => inspector.close_all(),
        }
        i3tui_tiles::Outcome::Handled
    }

    fn copied(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let text = if act.action == "copy-path" {
            self.inspector.path_text()
        } else {
            self.inspector.value_text()
        };
        pane.say(format!("copied {}", crate::text::fit(&text, 40)));
        i3tui_tiles::Outcome::Copy(text)
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for InspectorWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        self.page = usize::from(area.height);
        InspectorView::new(&self.inspector, &self.theme)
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
        let path = self.inspector.path_text();
        Some(if path.is_empty() {
            "(root)".to_owned()
        } else {
            path
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Inspector {
        Inspector::new(json!({
            "name": "Ada", "born": 1952, "alive": true, "notes": null,
            "links": [{"to": "Maersk"}, {"to": "Bo"}],
        }))
    }

    #[test]
    fn containers_open_and_close_and_h_goes_up() {
        let mut inspector = sample();
        assert_eq!(inspector.shown().len(), 6, "the root and its five");
        inspector.to_end(false);
        assert_eq!(inspector.path_text(), "links");
        assert!(inspector.open());
        inspector.step(1);
        inspector.open();
        inspector.step(1);
        assert_eq!(inspector.path_text(), "links[0].to");
        inspector.close();
        assert_eq!(inspector.path_text(), "links[0]", "a scalar: up");
        inspector.close();
        assert_eq!(inspector.shown().len(), 8, "links[0] closed");
        inspector.close_all();
        assert_eq!(inspector.shown().len(), 6);
        assert_eq!(inspector.path_text(), "links");
    }

    #[test]
    fn a_serde_value_is_inspected_as_json() {
        #[derive(serde::Serialize)]
        struct Story {
            title: &'static str,
            sources: u32,
        }
        let Ok(mut inspector) = Inspector::of(&Story {
            title: "Port deal",
            sources: 6,
        }) else {
            panic!("a value");
        };
        inspector.step(2);
        assert_eq!(inspector.value_text(), "6");
    }

    #[test]
    fn lines_show_names_and_values_by_kind_and_closed_counts() {
        let theme = Theme::default();
        let inspector = sample();
        let mut buf = Buffer::empty(Rect::new(0, 0, 24, 6));
        InspectorView::new(&inspector, &theme).render(buf.area, &mut buf);
        let row = |y: u16| -> String {
            (0..24)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        assert_eq!(row(0), "▾");
        assert_eq!(row(1), "    name: \"Ada\"");
        assert_eq!(row(5), "  ▸ links: [2]");
        assert_eq!(buf[(10, 1)].fg, theme.ok.colour(), "text in its colour");
    }

    #[test]
    fn every_key_does_something() {
        let actions = InspectorWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
