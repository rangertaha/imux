//! A form: labelled fields, checked as they are submitted, Tab between
//! them, Submit and Cancel.
//!
//! [`Form`] is the model: its fields (text, a number, a toggle, one of
//! some options), the one the cursor is on (the buttons after the
//! fields), and each field's error after a submit. A field may be
//! required, a number held to a range, a text checked by a function of
//! the caller's. [`Form::submit`] answers the values by name, or puts
//! each field's error on it and the cursor on the first. [`FormView`]
//! draws it: labels lined up (`*` the required), the values, the errors
//! under their fields, the buttons. [`FormWidget`] is a pane part: it
//! types into the field (Space flips a toggle, `←` `→` change an option),
//! Tab / Shift+Tab or ↓ ↑ move, Enter goes on (on a button: presses it),
//! Ctrl+s submits, Esc cancels; its answer is taken with
//! [`FormWidget::take_answer`].
//!
//! ```
//! use ctm_widgets::form::{Field, Form, Value};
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

use ctm::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;

use crate::choice::Look;

/// A check of a text field's value: why it is wrong, or nothing.
pub type Check = fn(&str) -> Result<(), String>;

/// What a field holds.
#[derive(Debug, Clone)]
pub enum Kind {
    /// Text, checked by a function if given.
    Text(Option<Check>),
    /// A number from `min` to `max`.
    Number(f64, f64),
    /// On or off.
    Toggle,
    /// One of these options.
    Select(Vec<String>),
}

/// A field's value, as submitted.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A text field's.
    Text(String),
    /// A number field's; none when left empty.
    Number(f64),
    /// A toggle's.
    Bool(bool),
    /// A select's option.
    Choice(String),
    /// A field left empty (not required).
    Empty,
}

/// One field.
#[derive(Debug, Clone)]
pub struct Field {
    name: String,
    label: String,
    kind: Kind,
    required: bool,
    /// A text or number field's text.
    text: Vec<char>,
    cursor: usize,
    /// A toggle's state, or a select's option.
    on: bool,
    option: usize,
    error: Option<String>,
}

impl Field {
    fn new(name: &str, label: &str, kind: Kind) -> Self {
        Self {
            name: name.to_owned(),
            label: label.to_owned(),
            kind,
            required: false,
            text: Vec::new(),
            cursor: 0,
            on: false,
            option: 0,
            error: None,
        }
    }

    /// A text field.
    #[must_use]
    pub fn text(name: &str, label: &str) -> Self {
        Self::new(name, label, Kind::Text(None))
    }

    /// A number field, from `min` to `max`.
    #[must_use]
    pub fn number(name: &str, label: &str, min: f64, max: f64) -> Self {
        Self::new(name, label, Kind::Number(min, max))
    }

    /// A toggle, on or off at first.
    #[must_use]
    pub fn toggle(name: &str, label: &str, on: bool) -> Self {
        let mut field = Self::new(name, label, Kind::Toggle);
        field.on = on;
        field
    }

    /// One of `options`, the first at first.
    #[must_use]
    pub fn select<S: Into<String>>(
        name: &str,
        label: &str,
        options: impl IntoIterator<Item = S>,
    ) -> Self {
        Self::new(
            name,
            label,
            Kind::Select(options.into_iter().map(Into::into).collect()),
        )
    }

    /// Required: it may not be left empty.
    #[must_use]
    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    /// A text field checked by `check` as it is submitted.
    #[must_use]
    pub fn checked(mut self, check: Check) -> Self {
        if let Kind::Text(_) = self.kind {
            self.kind = Kind::Text(Some(check));
        }
        self
    }

    /// `text` in it at first.
    #[must_use]
    pub fn with_text(mut self, text: &str) -> Self {
        self.text = text.chars().collect();
        self.cursor = self.text.len();
        self
    }

    /// Its error, after a submit.
    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether it takes typing (text and numbers).
    const fn typed(&self) -> bool {
        matches!(self.kind, Kind::Text(_) | Kind::Number(..))
    }

    /// Its value shown: its text, a toggle's mark, `‹ option ›`.
    fn shown(&self, ascii: bool) -> String {
        match &self.kind {
            Kind::Text(_) | Kind::Number(..) => self.text.iter().collect(),
            Kind::Toggle => Look::Toggle.mark(self.on, ascii).to_owned(),
            Kind::Select(options) => format!(
                "‹ {} ›",
                options.get(self.option).map_or("", String::as_str)
            ),
        }
    }

    /// Its value, checked.
    fn value(&self) -> Result<Value, String> {
        let text: String = self.text.iter().collect();
        let text = text.trim();
        let empty = match self.kind {
            Kind::Text(_) | Kind::Number(..) => text.is_empty(),
            Kind::Toggle | Kind::Select(_) => false,
        };
        if empty {
            return if self.required {
                Err(format!("{} is needed", self.label))
            } else {
                Ok(Value::Empty)
            };
        }
        match &self.kind {
            Kind::Text(check) => {
                if let Some(check) = check {
                    check(text)?;
                }
                Ok(Value::Text(text.to_owned()))
            }
            Kind::Number(min, max) => match text.parse::<f64>() {
                Ok(number) if (*min..=*max).contains(&number) => Ok(Value::Number(number)),
                Ok(_) => Err(format!("{} is from {min} to {max}", self.label)),
                Err(_) => Err(format!("{} is a number", self.label)),
            },
            Kind::Toggle => Ok(Value::Bool(self.on)),
            Kind::Select(options) => Ok(Value::Choice(
                options.get(self.option).cloned().unwrap_or_default(),
            )),
        }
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

    /// Types `c`: into a text or number field; Space flips a toggle.
    pub fn type_char(&mut self, c: char) {
        let Some(field) = self.field() else {
            return;
        };
        if field.typed() {
            field.text.insert(field.cursor, c);
            field.cursor += 1;
            field.error = None;
        } else if c == ' ' && matches!(field.kind, Kind::Toggle) {
            field.on = !field.on;
        }
    }

    /// Types `text`.
    pub fn type_str(&mut self, text: &str) {
        text.chars().for_each(|c| self.type_char(c));
    }

    /// Backspace in a text or number field.
    pub fn backspace(&mut self) {
        if let Some(field) = self.field()
            && field.typed()
            && field.cursor > 0
        {
            field.cursor -= 1;
            field.text.remove(field.cursor);
            field.error = None;
        }
    }

    /// `←` / `→`: a field's cursor moved, a select's option changed, a
    /// toggle flipped.
    pub fn sideways(&mut self, right: bool) {
        let Some(field) = self.field() else {
            return;
        };
        match &field.kind {
            Kind::Text(_) | Kind::Number(..) => {
                field.cursor = if right {
                    (field.cursor + 1).min(field.text.len())
                } else {
                    field.cursor.saturating_sub(1)
                };
            }
            Kind::Toggle => field.on = right,
            Kind::Select(options) => {
                let count = options.len().max(1);
                field.option = if right {
                    (field.option + 1) % count
                } else {
                    (field.option + count - 1) % count
                };
            }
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

/// Draws a [`Form`]: a field a line (and its error's under it), the
/// labels lined up, the buttons last.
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
        let theme = self.theme;
        let ascii = theme.glyphs.cursor.is_ascii();
        let labels = self
            .form
            .fields
            .iter()
            .map(|field| field.label.width() + 2)
            .max()
            .unwrap_or(0);
        let value_x = area.x + u16::try_from(labels + 1).unwrap_or(0);
        let room = usize::from(area.right().saturating_sub(value_x));
        let mut cursor = None;
        let mut y = area.y;
        for (at, field) in self.form.fields.iter().enumerate() {
            if y >= area.bottom() {
                return cursor;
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
            buf.set_stringn(area.x, y, label, labels, label_style);
            let value_style = if field.typed() {
                theme.plain().add_modifier(Modifier::UNDERLINED)
            } else if here {
                Theme::coloured(theme.focused)
            } else {
                theme.plain()
            };
            if field.typed() {
                buf.set_stringn(value_x, y, " ".repeat(room), room, value_style);
            }
            // A long text shows its end, the cursor in sight.
            let shown = field.shown(ascii);
            let before: String = field.text[..field.cursor.min(field.text.len())]
                .iter()
                .collect();
            let skip = before.width().saturating_sub(room.saturating_sub(1));
            let visible: String = shown.chars().skip(skip).collect();
            buf.set_stringn(value_x, y, &visible, room, value_style);
            if here && field.typed() {
                let x = before.width() - skip;
                cursor = Some(Position::new(value_x + u16::try_from(x).unwrap_or(0), y));
            }
            y += 1;
            if let Some(error) = &field.error
                && y < area.bottom()
            {
                buf.set_stringn(value_x, y, error, room, Theme::coloured(theme.danger));
                y += 1;
            }
        }
        // The buttons, a blank line after the fields.
        let y = y + 1;
        if y < area.bottom() {
            let mut x = value_x;
            for (n, label) in BUTTONS.iter().enumerate() {
                let text = format!("[ {label} ]");
                let style = if self.focused && self.form.on_button(n) {
                    Theme::coloured(theme.focused).add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    theme.plain()
                };
                buf.set_stringn(
                    x,
                    y,
                    &text,
                    usize::from(area.right().saturating_sub(x)),
                    style,
                );
                x += u16::try_from(text.width() + 1).unwrap_or(0);
            }
        }
        cursor
    }

    /// How many lines it takes: a field and its error each, a blank, the
    /// buttons.
    #[must_use]
    pub fn height(form: &Form) -> u16 {
        let errors = form
            .fields
            .iter()
            .filter(|field| field.error.is_some())
            .count();
        u16::try_from(form.fields.len() + errors + 2).unwrap_or(u16::MAX)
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
pub struct FormWidget<A: ctm::App = ctm::NoApp> {
    form: Form,
    theme: Theme,
    at: Option<Position>,
    answer: Option<FormAnswer>,
    actions: std::rc::Rc<ctm::actions::Actions<Self, A>>,
}

impl<A: ctm::App> FormWidget<A> {
    /// `form` in `theme`.
    #[must_use]
    pub fn new(form: Form, theme: Theme) -> Self {
        Self {
            form,
            theme,
            at: None,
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

    fn actions() -> ctm::actions::Actions<Self, A> {
        use ctm::Bind;
        ctm::actions::Actions::new("form")
            .mode(ctm::ModeMap::new("form", "FORM").text())
            .bind_all(
                [
                    Bind::act("Tab", "next", "the next field"),
                    Bind::act("Down", "next", "the next field"),
                    Bind::act("Shift+Tab", "previous", "the field before"),
                    Bind::act("Up", "previous", "the field before"),
                    Bind::act("Left", "left", "left; the option before"),
                    Bind::act("Right", "right", "right; the next option"),
                    Bind::act("Backspace", "backspace", "delete before the cursor"),
                    Bind::act("Enter", "enter", "the next field; a button pressed"),
                    Bind::act("Ctrl+s", "submit", "submit it"),
                    Bind::act("Esc", "cancel", "cancel it"),
                ],
                Self::key,
            )
    }

    fn key(&mut self, act: &ctm::Act, pane: &mut ctm::PaneCtx<'_>) -> ctm::Outcome<A> {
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
        ctm::Outcome::Handled
    }
}

impl<A: ctm::App> ctm::widget::Widget<A> for FormWidget<A> {
    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &ctm::PaneView<'_>) {
        self.at = FormView::new(&self.form, &self.theme)
            .focused(view.focused)
            .draw(area, buf);
    }

    fn height(&self, _width: u16) -> Option<u16> {
        Some(FormView::height(&self.form))
    }

    fn keymaps(&self) -> ctm::Keymaps {
        self.actions.keymaps()
    }

    fn act(&mut self, act: &ctm::Act, pane: &mut ctm::PaneCtx<'_>) -> ctm::Outcome<A> {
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
    fn every_key_does_something() {
        let actions = FormWidget::<ctm::NoApp>::actions();
        assert_eq!(actions.unhandled(), Vec::<String>::new());
    }
}
