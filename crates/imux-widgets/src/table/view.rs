//! Drawing a [`Table`]: the headings (an `M` at their end), the rows in
//! sight (an `A` at each one's end when there are actions), a bar along
//! the bottom, and what floats over them: a row's actions, the menu, an
//! action's form. Where each thing went is kept ([`super::Drawn`]) for
//! the clicks.

use std::collections::HashMap;
use std::time::Instant;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use super::colours;
use super::model::{self, ColumnKind, Stats, Tone};
use super::{Drawn, Popup, Tab, Table};
use crate::form::FormView;

/// The narrowest a column is drawn, and the widest.
const NARROWEST: usize = 3;
const WIDEST: usize = 32;

/// `text` cut to `width` cells, padded to it: from the right for numbers.
fn fit(text: &str, width: usize, right: bool) -> String {
    let cut = model::cut(text, width);
    let pad = width.saturating_sub(cut.width());
    if right {
        format!("{}{cut}", " ".repeat(pad))
    } else {
        format!("{cut}{}", " ".repeat(pad))
    }
}

/// A number in `width` cells, from the right; `#` in each when it does
/// not fit, as a spreadsheet shows one: a number cut is a wrong number
/// (`61200.5` in four cells, `6120`).
fn fit_number(text: &str, width: usize) -> String {
    if text.width() <= width {
        fit(text, width, true)
    } else {
        "#".repeat(width)
    }
}

/// A box of `width` by `height` centred in `area` (as much as fits),
/// cleared and framed, `title` on its top: its inside.
fn float(
    area: Rect,
    width: u16,
    height: u16,
    title: &str,
    theme: &Theme,
    buf: &mut Buffer,
) -> (Rect, Rect) {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let outer = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    Clear.render(outer, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(theme.lines())
        .border_style(Theme::coloured(theme.focused))
        .title(format!(" {title} "))
        .style(theme.plain());
    let inside = block.inner(outer);
    block.render(outer, buf);
    (outer, inside)
}

/// The headings' look: bold and light on their band.
fn heading_style() -> Style {
    Style::default()
        .fg(colours::HEADING)
        .bg(colours::HEADING_GROUND)
        .add_modifier(Modifier::BOLD)
}

impl Table {
    /// Draws it in `area`: where typing goes, when a form takes it.
    pub(super) fn draw(&mut self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        let _span = i3tui_tiles::trace::span("table.draw");
        self.drawn = Drawn::default();
        let shown = self.bar_shown();
        let bar = u16::from(shown);
        if area.width < 4 || area.height < 2 + bar {
            return None;
        }
        Clear.render(area, buf);
        let rows = usize::from(area.height - 1 - bar);
        self.drawn.rows = rows;
        self.keep_in_sight(rows);
        // The headings' band, to the marks column.
        let band = usize::from(area.width - 1);
        buf.set_stringn(area.x, area.y, " ".repeat(band), band, heading_style());
        self.draw_rows(area, rows, buf);
        if shown {
            self.draw_bar(area, buf);
        }
        let at = self.draw_popup(area, buf);
        self.drawn.popup = self.drawn.popup.map(|rect| relative(rect, area));
        self.drawn.popup_rows = self.drawn.popup_rows.map(|rect| relative(rect, area));
        self.drawn.form = self
            .drawn
            .form
            .take()
            .map(|drawn| drawn.relative_to(Position::new(area.x, area.y)));
        for (_, x, _) in &mut self.drawn.tabs {
            *x -= area.x;
        }
        at
    }

    /// The first row in sight moved so the cursor's row is.
    fn keep_in_sight(&mut self, rows: usize) {
        if let Some(row) = self.cursor.row {
            if row < self.top {
                self.top = row;
            } else if row >= self.top + rows {
                self.top = row + 1 - rows;
            }
        }
        self.top = self.top.min(self.model.len().saturating_sub(rows));
    }

    /// The headings and the rows in sight.
    fn draw_rows(&mut self, area: Rect, rows: usize, buf: &mut Buffer) {
        let top = self.top;
        let shown: Vec<Shown> = self.model.shown().into_iter().map(Shown::of).collect();
        let red_up = self.model.red_up;
        // The trend cells' last moves, and those flashing, for the rows
        // in sight: looked up only when a column ticks.
        let ticks = if shown.iter().any(|column| column.trend) {
            self.ticks_in_sight(top, rows, &shown)
        } else {
            self.flash_ends = None;
            HashMap::new()
        };
        let theme = &self.theme;
        let sort = self.model.sort().map(|(key, up)| (key.to_owned(), up));
        let waiting = !self.model.has_schema();
        // Before the rows are borrowed: whether an `M` or `A` is drawn.
        let marks = self.marks_column(area.width);
        let in_sight = self.model.rows(top, rows);
        let room = usize::from(area.width - 2);
        let widths = widths(&shown, &in_sight, room);
        // The columns from the first that leaves the cursor's in sight.
        let col = self.cursor.col;
        let first = first_in_sight(&widths, col, room);
        self.drawn.marks = marks;
        self.drawn.heading = 0;
        self.drawn.first_line = 1;
        self.drawn.top = top;
        let heading_style = heading_style();
        // Text on the terminal's own ground: the table is see-through.
        let plain = Style::default().fg(theme.text.colour());
        let selected = theme.selected_row();
        let mut x = area.x;
        for (at, column) in shown.iter().enumerate().skip(first) {
            let (key, name, kind) = (&column.key, &column.name, &column.kind);
            let width = widths[at];
            let left = usize::from(area.x + marks - x);
            if left < NARROWEST {
                break;
            }
            let width = width.min(left - 1);
            let arrow = match &sort {
                Some((sorted, up)) if sorted == key => colours::arrow(*up),
                _ => "",
            };
            let heading = fit(
                &format!("{name}{arrow}"),
                width,
                *kind == ColumnKind::Number,
            );
            let style = if self.cursor.row.is_none() && at == col {
                heading_style.add_modifier(Modifier::REVERSED)
            } else {
                heading_style
            };
            buf.set_stringn(x, area.y, &heading, width, style);
            let width_u16 = u16::try_from(width).unwrap_or(0);
            self.drawn.columns.push((at, x - area.x, width_u16));
            for (line, row) in in_sight.iter().enumerate() {
                let y = area.y + 1 + u16::try_from(line).unwrap_or(0);
                let here = self.cursor.row == Some(top + line);
                let value = row.cells.get(key);
                let tick = ticks.get(&(row.key.clone(), key.clone())).copied();
                let mut style = cell_style(plain, column, row.highlight, value, tick, red_up);
                if here && !matches!(tick, Some((_, true))) {
                    style = on_cursor(style, plain, selected, row.highlight.is_some(), at == col);
                }
                let numeric = *kind == ColumnKind::Number;
                let mut text = model::shown(value);
                // The arrow goes first when the number alone fits.
                if column.trend && (!numeric || text.width() < width) {
                    text.push_str(tick.map_or(" ", |(up, _)| colours::arrow(up)));
                }
                let cell = if numeric {
                    fit_number(&text, width)
                } else {
                    fit(&text, width, false)
                };
                buf.set_stringn(x, y, &cell, width, style);
                let gap = match (here, row.highlight) {
                    (true, _) => Some(selected),
                    (false, Some(tone)) => Some(colours::row(tone, red_up)),
                    (false, None) => None,
                };
                if let Some(gap) = gap {
                    buf.set_stringn(x + width_u16, y, " ", 1, gap);
                }
            }
            x += width_u16 + 1;
        }
        let cursor_line = self.cursor.row.and_then(|row| row.checked_sub(top));
        tint_rest(
            buf,
            (x, area.x + marks, area.y + 1),
            &in_sight,
            cursor_line,
            red_up,
        );
        let count = in_sight.len();
        self.draw_marks(area, x, count, waiting, buf);
    }

    /// The row under the cursor highlighted to its end (from `x`, past
    /// the last column), the marks, and what an empty table says.
    fn draw_marks(&self, area: Rect, x: u16, count: usize, waiting: bool, buf: &mut Buffer) {
        let theme = &self.theme;
        let (top, marks) = (self.top, self.drawn.marks);
        let marked = self.offers_actions();
        // The row under the cursor highlighted to its end; the marks.
        for line in 0..count {
            let y = area.y + 1 + u16::try_from(line).unwrap_or(0);
            if self.cursor.row == Some(top + line) {
                let from = x.min(area.x + marks);
                let width = usize::from(area.x + marks - from);
                buf.set_stringn(from, y, " ".repeat(width), width, theme.selected_row());
            }
            if marked {
                buf.set_stringn(area.x + marks, y, "A", 1, Theme::coloured(theme.indicator));
            }
        }
        if self.has_menu() {
            buf.set_stringn(
                area.x + marks,
                area.y,
                "M",
                1,
                Theme::coloured(theme.indicator).add_modifier(Modifier::BOLD),
            );
        }
        if count == 0 {
            let says = if waiting {
                "waiting for the source's schema"
            } else {
                "no rows yet"
            };
            buf.set_stringn(
                area.x + 1,
                area.y + 1,
                says,
                usize::from(area.width - 2),
                theme.dim(),
            );
        }
    }

    /// The bar: the title, the status, where the cursor is, the sort, the
    /// alerts; the keys for where the cursor is, on the right.
    fn draw_bar(&self, area: Rect, buf: &mut Buffer) {
        let theme = &self.theme;
        let y = area.bottom() - 1;
        let width = usize::from(area.width);
        buf.set_stringn(area.x, y, " ".repeat(width), width, theme.on_bar());
        let mut parts = Vec::new();
        if let Some(title) = &self.model.title {
            parts.push(title.clone());
        }
        parts.push(self.position());
        if let Some((key, up)) = self.model.sort() {
            let name = self
                .model
                .column(key)
                .map_or(key, |column| column.name.as_str());
            parts.push(format!("{name} {}", if up { "▲" } else { "▼" }));
        }
        if !self.model.alerts.is_empty() {
            parts.push(format!("⚠ {}", self.model.alerts.len()));
        }
        if let Some(status) = &self.model.status {
            parts.push(status.clone());
        }
        let left = format!(" {}", parts.join(" · "));
        buf.set_stringn(
            area.x,
            y,
            &left,
            width,
            theme.on_bar().add_modifier(Modifier::BOLD),
        );
        let keys = match (&self.popup, self.cursor.row) {
            (Popup::None, None) if !self.has_menu() => "hjkl move · s sort",
            (Popup::None, None) => "hjkl move · s sort · m menu",
            (Popup::None, Some(_)) => match (self.offers_actions(), self.has_menu()) {
                (true, true) => "hjkl move · a actions · ⏎ pick · m menu",
                (true, false) => "hjkl move · a actions · ⏎ pick",
                (false, true) => "hjkl move · ⏎ pick · m menu",
                (false, false) => "hjkl move · ⏎ pick",
            },
            (Popup::Actions { .. }, _) => "key runs · esc",
            (Popup::Menu { .. }, _) => "tab · jk · esc",
            (Popup::Form { .. }, _) => "tab · ^s submit · esc",
        };
        let keys_width = keys.width() + 1;
        if left.width() + keys_width + 2 <= width {
            let x = area.right() - u16::try_from(keys_width).unwrap_or(0);
            buf.set_stringn(x, y, keys, keys_width, theme.on_bar());
        }
    }

    /// What floats over it, if anything.
    fn draw_popup(&mut self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        match &self.popup {
            Popup::None => None,
            Popup::Actions { on, .. } => {
                let on = *on;
                self.draw_actions(area, on, buf);
                None
            }
            Popup::Menu { tab, on } => {
                let (tab, on) = (*tab, *on);
                self.draw_menu(area, tab, on, buf);
                None
            }
            Popup::Form { action, form, .. } => {
                let name = self
                    .model
                    .actions
                    .iter()
                    .find(|seen| seen.key == *action)
                    .map_or_else(String::new, |action| format!("{} parameters", action.name));
                let width = u16::try_from(name.width() + 6).unwrap_or(u16::MAX).max(44);
                let height = FormView::height(form) + 2;
                let (outer, inside) = float(area, width, height, &name, &self.theme, buf);
                self.drawn.popup = Some(outer);
                let drawn = FormView::new(form, &self.theme)
                    .focused(true)
                    .drawn(inside, buf);
                let cursor = drawn.cursor;
                self.drawn.form = Some(drawn);
                cursor
            }
        }
    }

    fn draw_actions(&mut self, area: Rect, on: usize, buf: &mut Buffer) {
        let theme = &self.theme;
        let lines: Vec<String> = self
            .model
            .actions
            .iter()
            .map(|action| format!("{} - {}", action.key, action.name))
            .collect();
        let width = lines.iter().map(|line| line.width()).max().unwrap_or(0) + 4;
        let width = u16::try_from(width).unwrap_or(u16::MAX).max(16);
        let height = u16::try_from(lines.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2);
        let (outer, inside) = float(area, width, height, "Actions", theme, buf);
        for (at, line) in lines.iter().enumerate().take(usize::from(inside.height)) {
            let style = if at == on {
                theme.selected_row()
            } else {
                theme.plain()
            };
            let y = inside.y + u16::try_from(at).unwrap_or(0);
            buf.set_stringn(
                inside.x,
                y,
                fit(line, usize::from(inside.width), false),
                usize::from(inside.width),
                style,
            );
        }
        self.drawn.popup = Some(outer);
        self.drawn.popup_rows = Some(inside);
    }

    fn draw_menu(&mut self, area: Rect, tab: Tab, on: usize, buf: &mut Buffer) {
        let width = area.width.saturating_sub(4).clamp(20, 72);
        let height = area.height.saturating_sub(2).max(6);
        let (outer, inside) = float(area, width, height, "Table menu", &self.theme, buf);
        self.drawn.popup = Some(outer);
        // The tabs, on the inside's first line.
        let mut x = inside.x;
        for each in Tab::ALL {
            let name = format!(" {} ", each.name());
            let style = if each == tab {
                Theme::coloured(self.theme.tabs.colour())
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                self.theme.dim()
            };
            let room = usize::from(inside.right().saturating_sub(x));
            crate::put_in(buf, inside, (x, inside.y), &name, room, style);
            let name_width = u16::try_from(name.width()).unwrap_or(0);
            self.drawn.tabs.push((each, x, name_width));
            x += name_width + 1;
        }
        // No room for a body under the tabs and the blank: none drawn,
        // nothing written past the box (a short pane, a preview).
        if inside.height < 3 {
            return;
        }
        // One cell in from each side, as the tabs' names are.
        let body = Rect::new(
            inside.x + 1,
            inside.y + 2,
            inside.width.saturating_sub(2),
            inside.height.saturating_sub(2),
        );
        match tab {
            Tab::Input => self.draw_input(body, on, buf),
            Tab::Columns => self.draw_columns(body, on, buf),
            Tab::Alerts => self.draw_alerts(body, on, buf),
        }
    }

    /// The holder's lines, then what writes the table's lines, a row
    /// each, the one `on` marked: Enter focuses its pane, `e` edits its
    /// script.
    fn draw_input(&mut self, body: Rect, on: usize, buf: &mut Buffer) {
        let width = usize::from(body.width);
        let said = vec!["no source said".to_owned()];
        let lines = if self.input.is_empty() {
            &said
        } else {
            &self.input
        };
        for (at, line) in lines.iter().enumerate().take(usize::from(body.height)) {
            let y = body.y + u16::try_from(at).unwrap_or(0);
            buf.set_stringn(body.x, y, line, width, self.theme.plain());
        }
        // A blank, the heading, then a row a source.
        let heading = body.y + u16::try_from(lines.len() + 1).unwrap_or(u16::MAX);
        if heading >= body.bottom() {
            return;
        }
        let head = if self.sources.is_empty() {
            "Inputs: none connected"
        } else {
            "Inputs (Enter: its pane · e: its script)"
        };
        buf.set_stringn(
            body.x,
            heading,
            head,
            width,
            self.theme.dim().add_modifier(Modifier::BOLD),
        );
        let rows = Rect::new(
            body.x,
            heading + 1,
            body.width,
            body.bottom().saturating_sub(heading + 1),
        );
        let names = self
            .sources
            .iter()
            .map(|source| source.name.width())
            .max()
            .unwrap_or(0)
            .min(width / 3);
        let skip = on.saturating_sub(usize::from(rows.height).saturating_sub(1));
        for (at, source) in self
            .sources
            .iter()
            .enumerate()
            .skip(skip)
            .take(usize::from(rows.height))
        {
            let y = rows.y + u16::try_from(at - skip).unwrap_or(0);
            let style = if at == on {
                self.theme.selected_row()
            } else {
                self.theme.plain()
            };
            let script = source.script.as_deref().unwrap_or("");
            let text = format!(
                "{} {}  {}  {script}",
                if source.in_pane { "●" } else { "○" },
                fit(&source.name, names, false),
                source.detail,
            );
            buf.set_stringn(body.x, y, fit(&text, width, false), width, style);
        }
    }

    /// Each column's numbers, worked out again only when the rows
    /// changed.
    fn column_stats(&mut self) -> &[(String, Option<Stats>)] {
        if self.stats.0 != self.model.generation {
            let _span = i3tui_tiles::trace::span("table.stats");
            let stats = self
                .model
                .order()
                .iter()
                .map(|key| (key.clone(), self.model.stats(key)))
                .collect();
            self.stats = (self.model.generation, stats);
        }
        &self.stats.1
    }

    fn draw_columns(&mut self, body: Rect, on: usize, buf: &mut Buffer) {
        if body.height == 0 {
            return;
        }
        let width = usize::from(body.width);
        let line = |cells: [&str; 6]| -> String {
            format!(
                "{} {} {} {} {} {}",
                fit(cells[0], 5, false),
                fit(cells[1], 4, false),
                fit(
                    cells[2],
                    width.saturating_sub(5 + 4 + 3 * 8 + 5).max(4),
                    false
                ),
                fit_number(cells[3], 8),
                fit_number(cells[4], 8),
                fit_number(cells[5], 8),
            )
        };
        let heading = line(["Order", "Sort", "Name", "Min", "Max", "Mean"]);
        buf.set_stringn(
            body.x,
            body.y,
            &heading,
            width,
            Theme::coloured(self.theme.heading.colour()).add_modifier(Modifier::BOLD),
        );
        let rows = Rect::new(body.x, body.y + 1, body.width, body.height - 1);
        self.drawn.popup_rows = Some(rows);
        let sort = self.model.sort().map(|(key, up)| (key.to_owned(), up));
        let stats = self.column_stats().to_vec();
        let skip = on.saturating_sub(usize::from(rows.height).saturating_sub(1));
        let order: Vec<String> = self.model.order().to_vec();
        for (at, key) in order
            .iter()
            .enumerate()
            .skip(skip)
            .take(usize::from(rows.height))
        {
            let y = rows.y + u16::try_from(at - skip).unwrap_or(0);
            let name = self
                .model
                .column(key)
                .map_or(key.as_str(), |column| column.name.as_str());
            let hidden = self.model.is_hidden(key);
            let sorted = match &sort {
                Some((sorted, up)) if sorted == key => {
                    if *up {
                        "▲"
                    } else {
                        "▼"
                    }
                }
                _ => "",
            };
            let found = stats
                .iter()
                .find(|(seen, _)| seen == key)
                .and_then(|(_, stats)| *stats);
            let number = |pick: fn(&Stats) -> f64| {
                found
                    .as_ref()
                    .map_or_else(String::new, |stats| model::short(pick(stats)))
            };
            let text = line([
                &(at + 1).to_string(),
                sorted,
                &if hidden {
                    format!("{name} (hidden)")
                } else {
                    name.to_owned()
                },
                &number(|stats| stats.min),
                &number(|stats| stats.max),
                &number(|stats| stats.mean),
            ]);
            let style = match (at == on, hidden) {
                (true, _) => self.theme.selected_row(),
                (false, true) => self.theme.dim(),
                (false, false) => self.theme.plain(),
            };
            buf.set_stringn(body.x, y, &text, width, style);
        }
    }

    fn draw_alerts(&mut self, body: Rect, on: usize, buf: &mut Buffer) {
        if body.height == 0 {
            return;
        }
        let width = usize::from(body.width);
        self.drawn.popup_rows = Some(body);
        if self.model.alerts.is_empty() {
            buf.set_stringn(body.x, body.y, "no alerts", width, self.theme.dim());
            return;
        }
        let skip = on.saturating_sub(usize::from(body.height).saturating_sub(1));
        for (at, alert) in self
            .model
            .alerts
            .iter()
            .rev()
            .enumerate()
            .skip(skip)
            .take(usize::from(body.height))
        {
            let y = body.y + u16::try_from(at - skip).unwrap_or(0);
            let colour = match alert.level.as_str() {
                "error" | "danger" => self.theme.danger,
                "warning" | "warn" => self.theme.warning,
                "ok" | "success" => self.theme.ok,
                _ => self.theme.info,
            };
            let style = if at == on {
                self.theme.selected_row()
            } else {
                Theme::coloured(colour)
            };
            let row = alert
                .row
                .as_deref()
                .map_or_else(String::new, |row| format!(" [{row}]"));
            let text = format!("{} {:<7} {}{row}", alert.at, alert.level, alert.text);
            buf.set_stringn(body.x, y, fit(&text, width, false), width, style);
        }
    }
}

/// `rect` from `area`'s top-left.
/// A cell on the cursor's row: its ground, the tones' text kept (plain
/// text takes the row's), the cursor's own cell bold and underlined.
fn on_cursor(style: Style, plain: Style, selected: Style, highlighted: bool, here: bool) -> Style {
    let mut style = style.bg(selected.bg.unwrap_or_default());
    if !highlighted && style.fg == plain.fg {
        style.fg = selected.fg.or(plain.fg);
    }
    if here {
        style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    }
    style
}

/// Each highlighted row's ground carried from `x` to `end` (the marks),
/// past its last column; the cursor's row (`cursor_line`) left alone.
/// `at` is `(x, end, y of the first row)`.
fn tint_rest(
    buf: &mut Buffer,
    (x, end, first): (u16, u16, u16),
    rows: &[&model::Row],
    cursor_line: Option<usize>,
    red_up: bool,
) {
    if x >= end {
        return;
    }
    let rest = usize::from(end - x);
    for (line, row) in rows.iter().enumerate() {
        if let (false, Some(tone)) = (cursor_line == Some(line), row.highlight) {
            let y = first + u16::try_from(line).unwrap_or(0);
            buf.set_stringn(x, y, " ".repeat(rest), rest, colours::row(tone, red_up));
        }
    }
}

/// A column as drawn: what its cells need of it.
struct Shown {
    key: String,
    name: String,
    kind: ColumnKind,
    trend: bool,
    sign: bool,
    tone: Option<Tone>,
}

impl Shown {
    fn of(column: &model::Column) -> Self {
        Self {
            key: column.key.clone(),
            name: column.name.clone(),
            kind: column.kind,
            trend: column.trend,
            sign: column.sign,
            tone: column.tone,
        }
    }
}

/// A cell's style by the colour code ([`colours`]): the row's highlight,
/// then the column's tone, its sign, its last tick (flashing: `tick`'s
/// second), over `plain`.
fn cell_style(
    plain: Style,
    column: &Shown,
    highlight: Option<Tone>,
    value: Option<&serde_json::Value>,
    tick: Option<(bool, bool)>,
    red_up: bool,
) -> Style {
    if let Some((up, true)) = tick {
        return colours::flash(up, red_up);
    }
    let mut style = highlight.map_or(plain, |tone| colours::row(tone, red_up));
    let tone = if let Some((up, _)) = tick {
        Some(if up { Tone::Up } else { Tone::Down })
    } else if column.sign {
        match value.and_then(model::number_of) {
            Some(n) if n > 0.0 => Some(Tone::Up),
            Some(n) if n < 0.0 => Some(Tone::Down),
            _ => None,
        }
    } else {
        column.tone
    };
    // An alert row stays white on red: what it says comes first.
    if let Some(tone) = tone
        && highlight != Some(Tone::Alert)
    {
        style = style.fg(colours::text(tone, red_up));
    }
    style
}

impl Table {
    /// The last move of each trend cell in sight, and whether it still
    /// flashes; flashes ended forgotten, and when the next one ends kept.
    fn ticks_in_sight(
        &mut self,
        top: usize,
        rows: usize,
        shown: &[Shown],
    ) -> HashMap<(String, String), (bool, bool)> {
        let now = Instant::now();
        self.flashes
            .retain(|_, began| now.duration_since(*began) < colours::FLASH);
        self.flash_ends = self
            .flashes
            .values()
            .map(|began| *began + colours::FLASH)
            .min();
        let keys: Vec<String> = self
            .model
            .rows(top, rows)
            .into_iter()
            .map(|row| row.key.clone())
            .collect();
        let mut ticks = HashMap::new();
        for key in keys {
            for column in shown.iter().filter(|column| column.trend) {
                if let Some(up) = self.model.tick_of(&key, &column.key) {
                    let cell = (key.clone(), column.key.clone());
                    let flashing = self.flashes.contains_key(&cell);
                    ticks.insert(cell, (up, flashing));
                }
            }
        }
        ticks
    }
}

const fn relative(rect: Rect, area: Rect) -> Rect {
    Rect::new(rect.x - area.x, rect.y - area.y, rect.width, rect.height)
}

/// The first column to draw so that the cursor's, `col`, is in `room`.
/// Each column as wide as its heading and the cells in sight, from
/// [`NARROWEST`] to [`WIDEST`]; the last (a headline, a note) takes the
/// room the others leave, up to its text: no cut with nothing after it.
fn widths(shown: &[Shown], in_sight: &[&model::Row], room: usize) -> Vec<usize> {
    let natural: Vec<usize> = shown
        .iter()
        .map(|column| {
            // A ticking price keeps a place for its arrow.
            let arrow = usize::from(column.trend);
            in_sight
                .iter()
                .map(|row| model::shown(row.cells.get(&column.key)).width() + arrow)
                .chain([column.name.width() + 1])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut widths: Vec<usize> = natural
        .iter()
        .map(|width| (*width).clamp(NARROWEST, WIDEST))
        .collect();
    if let (Some(last), Some(wanted)) = (widths.len().checked_sub(1), natural.last()) {
        let others: usize = widths[..last].iter().map(|width| width + 1).sum();
        widths[last] = widths[last].max((*wanted).min(room.saturating_sub(others)));
    }
    widths
}

fn first_in_sight(widths: &[usize], col: usize, room: usize) -> usize {
    let mut first = 0;
    while first < col
        && widths[first..=col]
            .iter()
            .map(|width| width + 1)
            .sum::<usize>()
            > room
    {
        first += 1;
    }
    first
}
