//! Tutorial, step 3: a pane with keys of its own: a counter.
//!
//! In the counter, `k` counts up, `j` down (`5k` five up), `r` resets;
//! `?` lists the keys. `$mod+h j k l` moves the focus; `:q` quits.
//!
//! `docs/ui-tutorial.rst` walks through it, a step a file.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::borrow::Cow;
use std::time::Instant;

use ctm::{
    Act, Bind, Component, Components, Config, Effect, Keymaps, Manager, ModeMap, Outcome, PaneCtx,
    PaneView,
};
use ctm_app::{Application, Flow};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

// [tutorial:component]
/// What a pane shows: lines of text under a title.
struct Text {
    title: &'static str,
    lines: &'static [&'static str],
}

impl Component for Text {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let room = usize::from(area.width.saturating_sub(1));
        for (y, line) in (area.y..area.bottom()).zip(self.lines) {
            buf.set_stringn(area.x + 1, y, line, room, Style::default());
        }
        // `pane` says how it is shown: here, whether it has the focus.
        if pane.focused && area.height > 1 {
            buf.set_stringn(
                area.x + 1,
                area.bottom() - 1,
                "(focused)",
                room,
                Style::default(),
            );
        }
    }
}
// [/tutorial:component]

// [tutorial:counter]
/// A number the person changes by keys.
#[derive(Default)]
struct Counter {
    count: i64,
}

impl Component for Counter {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("counter")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        let room = usize::from(area.width.saturating_sub(1));
        let line = format!("count: {}", self.count);
        buf.set_stringn(area.x + 1, area.y, line, room, Style::default());
    }

    /// Its keys, by mode: each key names an action, said in the help.
    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "counter".to_owned(),
            // `counts()`: a number typed first comes with the action.
            modes: vec![ModeMap::new("normal", "NORMAL").counts().binds([
                Bind::act("k", "up", "count up"),
                Bind::act("j", "down", "count down"),
                Bind::act("r", "reset", "back to zero"),
            ])],
        }
    }

    /// A key's action, with the count typed before it (`5k`).
    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        let by = i64::try_from(act.times()).unwrap_or(1);
        match act.action.as_str() {
            "up" => self.count += by,
            "down" => self.count -= by,
            "reset" => {
                self.count = 0;
                pane.say("reset");
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }
}
// [/tutorial:counter]

// [tutorial:components]
/// The components the application can open, by name.
struct Parts;

/// Each component: its name, its title, what it shows.
const PARTS: [(&str, &str, &[&str]); 2] = [
    ("hello", "Hello", &["Hello from a pane."]),
    (
        "notes",
        "Notes",
        &["A second component.", "$mod+h j k l moves the focus."],
    ),
];

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        let mut names = PARTS.map(|(name, ..)| name.to_owned()).to_vec();
        names.push("counter".to_owned());
        names
    }

    fn default_name(&self) -> String {
        "hello".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        if name == "counter" {
            return Some("Counter".to_owned());
        }
        PARTS
            .iter()
            .find(|(part, ..)| *part == name)
            .map(|(_, title, _)| (*title).to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        _saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        if name == "counter" {
            return Some(Box::new(Counter::default()));
        }
        let (_, title, lines) = PARTS.into_iter().find(|p| p.0 == name)?;
        Some(Box::new(Text { title, lines }))
    }
}
// [/tutorial:components]

// [tutorial:application]
/// The application: the manager it holds, and whether it is ending.
struct Tutorial {
    manager: Manager,
    exiting: bool,
}

impl Application for Tutorial {
    type App = ctm::NoApp;

    fn manager(&mut self) -> &mut Manager {
        &mut self.manager
    }

    /// Every key, click and resize goes to the manager; what it asks of
    /// the application comes back as effects.
    fn event(&mut self, event: ctm::Event, _now: Instant) -> Flow {
        for effect in self.manager.update(event) {
            if matches!(effect, Effect::Exit) {
                self.exiting = true;
            }
        }
        if self.exiting {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }

    fn exiting(&self) -> bool {
        self.exiting
    }

    fn exit(&mut self) {
        self.exiting = true;
    }
}
// [/tutorial:application]

// [tutorial:main]
fn main() {
    let mut app = Tutorial {
        manager: Manager::new(Config::default(), Box::new(Parts)),
        exiting: false,
    };
    // The counter opens last, so it has the focus.
    for command in ["open notes", "open counter"] {
        let _ = app.manager.command(command);
    }
    if let Err(why) = ctm_app::run(&mut app) {
        eprintln!("{why:?}");
    }
}
// [/tutorial:main]
