//! A day typed, `2026-12-13`, or stepped: `PageUp` and `PageDown` (Up and
//! Down alone, where a form does not move between fields with them) a
//! day, with Shift a month (to the same day, or the month's last).
//! Checked as it is taken: a day that is no date is wrong, and so is one
//! outside its range when it has one. [`crate::datepick`] picks a day on
//! a calendar, for a pane with room for one.

use i3tui_tiles::time::{civil, days_from_civil};
use i3tui_tiles::{Chord, Key, LineEdit, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::{FieldInput, Value, draw_line};
use crate::datepick::parse_day;

/// A day, as days since 1970-01-01 ([`i3tui_tiles::time`]'s), its text.
fn day_text(day: i64) -> String {
    let (year, month, date) = civil(day);
    format!("{year:04}-{month:02}-{date:02}")
}

/// A day typed or stepped, held from `first` to `last` when given.
#[derive(Debug, Clone, Default)]
pub struct DateInput {
    line: LineEdit,
    first: Option<i64>,
    last: Option<i64>,
    /// The day a step starts from when nothing is typed.
    today: i64,
}

impl DateInput {
    /// Empty; a step from nothing starts at `today` (days since
    /// 1970-01-01).
    #[must_use]
    pub fn new(today: i64) -> Self {
        Self {
            today,
            ..Self::default()
        }
    }

    /// On `day`.
    #[must_use]
    pub fn on(mut self, day: i64) -> Self {
        self.line = LineEdit::of(&day_text(day));
        self
    }

    /// Held from `first` to `last` (either none: not held that way).
    #[must_use]
    pub const fn between(mut self, first: Option<i64>, last: Option<i64>) -> Self {
        self.first = first;
        self.last = last;
        self
    }

    /// `text` in it, as typed.
    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.line = LineEdit::of(text);
        self
    }

    /// The day in it, when it is one.
    #[must_use]
    pub fn day(&self) -> Option<i64> {
        parse_day(self.line.text()).ok()
    }

    /// `day` held to the range.
    fn held(&self, day: i64) -> i64 {
        let day = self.first.map_or(day, |first| day.max(first));
        self.last.map_or(day, |last| day.min(last))
    }

    /// Moved `days` days, or `months` months, from the day in it (or
    /// today).
    fn step(&mut self, days: i64, months: i64) {
        let from = self.day().unwrap_or(self.today);
        let (year, month, date) = civil(from);
        let to = if months == 0 {
            from + days
        } else {
            let index = year * 12 + i64::from(month) - 1 + months;
            let (year, month) = (index.div_euclid(12), index.rem_euclid(12) + 1);
            let month = u32::try_from(month).unwrap_or(1);
            let mut date = date;
            // The same day, or the month's last.
            while date > 28 && civil(days_from_civil(year, month, date)).1 != month {
                date -= 1;
            }
            days_from_civil(year, month, date)
        };
        self.line = LineEdit::of(&day_text(self.held(to)));
    }
}

impl FieldInput for DateInput {
    fn key(&mut self, chord: Chord) -> bool {
        match chord.key {
            Key::PageUp if chord.shift => self.step(0, 1),
            Key::PageDown if chord.shift => self.step(0, -1),
            Key::Up | Key::PageUp => self.step(1, 0),
            Key::Down | Key::PageDown => self.step(-1, 0),
            _ => return self.line.key(chord),
        }
        true
    }

    /// The day's text, `2026-12-13`.
    fn value(&self, label: &str) -> Result<Value, String> {
        let day = parse_day(self.line.text()).map_err(|why| format!("{label}: {why}"))?;
        if self.held(day) != day {
            let bound = |day: Option<i64>| day.map_or_else(|| "…".to_owned(), day_text);
            return Err(format!(
                "{label} is from {} to {}",
                bound(self.first),
                bound(self.last)
            ));
        }
        Ok(Value::Text(day_text(day)))
    }

    fn is_empty(&self) -> bool {
        self.line.text().trim().is_empty()
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        draw_line(&self.line, area, theme, focused, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_typed_or_stepped_and_checked() {
        let today = days_from_civil(2026, 1, 31);
        let mut due = DateInput::new(today);
        due.key(Chord::plain(Key::Up));
        assert_eq!(due.value("Due"), Ok(Value::Text("2026-02-01".to_owned())));
        due.key(Chord::plain(Key::PageDown));
        let Ok(month) = "Shift+PageUp".parse::<Chord>() else {
            panic!("Shift+PageUp reads");
        };
        due.key(month);
        assert_eq!(
            due.value("Due"),
            Ok(Value::Text("2026-02-28".to_owned())),
            "the month's last"
        );
        let mut typed = DateInput::new(today).with_text("2026-02-30");
        assert_eq!(
            typed.value("Due"),
            Err("Due: 2026-02-30: no such day".to_owned())
        );
        typed = typed.with_text("2025-12-31").between(Some(today), None);
        assert_eq!(
            typed.value("Due"),
            Err("Due is from 2026-01-31 to …".to_owned())
        );
        typed.key(Chord::plain(Key::Up));
        assert_eq!(typed.day(), Some(today), "a step lands in the range");
    }
}
