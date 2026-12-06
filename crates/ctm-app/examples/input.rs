//! Input widgets in panes: a form, a text area, choices, a date picker
//! and a range picker.
//!
//! The form types as it is: Tab between fields, Space a toggle, ← → an
//! option, Ctrl+s submits, Esc cancels. The text area takes vim's keys
//! (`i` to type, Esc back, `/` a search). Choices: `j` / `k`, Space.
//! Dates: `h l j k` days and weeks, `H` / `L` months, `t` today, `i` to
//! type one; the range: Space its ends, `1` `7` `3` the last 24 hours,
//! 7 days, 30 days. `$mod+j k l ;` between panes; `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use ctm::Theme;
use ctm::widget::{Axis, Stack, WidgetPane};
use ctm_widgets::choice::{Choices, ChoicesWidget, Look, Pick};
use ctm_widgets::datepick::{DatePickerWidget, RangePickerWidget};
use ctm_widgets::form::{Field, Form, FormWidget};
use ctm_widgets::textarea::{TextArea, TextAreaWidget};
use support::{Demo, Registry};

/// An email has an `@`.
fn email(text: &str) -> Result<(), String> {
    if text.contains('@') {
        Ok(())
    } else {
        Err("an email has an @".to_owned())
    }
}

fn form() -> FormWidget {
    FormWidget::new(
        Form::new(vec![
            Field::text("name", "Name").required(),
            Field::text("email", "Email").checked(email),
            Field::number("age", "Age", 0.0, 150.0),
            Field::toggle("follow", "Follow", true),
            Field::select("level", "Alerts", ["all", "important", "none"]),
        ]),
        Theme::default(),
    )
}

fn notes() -> TextAreaWidget {
    TextAreaWidget::new(
        TextArea::new(
            "Port strike, Santos\n\
             \n\
             The union called the strike on November 20; the port authority \
             expects it to end by December 5. Shipping lines are rerouting to \
             Paranaguá and Itajaí.\n\
             \n\
             - follow Maersk's statements\n\
             - watch container volumes at Paranaguá",
        ),
        Theme::default(),
    )
}

fn choices() -> Stack {
    let theme = Theme::default();
    let mut sources = Choices::new(["Reuters", "AP", "Bloomberg", "Local press"], Pick::Many);
    sources.set_chosen(&["Reuters", "AP"]);
    let mut level = Choices::new(["error", "warn", "info"], Pick::One);
    level.set_chosen(&["warn"]);
    Stack::new(Axis::Down)
        .part(ChoicesWidget::new(sources, Look::Check, theme))
        .part(ChoicesWidget::new(level, Look::Radio, theme))
        .part(ChoicesWidget::new(
            Choices::single("Live updates", true),
            Look::Toggle,
            theme,
        ))
}

fn main() {
    let registry = Registry::new(vec![
        ("form", "Form", |_| {
            Box::new(WidgetPane::new("form", form()))
        }),
        ("notes", "Notes", |_| {
            Box::new(WidgetPane::new("notes", notes()))
        }),
        ("choices", "Choices", |_| {
            Box::new(WidgetPane::new("choices", choices()))
        }),
        ("date", "Date", |_| {
            Box::new(WidgetPane::new(
                "date",
                DatePickerWidget::today(Theme::default()),
            ))
        }),
        ("range", "Range", |_| {
            Box::new(WidgetPane::new(
                "range",
                RangePickerWidget::today(Theme::default()),
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "input: Tab fields · i types · Space chooses · hjkl days · Alt+j k l ; panes · :q",
    );
    demo.command("open form");
    demo.command("open notes");
    demo.command("split v");
    demo.command("open choices");
    demo.command("focus left");
    demo.command("split v");
    demo.command("open date");
    demo.command("open range");
    demo.command("focus up");
    demo.command("focus up");
    demo.run();
}
