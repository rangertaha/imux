//! A row of buttons: `[ OK ] [ Cancel ]`, the chosen one marked, each
//! answering a click. One look for every button there is (a dialog's, a
//! form's, a logout's), and one way to find the button under the mouse:
//! [`Buttons::draw`] answers where each landed ([`Hits`]), which a widget
//! keeps to read a click with ([`Hits::at`]).

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

/// Where a row of buttons sits on its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// From a column on (a form's, under its values).
    #[default]
    Left,
    /// Against the right of the room (a dialog's, a logout's).
    Right,
}

/// A row of buttons, to draw.
#[derive(Debug, Clone)]
pub struct Buttons<'a> {
    labels: &'a [&'a str],
    chosen: Option<usize>,
    /// The chosen button's look; its colour reversed and bold.
    accent: Style,
    plain: Style,
    align: Align,
}

impl<'a> Buttons<'a> {
    /// Buttons named `labels`, none chosen, plain.
    #[must_use]
    pub fn new(labels: &'a [&'a str]) -> Self {
        Self {
            labels,
            chosen: None,
            accent: Style::default(),
            plain: Style::default(),
            align: Align::Left,
        }
    }

    /// Button `chosen` marked (none: no button has the cursor).
    #[must_use]
    pub const fn chosen(mut self, chosen: Option<usize>) -> Self {
        self.chosen = chosen;
        self
    }

    /// Drawn in `plain`, the chosen one in `accent` reversed and bold.
    #[must_use]
    pub const fn styles(mut self, accent: Style, plain: Style) -> Self {
        self.accent = accent;
        self.plain = plain;
        self
    }

    /// Placed as `align` says.
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// A button's text.
    fn text(label: &str) -> String {
        format!("[ {label} ]")
    }

    /// The cells the row takes, a space between buttons.
    #[must_use]
    pub fn width(&self) -> u16 {
        let cells: usize = self
            .labels
            .iter()
            .map(|label| Self::text(label).width() + 1)
            .sum();
        u16::try_from(cells.saturating_sub(1)).unwrap_or(u16::MAX)
    }

    /// Where the row goes on line `y` of `room`, from column `x`
    /// (aligned left) or against `room`'s right, cut at its edge: each
    /// button's cells, drawn or not (what a view that draws by value
    /// reads a click with).
    #[must_use]
    pub fn place(&self, room: Rect, x: u16, y: u16) -> Hits {
        let mut hits = Hits::default();
        if y < room.y || y >= room.bottom() {
            return hits;
        }
        let mut x = match self.align {
            Align::Left => x.max(room.x),
            Align::Right => room.right().saturating_sub(self.width()).max(room.x),
        };
        for label in self.labels {
            let width = u16::try_from(Self::text(label).width()).unwrap_or(u16::MAX);
            let shown = width.min(room.right().saturating_sub(x));
            if shown == 0 {
                break;
            }
            hits.0.push(Rect::new(x, y, shown, 1));
            x = x.saturating_add(width + 1);
        }
        hits
    }

    /// Draws the row as [`Self::place`] places it, never outside `room`:
    /// where each button landed, for a click.
    pub fn draw(&self, buf: &mut Buffer, room: Rect, x: u16, y: u16) -> Hits {
        let hits = self.place(room, x, y);
        for (n, (label, rect)) in self.labels.iter().zip(&hits.0).enumerate() {
            let style = if self.chosen == Some(n) {
                self.accent
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else {
                self.plain
            };
            let text = Self::text(label);
            crate::put_in(
                buf,
                room,
                (rect.x, rect.y),
                &text,
                usize::from(rect.width),
                style,
            );
        }
        hits
    }
}

/// Where a row's buttons were drawn: the button under a click.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits(Vec<Rect>);

impl Hits {
    /// The button at `at` (in the cells they were drawn in), if any.
    #[must_use]
    pub fn at(&self, at: Position) -> Option<usize> {
        self.0.iter().position(|rect| rect.contains(at))
    }

    /// Where button `n` was drawn.
    #[must_use]
    pub fn rect(&self, n: usize) -> Option<Rect> {
        self.0.get(n).copied()
    }

    /// Read from `origin`: a row drawn on the screen, in its widget's
    /// own cells (`origin` its top-left, 0, 0).
    #[must_use]
    pub fn relative_to(&self, origin: Position) -> Self {
        Self(
            self.0
                .iter()
                .map(|rect| {
                    Rect::new(
                        rect.x.saturating_sub(origin.x),
                        rect.y.saturating_sub(origin.y),
                        rect.width,
                        rect.height,
                    )
                })
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Align, Buttons};
    use ratatui::buffer::Buffer;
    use ratatui::layout::{Position, Rect};
    use ratatui::style::Modifier;

    fn line(buf: &Buffer, y: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
    }

    #[test]
    fn a_row_is_drawn_left_or_right_and_a_click_finds_its_button() {
        let room = Rect::new(0, 0, 30, 2);
        let mut buf = Buffer::empty(room);
        let row = Buttons::new(&["OK", "Cancel"]).chosen(Some(1));
        assert_eq!(row.width(), 17);
        let hits = row.draw(&mut buf, room, 2, 0);
        assert_eq!(line(&buf, 0), "  [ OK ] [ Cancel ]           ");
        assert_eq!(hits.at(Position::new(2, 0)), Some(0));
        assert_eq!(hits.at(Position::new(8, 0)), None, "the gap");
        assert_eq!(hits.at(Position::new(12, 0)), Some(1));
        assert!(buf[(12, 0)].modifier.contains(Modifier::REVERSED));
        let hits = row.align(Align::Right).draw(&mut buf, room, 0, 1);
        assert_eq!(line(&buf, 1), "             [ OK ] [ Cancel ]");
        assert_eq!(hits.at(Position::new(29, 1)), Some(1));
        let relative = hits.relative_to(Position::new(13, 1));
        assert_eq!(relative.at(Position::new(0, 0)), Some(0));
    }

    #[test]
    fn a_row_too_wide_is_cut_at_its_room() {
        let room = Rect::new(0, 0, 12, 1);
        let mut buf = Buffer::empty(room);
        let hits = Buttons::new(&["Yes", "No"]).draw(&mut buf, room, 0, 0);
        assert_eq!(line(&buf, 0), "[ Yes ] [ No");
        assert_eq!(hits.rect(1), Some(Rect::new(8, 0, 4, 1)));
        // Off its room: nothing.
        let hits = Buttons::new(&["Yes"]).draw(&mut buf, room, 0, 3);
        assert_eq!(hits.at(Position::new(0, 3)), None);
    }
}
