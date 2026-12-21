//! A user interface described as JSON and drawn from the widgets here:
//! what a script, a plugin or a program outside says to draw a pane of
//! its own, without writing a widget. Each part is a JSON value:
//!
//! - `"text"`, or `{"text": "…", "tone": "dim"}`: lines of text (`tone`
//!   one of `dim`, `bold`, `ok`, `warn`, `danger`, `info`);
//! - `{"rows": [part, …]}`, `{"cols": [part, …]}`: parts one under
//!   another, or side by side. A part's `"size"` is its cells; one
//!   without takes its own height in rows (text its lines, a gauge, bar,
//!   sparkline or buttons a line), and what is left is shared by the
//!   rest (a list, a table, a box, rows, cols);
//! - `{"box": part, "title": "…"}`: a part in a box;
//! - `{"gauge": 42, "label", "min", "max", "unit", "warn", "danger",
//!   "falling"}`: a reading against its range ([`crate::gauge`]), high
//!   readings the bad ones, or low ones with `"falling": true` (warn
//!   and danger then at or below);
//! - `{"progress": 40, "label"}`: a bar to 100, `null` sweeping (busy)
//!   ([`crate::progress`]);
//! - `{"sparkline": [1, 4, 2], "label"}` ([`crate::sparks`]);
//! - `{"list": ["…", …], "selected": 0, "id": "…"}`: lines, one marked;
//! - `{"table": [["…", …], …], "headings": ["…", …]}` ([`crate::list`]);
//! - `{"buttons": ["OK", "Cancel"], "chosen": 0, "id": "…", "align":
//!   "right"}` ([`crate::button`]).
//!
//! [`draw`] draws it and gives where each part a click means something
//! in went ([`Hit`]): a button (its label), a list's line (its number).
//! A part that does not read is drawn as why, in the danger colour.
//!
//! ```
//! use std::time::Instant;
//! use i3tui_tiles::Theme;
//! use imux_widgets::spec;
//! use ratatui::{buffer::Buffer, layout::{Position, Rect}};
//! use serde_json::json;
//!
//! let ui = json!({"rows": [
//!     {"text": "Deploy", "tone": "bold"},
//!     {"gauge": 72, "label": "disk", "unit": "%", "warn": 80},
//!     {"buttons": ["Run", "Stop"], "id": "deploy"},
//! ]});
//! let area = Rect::new(0, 0, 40, 5);
//! let mut buf = Buffer::empty(area);
//! let drawn = spec::draw(&ui, area, &Theme::default(), Instant::now(), &mut buf);
//! let Some(hit) = drawn.at(Position::new(1, 2)) else { panic!("a button") };
//! assert_eq!((hit.id.as_str(), hit.value.clone()), ("deploy", json!("Run")));
//! ```

use std::time::Instant;

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, Borders, Widget};
use serde_json::Value;

/// How deep parts may sit in parts: deeper is drawn as why not.
const DEEPEST: usize = 32;

/// A part a click means something in: what it is (its `id`, else its
/// kind) and what was clicked (a button's label, a list line's number).
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// Its cells.
    pub area: Rect,
    /// The part's `id`, or its kind (`buttons`, `list`).
    pub id: String,
    /// What under it was clicked.
    pub value: Value,
}

/// Where a drawn spec's clickable parts went, and whether it moves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawn {
    /// Each clickable part's cells, in the order drawn.
    pub hits: Vec<Hit>,
    /// Whether it showed something that moves on its own (a busy bar's
    /// sweep): to draw again while it shows, as often as it moves.
    pub moving: bool,
}

/// When busy bars began sweeping: one time for all, so a bar drawn again
/// goes on from where it was, never from its start.
fn sweep_began() -> Instant {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

impl Drawn {
    /// What a click at `at` lands on, if anything.
    #[must_use]
    pub fn at(&self, at: Position) -> Option<&Hit> {
        self.hits.iter().find(|hit| hit.area.contains(at))
    }
}

/// Draws `spec` in `area`, in `theme`, as at `now` (a busy bar's sweep):
/// where its clickable parts went.
pub fn draw(spec: &Value, area: Rect, theme: &Theme, now: Instant, buf: &mut Buffer) -> Drawn {
    let _span = i3tui_tiles::trace::span("spec.draw");
    let mut drawing = Drawing {
        theme,
        now,
        buf,
        drawn: Drawn::default(),
    };
    drawing.part(spec, area, 0);
    drawing.drawn
}

/// The rows a part takes of its own in a column of rows: its `size`, or
/// its natural height; none (`None`) for one that shares what is left.
fn own_rows(part: &Value) -> Option<u16> {
    if let Some(size) = part.get("size").and_then(Value::as_u64) {
        return Some(u16::try_from(size).unwrap_or(u16::MAX));
    }
    match part {
        Value::String(text) => Some(lines_in(text)),
        Value::Object(object) => {
            if let Some(text) = object.get("text").and_then(Value::as_str) {
                Some(lines_in(text))
            } else if ["gauge", "progress", "sparkline", "buttons"]
                .iter()
                .any(|kind| object.contains_key(*kind))
            {
                Some(1)
            } else {
                None
            }
        }
        _ => Some(1),
    }
}

fn lines_in(text: &str) -> u16 {
    u16::try_from(text.lines().count().max(1)).unwrap_or(u16::MAX)
}

/// `length` cells shared out among parts: each fixed one its own (as
/// far as they go), the rest evenly among those that share.
fn share(own: &[Option<u16>], length: u16) -> Vec<u16> {
    let fixed: u16 = own
        .iter()
        .flatten()
        .fold(0, |sum, n| sum.saturating_add(*n));
    let sharing = own.iter().filter(|own| own.is_none()).count();
    let left = length.saturating_sub(fixed);
    let each = u16::try_from(usize::from(left) / sharing.max(1)).unwrap_or(0);
    let mut extra = u16::try_from(usize::from(left) % sharing.max(1)).unwrap_or(0);
    let mut room = length;
    own.iter()
        .map(|own| {
            let wanted = own.unwrap_or_else(|| {
                let one = u16::from(extra > 0);
                extra = extra.saturating_sub(1);
                each + one
            });
            let given = wanted.min(room);
            room -= given;
            given
        })
        .collect()
}

/// What is being drawn, and what was.
struct Drawing<'a, 'b> {
    theme: &'a Theme,
    now: Instant,
    buf: &'b mut Buffer,
    drawn: Drawn,
}

impl Drawing<'_, '_> {
    /// Draws `part` in `area`, `depth` parts down.
    fn part(&mut self, part: &Value, area: Rect, depth: usize) {
        if area.is_empty() {
            return;
        }
        if depth > DEEPEST {
            self.why(area, "parts too deep");
            return;
        }
        let object = match part {
            Value::String(text) => return self.text(text, None, area),
            Value::Object(object) => object,
            Value::Null => return,
            other => return self.text(&other.to_string(), None, area),
        };
        let text = |key: &str| object.get(key).and_then(Value::as_str);
        if let Some(said) = text("text") {
            self.text(said, text("tone"), area);
        } else if let Some(parts) = object.get("rows").and_then(Value::as_array) {
            self.split(parts, area, depth, true);
        } else if let Some(parts) = object.get("cols").and_then(Value::as_array) {
            self.split(parts, area, depth, false);
        } else if let Some(inside) = object.get("box") {
            self.boxed(inside, text("title"), area, depth);
        } else if object.contains_key("gauge") {
            self.gauge(part, area);
        } else if object.contains_key("progress") {
            self.progress(part, area);
        } else if let Some(values) = object.get("sparkline").and_then(Value::as_array) {
            self.sparkline(values, text("label"), area);
        } else if let Some(items) = object.get("list").and_then(Value::as_array) {
            self.list(part, items, area);
        } else if let Some(rows) = object.get("table").and_then(Value::as_array) {
            self.table(part, rows, area);
        } else if let Some(labels) = object.get("buttons").and_then(Value::as_array) {
            self.buttons(part, labels, area);
        } else {
            self.why(area, "a part is text, rows, cols, box, gauge, progress, sparkline, list, table or buttons");
        }
    }

    /// What does not read, said where it would have been.
    fn why(&mut self, area: Rect, why: &str) {
        let style = Theme::coloured(self.theme.danger);
        self.buf
            .set_stringn(area.x, area.y, why, usize::from(area.width), style);
    }

    fn text(&mut self, text: &str, tone: Option<&str>, area: Rect) {
        let theme = self.theme;
        let style = match tone {
            Some("dim") => theme.dim(),
            Some("bold") => theme.plain().add_modifier(Modifier::BOLD),
            Some("ok") => Theme::coloured(theme.ok),
            Some("warn") => Theme::coloured(theme.warning),
            Some("danger") => Theme::coloured(theme.danger),
            Some("info") => Theme::coloured(theme.info),
            _ => theme.plain(),
        };
        for (y, line) in (area.y..area.bottom()).zip(text.lines()) {
            crate::put_in(
                self.buf,
                area,
                (area.x, y),
                line,
                usize::from(area.width),
                style,
            );
        }
    }

    /// `parts` one under another (`down`) or side by side.
    fn split(&mut self, parts: &[Value], area: Rect, depth: usize, down: bool) {
        let own: Vec<Option<u16>> = parts
            .iter()
            .map(|part| {
                if down {
                    own_rows(part)
                } else {
                    part.get("size")
                        .and_then(Value::as_u64)
                        .map(|size| u16::try_from(size).unwrap_or(u16::MAX))
                }
            })
            .collect();
        let length = if down { area.height } else { area.width };
        let mut at = if down { area.y } else { area.x };
        for (part, cells) in parts.iter().zip(share(&own, length)) {
            let room = if down {
                Rect::new(area.x, at, area.width, cells)
            } else {
                Rect::new(at, area.y, cells, area.height)
            };
            self.part(part, room, depth + 1);
            at += cells;
        }
    }

    fn boxed(&mut self, inside: &Value, title: Option<&str>, area: Rect, depth: usize) {
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_style(self.theme.dim());
        if let Some(title) = title {
            block = block.title(format!(" {title} "));
        }
        let inner = block.inner(area);
        block.render(area, self.buf);
        self.part(inside, inner, depth + 1);
    }

    fn gauge(&mut self, part: &Value, area: Rect) {
        let number = |key: &str| part.get(key).and_then(Value::as_f64);
        let label = part.get("label").and_then(Value::as_str).unwrap_or("");
        let mut gauge = crate::gauge::Gauge::new(
            label,
            number("min").unwrap_or(0.0),
            number("max").unwrap_or(100.0),
        );
        if let Some(unit) = part.get("unit").and_then(Value::as_str) {
            gauge = gauge.unit(unit);
        }
        if let Some(warn) = number("warn") {
            gauge = gauge.warn_at(warn);
        }
        if let Some(danger) = number("danger") {
            gauge = gauge.danger_at(danger);
        }
        if part.get("falling").and_then(Value::as_bool) == Some(true) {
            gauge = gauge.falling();
        }
        gauge.set(number("gauge").unwrap_or(0.0));
        crate::gauge::GaugeView::new(&gauge, self.theme).render(area, self.buf);
    }

    fn progress(&mut self, part: &Value, area: Rect) {
        let label = part.get("label").and_then(Value::as_str).unwrap_or("");
        let done = part.get("progress").and_then(Value::as_f64);
        // Busy: swept from one start for all, so each draw moves it on.
        let began = if done.is_some() {
            self.now
        } else {
            self.drawn.moving = true;
            sweep_began().min(self.now)
        };
        let mut progress = crate::progress::Progress::new(label, done.map(|_| 100), began);
        if let Some(done) = done {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "held to 0 to 100 first"
            )]
            progress.set(done.clamp(0.0, 100.0).round() as u64, self.now);
        }
        crate::progress::ProgressBar::new(&progress, self.theme, self.now).render(area, self.buf);
    }

    fn sparkline(&mut self, values: &[Value], label: Option<&str>, area: Rect) {
        let values: Vec<f64> = values.iter().filter_map(Value::as_f64).collect();
        let sparks = crate::sparks::Sparks::new(vec![(label.unwrap_or("").to_owned(), values)]);
        crate::sparks::SparksView::new(&sparks, self.theme).render(area, self.buf);
    }

    fn list(&mut self, part: &Value, items: &[Value], area: Rect) {
        let selected = part
            .get("selected")
            .and_then(Value::as_u64)
            .and_then(|at| usize::try_from(at).ok());
        let id = id_of(part, "list");
        // The selected line kept in sight.
        let height = usize::from(area.height);
        let top = selected.map_or(0, |at| at.saturating_sub(height.saturating_sub(1)));
        for (n, item) in items.iter().enumerate().skip(top).take(height) {
            let y = area.y + u16::try_from(n - top).unwrap_or(0);
            let style = if selected == Some(n) {
                self.theme.selected_row()
            } else {
                self.theme.plain()
            };
            let text = match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let width = usize::from(area.width);
            self.buf
                .set_stringn(area.x, y, format!("{text:width$}"), width, style);
            self.drawn.hits.push(Hit {
                area: Rect::new(area.x, y, area.width, 1),
                id: id.clone(),
                value: Value::from(n),
            });
        }
    }

    fn table(&mut self, part: &Value, rows: &[Value], area: Rect) {
        let cells = |row: &Value| -> Vec<String> {
            row.as_array()
                .map(|cells| {
                    cells
                        .iter()
                        .map(|cell| match cell {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let widest = rows.iter().map(|row| cells(row).len()).max().unwrap_or(0);
        let headings = part
            .get("headings")
            .map_or_else(|| (1..=widest).map(|n| n.to_string()).collect(), cells);
        let mut model = crate::list::ListModel::new(headings);
        model.set_rows(
            rows.iter()
                .enumerate()
                .map(|(n, row)| (n.to_string(), cells(row)))
                .collect(),
        );
        crate::list::ListView::new(&model, self.theme)
            .focused(false)
            .render(area, self.buf);
    }

    fn buttons(&mut self, part: &Value, labels: &[Value], area: Rect) {
        let labels: Vec<&str> = labels.iter().filter_map(Value::as_str).collect();
        let chosen = part
            .get("chosen")
            .and_then(Value::as_u64)
            .and_then(|at| usize::try_from(at).ok());
        let align = match part.get("align").and_then(Value::as_str) {
            Some("right") => crate::button::Align::Right,
            _ => crate::button::Align::Left,
        };
        let hits = crate::button::Buttons::new(&labels)
            .chosen(chosen)
            .styles(Theme::coloured(self.theme.focused), self.theme.plain())
            .align(align)
            .draw(self.buf, area, area.x, area.y);
        let id = id_of(part, "buttons");
        for (n, label) in labels.iter().enumerate() {
            if let Some(cells) = hits.rect(n) {
                self.drawn.hits.push(Hit {
                    area: cells,
                    id: id.clone(),
                    value: Value::from(*label),
                });
            }
        }
    }
}

/// A part's `id`, else its kind.
fn id_of(part: &Value, kind: &str) -> String {
    part.get("id")
        .and_then(Value::as_str)
        .unwrap_or(kind)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn screen(spec: &Value, width: u16, height: u16) -> (Vec<String>, Drawn) {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let drawn = draw(spec, area, &Theme::default(), Instant::now(), &mut buf);
        let lines = (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect();
        (lines, drawn)
    }

    #[test]
    fn rows_give_text_its_lines_and_share_the_rest() {
        let ui = json!({"rows": [
            "title\nsub",
            {"list": ["a", "b", "c"], "selected": 1, "id": "pick"},
            {"buttons": ["OK"], "align": "right"},
        ]});
        let (lines, drawn) = screen(&ui, 20, 7);
        assert_eq!(lines[0].trim_end(), "title");
        assert_eq!(lines[1].trim_end(), "sub");
        assert_eq!(lines[2].trim_end(), "a");
        assert!(lines[6].ends_with("[ OK ]"), "{lines:?}");
        let Some(line) = drawn.at(Position::new(3, 3)) else {
            panic!("a list line: {drawn:?}");
        };
        assert_eq!((line.id.as_str(), &line.value), ("pick", &json!(1)));
        let Some(ok) = drawn.at(Position::new(18, 6)) else {
            panic!("the button");
        };
        assert_eq!((ok.id.as_str(), &ok.value), ("buttons", &json!("OK")));
    }

    #[test]
    fn cols_boxes_and_the_rest_draw_and_a_bad_part_says_why() {
        let ui = json!({"cols": [
            {"box": {"table": [["x", 1], ["y", 2]], "headings": ["k", "v"]}, "title": "T", "size": 12},
            {"rows": [
                {"gauge": 30, "label": "cpu"},
                {"progress": 50, "label": "job"},
                {"sparkline": [1, 2, 3], "label": "s"},
                {"what": 1},
            ]},
        ]});
        let (lines, _) = screen(&ui, 40, 6);
        assert!(lines[0].starts_with("┌ T "), "{lines:?}");
        assert!(lines.iter().any(|line| line.contains('y')), "{lines:?}");
        assert!(lines[0].contains("cpu"), "{lines:?}");
        assert!(lines[1].contains("job"), "{lines:?}");
        assert!(lines[3].contains("a part is"), "{lines:?}");
    }

    #[test]
    fn a_busy_bar_sweeps_on_between_draws_and_says_it_moves() {
        let ui = json!({"progress": null, "label": "busy"});
        let area = Rect::new(0, 0, 40, 1);
        let at = |now: Instant| {
            let mut buf = Buffer::empty(area);
            let drawn = draw(&ui, area, &Theme::default(), now, &mut buf);
            let line: String = (0..40).map(|x| buf[(x, 0)].symbol()).collect();
            (line, drawn.moving)
        };
        let now = sweep_began() + std::time::Duration::from_secs(5);
        let (first, moving) = at(now);
        let (later, _) = at(now + std::time::Duration::from_millis(500));
        assert!(moving, "a busy bar moves");
        assert_ne!(first, later, "swept on");
        assert!(!screen(&json!({"progress": 40}), 40, 1).1.moving);
    }

    #[test]
    fn a_falling_gauge_takes_low_readings_for_the_bad_ones() {
        let style = |ui: &Value| {
            let area = Rect::new(0, 0, 30, 1);
            let mut buf = Buffer::empty(area);
            draw(ui, area, &Theme::default(), Instant::now(), &mut buf);
            (0..30).map(|x| buf[(x, 0)].fg).collect::<Vec<_>>()
        };
        let all_passed = json!({"gauge": 100, "label": "p", "warn": 99, "danger": 50});
        let falling =
            json!({"gauge": 100, "label": "p", "warn": 99, "danger": 50, "falling": true});
        let plain = json!({"gauge": 100, "label": "p"});
        assert_ne!(
            style(&all_passed),
            style(&plain),
            "rising: 100 is past danger"
        );
        assert_eq!(style(&falling), style(&plain), "falling: 100 is fine");
    }

    #[test]
    fn shares_go_to_fixed_parts_first_then_evenly() {
        assert_eq!(share(&[Some(2), None, None], 9), [2, 4, 3]);
        assert_eq!(share(&[Some(5), Some(5)], 7), [5, 2], "cut at the end");
    }
}
