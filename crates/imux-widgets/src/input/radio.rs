//! One of some options, all shown in a row: `(•) Low  ( ) Mid  ( ) High`.
//! Left and Right (`h`, `l`) choose the one before or after; a click
//! chooses the one under it. A [`super::SelectInput`] shows only the one
//! chosen, for options too many for a row.

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use unicode_width::UnicodeWidthStr;

use super::{FieldInput, Value, chosen_style};
use crate::choice::Look;

/// The cells between two options.
const GAP: u16 = 2;

/// One of `options`, all shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioInput {
    options: Vec<String>,
    on: usize,
}

impl RadioInput {
    /// `options`, the first chosen.
    #[must_use]
    pub fn new<S: Into<String>>(options: impl IntoIterator<Item = S>) -> Self {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            on: 0,
        }
    }

    /// `option` chosen, when it is one.
    #[must_use]
    pub fn with_option(mut self, option: &str) -> Self {
        if let Some(at) = self.options.iter().position(|seen| seen == option) {
            self.on = at;
        }
        self
    }

    /// The option chosen.
    #[must_use]
    pub fn chosen(&self) -> &str {
        self.options.get(self.on).map_or("", String::as_str)
    }
}

/// Where each of `options` starts in a row from `x`, a mark of three
/// cells and a space before each, and the cell after the last.
pub(super) fn spans(options: &[String], x: u16) -> Vec<(u16, u16)> {
    let mut at = x;
    options
        .iter()
        .map(|option| {
            let wide = 4 + u16::try_from(option.width()).unwrap_or(u16::MAX);
            let span = (at, at.saturating_add(wide));
            at = span.1.saturating_add(GAP);
            span
        })
        .collect()
}

/// Draws `options` in a row in `area`, each its mark (on as `on` says),
/// the one at `cursor` in `style` and the rest plain.
pub(super) fn draw_row(
    options: &[String],
    look: Look,
    on: impl Fn(usize) -> bool,
    cursor: Option<usize>,
    (area, theme, focused): (Rect, &Theme, bool),
    buf: &mut Buffer,
) {
    let ascii = theme.glyphs.cursor.is_ascii();
    for (n, (option, (start, end))) in options.iter().zip(spans(options, area.x)).enumerate() {
        if start >= area.right() {
            return;
        }
        let style = if cursor == Some(n) {
            chosen_style(theme, focused)
        } else {
            theme.plain()
        };
        let text = format!("{} {option}", look.mark(on(n), ascii));
        crate::put_in(
            buf,
            area,
            (start, area.y),
            &text,
            usize::from(end - start),
            style,
        );
    }
}

impl FieldInput for RadioInput {
    fn key(&mut self, chord: Chord) -> bool {
        let count = self.options.len().max(1);
        match chord.key {
            Key::Right | Key::Char('l') => self.on = (self.on + 1) % count,
            Key::Left | Key::Char('h') => self.on = (self.on + count - 1) % count,
            _ => return false,
        }
        true
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        Ok(Value::Choice(self.chosen().to_owned()))
    }

    fn click(&mut self, at: Position, area: Rect) -> bool {
        let Some(n) = spans(&self.options, area.x)
            .iter()
            .position(|(start, end)| (*start..*end).contains(&at.x))
        else {
            return false;
        };
        self.on = n;
        true
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        draw_row(
            &self.options,
            Look::Radio,
            |n| n == self.on,
            Some(self.on),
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
    fn arrows_and_clicks_choose_one_of_the_row() {
        let mut level = RadioInput::new(["Low", "Mid", "High"]).with_option("Mid");
        level.key(Chord::plain(Key::Right));
        assert_eq!(level.chosen(), "High");
        level.key(Chord::plain(Key::Right));
        assert_eq!(level.chosen(), "Low", "round");
        // "(•) Low  ( ) Mid  ( ) High": Mid from 9 to 16.
        let area = Rect::new(0, 0, 30, 1);
        assert!(level.click(Position::new(10, 0), area));
        assert_eq!(level.value("L"), Ok(Value::Choice("Mid".to_owned())));
        assert!(!level.click(Position::new(7, 0), area), "the gap");
        let theme = Theme::default();
        let mut buf = Buffer::empty(area);
        level.draw(area, &theme, true, &mut buf);
        let row: String = (0..26).map(|x| buf[(x, 0)].symbol().to_owned()).collect();
        assert_eq!(row, "( ) Low  (•) Mid  ( ) High");
    }
}
