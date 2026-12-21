//! Field inputs: a line of text, a number, lines of text, one of some
//! options, a toggle; a passphrase typed hidden ([`PasswordInput`]), a
//! number on a slider ([`SliderInput`]), a radio row of options
//! ([`RadioInput`]), checkboxes of which any are chosen
//! ([`ChecksInput`]), a day typed or stepped ([`DateInput`]). Each is a
//! model that takes keys and clicks and checks its value, and draws
//! itself in the room it is given: a form is made of them
//! ([`crate::form`]), and anything else that wants one field (a prompt,
//! a cell edited in place, a search box) takes it alone.
//!
//! The text inputs edit as every line in ctm does: a line is
//! [`i3tui_tiles::LineEdit`] (readline's keys: words with Ctrl+Left/Right or
//! Alt+b/f, Ctrl+w, Ctrl+u, Home/End), lines are a
//! [`crate::textarea::TextArea`] kept typing.
//!
//! ```
//! use i3tui_tiles::{Chord, Key};
//! use imux_widgets::input::{FieldInput, NumberInput, Value};
//!
//! let mut qty = NumberInput::new(0.0, 9.0);
//! qty.key(Chord::plain(Key::Char('1')));
//! qty.key(Chord::plain(Key::Char('2')));
//! assert_eq!(qty.value("Qty"), Err("Qty is from 0 to 9".to_owned()));
//! qty.key(Chord::plain(Key::Backspace));
//! assert_eq!(qty.value("Qty"), Ok(Value::Number(1.0)));
//! ```

use std::cell::Cell;

use i3tui_tiles::{Chord, Key, LineEdit, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::choice::Look;
use crate::textarea::{Motion, TextArea, TextAreaView};

mod checks;
mod date;
mod password;
mod radio;
mod slider;

pub use checks::ChecksInput;
pub use date::DateInput;
pub use password::PasswordInput;
pub use radio::RadioInput;
pub use slider::SliderInput;

/// A check of a text input's value: why it is wrong, or nothing.
pub type Check = fn(&str) -> Result<(), String>;

/// How many lines a [`LinesInput`] is drawn on.
pub const LINES: u16 = 3;

/// An input's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// Text, of a line or of lines.
    Text(String),
    /// A number.
    Number(f64),
    /// A toggle's.
    Bool(bool),
    /// An option chosen.
    Choice(String),
    /// The options chosen, of several (checkboxes).
    Choices(Vec<String>),
    /// Left empty.
    Empty,
}

impl Value {
    /// As JSON, as a form's values are sent: text and a choice a
    /// string, choices a list of them, empty null.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Text(text) | Self::Choice(text) => serde_json::json!(text),
            Self::Number(number) => serde_json::json!(number),
            Self::Bool(on) => serde_json::json!(on),
            Self::Choices(chosen) => serde_json::json!(chosen),
            Self::Empty => serde_json::Value::Null,
        }
    }
}

/// What every field input does.
pub trait FieldInput {
    /// Takes `chord`: whether it was the input's.
    fn key(&mut self, chord: Chord) -> bool;

    /// Its value, checked; `label` names it in what it says when wrong.
    ///
    /// # Errors
    ///
    /// Why the value is wrong.
    fn value(&self, label: &str) -> Result<Value, String>;

    /// Whether nothing is in it (a toggle and a choice never are).
    fn is_empty(&self) -> bool {
        false
    }

    /// How many lines it is drawn on.
    fn height(&self) -> u16 {
        1
    }

    /// Draws it in `area`: where the cursor goes, when it is focused and
    /// typed in.
    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position>;

    /// A click at `at`, in the `area` it was drawn in: whether it changed
    /// it (a toggle flipped, an option chosen, a slider set). None of
    /// the typed inputs take one: the click gives them the focus.
    fn click(&mut self, at: Position, area: Rect) -> bool {
        let _ = (at, area);
        false
    }
}

/// The style a choosing input (not typed) is drawn in: the focus's
/// colour when focused.
fn chosen_style(theme: &Theme, focused: bool) -> Style {
    if focused {
        Theme::coloured(theme.focused)
    } else {
        theme.plain()
    }
}

/// The style a typed input is drawn in: underlined, the room it has
/// shown.
fn typed_style(theme: &Theme) -> Style {
    theme.plain().add_modifier(Modifier::UNDERLINED)
}

/// Draws a line being typed in `area`'s first row, its cursor in sight.
fn draw_line(
    line: &LineEdit,
    area: Rect,
    theme: &Theme,
    focused: bool,
    buf: &mut Buffer,
) -> Option<Position> {
    let cursor = line.text()[..line.cursor()].chars().count();
    draw_typed(line.text(), cursor, area, theme, focused, buf)
}

/// Draws `text` as typed in `area`'s first row, the cursor `cursor`
/// characters in and in sight.
fn draw_typed(
    text: &str,
    cursor: usize,
    area: Rect,
    theme: &Theme,
    focused: bool,
    buf: &mut Buffer,
) -> Option<Position> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let room = usize::from(area.width);
    let style = typed_style(theme);
    buf.set_stringn(area.x, area.y, " ".repeat(room), room, style);
    let (visible, x) = crate::in_sight(text, cursor, room);
    crate::put_in(buf, area, (area.x, area.y), &visible, room, style);
    focused.then(|| Position::new(area.x + u16::try_from(x).unwrap_or(0), area.y))
}

/// A line of text, checked by a function if given.
#[derive(Debug, Clone, Default)]
pub struct TextInput {
    line: LineEdit,
    check: Option<Check>,
}

impl TextInput {
    /// An empty line.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `text` in it, the cursor at its end.
    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.line = LineEdit::of(text);
        self
    }

    /// Checked by `check` as its value is taken.
    #[must_use]
    pub fn checked(mut self, check: Check) -> Self {
        self.check = Some(check);
        self
    }

    /// Its text.
    #[must_use]
    pub fn text(&self) -> &str {
        self.line.text()
    }

    /// Its line, to edit as a caller likes.
    pub const fn line(&mut self) -> &mut LineEdit {
        &mut self.line
    }
}

impl FieldInput for TextInput {
    fn key(&mut self, chord: Chord) -> bool {
        self.line.key(chord)
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        let text = self.line.text().trim();
        if let Some(check) = self.check {
            check(text)?;
        }
        Ok(Value::Text(text.to_owned()))
    }

    fn is_empty(&self) -> bool {
        self.line.text().trim().is_empty()
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        draw_line(&self.line, area, theme, focused, buf)
    }
}

/// A number from `min` to `max` (either infinite: held one way only, or
/// not at all).
#[derive(Debug, Clone)]
pub struct NumberInput {
    line: LineEdit,
    min: f64,
    max: f64,
}

impl NumberInput {
    /// An empty number from `min` to `max`.
    #[must_use]
    pub fn new(min: f64, max: f64) -> Self {
        Self {
            line: LineEdit::default(),
            min,
            max,
        }
    }

    /// `text` in it.
    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.line = LineEdit::of(text);
        self
    }
}

impl FieldInput for NumberInput {
    fn key(&mut self, chord: Chord) -> bool {
        self.line.key(chord)
    }

    fn value(&self, label: &str) -> Result<Value, String> {
        let (min, max) = (self.min, self.max);
        match self.line.text().trim().parse::<f64>() {
            Ok(number) if number.is_finite() && (min..=max).contains(&number) => {
                Ok(Value::Number(number))
            }
            Ok(_) => Err(match (min.is_finite(), max.is_finite()) {
                (true, true) => format!("{label} is from {min} to {max}"),
                (true, false) => format!("{label} is at least {min}"),
                (false, true) => format!("{label} is at most {max}"),
                (false, false) => format!("{label} is a number"),
            }),
            Err(_) => Err(format!("{label} is a number")),
        }
    }

    fn is_empty(&self) -> bool {
        self.line.text().trim().is_empty()
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        draw_line(&self.line, area, theme, focused, buf)
    }
}

/// Lines of text: a text area always typing, Enter a new line, drawn on
/// [`LINES`] lines, the cursor's in sight.
#[derive(Debug, Clone)]
pub struct LinesInput {
    area: TextArea,
    top: Cell<usize>,
}

impl Default for LinesInput {
    fn default() -> Self {
        Self::new("")
    }
}

impl LinesInput {
    /// `text` in it, the cursor at its end.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut area = TextArea::new(text);
        area.motion(Motion::Bottom, 1);
        area.insert_at(true);
        Self {
            area,
            top: Cell::new(0),
        }
    }

    /// Its text, lines joined by `\n`.
    #[must_use]
    pub fn text(&self) -> String {
        self.area.text()
    }
}

impl FieldInput for LinesInput {
    fn key(&mut self, chord: Chord) -> bool {
        if chord.modifier || chord.alt {
            return false;
        }
        match (chord.key, chord.ctrl) {
            (Key::Enter, false) => self.area.type_char('\n'),
            (Key::Backspace, false) | (Key::Char('h'), true) => self.area.backspace(),
            (Key::Left, false) => self.area.motion(Motion::Left, 1),
            (Key::Right, false) => self.area.motion(Motion::Right, 1),
            (Key::Home, false) => self.area.motion(Motion::LineStart, 1),
            (Key::End, false) => self.area.motion(Motion::LineEnd, 1),
            _ => match chord.typed() {
                Some(c) => self.area.type_char(c),
                None => return false,
            },
        }
        true
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        Ok(Value::Text(self.area.text().trim().to_owned()))
    }

    fn is_empty(&self) -> bool {
        self.area.text().trim().is_empty()
    }

    fn height(&self) -> u16 {
        LINES
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        let style = typed_style(theme);
        let room = usize::from(area.width);
        for row in 0..area.height {
            buf.set_stringn(area.x, area.y + row, " ".repeat(room), room, style);
        }
        let mut top = self.top.get();
        let at = TextAreaView::new(&self.area, theme, &mut top)
            .gutter(false)
            .focused(focused)
            .draw(area, buf);
        self.top.set(top);
        at.filter(|_| focused)
    }
}

/// One of some options: Left and Right (Space, `h`, `l`) go round them.
#[derive(Debug, Clone)]
pub struct SelectInput {
    options: Vec<String>,
    on: usize,
}

impl SelectInput {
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

    /// The next option (or the one before).
    pub const fn step(&mut self, forward: bool) {
        let count = if self.options.is_empty() {
            1
        } else {
            self.options.len()
        };
        self.on = if forward {
            (self.on + 1) % count
        } else {
            (self.on + count - 1) % count
        };
    }

    /// The option chosen.
    #[must_use]
    pub fn chosen(&self) -> &str {
        self.options.get(self.on).map_or("", String::as_str)
    }
}

impl FieldInput for SelectInput {
    fn key(&mut self, chord: Chord) -> bool {
        match chord.key {
            Key::Right | Key::Space | Key::Char(' ' | 'l') => self.step(true),
            Key::Left | Key::Char('h') => self.step(false),
            _ => return false,
        }
        true
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        Ok(Value::Choice(self.chosen().to_owned()))
    }

    /// `‹` (or anywhere left of the option's middle) the one before, the
    /// rest the next.
    fn click(&mut self, at: Position, area: Rect) -> bool {
        let wide = 4 + self.chosen().width();
        let middle = area.x + u16::try_from(wide / 2).unwrap_or(0);
        let shown = area.x + u16::try_from(wide).unwrap_or(u16::MAX);
        if at.x >= shown {
            return false;
        }
        self.step(at.x >= middle);
        true
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        let style = chosen_style(theme, focused);
        let room = usize::from(area.width);
        crate::put_in(
            buf,
            area,
            (area.x, area.y),
            &format!("‹ {} ›", self.chosen()),
            room,
            style,
        );
        None
    }
}

/// On or off: Space flips it, Left is off and Right on.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToggleInput {
    /// Whether on.
    pub on: bool,
}

impl FieldInput for ToggleInput {
    fn key(&mut self, chord: Chord) -> bool {
        match chord.key {
            Key::Space | Key::Char(' ') => self.on = !self.on,
            Key::Left => self.on = false,
            Key::Right => self.on = true,
            _ => return false,
        }
        true
    }

    fn value(&self, _label: &str) -> Result<Value, String> {
        Ok(Value::Bool(self.on))
    }

    /// Flips it, a click on its switch.
    fn click(&mut self, at: Position, area: Rect) -> bool {
        if at.x >= area.x + 2 {
            return false;
        }
        self.on = !self.on;
        true
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        let ascii = theme.glyphs.cursor.is_ascii();
        let style = chosen_style(theme, focused);
        let room = usize::from(area.width);
        crate::put_in(
            buf,
            area,
            (area.x, area.y),
            Look::Toggle.mark(self.on, ascii),
            room,
            style,
        );
        None
    }
}

/// Any of the inputs, as a form holds them.
#[derive(Debug, Clone)]
pub enum Input {
    /// A line of text.
    Text(TextInput),
    /// A number.
    Number(NumberInput),
    /// Lines of text.
    Lines(LinesInput),
    /// One of some options.
    Select(SelectInput),
    /// On or off.
    Toggle(ToggleInput),
    /// A passphrase, typed hidden.
    Password(PasswordInput),
    /// A number on a slider.
    Slider(SliderInput),
    /// One of some options, all shown in a row.
    Radio(RadioInput),
    /// Any of some options, checkboxes in a row.
    Checks(ChecksInput),
    /// A day, typed or stepped.
    Date(DateInput),
}

impl Input {
    fn as_dyn(&self) -> &dyn FieldInput {
        match self {
            Self::Text(input) => input,
            Self::Number(input) => input,
            Self::Lines(input) => input,
            Self::Select(input) => input,
            Self::Toggle(input) => input,
            Self::Password(input) => input,
            Self::Slider(input) => input,
            Self::Radio(input) => input,
            Self::Checks(input) => input,
            Self::Date(input) => input,
        }
    }

    fn as_dyn_mut(&mut self) -> &mut dyn FieldInput {
        match self {
            Self::Text(input) => input,
            Self::Number(input) => input,
            Self::Lines(input) => input,
            Self::Select(input) => input,
            Self::Toggle(input) => input,
            Self::Password(input) => input,
            Self::Slider(input) => input,
            Self::Radio(input) => input,
            Self::Checks(input) => input,
            Self::Date(input) => input,
        }
    }

    /// Whether it takes typing (a line, a number, lines, a passphrase, a
    /// day).
    #[must_use]
    pub const fn typed(&self) -> bool {
        matches!(
            self,
            Self::Text(_) | Self::Number(_) | Self::Lines(_) | Self::Password(_) | Self::Date(_)
        )
    }
}

impl FieldInput for Input {
    fn key(&mut self, chord: Chord) -> bool {
        self.as_dyn_mut().key(chord)
    }

    fn value(&self, label: &str) -> Result<Value, String> {
        self.as_dyn().value(label)
    }

    fn is_empty(&self) -> bool {
        self.as_dyn().is_empty()
    }

    fn height(&self) -> u16 {
        self.as_dyn().height()
    }

    fn draw(&self, area: Rect, theme: &Theme, focused: bool, buf: &mut Buffer) -> Option<Position> {
        self.as_dyn().draw(area, theme, focused, buf)
    }

    fn click(&mut self, at: Position, area: Rect) -> bool {
        self.as_dyn_mut().click(at, area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut impl FieldInput, keys: &str) {
        for key in keys.split_whitespace() {
            let Ok(chord) = key.parse::<Chord>() else {
                panic!("{key} reads");
            };
            input.key(chord);
        }
    }

    #[test]
    fn a_text_input_edits_as_every_line_in_ctm_does() {
        let mut text = TextInput::new().with_text("hello big world");
        press(&mut text, "ctrl+w ctrl+w");
        assert_eq!(text.text(), "hello ");
        press(&mut text, "Home x");
        assert_eq!(text.value("Name"), Ok(Value::Text("xhello".to_owned())));
        let theme = Theme::default();
        let area = Rect::new(0, 0, 10, 1);
        let mut buf = Buffer::empty(area);
        let at = text.draw(area, &theme, true, &mut buf);
        assert_eq!(at, Some(Position::new(1, 0)), "after the x");
    }

    #[test]
    fn each_input_takes_its_keys_and_gives_its_value() {
        let mut lines = LinesInput::default();
        press(&mut lines, "a Return b BackSpace c");
        assert_eq!(lines.value("Note"), Ok(Value::Text("a\nc".to_owned())));
        assert_eq!(lines.height(), LINES);
        let mut select = SelectInput::new(["First", "Second", "Third"]).with_option("Third");
        press(&mut select, "Right");
        assert_eq!(select.value("Side"), Ok(Value::Choice("First".to_owned())));
        let mut toggle = ToggleInput::default();
        press(&mut toggle, "Space");
        assert_eq!(toggle.value("On"), Ok(Value::Bool(true)));
        let mut floor = NumberInput::new(1.0, f64::INFINITY);
        press(&mut floor, "0");
        assert_eq!(floor.value("Floor"), Err("Floor is at least 1".to_owned()));
        assert!(
            !select.key(Chord::plain(Key::Char('x'))),
            "not a select's key"
        );
    }
}
