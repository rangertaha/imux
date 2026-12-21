//! A list view: rows of cells under headings, a cursor on a row and a
//! column, sorted by a column, scrolled to keep the cursor in sight.
//!
//! [`ListModel`] is the model: pure, tested without a terminal. Its
//! columns are as wide as their widest cell (at most [`WIDEST`]); those
//! that do not fit the width are left out at the right. [`ListView`]
//! draws it in ctm's theme; [`List`] is it as a part of a pane, with its
//! keys: `j` `k` rows, `g` `G` the first and the last, `h` `l` columns,
//! `s` sorts by the cursor's column (up, down, off); its columns are
//! items (`$mod+h` / `$mod+l` along them, `$mod+Shift+h` /
//! `$mod+Shift+l` move one).
//!
//! ```
//! use i3tui_tiles::Theme;
//! use imux_widgets::list::{ListModel, ListView};
//! use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
//!
//! let mut list = ListModel::new(vec!["name".to_owned(), "born".to_owned()]);
//! list.set_rows(vec![
//!     ("ada".to_owned(), vec!["Ada Okafor".to_owned(), "1952".to_owned()]),
//!     ("bo".to_owned(), vec!["Bo Lindqvist".to_owned(), "1968".to_owned()]),
//! ]);
//! let theme = Theme::default();
//! let mut buf = Buffer::empty(Rect::new(0, 0, 40, 4));
//! ListView::new(&list, &theme).render(buf.area, &mut buf);
//! let text: String = buf.content().iter().map(|cell| cell.symbol()).collect();
//! assert!(text.contains("NAME") && text.contains("Bo Lindqvist"));
//! ```

use std::cmp::Ordering;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::Widget;
use unicode_width::UnicodeWidthStr;

use i3tui_tiles::Theme;

/// The widest a column is drawn.
pub const WIDEST: usize = 40;

/// The gap between two columns.
const GAP: usize = 2;

/// The least room a column cut to fit is drawn in.
const MIN_CUT: usize = 8;

/// One row: its key (what it is, to open) and its cells, a column each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its key.
    pub key: String,
    /// Its cells, in the headings' order.
    pub cells: Vec<String>,
}

/// A list's model: its headings, its rows, its cursor and its sort.
#[derive(Debug, Clone, Default)]
pub struct ListModel {
    headings: Vec<String>,
    /// The columns' order as shown, by their place in the headings.
    columns: Vec<usize>,
    rows: Vec<Row>,
    /// The rows in the order shown, by their place.
    order: Vec<usize>,
    /// The row the cursor is on, in the order shown.
    cursor: usize,
    /// The column the cursor is on, in the order shown.
    column: usize,
    /// The first row in sight.
    top: usize,
    /// The column sorted by (its place in the headings), descending or
    /// not.
    sort: Option<(usize, bool)>,
}

impl ListModel {
    /// No rows yet, under `headings`.
    #[must_use]
    pub fn new(headings: Vec<String>) -> Self {
        let columns = (0..headings.len()).collect();
        Self {
            headings,
            columns,
            ..Self::default()
        }
    }

    /// Its rows (key, cells), the cursor kept on the same row.
    pub fn set_rows(&mut self, rows: Vec<(String, Vec<String>)>) {
        let kept = self.selected().map(|row| row.key.clone());
        self.rows = rows
            .into_iter()
            .map(|(key, cells)| Row { key, cells })
            .collect();
        self.sorted();
        self.cursor = kept
            .and_then(|key| self.order.iter().position(|at| self.rows[*at].key == key))
            .unwrap_or(0)
            .min(self.order.len().saturating_sub(1));
    }

    /// The row the cursor is on.
    #[must_use]
    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(*self.order.get(self.cursor)?)
    }

    /// The heading of the column the cursor is on.
    #[must_use]
    pub fn column_name(&self) -> Option<&str> {
        let at = *self.columns.get(self.column)?;
        self.headings.get(at).map(String::as_str)
    }

    /// The rows put in the sort's order.
    fn sorted(&mut self) {
        self.order = (0..self.rows.len()).collect();
        if let Some((column, down)) = self.sort {
            let cell = |at: usize| self.rows[at].cells.get(column).map_or("", String::as_str);
            self.order.sort_by(|a, b| {
                let order = compare(cell(*a), cell(*b));
                if down { order.reverse() } else { order }
            });
        }
    }

    /// The cursor `by` rows down (up, negative), held to the rows.
    pub fn step(&mut self, by: isize) {
        let last = self.order.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
    }

    /// The cursor to the first row (`first`) or the last.
    pub const fn to_end(&mut self, first: bool) {
        self.cursor = if first {
            0
        } else {
            self.order.len().saturating_sub(1)
        };
    }

    /// The cursor a column left (or right): whether there was one.
    pub fn step_column(&mut self, right: bool) -> bool {
        let next = if right {
            Some(self.column + 1).filter(|next| *next < self.columns.len())
        } else {
            self.column.checked_sub(1)
        };
        next.is_some_and(|next| {
            self.column = next;
            true
        })
    }

    /// The cursor's column moved a place left (or right): whether it
    /// moved.
    pub fn move_column(&mut self, right: bool) -> bool {
        let next = if right {
            Some(self.column + 1).filter(|next| *next < self.columns.len())
        } else {
            self.column.checked_sub(1)
        };
        next.is_some_and(|next| {
            self.columns.swap(self.column, next);
            self.column = next;
            true
        })
    }

    /// Sorted by the cursor's column: up, then down, then not.
    pub fn sort_step(&mut self) {
        let Some(column) = self.columns.get(self.column).copied() else {
            return;
        };
        self.sort = match self.sort {
            Some((at, false)) if at == column => Some((column, true)),
            Some((at, true)) if at == column => None,
            _ => Some((column, false)),
        };
        let kept = self.selected().map(|row| row.key.clone());
        self.sorted();
        if let Some(key) = kept {
            self.cursor = self
                .order
                .iter()
                .position(|at| self.rows[*at].key == key)
                .unwrap_or(0);
        }
    }

    /// Each shown column (its place in the headings) and its width, as
    /// many as fit `width`.
    #[must_use]
    pub fn fitted(&self, width: usize) -> Vec<(usize, usize)> {
        let mut fitted = Vec::new();
        let mut used = 0;
        for &column in &self.columns {
            let wide = self
                .rows
                .iter()
                .filter_map(|row| row.cells.get(column))
                .map(|cell| cell.width())
                .chain([self.headings[column].width() + 2])
                .max()
                .unwrap_or(0)
                .min(WIDEST);
            let gap = if fitted.is_empty() { 0 } else { GAP };
            if used + gap + wide > width && !fitted.is_empty() {
                // The room left, when there is enough of it: the column
                // cut to it.
                let left = width.saturating_sub(used + gap);
                if left >= MIN_CUT {
                    fitted.push((column, left));
                }
                break;
            }
            used += gap + wide;
            fitted.push((column, wide));
        }
        fitted
    }

    /// The first row in sight for a view of `rows` rows, the cursor kept
    /// in it.
    pub fn keep_in_sight(&mut self, rows: usize) -> usize {
        self.top = in_sight(self.top, self.cursor, self.order.len(), rows);
        self.top
    }
}

/// The first row in sight of `rows` rows from `top`: the cursor in them,
/// and no blank rows below while rows above are hidden (the list shrunk).
fn in_sight(top: usize, cursor: usize, len: usize, rows: usize) -> usize {
    let rows = rows.max(1);
    let top = if cursor < top {
        cursor
    } else if cursor >= top + rows {
        cursor + 1 - rows
    } else {
        top
    };
    top.min(len.saturating_sub(rows))
}

/// Two cells compared: as numbers when both read as one, else as text,
/// case folded; a number before any text. One order for every pair (a
/// sort given one that is not panics): `9`, `10` and `1a` can make no
/// ring, and NaN has its place.
fn compare(a: &str, b: &str) -> Ordering {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(a), Ok(b)) => a.total_cmp(&b),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.to_lowercase().cmp(&b.to_lowercase()),
    }
}

/// A [`ListModel`] drawn in ctm's theme: its headings (the sort's arrow
/// beside its column), then its rows from the first in sight, the
/// cursor's reversed when it is focused.
pub struct ListView<'a> {
    list: &'a ListModel,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> ListView<'a> {
    /// `list`, drawn in `theme`, its cursor shown.
    #[must_use]
    pub const fn new(list: &'a ListModel, theme: &'a Theme) -> Self {
        Self {
            list,
            theme,
            focused: true,
        }
    }

    /// Its cursor shown (`focused`), or not.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl Widget for ListView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let list = self.list;
        let fitted = list.fitted(usize::from(area.width));
        let heading = Style::default()
            .fg(self.theme.heading.colour())
            .add_modifier(Modifier::BOLD);
        let mut x = area.x;
        for (column, wide) in &fitted {
            let arrow = match list.sort {
                Some((at, false)) if at == *column => " ▲",
                Some((at, true)) if at == *column => " ▼",
                _ => "",
            };
            let text = format!("{}{arrow}", list.headings[*column].to_uppercase());
            let mut style = heading;
            if self.focused && list.columns.get(list.column) == Some(column) {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            let room = usize::from(area.right().saturating_sub(x));
            buf.set_stringn(x, area.y, text, (*wide).min(room), style);
            x = x.saturating_add(u16::try_from(wide + GAP).unwrap_or(u16::MAX));
        }
        let rows = usize::from(area.height.saturating_sub(1));
        // The cursor drawn whether or not the caller kept it in sight.
        let top = in_sight(list.top, list.cursor, list.order.len(), rows);
        for (line, &at) in list.order.iter().enumerate().skip(top).take(rows) {
            let y = area.y + 1 + u16::try_from(line - top).unwrap_or(0);
            let row = &list.rows[at];
            let style = if self.focused && line == list.cursor {
                Style::default()
                    .fg(self.theme.text.colour())
                    .add_modifier(Modifier::REVERSED)
            } else {
                Style::default().fg(self.theme.text.colour())
            };
            buf.set_style(Rect::new(area.x, y, area.width, 1), style);
            let mut x = area.x;
            for (column, wide) in &fitted {
                let cell = row.cells.get(*column).map_or("", String::as_str);
                let room = usize::from(area.right().saturating_sub(x));
                buf.set_stringn(
                    x,
                    y,
                    crate::text::fit(cell, *wide),
                    (*wide).min(room),
                    style,
                );
                x = x.saturating_add(u16::try_from(wide + GAP).unwrap_or(u16::MAX));
            }
        }
    }
}

/// A list as a part of a pane (a ctm widget), with its keys.
pub struct List<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    model: ListModel,
    theme: Theme,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
    /// The rows last drawn: what half a page and a page move.
    page: usize,
}

impl<A: i3tui_tiles::App> List<A> {
    /// `model`, drawn in `theme`.
    #[must_use]
    pub fn new(model: ListModel, theme: Theme) -> Self {
        Self {
            model,
            theme,
            actions: std::rc::Rc::new(Self::actions()),
            page: 1,
        }
    }

    /// Its model.
    #[must_use]
    pub const fn model(&self) -> &ListModel {
        &self.model
    }

    /// Its model, to change (its rows).
    pub const fn model_mut(&mut self) -> &mut ListModel {
        &mut self.model
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("list")
            .mode(i3tui_tiles::ModeMap::new("normal", "NORMAL").counts())
            .bind_all(i3tui_tiles::keymap::row_navigation(), Self::rows)
            .bind_all(
                i3tui_tiles::keymap::navigation()
                    .into_iter()
                    .filter(|bind| bind.action.starts_with("column-")),
                Self::columns,
            )
            .bind(
                Bind::act("s", "sort", "sort by this column: up, down, off"),
                Self::sort,
            )
    }

    fn rows(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match i3tui_tiles::keymap::Move::of(&act.action, act.count, self.page) {
            Some(i3tui_tiles::keymap::Move::By(by)) => self.model.step(by),
            Some(i3tui_tiles::keymap::Move::First) => self.model.to_end(true),
            Some(i3tui_tiles::keymap::Move::Last) => self.model.to_end(false),
            Some(i3tui_tiles::keymap::Move::Row(n)) => {
                // To row n: the first, then n on.
                self.model.to_end(true);
                let by = isize::try_from(n).unwrap_or(isize::MAX);
                self.model.step(by);
            }
            None => return i3tui_tiles::Outcome::Ignored,
        }
        i3tui_tiles::Outcome::Handled
    }

    fn columns(
        &mut self,
        act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        self.model.step_column(act.action == "column-right");
        i3tui_tiles::Outcome::Handled
    }

    fn sort(
        &mut self,
        _act: &i3tui_tiles::Act,
        _pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        self.model.sort_step();
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for List<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        // The header aside.
        self.page = usize::from(area.height.saturating_sub(1));
        self.model
            .keep_in_sight(usize::from(area.height.saturating_sub(1)));
        ListView::new(&self.model, &self.theme)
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

    fn has_items(&self) -> bool {
        !self.model.columns.is_empty()
    }

    fn focus_item(&mut self, direction: i3tui_tiles::Direction) -> bool {
        match direction {
            i3tui_tiles::Direction::Left | i3tui_tiles::Direction::Right => self
                .model
                .step_column(direction == i3tui_tiles::Direction::Right),
            i3tui_tiles::Direction::Up | i3tui_tiles::Direction::Down => false,
        }
    }

    fn enter_items(&mut self, from: i3tui_tiles::Direction) {
        if from == i3tui_tiles::Direction::Left {
            self.model.column = 0;
        } else if from == i3tui_tiles::Direction::Right {
            self.model.column = self.model.columns.len().saturating_sub(1);
        }
    }

    fn move_item(&mut self, direction: i3tui_tiles::Direction) -> bool {
        match direction {
            i3tui_tiles::Direction::Left | i3tui_tiles::Direction::Right => self
                .model
                .move_column(direction == i3tui_tiles::Direction::Right),
            i3tui_tiles::Direction::Up | i3tui_tiles::Direction::Down => false,
        }
    }

    fn item_name(&self) -> Option<String> {
        self.model.column_name().map(str::to_uppercase)
    }

    fn status(&self) -> Option<String> {
        Some(format!("{} rows", self.model.rows.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(range: std::ops::Range<usize>) -> Vec<(String, Vec<String>)> {
        range
            .map(|n| (n.to_string(), vec![format!("row{n}")]))
            .collect()
    }

    fn shown(list: &ListModel, height: u16) -> String {
        let theme = Theme::default();
        let mut buf = Buffer::empty(Rect::new(0, 0, 20, height));
        ListView::new(list, &theme).render(buf.area, &mut buf);
        buf.content()
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }

    #[test]
    fn a_list_shrunk_shows_the_rows_above_and_the_cursor_is_drawn_unkept() {
        let mut list = ListModel::new(vec!["n".to_owned()]);
        list.set_rows(numbered(0..100));
        list.cursor = 90;
        let _ = list.keep_in_sight(10);
        // Shrunk to ten rows, the cursor's kept: all ten in a view of ten.
        list.set_rows(numbered(85..95));
        assert_eq!(list.keep_in_sight(10), 0);
        let text = shown(&list, 11);
        assert!(text.contains("row85") && text.contains("row94"), "{text}");
        // Its cursor moved and never kept by the caller: drawn still.
        let mut list = ListModel::new(vec!["n".to_owned()]);
        list.set_rows(numbered(0..30));
        list.cursor = 20;
        assert!(shown(&list, 5).contains("row20"));
    }

    #[test]
    fn a_column_of_numbers_and_text_sorts_numbers_first_in_one_order() {
        // Numbers, text and both mixed: once a sort panicked on them.
        let mut cells: Vec<String> = Vec::new();
        for n in 0..400 {
            cells.push(match n % 4 {
                0 => format!("{}", (n * 37) % 101),
                1 => format!("{} MB", n % 13),
                2 => "NaN".to_owned(),
                _ => format!("{}a", n % 7),
            });
        }
        let mut sorted = cells.clone();
        sorted.sort_by(|a, b| compare(a, b));
        let first_text = sorted
            .iter()
            .position(|cell| cell.trim().parse::<f64>().is_err())
            .unwrap_or(sorted.len());
        assert!(
            sorted[first_text..]
                .iter()
                .all(|cell| cell.trim().parse::<f64>().is_err()),
            "{sorted:?}"
        );
        assert_eq!(compare("9", "10"), Ordering::Less);
        assert_eq!(compare("10", "1a"), Ordering::Less);
        assert_eq!(compare("1a", "9"), Ordering::Greater);
    }

    fn people() -> ListModel {
        let mut list = ListModel::new(vec!["name".to_owned(), "born".to_owned()]);
        list.set_rows(vec![
            (
                "ada".to_owned(),
                vec!["Ada Okafor".to_owned(), "1952".to_owned()],
            ),
            (
                "bo".to_owned(),
                vec!["Bo Lindqvist".to_owned(), "1968".to_owned()],
            ),
            (
                "chen".to_owned(),
                vec!["Chen Wei".to_owned(), "1975".to_owned()],
            ),
        ]);
        list
    }

    #[test]
    fn a_sort_by_a_column_goes_up_down_and_off_the_cursor_kept_on_its_row() {
        let mut list = people();
        list.step(1);
        assert_eq!(list.selected().map(|row| row.key.as_str()), Some("bo"));
        assert!(list.step_column(true));
        list.sort_step();
        list.sort_step();
        // Born, descending: Chen, Bo, Ada; the cursor still on Bo.
        assert_eq!(list.selected().map(|row| row.key.as_str()), Some("bo"));
        assert_eq!(list.order, vec![2, 1, 0]);
        list.sort_step();
        assert_eq!(list.order, vec![0, 1, 2]);
    }

    #[test]
    fn columns_that_do_not_fit_are_left_out_at_the_right_and_one_moves() {
        let mut list = people();
        assert_eq!(list.fitted(40).len(), 2);
        assert_eq!(list.fitted(14).len(), 1);
        // A long column with room for some of it: cut to what is left.
        let mut long = ListModel::new(vec!["a".to_owned(), "message".to_owned()]);
        long.set_rows(vec![(
            "1".to_owned(),
            vec!["xx".to_owned(), "a very long message indeed".to_owned()],
        )]);
        assert_eq!(long.fitted(14), vec![(0, 3), (1, 9)]);
        assert!(list.move_column(true));
        assert_eq!(list.column_name(), Some("name"));
        assert_eq!(list.fitted(40)[0].0, 1, "born first now");
    }

    #[test]
    fn numbers_sort_as_numbers() {
        assert_eq!(compare("9", "10"), Ordering::Less);
        assert_eq!(compare("b", "A"), Ordering::Greater);
    }
}
