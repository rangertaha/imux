//! A form: labelled fields, checked as they are submitted, Tab between
//! them, Submit and Cancel.
//!
//! [`Form`] is the model: its fields, each an input of [`crate::input`]
//! (a line of text, lines, a number, a toggle, one of some options, a
//! passphrase, a slider, a radio row, checkboxes, a day), the one the
//! cursor is on (the buttons after the fields), and each field's error after a submit. A field may be
//! required, a number held to a range (or held only one way), a text
//! checked by a function of the caller's, and say its own words when it
//! is wrong ([`Field::message`]); a lines field takes text of several
//! lines, Enter a new line in it. [`Form::submit`] answers the values by name, or puts
//! each field's error on it and the cursor on the first. [`FormView`]
//! draws it: labels lined up (`*` the required), the values, the errors
//! under their fields, the buttons. [`FormWidget`] is a pane part: it
//! types into the field (Space flips a toggle or checks a box, `←` `→`
//! change an option or move a slider, `PageUp` / `PageDown` step a day or a
//! slider), Tab / Shift+Tab or ↓ ↑ move, Enter goes on (on a button:
//! presses it), Ctrl+s submits, Esc cancels, and a click goes to a field
//! (and chooses the option, flips the toggle, sets the slider under it)
//! or presses a button ([`Form::click`], the buttons [`crate::button`]'s); its
//! answer is taken with [`FormWidget::take_answer`].
//!
//! ```
//! use imux_widgets::form::{Field, Form, Value};
//!
//! let mut form = Form::new(vec![
//!     Field::text("name", "Name").required(),
//!     Field::number("age", "Age", 0.0, 150.0),
//!     Field::toggle("follow", "Follow", true),
//! ]);
//! assert!(form.submit().is_err(), "a name is needed");
//! form.type_char('A');
//! form.next(true);
//! form.type_str("41");
//! let Ok(values) = form.submit() else { panic!() };
//! assert_eq!(values[1], ("age".to_owned(), Value::Number(41.0)));
//! ```

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;

pub use crate::input::{Check, LINES, Value};
use crate::input::{
    ChecksInput, DateInput, FieldInput, Input, LinesInput, NumberInput, PasswordInput, RadioInput,
    SelectInput, SliderInput, TextInput, ToggleInput,
};

/// One field: a name, a label, and its input ([`crate::input`]).
#[derive(Debug, Clone)]
pub struct Field {
    name: String,
    label: String,
    input: Input,
    required: bool,
    error: Option<String>,
    /// What it says when wrong, in place of its own words.
    message: Option<String>,
}

impl Field {
    /// A field of `input`, named and labelled.
    #[must_use]
    pub fn of(name: &str, label: &str, input: Input) -> Self {
        Self {
            name: name.to_owned(),
            label: label.to_owned(),
            input,
            required: false,
            error: None,
            message: None,
        }
    }

    /// A line of text.
    #[must_use]
    pub fn text(name: &str, label: &str) -> Self {
        Self::of(name, label, Input::Text(TextInput::new()))
    }

    /// Text of several lines ([`LINES`] drawn), Enter a new line.
    #[must_use]
    pub fn lines(name: &str, label: &str) -> Self {
        Self::of(name, label, Input::Lines(LinesInput::default()))
    }

    /// A number from `min` to `max` (infinite: held one way, or none).
    #[must_use]
    pub fn number(name: &str, label: &str, min: f64, max: f64) -> Self {
        Self::of(name, label, Input::Number(NumberInput::new(min, max)))
    }

    /// A toggle, on or off at first.
    #[must_use]
    pub fn toggle(name: &str, label: &str, on: bool) -> Self {
        Self::of(name, label, Input::Toggle(ToggleInput { on }))
    }

    /// One of `options`, the first at first.
    #[must_use]
    pub fn select<S: Into<String>>(
        name: &str,
        label: &str,
        options: impl IntoIterator<Item = S>,
    ) -> Self {
        Self::of(name, label, Input::Select(SelectInput::new(options)))
    }

    /// A passphrase, typed hidden (Ctrl+r shows it), of at least
    /// `least` characters.
    #[must_use]
    pub fn password(name: &str, label: &str, least: usize) -> Self {
        Self::of(
            name,
            label,
            Input::Password(PasswordInput::new().least(least)),
        )
    }

    /// A number from `min` to `max` by `step` on a slider, at `at`.
    #[must_use]
    pub fn slider(name: &str, label: &str, (min, max, step): (f64, f64, f64), at: f64) -> Self {
        Self::of(
            name,
            label,
            Input::Slider(SliderInput::new(min, max, step).at(at)),
        )
    }

    /// One of `options`, all shown in a row, the first at first.
    #[must_use]
    pub fn radio<S: Into<String>>(
        name: &str,
        label: &str,
        options: impl IntoIterator<Item = S>,
    ) -> Self {
        Self::of(name, label, Input::Radio(RadioInput::new(options)))
    }

    /// Any of `options`, checkboxes in a row, none checked at first:
    /// required, at least one.
    #[must_use]
    pub fn checks<S: Into<String>>(
        name: &str,
        label: &str,
        options: impl IntoIterator<Item = S>,
    ) -> Self {
        Self::of(name, label, Input::Checks(ChecksInput::new(options)))
    }

    /// A day, typed or stepped from `today` (days since 1970-01-01).
    #[must_use]
    pub fn date(name: &str, label: &str, today: i64) -> Self {
        Self::of(name, label, Input::Date(DateInput::new(today)))
    }

    /// Required: it may not be left empty.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// A line of text checked by `check` as it is submitted.
    #[must_use]
    pub fn checked(mut self, check: Check) -> Self {
        if let Input::Text(input) = self.input {
            self.input = Input::Text(input.checked(check));
        }
        self
    }

    /// Says `message` when it is wrong (empty and needed, out of range,
    /// not a number, failing its check), in place of its own words: a
    /// caller's, such as a form a plugin declared.
    #[must_use]
    pub fn message(mut self, message: &str) -> Self {
        self.message = Some(message.to_owned());
        self
    }

    /// `text` in it at first (a line, a number, lines, a day; a
    /// slider's number).
    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.input = match self.input {
            Input::Text(input) => Input::Text(input.with_text(text)),
            Input::Number(input) => Input::Number(input.with_text(text)),
            Input::Lines(_) => Input::Lines(LinesInput::new(text)),
            Input::Date(input) => Input::Date(input.with_text(text)),
            Input::Slider(input) => match text.trim().parse::<f64>() {
                Ok(at) => Input::Slider(input.at(at)),
                Err(_) => Input::Slider(input),
            },
            other => other,
        };
        self
    }

    /// A select or a radio row on option `option` at first, when it has
    /// it; checkboxes with it checked.
    #[must_use]
    pub fn with_option(mut self, option: &str) -> Self {
        self.input = match self.input {
            Input::Select(input) => Input::Select(input.with_option(option)),
            Input::Radio(input) => Input::Radio(input.with_option(option)),
            Input::Checks(input) => Input::Checks(input.with_checked([option])),
            other => other,
        };
        self
    }

    /// Its name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Its input.
    #[must_use]
    pub const fn input(&self) -> &Input {
        &self.input
    }

    /// How many lines it is drawn on.
    #[must_use]
    pub fn height(&self) -> u16 {
        self.input.height()
    }

    /// Its error, after a submit.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Its value, checked: when wrong, its message if it has one.
    fn value(&self) -> Result<Value, String> {
        let checked = if self.input.is_empty() {
            if self.required {
                Err(format!("{} is needed", self.label))
            } else {
                Ok(Value::Empty)
            }
        } else {
            self.input.value(&self.label)
        };
        checked.map_err(|why| self.message.clone().unwrap_or(why))
    }

    /// Takes `chord` into its input; an error said goes once it changes.
    fn key(&mut self, chord: Chord) -> bool {
        let took = self.input.key(chord);
        if took {
            self.error = None;
        }
        took
    }
}

/// What a form's buttons are.
const BUTTONS: [&str; 2] = ["Submit", "Cancel"];

/// A form: its fields, and the cursor on one of them or a button.
#[derive(Debug, Clone)]
pub struct Form {
    fields: Vec<Field>,
    on: usize,
}

impl Form {
    /// `fields`, the cursor on the first.
    #[must_use]
    pub const fn new(fields: Vec<Field>) -> Self {
        Self { fields, on: 0 }
    }

    /// Its fields.
    #[must_use]
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// Where the cursor is: a field, then Submit, then Cancel.
    #[must_use]
    pub const fn on(&self) -> usize {
        self.on
    }

    /// Whether the cursor is on button `n` (0 Submit, 1 Cancel).
    #[must_use]
    pub const fn on_button(&self, n: usize) -> bool {
        self.on == self.fields.len() + n
    }

    /// The cursor to stop `on`: a field, then Submit, then Cancel.
    pub fn go_to(&mut self, on: usize) {
        self.on = on.min(self.fields.len() + BUTTONS.len() - 1);
    }

    /// A click at `at`, in the cells `drawn` says (a [`FormView`]'s): the
    /// cursor to the field under it, or the button pressed.
    pub fn click(&mut self, drawn: &Drawn, at: Position) -> Option<Clicked> {
        if let Some(n) = drawn.buttons.at(at) {
            self.go_to(self.fields.len() + n);
            return Some(if n == 0 {
                Clicked::Submit
            } else {
                Clicked::Cancel
            });
        }
        let (field, _) = drawn.fields.iter().find(|(_, rect)| rect.contains(at))?;
        let field = *field;
        self.go_to(field);
        if let Some((_, area)) = drawn.inputs.iter().find(|(n, _)| *n == field)
            && area.contains(at)
            && let Some(clicked) = self.fields.get_mut(field)
            && clicked.input.click(at, *area)
        {
            clicked.error = None;
        }
        Some(Clicked::Field(field))
    }

    /// Tab / Shift+Tab: the next (or last) field or button, round.
    pub const fn next(&mut self, forward: bool) {
        let stops = self.fields.len() + BUTTONS.len();
        self.on = if forward {
            (self.on + 1) % stops
        } else {
            (self.on + stops - 1) % stops
        };
    }

    fn field(&mut self) -> Option<&mut Field> {
        self.fields.get_mut(self.on)
    }

    /// Takes `chord` into the field the cursor is on (a line's editing
    /// keys, a select's arrows): whether it took it.
    pub fn key(&mut self, chord: Chord) -> bool {
        self.field().is_some_and(|field| field.key(chord))
    }

    /// Types `c`: into a typed field (a line, a number, lines, a
    /// passphrase, a day); Space into any other (a toggle flipped, a box
    /// checked, the next option).
    pub fn type_char(&mut self, c: char) {
        if let Some(field) = self.field() {
            if field.input.typed() {
                let key = if c == ' ' { Key::Space } else { Key::Char(c) };
                field.key(Chord::plain(key));
            } else if c == ' ' {
                field.key(Chord::plain(Key::Space));
            }
        }
    }

    /// Enter in a lines field: a new line. Whether the cursor is on one
    /// (else Enter is the form's: the next field, a button).
    pub fn newline(&mut self) -> bool {
        match self.field() {
            Some(field) if matches!(field.input, Input::Lines(_)) => {
                field.key(Chord::plain(Key::Enter))
            }
            _ => false,
        }
    }

    /// Types `text`.
    pub fn type_str(&mut self, text: &str) {
        text.chars().for_each(|c| self.type_char(c));
    }

    /// Backspace in a text or number field.
    pub fn backspace(&mut self) {
        if let Some(field) = self.field()
            && field.input.typed()
        {
            field.key(Chord::plain(Key::Backspace));
        }
    }

    /// `←` / `→`: a field's cursor moved, a select's option changed, a
    /// toggle flipped.
    pub fn sideways(&mut self, right: bool) {
        let key = if right { Key::Right } else { Key::Left };
        if let Some(field) = self.field() {
            field.key(Chord::plain(key));
        }
    }

    /// Checks every field: their values by name, or each one's error put
    /// on it and the cursor on the first wrong, and the errors.
    ///
    /// # Errors
    ///
    /// Each wrong field's error, in order.
    pub fn submit(&mut self) -> Result<Vec<(String, Value)>, Vec<String>> {
        let mut values = Vec::new();
        let mut errors = Vec::new();
        let mut first = None;
        for (at, field) in self.fields.iter_mut().enumerate() {
            match field.value() {
                Ok(value) => {
                    field.error = None;
                    values.push((field.name.clone(), value));
                }
                Err(why) => {
                    first.get_or_insert(at);
                    errors.push(why.clone());
                    field.error = Some(why);
                }
            }
        }
        match first {
            Some(at) => {
                self.on = at;
                Err(errors)
            }
            None => Ok(values),
        }
    }
}

/// What a click on a form came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clicked {
    /// The cursor to this field.
    Field(usize),
    /// Submit pressed.
    Submit,
    /// Cancel pressed.
    Cancel,
}

/// Where a [`FormView`] drew a form's parts: what a click is read in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drawn {
    /// Where the typed field's cursor is.
    pub cursor: Option<Position>,
    /// Each field's lines, label to value.
    pub fields: Vec<(usize, Rect)>,
    /// Each field's input: the cells a click is handed to it in.
    pub inputs: Vec<(usize, Rect)>,
    /// The buttons.
    pub buttons: crate::button::Hits,
}

impl Drawn {
    /// Read from `origin`: what was drawn on the screen, in its widget's
    /// own cells (`origin` its top-left, 0, 0).
    #[must_use]
    pub fn relative_to(&self, origin: Position) -> Self {
        let back = |rect: &Rect| {
            Rect::new(
                rect.x.saturating_sub(origin.x),
                rect.y.saturating_sub(origin.y),
                rect.width,
                rect.height,
            )
        };
        Self {
            cursor: self.cursor,
            fields: self
                .fields
                .iter()
                .map(|(n, rect)| (*n, back(rect)))
                .collect(),
            inputs: self
                .inputs
                .iter()
                .map(|(n, rect)| (*n, back(rect)))
                .collect(),
            buttons: self.buttons.relative_to(origin),
        }
    }
}

/// Draws a [`Form`]: each field's input on its lines (and its error's
/// under it), the labels lined up, the buttons last.
pub struct FormView<'a> {
    form: &'a Form,
    theme: &'a Theme,
    focused: bool,
}

impl<'a> FormView<'a> {
    /// `form` in `theme`.
    #[must_use]
    pub const fn new(form: &'a Form, theme: &'a Theme) -> Self {
        Self {
            form,
            theme,
            focused: false,
        }
    }

    /// Focused: the cursor's field and its cursor shown.
    #[must_use]
    pub const fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Draws it in `area`, and gives where a typed field's cursor is.
    pub fn draw(self, area: Rect, buf: &mut Buffer) -> Option<Position> {
        self.drawn(area, buf).cursor
    }

    /// Draws it in `area`: where its fields and buttons went, and the
    /// typed field's cursor.
    pub fn drawn(self, area: Rect, buf: &mut Buffer) -> Drawn {
        let theme = self.theme;
        let labels = self
            .form
            .fields
            .iter()
            .map(|field| field.label.width() + 2)
            .max()
            .unwrap_or(0);
        let value_x = area.x + u16::try_from(labels + 1).unwrap_or(0);
        let room = area.right().saturating_sub(value_x);
        let mut drawn = Drawn::default();
        let mut y = area.y;
        for (at, field) in self.form.fields.iter().enumerate() {
            if y >= area.bottom() {
                return drawn;
            }
            let here = self.focused && at == self.form.on;
            let label = if field.required {
                format!("{}*", field.label)
            } else {
                field.label.clone()
            };
            let label_style = if here {
                Theme::coloured(theme.focused).add_modifier(Modifier::BOLD)
            } else {
                theme.dim()
            };
            crate::put_in(buf, area, (area.x, y), &label, labels, label_style);
            let lines = field.height().min(area.bottom() - y);
            let input = Rect::new(value_x, y, room, lines);
            let shown = field.input.draw(input, theme, here, buf);
            drawn.inputs.push((at, input));
            if here {
                drawn.cursor = shown;
            }
            drawn
                .fields
                .push((at, Rect::new(area.x, y, area.width, lines)));
            y += lines;
            if let Some(error) = &field.error
                && y < area.bottom()
            {
                buf.set_stringn(
                    value_x,
                    y,
                    error,
                    usize::from(room),
                    Theme::coloured(theme.danger),
                );
                y += 1;
            }
        }
        // The buttons, a blank line after the fields.
        let chosen = (0..BUTTONS.len()).find(|n| self.focused && self.form.on_button(*n));
        drawn.buttons = crate::button::Buttons::new(&BUTTONS)
            .chosen(chosen)
            .styles(Theme::coloured(theme.focused), theme.plain())
            .draw(buf, area, value_x, y + 1);
        drawn
    }

    /// How many lines it takes: each field's and its error's, a blank,
    /// the buttons.
    #[must_use]
    pub fn height(form: &Form) -> u16 {
        let errors = form
            .fields
            .iter()
            .filter(|field| field.error.is_some())
            .count();
        let lines: usize = form
            .fields
            .iter()
            .map(|field| usize::from(field.height()))
            .sum();
        u16::try_from(lines + errors + 2).unwrap_or(u16::MAX)
    }
}

/// What a form was answered.
#[derive(Debug, Clone, PartialEq)]
pub enum FormAnswer {
    /// Submitted: its values by name.
    Submitted(Vec<(String, Value)>),
    /// Cancelled.
    Cancelled,
}

/// A form as a part of a pane, with its keys: always typing.
pub struct FormWidget<A: i3tui_tiles::App = i3tui_tiles::NoApp> {
    form: Form,
    theme: Theme,
    at: Option<Position>,
    /// Where it was last drawn, in its own cells: what a click reads.
    drawn: Drawn,
    answer: Option<FormAnswer>,
    actions: std::rc::Rc<i3tui_tiles::actions::Actions<Self, A>>,
}

impl<A: i3tui_tiles::App> FormWidget<A> {
    /// `form` in `theme`.
    #[must_use]
    pub fn new(form: Form, theme: Theme) -> Self {
        Self {
            form,
            theme,
            at: None,
            drawn: Drawn::default(),
            answer: None,
            actions: std::rc::Rc::new(Self::actions()),
        }
    }

    /// Its form.
    #[must_use]
    pub const fn form(&self) -> &Form {
        &self.form
    }

    /// Its answer, once submitted or cancelled: taken.
    pub const fn take_answer(&mut self) -> Option<FormAnswer> {
        self.answer.take()
    }

    fn actions() -> i3tui_tiles::actions::Actions<Self, A> {
        use i3tui_tiles::Bind;
        i3tui_tiles::actions::Actions::new("form")
            .mode(i3tui_tiles::ModeMap::new("form", "FORM").text())
            .bind_all(
                [
                    Bind::act("Tab", "next", "the next field"),
                    Bind::act("Down", "next", "the next field"),
                    Bind::act("Shift+Tab", "previous", "the field before"),
                    Bind::act("Up", "previous", "the field before"),
                    Bind::act("Left", "left", "left; the option before"),
                    Bind::act("Right", "right", "right; the next option"),
                    Bind::act("Backspace", "backspace", "delete before the cursor"),
                    Bind::act("Home", "key Home", "the start; a slider's least"),
                    Bind::act("End", "key End", "the end; a slider's most"),
                    Bind::act("PageUp", "key PageUp", "a day on; a slider ten steps"),
                    Bind::act("PageDown", "key PageDown", "a day back; a slider ten steps"),
                    Bind::act("Shift+PageUp", "key Shift+PageUp", "a month on"),
                    Bind::act("Shift+PageDown", "key Shift+PageDown", "a month back"),
                    Bind::act("Enter", "enter", "the next field; a button pressed"),
                    Bind::act("Ctrl+s", "submit", "submit it"),
                    Bind::act("Esc", "cancel", "cancel it"),
                ],
                Self::key,
            )
    }

    fn key(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        let form = &mut self.form;
        match act.action.as_str() {
            "type" => {
                if let Some(c) = act.text {
                    form.type_char(c);
                }
            }
            "next" => form.next(true),
            "previous" => form.next(false),
            "left" | "right" => form.sideways(act.action == "right"),
            "backspace" => form.backspace(),
            key if key.starts_with("key ") => {
                if let Ok(chord) = key["key ".len()..].parse::<Chord>() {
                    form.key(chord);
                }
            }
            "enter" if form.newline() => {}
            "enter" if form.on_button(1) => {
                self.answer = Some(FormAnswer::Cancelled);
                pane.say("cancelled");
            }
            "enter" if !form.on_button(0) => form.next(true),
            "cancel" => {
                self.answer = Some(FormAnswer::Cancelled);
                pane.say("cancelled");
            }
            _ => match form.submit() {
                Ok(values) => {
                    pane.say(format!("submitted {} fields", values.len()));
                    self.answer = Some(FormAnswer::Submitted(values));
                }
                Err(errors) => pane.say(errors.join(" · ")),
            },
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl<A: i3tui_tiles::App> i3tui_tiles::widget::Widget<A> for FormWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &i3tui_tiles::PaneView<'_>) {
        let drawn = FormView::new(&self.form, &self.theme)
            .focused(view.focused)
            .drawn(area, buf);
        self.at = drawn.cursor;
        self.drawn = drawn.relative_to(Position::new(area.x, area.y));
    }

    /// A click on a field puts the cursor there; on a button presses it.
    fn click(
        &mut self,
        at: Position,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        match self.form.click(&self.drawn, at) {
            Some(Clicked::Field(_)) => i3tui_tiles::Outcome::Handled,
            Some(Clicked::Submit) => self.key(&i3tui_tiles::Act::named("submit"), pane),
            Some(Clicked::Cancel) => self.key(&i3tui_tiles::Act::named("cancel"), pane),
            None => i3tui_tiles::Outcome::Ignored,
        }
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(FormView::height(&self.form))
    }

    fn keymaps(&self) -> i3tui_tiles::Keymaps {
        self.actions.keymaps()
    }

    fn act(
        &mut self,
        act: &i3tui_tiles::Act,
        pane: &mut i3tui_tiles::PaneCtx<'_>,
    ) -> i3tui_tiles::Outcome<A> {
        if act.action == "type" {
            return self.key(act, pane);
        }
        let actions = std::rc::Rc::clone(&self.actions);
        actions.run(self, act, pane)
    }

    fn cursor(&self) -> Option<Position> {
        self.at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn email(text: &str) -> Result<(), String> {
        if text.contains('@') {
            Ok(())
        } else {
            Err("an email has an @".to_owned())
        }
    }

    fn sample() -> Form {
        Form::new(vec![
            Field::text("name", "Name").required(),
            Field::text("email", "Email").checked(email),
            Field::number("age", "Age", 0.0, 150.0),
            Field::toggle("follow", "Follow", false),
            Field::select("level", "Level", ["info", "warn"]),
        ])
    }

    #[test]
    fn a_submit_says_each_wrong_field_and_goes_to_the_first() {
        let mut form = sample();
        form.next(true);
        form.type_str("nobody");
        form.next(true);
        form.type_str("200");
        let Err(errors) = form.submit() else {
            panic!("three wrong");
        };
        assert_eq!(
            errors,
            [
                "Name is needed",
                "an email has an @",
                "Age is from 0 to 150"
            ]
        );
        assert_eq!(form.on(), 0, "the cursor on the first wrong");
        assert_eq!(form.fields()[1].error(), Some("an email has an @"));
    }

    #[test]
    fn a_right_form_answers_its_values_by_name() {
        let mut form = sample();
        form.type_str("Ada");
        form.next(true);
        form.next(true);
        form.next(true);
        form.type_char(' ');
        form.next(true);
        form.sideways(true);
        assert_eq!(
            form.submit(),
            Ok(vec![
                ("name".to_owned(), Value::Text("Ada".to_owned())),
                ("email".to_owned(), Value::Empty),
                ("age".to_owned(), Value::Empty),
                ("follow".to_owned(), Value::Bool(true)),
                ("level".to_owned(), Value::Choice("warn".to_owned())),
            ])
        );
        form.next(true);
        form.next(true);
        assert!(form.on_button(1), "round past the fields: Submit, Cancel");
    }

    #[test]
    fn labels_line_up_errors_show_under_and_the_cursor_is_found() {
        let theme = Theme::default();
        let mut form = sample();
        let _ = form.submit();
        let area = Rect::new(0, 0, 32, 10);
        let mut buf = Buffer::empty(area);
        let cursor = FormView::new(&form, &theme)
            .focused(true)
            .draw(area, &mut buf);
        let row = |y: u16| -> String { (0..32).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(row(0).starts_with("Name*   "), "{:?}", row(0));
        assert!(row(1).contains("Name is needed"), "{:?}", row(1));
        assert!(row(2).starts_with("Email   "), "{:?}", row(2));
        assert_eq!(cursor, Some(Position::new(9, 0)), "after the widest label");
        assert_eq!(FormView::height(&form), 8);
    }

    #[test]
    fn a_field_says_its_own_words_a_lines_field_takes_new_lines_and_a_select_starts_where_told() {
        let mut form = Form::new(vec![
            Field::number("qty", "Qty", 0.0, 9.0)
                .required()
                .message("Invalid number must be between 0-9"),
            Field::select("side", "Side", ["First", "Second", "Third"]).with_option("Second"),
            Field::lines("note", "Note"),
            Field::number("floor", "Floor", 1.0, f64::INFINITY),
        ]);
        form.type_str("12");
        let Err(errors) = form.submit() else {
            panic!("12 is out of range");
        };
        assert_eq!(errors, ["Invalid number must be between 0-9"]);
        form.backspace();
        form.next(true);
        form.next(true);
        form.type_str("hi");
        assert!(form.newline(), "a new line in a lines field");
        form.type_str("to");
        form.next(true);
        assert!(!form.newline(), "Enter is the form's elsewhere");
        form.type_str("0");
        assert_eq!(
            form.submit().err(),
            Some(vec!["Floor is at least 1".to_owned()])
        );
        form.backspace();
        assert_eq!(
            form.submit(),
            Ok(vec![
                ("qty".to_owned(), Value::Number(1.0)),
                ("side".to_owned(), Value::Choice("Second".to_owned())),
                ("note".to_owned(), Value::Text("hi\nto".to_owned())),
                ("floor".to_owned(), Value::Empty),
            ])
        );
        // The lines field drawn on its three lines, the cursor on its second.
        let theme = Theme::default();
        let area = Rect::new(0, 0, 30, 10);
        let mut buf = Buffer::empty(area);
        form.next(false);
        let cursor = FormView::new(&form, &theme)
            .focused(true)
            .draw(area, &mut buf);
        let row = |y: u16| -> String { (0..30).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(
            row(2).contains("hi") && row(3).contains("to"),
            "{:?} {:?}",
            row(2),
            row(3)
        );
        assert_eq!(cursor.map(|at| at.y), Some(3));
        assert_eq!(FormView::height(&form), 8);
    }

    #[test]
    fn a_click_goes_to_a_field_or_presses_a_button() {
        let theme = Theme::default();
        let area = Rect::new(2, 1, 40, 12);
        let mut buf = Buffer::empty(Rect::new(0, 0, 50, 14));
        let mut form = sample();
        let drawn = FormView::new(&form, &theme)
            .focused(true)
            .drawn(area, &mut buf)
            .relative_to(Position::new(area.x, area.y));
        // The third field's line, from the form's own top-left.
        assert_eq!(
            form.click(&drawn, Position::new(1, 2)),
            Some(Clicked::Field(2))
        );
        assert_eq!(form.on(), 2);
        let Some(submit) = drawn.buttons.rect(0) else {
            panic!("the buttons drawn");
        };
        assert_eq!(
            form.click(&drawn, Position::new(submit.x, submit.y)),
            Some(Clicked::Submit)
        );
        assert!(form.on_button(0));
        let Some(cancel) = drawn.buttons.rect(1) else {
            panic!("Cancel drawn");
        };
        assert_eq!(
            form.click(&drawn, Position::new(cancel.right() - 1, cancel.y)),
            Some(Clicked::Cancel)
        );
        assert_eq!(form.click(&drawn, Position::new(39, 11)), None);
    }

    #[test]
    fn the_other_inputs_take_space_clicks_and_page_keys_in_a_form() {
        let today = i3tui_tiles::time::days_from_civil(2026, 12, 13);
        let mut form = Form::new(vec![
            Field::password("pass", "Passphrase", 2),
            Field::slider("vol", "Volume", (0.0, 10.0, 1.0), 5.0),
            Field::radio("size", "Size", ["S", "M", "L"]).with_option("M"),
            Field::checks("by", "By", ["Email", "SMS"]).required(),
            Field::date("due", "Due", today),
        ]);
        form.type_str("a b");
        form.next(true);
        form.sideways(true);
        form.key(Chord::plain(Key::End));
        form.next(true);
        form.sideways(false);
        form.next(true);
        assert!(form.submit().is_err(), "a box checked is needed");
        form.go_to(3);
        form.type_char(' ');
        form.go_to(4);
        form.key(Chord::plain(Key::PageUp));
        let Ok(values) = form.submit() else {
            panic!("all good");
        };
        assert_eq!(
            values
                .iter()
                .map(|(_, value)| value.to_json())
                .collect::<Vec<_>>(),
            [
                serde_json::json!("a b"),
                serde_json::json!(10.0),
                serde_json::json!("S"),
                serde_json::json!(["Email"]),
                serde_json::json!("2026-12-14"),
            ]
        );
        // A click lands in the input: a radio option chosen, a box checked.
        let theme = Theme::default();
        let area = Rect::new(0, 0, 50, 12);
        let mut buf = Buffer::empty(area);
        let drawn = FormView::new(&form, &theme).drawn(area, &mut buf);
        let Some((_, size)) = drawn.inputs.iter().find(|(n, _)| *n == 2) else {
            panic!("the radio row drawn");
        };
        // "( ) S  ( ) M  (•) L": L from 14.
        form.click(&drawn, Position::new(size.x + 15, size.y));
        let Some((_, by)) = drawn.inputs.iter().find(|(n, _)| *n == 3) else {
            panic!("the boxes drawn");
        };
        form.click(&drawn, Position::new(by.x + 12, by.y));
        let Ok(values) = form.submit() else {
            panic!("still good");
        };
        assert_eq!(values[2].1, Value::Choice("L".to_owned()));
        assert_eq!(
            values[3].1,
            Value::Choices(vec!["Email".to_owned(), "SMS".to_owned()])
        );
    }

    #[test]
    fn every_key_does_something() {
        let actions = FormWidget::<i3tui_tiles::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
