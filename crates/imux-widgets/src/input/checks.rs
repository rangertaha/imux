//! Any of some options, checkboxes in a row: `[x] Email  [ ] SMS`.
//! Left and Right (`h`, `l`) move between them, Space checks or
//! unchecks the one on; a click checks or unchecks the one under it.
//! Left with none checked it is empty: a required one is then wrong.

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use super::radio::{draw_row, spans};
use super::{FieldInput, Value};
use crate::choice::Look;

/// Any of `options`, each checked or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecksInput {
    options: Vec<String>,
    checked: Vec<bool>,
    on: usize,
}

impl ChecksInput {
    /// `options`, none checked.
    #[must_use]
    pub fn new<S: Into<String>>(options: impl IntoIterator<Item = S>) -> Self {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        Self {
            checked: vec![false; options.len()],
            options,
            on: 0,
        }
    }

    /// `chosen` checked (those that are options).
    #[must_use]
    pub fn with_checked<S: AsRef<str>>(mut self, chosen: impl IntoIterator<Item = S>) -> Self {
        for one in chosen {
            if let Some(at) = self.options.iter().position(|seen| seen == one.as_ref()) {
                self.checked[at] = true;
            }
        }
        self
    }

    /// The options checked, in their order.
    #[must_use]
    pub fn chosen(&self) -> Vec<String> {
        self.options
            .iter()
            .zip(&self.checked)
            .filter(|(_, on)| **on)
            .map(|(option, _)| option.clone())
            .collect()
    }

    /// The option at `n` checked or unchecked.
    fn flip(&mut self, n: usize) {
        if let Some(on) = self.checked.get_mut(n) {
            *on = !*on;
        }
    }
}

impl FieldInput for ChecksInput {
    fn key(&mut self, chord: Chord) -> bool {
        let count = self.options.len().max(1);
        match chord.key {
            Key::Right | Key::Char('l') => self.on = (self.on + 1) % count,
            Key::Left | Key::Char('h') => self.on = (self.on + count - 1) % count,
            Key::Space | Key::Char(' ') => self.flip(self.on),
            _ => return false,
        }
        true
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        Ok(Value::Choices(self.chosen()))
    }

    fn is_empty(&self) -> bool {
        !self.checked.contains(&true)
    }

    fn click(&mut self, at: Position, area: Rect) -> bool {
        let Some(n) = spans(&self.options, area.x)
            .iter()
            .position(|(start, end)| (*start..*end).contains(&at.x))
        else {
            return false;
        };
        self.on = n;
        self.flip(n);
        true
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        draw_row(
            &self.options,
            Look::Check,
            |n| self.checked.get(n).copied().unwrap_or(false),
            focused.then_some(self.on),
            (area, theme, focused),
            buf,
        );
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_and_clicks_check_any_of_them() {
        let mut by = ChecksInput::new(["Email", "SMS", "Push"]).with_checked(["Push"]);
        by.key(Chord::plain(Key::Space));
        assert_eq!(
            by.value("By"),
            Ok(Value::Choices(vec!["Email".to_owned(), "Push".to_owned()]))
        );
        // "[x] Email  [ ] SMS  [x] Push": SMS from 11 to 18.
        let area = Rect::new(0, 0, 30, 1);
        assert!(by.click(Position::new(12, 0), area));
        assert!(by.click(Position::new(0, 0), area), "Email off");
        assert!(by.click(Position::new(20, 0), area), "Push off");
        assert_eq!(by.chosen(), ["SMS"]);
        assert!(by.click(Position::new(12, 0), area));
        assert!(by.is_empty(), "none checked");
        let theme = Theme::default();
        let mut buf = Buffer::empty(area);
        by.key(Chord::plain(Key::Space));
        by.draw(area, &theme, true, &mut buf);
        let row: String = (0..18).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
        assert_eq!(row, "[ ] Email  [x] SMS");
    }
}
