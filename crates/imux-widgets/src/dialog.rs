//! Dialogs: an alert, a confirm, a prompt, drawn over what is behind.
//!
//! [`Dialog`] is the model: its kind, its title and message, a prompt's
//! text and cursor, and the button chosen. It takes its keys as calls
//! (typing, Tab to the next button, Enter, Esc) and answers with an
//! [`Answer`], which the pane turns into its own message. A dialog that
//! does something hard to undo is marked dangerous: drawn in the danger
//! colour, its No chosen at first. [`DialogView`] draws it centred in an
//! area, its message wrapped.
//!
//! ```
//! use imux_widgets::dialog::{Answer, Dialog};
//!
//! let mut delete = Dialog::confirm("Delete", "Delete Ada Okafor?").dangerous();
//! assert_eq!(delete.enter(), Answer::No, "No first, when dangerous");
//! delete.next_button();
//! assert_eq!(delete.enter(), Answer::Yes);
//!
//! let mut rename = Dialog::prompt("Rename", "The workspace's name:", "1");
//! rename.backspace();
//! rename.type_char('m');
//! assert_eq!(rename.enter(), Answer::Text("m".to_owned()));
//! assert_eq!(rename.escape(), Answer::Cancel);
//! ```

use i3tui_tiles::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::widgets::{Block, BorderType, Borders, Clear, Widget};
use unicode_width::UnicodeWidthStr;

/// The widest a dialog is drawn, its box included.
pub const WIDEST: u16 = 60;

/// What a dialog is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Something said: OK.
    Alert,
    /// A question: Yes or No.
    Confirm,
    /// A line asked for: OK or Cancel.
    Prompt,
}

/// What a dialog was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// An alert seen.
    Ok,
    /// A confirm's Yes.
    Yes,
    /// A confirm's No.
    No,
    /// A prompt's text.
    Text(String),
    /// Esc, or a prompt's Cancel.
    Cancel,
}

/// A dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    kind: Kind,
    title: String,
    message: String,
    text: i3tui_tiles::LineEdit,
    button: usize,
    danger: bool,
}

impl Dialog {
    fn new(kind: Kind, title: &str, message: &str) -> Self {
        Self {
            kind,
            title: title.to_owned(),
            message: message.to_owned(),
            text: i3tui_tiles::LineEdit::default(),
            button: 0,
            danger: false,
        }
    }

    /// An alert.
    #[must_use]
    pub fn alert(title: &str, message: &str) -> Self {
        Self::new(Kind::Alert, title, message)
    }

    /// A question, Yes or No.
    #[must_use]
    pub fn confirm(title: &str, message: &str) -> Self {
        Self::new(Kind::Confirm, title, message)
    }

    /// A line asked for, `text` in it at first.
    #[must_use]
    pub fn prompt(title: &str, message: &str, text: &str) -> Self {
        let mut dialog = Self::new(Kind::Prompt, title, message);
        dialog.text = i3tui_tiles::LineEdit::of(text);
        dialog
    }

    /// Marked dangerous: the danger colour, and a confirm's No first.
    #[must_use]
    pub fn dangerous(mut self) -> Self {
        self.danger = true;
        if self.kind == Kind::Confirm {
            self.button = 1;
        }
        self
    }

    /// Its kind.
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.kind
    }

    /// Its buttons, in order.
    #[must_use]
    pub const fn buttons(&self) -> &'static [&'static str] {
        match self.kind {
            Kind::Alert => &["OK"],
            Kind::Confirm => &["Yes", "No"],
            Kind::Prompt => &["OK", "Cancel"],
        }
    }

    /// The button chosen.
    #[must_use]
    pub const fn button(&self) -> usize {
        self.button
    }

    /// A prompt's text.
    #[must_use]
    pub fn text(&self) -> String {
        self.text.text().to_owned()
    }

    /// Tab: the next button, round to the first.
    pub const fn next_button(&mut self) {
        self.button = (self.button + 1) % self.buttons().len();
    }

    /// Types `c` into a prompt.
    pub fn type_char(&mut self, c: char) {
        if self.kind == Kind::Prompt {
            self.text.insert(c.encode_utf8(&mut [0; 4]));
        }
    }

    /// A key into a prompt's line, edited as every line in ctm is
    /// ([`i3tui_tiles::LineEdit`]): whether it took it.
    pub fn key(&mut self, chord: i3tui_tiles::Chord) -> bool {
        self.kind == Kind::Prompt && self.text.key(chord)
    }

    /// Deletes before a prompt's cursor.
    pub fn backspace(&mut self) {
        self.key(i3tui_tiles::Chord::plain(i3tui_tiles::Key::Backspace));
    }

    /// Moves a prompt's cursor a character left or right.
    pub fn step_cursor(&mut self, right: bool) {
        let key = if right {
            i3tui_tiles::Key::Right
        } else {
            i3tui_tiles::Key::Left
        };
        self.key(i3tui_tiles::Chord::plain(key));
    }

    /// Where a prompt's cursor is, in characters.
    fn cursor_chars(&self) -> usize {
        self.text.text()[..self.text.cursor()].chars().count()
    }

    /// A click at `at` (on the screen, as `hits` were placed, by
    /// [`DialogView::buttons`]): the button under it chosen and answered.
    pub fn click(&mut self, hits: &crate::button::Hits, at: Position) -> Option<Answer> {
        let n = hits.at(at)?;
        self.button = n;
        Some(self.enter())
    }

    /// Enter: the button chosen, answered.
    #[must_use]
    pub fn enter(&self) -> Answer {
        match (self.kind, self.button) {
            (Kind::Alert, _) => Answer::Ok,
            (Kind::Confirm, 0) => Answer::Yes,
            (Kind::Confirm, _) => Answer::No,
            (Kind::Prompt, 0) => Answer::Text(self.text()),
            (Kind::Prompt, _) => Answer::Cancel,
        }
    }

    /// Esc: cancelled (an alert, seen).
    #[must_use]
    pub const fn escape(&self) -> Answer {
        match self.kind {
            Kind::Alert => Answer::Ok,
            Kind::Confirm | Kind::Prompt => Answer::Cancel,
        }
    }
}

/// `text` in lines of at most `width` cells, broken between words (a
/// word wider than a line, cut).
#[must_use]
pub fn wrapped(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let room = if line.is_empty() {
                width
            } else {
                width.saturating_sub(line.width() + 1)
            };
            if word.width() > room && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            // A wide glyph two cells: a line never wider than `width`
            // (a glyph alone on its line, wider than it, the one way).
            for c in word.chars() {
                let cells = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                if !line.is_empty() && line.width() + cells > width {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
        }
        lines.push(line);
    }
    lines
}

/// Draws a [`Dialog`] centred in an area; where its cursor is, for a
/// prompt, is [`DialogView::cursor`].
pub struct DialogView<'a> {
    dialog: &'a Dialog,
    theme: &'a Theme,
}

impl<'a> DialogView<'a> {
    /// `dialog` in `theme`.
    #[must_use]
    pub const fn new(dialog: &'a Dialog, theme: &'a Theme) -> Self {
        Self { dialog, theme }
    }

    /// Where it is drawn in `area`, and its message's lines.
    fn placed(&self, area: Rect) -> (Rect, Vec<String>) {
        let dialog = self.dialog;
        let widest_line = dialog
            .message
            .split('\n')
            .map(UnicodeWidthStr::width)
            .max()
            .unwrap_or(0)
            .max(dialog.title.width() + 2)
            .max(24);
        let width = u16::try_from(widest_line + 4)
            .unwrap_or(u16::MAX)
            .min(WIDEST)
            .min(area.width);
        let lines = wrapped(&dialog.message, usize::from(width.saturating_sub(4)));
        let input = u16::from(dialog.kind == Kind::Prompt);
        // The box, the message, a blank, the input, the buttons.
        let height = (u16::try_from(lines.len()).unwrap_or(u16::MAX) + input + 4).min(area.height);
        let x = area.x + (area.width - width) / 2;
        let y = area.y + (area.height - height) / 2;
        (Rect::new(x, y, width, height), lines)
    }

    /// Its buttons, and the line they go on inside `at` (the box) after
    /// `lines` of message.
    fn button_row(&self, at: Rect, lines: usize) -> (crate::button::Buttons<'static>, Rect, u16) {
        let mut y = at.y + 1;
        y = y
            .saturating_add(u16::try_from(lines).unwrap_or(u16::MAX))
            .min(at.bottom().saturating_sub(1));
        if self.dialog.kind == Kind::Prompt && y < at.bottom().saturating_sub(1) {
            y += 1;
        }
        let y = (y + 1).min(at.bottom().saturating_sub(2));
        let colour = if self.dialog.danger {
            self.theme.danger
        } else {
            self.theme.focused
        };
        let row = crate::button::Buttons::new(self.dialog.buttons())
            .chosen(Some(self.dialog.button))
            .styles(Theme::coloured(colour), self.theme.plain())
            .align(crate::button::Align::Right);
        // Inside its lines, never on the box's edge: a cell from its left
        // edge, two from its right, as the message's lines sit.
        let inside = Rect::new(at.x + 2, at.y, at.width.saturating_sub(5), at.height);
        (row, inside, y)
    }

    /// Where its buttons are drawn in `area`: what [`Dialog::click`]
    /// reads a click with.
    #[must_use]
    pub fn buttons(&self, area: Rect) -> crate::button::Hits {
        if area.width < 8 || area.height < 4 {
            return crate::button::Hits::default();
        }
        let (at, lines) = self.placed(area);
        let (row, inside, y) = self.button_row(at, lines.len());
        row.place(inside, inside.x, y)
    }

    /// Where a prompt's cursor is drawn in `area`.
    #[must_use]
    pub fn cursor(&self, area: Rect) -> Option<Position> {
        if self.dialog.kind != Kind::Prompt {
            return None;
        }
        let (at, lines) = self.placed(area);
        let room = usize::from(at.width.saturating_sub(4));
        let (_, x) = crate::in_sight(&self.dialog.text(), self.dialog.cursor_chars(), room);
        Some(Position::new(
            at.x + 2 + u16::try_from(x).unwrap_or(0),
            at.y + 1 + u16::try_from(lines.len()).unwrap_or(0),
        ))
    }
}

impl Widget for DialogView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width < 8 || area.height < 4 {
            return;
        }
        let (at, lines) = self.placed(area);
        let theme = self.theme;
        let colour = if self.dialog.danger {
            theme.danger
        } else {
            theme.focused
        };
        let edge = Theme::coloured(colour);
        Clear.render(at, buf);
        let ascii = theme.glyphs.cursor.is_ascii();
        Block::default()
            .borders(Borders::ALL)
            .border_type(if ascii {
                BorderType::Plain
            } else {
                BorderType::Double
            })
            .border_style(edge)
            .title(format!(" {} ", self.dialog.title))
            .title_style(edge.add_modifier(Modifier::BOLD))
            .render(at, buf);
        let room = usize::from(at.width.saturating_sub(4));
        let mut y = at.y + 1;
        for line in &lines {
            if y >= at.bottom() - 1 {
                break;
            }
            buf.set_stringn(at.x + 2, y, line, room, theme.plain());
            y += 1;
        }
        if self.dialog.kind == Kind::Prompt && y < at.bottom() - 1 {
            // The text, its end in sight.
            let (shown, _) = crate::in_sight(&self.dialog.text(), self.dialog.cursor_chars(), room);
            let field = Theme::coloured(theme.text).add_modifier(Modifier::UNDERLINED);
            buf.set_stringn(at.x + 2, y, " ".repeat(room), room, field);
            buf.set_stringn(at.x + 2, y, shown, room, field);
        }
        // The buttons, at the right of the last line inside.
        let (row, inside, y) = self.button_row(at, lines.len());
        row.draw(buf, inside, inside.x, y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_wrap_and_a_long_one_is_cut() {
        assert_eq!(wrapped("one two three", 7), ["one two", "three"]);
        assert_eq!(wrapped("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrapped("a\n\nb", 5), ["a", "", "b"]);
        // Wide glyphs two cells each: no line wider than asked.
        let lines = wrapped("日本語の文字です", 5);
        assert_eq!(lines, ["日本", "語の", "文字", "です"]);
    }

    #[test]
    fn a_click_on_a_button_answers_it() {
        let theme = Theme::default();
        let mut dialog = Dialog::confirm("Quit", "Leave?").dangerous();
        let area = Rect::new(0, 0, 40, 9);
        let mut buf = Buffer::empty(area);
        DialogView::new(&dialog, &theme).render(area, &mut buf);
        let hits = DialogView::new(&dialog, &theme).buttons(area);
        let Some(yes) = hits.rect(0) else {
            panic!("Yes placed");
        };
        // Where it is drawn, too.
        assert_eq!(buf[(yes.x, yes.y)].symbol(), "[");
        assert_eq!(buf[(yes.x + 2, yes.y)].symbol(), "Y");
        assert_eq!(
            dialog.click(&hits, Position::new(yes.x + 1, yes.y)),
            Some(Answer::Yes)
        );
        assert_eq!(dialog.click(&hits, Position::new(0, 0)), None);
    }

    #[test]
    fn its_buttons_never_leave_the_box_however_narrow() {
        let theme = Theme::default();
        let dialog = Dialog::confirm("Quit", "Leave?");
        for width in 8..=20u16 {
            let mut buf = Buffer::empty(Rect::new(0, 0, 30, 9));
            let area = Rect::new(0, 0, width, 9);
            DialogView::new(&dialog, &theme).render(area, &mut buf);
            for y in 0..9 {
                for x in width..30 {
                    assert_eq!(buf[(x, y)].symbol(), " ", "drawn at {x},{y} in {width}");
                }
            }
        }
    }

    #[test]
    fn a_confirm_is_drawn_centred_its_choice_reversed() {
        let theme = Theme::default();
        let dialog = Dialog::confirm("Quit", "Leave without saving?");
        let mut buf = Buffer::empty(Rect::new(0, 0, 40, 9));
        DialogView::new(&dialog, &theme).render(buf.area, &mut buf);
        let row = |y: u16| -> String { (0..40).map(|x| buf[(x, y)].symbol()).collect() };
        let all: Vec<String> = (0..9).map(row).collect();
        assert!(all.iter().any(|line| line.contains(" Quit ")), "{all:#?}");
        assert!(
            all.iter()
                .any(|line| line.contains("Leave without saving?")),
            "{all:#?}"
        );
        let buttons = all.iter().position(|line| line.contains("[ Yes ] [ No ]"));
        let Some(y) = buttons else {
            panic!("{all:#?}");
        };
        let x = all[y].find("[ Yes ]").unwrap_or(0);
        let x = u16::try_from(all[y][..x].chars().count()).unwrap_or(0);
        let y = u16::try_from(y).unwrap_or(0);
        assert!(
            buf[(x, y)].modifier.contains(Modifier::REVERSED),
            "Yes chosen"
        );
    }

    #[test]
    fn a_prompt_s_cursor_is_after_its_text() {
        let theme = Theme::default();
        let dialog = Dialog::prompt("Rename", "Name:", "abc");
        let area = Rect::new(0, 0, 40, 9);
        let mut buf = Buffer::empty(area);
        let view = DialogView::new(&dialog, &theme);
        let cursor = view.cursor(area);
        view.render(area, &mut buf);
        let Some(cursor) = cursor else {
            panic!("a prompt has a cursor");
        };
        let before: String = (cursor.x - 3..cursor.x)
            .map(|x| buf[(x, cursor.y)].symbol())
            .collect();
        assert_eq!(before, "abc");
    }
}
