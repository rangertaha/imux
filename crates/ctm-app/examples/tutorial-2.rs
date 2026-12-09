//! Tutorial, step 2: three panes, tiled: a split, and the focus moved.
//!
//! `$mod+h` / `$mod+l` / `$mod+j` / `$mod+k` move the focus; `:q` quits.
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
        PARTS.iter().map(|(name, ..)| (*name).to_owned()).collect()
    }

    fn default_name(&self) -> String {
        "hello".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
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
    // The same commands a person types after `:`. A pane opens beside the
    // focused one; `split v` makes the next one open under it.
    for command in ["open hello", "open notes", "split v", "open hello"] {
        let _ = app.manager.command(command);
    }
    if let Err(why) = ctm_app::run(&mut app) {
        eprintln!("{why:?}");
    }
}
// [/tutorial:main]
