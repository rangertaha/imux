//! Tutorial, step 1: an application whose one pane draws a line of text.
//!
//! `:q` quits.
//!
//! `docs/ui-tutorial.rst` walks through it, a step a file.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::borrow::Cow;
use std::time::Instant;

use ctm::{Component, Components, Config, Effect, Manager, PaneView};
use ctm_app::{Application, Flow};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

// [tutorial:component]
/// What a pane shows: a greeting.
struct Hello;

impl Component for Hello {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("hello")
    }

    /// `area` is the inside of the pane: its border is ctm's to draw.
    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        let room = usize::from(area.width.saturating_sub(1));
        buf.set_stringn(
            area.x + 1,
            area.y,
            "Hello from a pane.",
            room,
            Style::default(),
        );
    }
}
// [/tutorial:component]

// [tutorial:components]
/// The components the application can open, by name.
struct Parts;

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec!["hello".to_owned()]
    }

    fn default_name(&self) -> String {
        "hello".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        (name == "hello").then(|| "Hello".to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        _saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        match name {
            "hello" => Some(Box::new(Hello)),
            _ => None,
        }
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
    // The first pane: what `:open hello` would open.
    let _ = app.manager.command("open hello");
    if let Err(why) = ctm_app::run(&mut app) {
        eprintln!("{why:?}");
    }
}
// [/tutorial:main]
