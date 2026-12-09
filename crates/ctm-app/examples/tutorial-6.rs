//! Tutorial, step 6: commands: a pane's own, and the application's.
//!
//! `:` opens the command line: ctm's commands (`q`, `split v`, `open
//! people`), the application's `greet NAME`, and, in the counter, its own
//! (`set 5`, `reset`; `:pane-cmdline` opens its box of them alone).
//! `$mod+h j k l` moves the focus; `:` then `q` quits.
//!
//! `docs/ui-tutorial.rst` walks through it, a step a file.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ctm::Theme;
use ctm::widget::WidgetPane;
use ctm::{
    Act, Bind, Component, Components, Config, Effect, Keymaps, Manager, ModeMap, Outcome, PaneCtx,
    PaneView,
};
use ctm_app::{Application, Flow};
use ctm_data::waker::Waker;
use ctm_widgets::list::{List, ListModel};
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

    // [tutorial:pane-commands]
    /// Its own commands: the command line offers them while its pane has
    /// the focus.
    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("set <n>".to_owned(), "set the count".to_owned()),
            ("reset".to_owned(), "back to zero".to_owned()),
        ]
    }

    /// Runs a line typed in that box.
    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        let mut words = line.split_whitespace();
        match (words.next(), words.next().map(str::parse::<i64>)) {
            (Some("set"), Some(Ok(count))) => self.count = count,
            (Some("set"), _) => pane.say("set takes a number"),
            (Some("reset"), None) => self.count = 0,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }
    // [/tutorial:pane-commands]
}
// [/tutorial:counter]

// [tutorial:widget]
/// A list of people: ctm-widgets' `List` over a model of rows.
fn people() -> WidgetPane<List> {
    let headings = vec!["name".to_owned(), "born".to_owned()];
    let mut model = ListModel::new(headings);
    model.set_rows(vec![
        (
            "ada".to_owned(),
            vec!["Ada Lovelace".to_owned(), "1815".to_owned()],
        ),
        (
            "alan".to_owned(),
            vec!["Alan Turing".to_owned(), "1912".to_owned()],
        ),
        (
            "grace".to_owned(),
            vec!["Grace Hopper".to_owned(), "1906".to_owned()],
        ),
    ]);
    // A widget is drawn and keyed as a pane by `WidgetPane`.
    WidgetPane::new("people", List::new(model, Theme::default()))
}
// [/tutorial:widget]

// [tutorial:data]
/// Samples taken in the background: the last few, and how many so far.
#[derive(Default)]
struct Samples {
    values: Mutex<Vec<u64>>,
    taken: AtomicU64,
}

/// Takes a sample twice a second on a thread of its own, and wakes the
/// application's loop each time, which draws it at once.
fn sample(samples: Arc<Samples>, waker: Waker) {
    const MULTIPLIER: u64 = 6_364_136_223_846_793_005;
    std::thread::spawn(move || {
        let mut seed: u64 = 7;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            seed = seed.wrapping_mul(MULTIPLIER).wrapping_add(1);
            {
                let mut values = samples
                    .values
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                values.push(seed >> 61);
                if values.len() > 60 {
                    values.remove(0);
                }
            }
            samples.taken.fetch_add(1, Ordering::Relaxed);
            waker.wake();
        }
    });
}

/// The samples as bars, and how many were taken.
struct Live {
    samples: Arc<Samples>,
    /// How many there were when it last drew.
    drawn: u64,
}

impl Component for Live {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("live")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        self.drawn = self.samples.taken.load(Ordering::Relaxed);
        let values = self
            .samples
            .values
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let bars: String = values
            .iter()
            .filter_map(|value| BARS.get(usize::try_from(*value).ok()?))
            .collect();
        let room = usize::from(area.width.saturating_sub(1));
        let said = format!("{} samples", self.drawn);
        buf.set_stringn(area.x + 1, area.y, said, room, Style::default());
        let below = area.y + 1;
        buf.set_stringn(area.x + 1, below, bars, room, Style::default());
    }

    /// Whether it has more to show than it drew: the loop, woken, draws
    /// the panes that say so.
    fn stale(&self) -> bool {
        self.samples.taken.load(Ordering::Relaxed) != self.drawn
    }
}
// [/tutorial:data]

// [tutorial:components]
/// The components the application can open, by name, and what they
/// share: the samples.
struct Parts {
    samples: Arc<Samples>,
}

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
        names.push("people".to_owned());
        names.push("live".to_owned());
        names
    }

    fn default_name(&self) -> String {
        "hello".to_owned()
    }

    /// The application's own commands, typed on the global command line:
    /// ctm hands them back as `Effect::Host`.
    fn commands(&self) -> Vec<String> {
        vec!["greet".to_owned()]
    }

    fn title(&self, name: &str) -> Option<String> {
        match name {
            "counter" => return Some("Counter".to_owned()),
            "people" => return Some("People".to_owned()),
            "live" => return Some("Live".to_owned()),
            _ => {}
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
        match name {
            "counter" => return Some(Box::new(Counter::default())),
            "people" => return Some(Box::new(people())),
            "live" => {
                let samples = Arc::clone(&self.samples);
                return Some(Box::new(Live { samples, drawn: 0 }));
            }
            _ => {}
        }
        let (_, title, lines) = PARTS.into_iter().find(|p| p.0 == name)?;
        Some(Box::new(Text { title, lines }))
    }
}
// [/tutorial:components]

// [tutorial:application]
/// The application: the manager it holds, whether it is ending, the
/// waker its background work holds, and what it says over the bar.
struct Tutorial {
    manager: Manager,
    exiting: bool,
    waker: Waker,
    said: Option<String>,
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
            match effect {
                Effect::Exit => self.exiting = true,
                // [tutorial:host-command]
                // A command of its own, as typed: `greet Ada`.
                Effect::Host(line) => {
                    if let Some(name) = line.strip_prefix("greet") {
                        self.said = Some(format!("Hello, {}!", name.trim()));
                    }
                }
                // [/tutorial:host-command]
                _ => {}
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

    /// What it says over the bar's last line.
    fn notice(&self) -> Option<&str> {
        self.said.as_deref()
    }

    /// The runner tells the waker what waking does: wake its loop.
    fn waker(&self) -> Option<Waker> {
        Some(self.waker.clone())
    }
}
// [/tutorial:application]

// [tutorial:main]
fn main() {
    let samples = Arc::new(Samples::default());
    let waker = Waker::default();
    sample(Arc::clone(&samples), waker.clone());
    let parts = Box::new(Parts { samples });
    let mut app = Tutorial {
        manager: Manager::new(Config::default(), parts),
        exiting: false,
        waker,
        said: None,
    };
    for command in ["open live", "open counter", "split v", "open people"] {
        let _ = app.manager.command(command);
    }
    if let Err(why) = ctm_app::run(&mut app) {
        eprintln!("{why:?}");
    }
}
// [/tutorial:main]
