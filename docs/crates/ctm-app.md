# ctm-app

ctm-app is the runner an application's `main` calls. The application
implements one trait, `Application`: the `ctm::Manager` it holds, what
it does with an event, its work as time passes. `ctm_app::run` does the
rest: it sets the terminal up and puts it back however the run ends, a
panic included; it takes a signal to end as a key to leave; it draws
only when something changed; it puts copies on the clipboard by OSC 52.
It sits on top of the others: [ctm-core](ctm-core.md) is the pure
state, `ctm` the screen and its panes, [ctm-data](ctm-data.md) what
wakes the loop. `testing` drives an application without a terminal.
imux itself does not use it: it runs its own server loop.

![main builds an Application holding a ctm Manager and hands it to ctm_app::run](../diagrams/crate-ctm-app-parts.svg)

| item | what it is |
|---|---|
| [`Application`](#the-application-trait) | the trait an application implements |
| [`run`](#run) | runs an `Application` in the terminal until it ends |
| [`Flow`](#the-application-trait) | `Continue` or `Exit`, what `event` returns |
| [`RunError`](#run) | why `run` could not run, or stopped |
| [`testing`](#testing-an-application-without-a-terminal) | keys, text, the screen as text, waits |

[Making a UI, step by step](../ui-tutorial.rst) builds an application
on these crates, a step an example. This page is the reference.

## The application trait

```rust
pub trait Application {
    type App: ctm::App;

    fn manager(&mut self) -> &mut ctm::Manager<Self::App>;
    fn event(&mut self, event: ctm::Event, now: Instant) -> Flow;
    fn exiting(&self) -> bool;
    fn exit(&mut self);

    fn tick(&mut self, now: Instant) -> bool { false }
    fn minute(&mut self, clock: &str) { self.manager().set_clock(clock.to_owned()); }
    fn notice(&self) -> Option<&str> { None }
    fn take_clipboard(&mut self) -> Option<String> { None }
    fn take_browse(&mut self) -> Option<String> { None }
    fn save(&mut self) {}
    fn waker(&self) -> Option<ctm_data::waker::Waker> { None }
}
```

| method | the runner calls it | the application |
|---|---|---|
| `App` | | its messages, as ctm knows them: `ctm::NoApp` for none |
| `manager` | to draw, and for the metrics | gives the `Manager` it holds |
| `event` | for each key, mouse event or paste | hands it on, usually to `manager.update`; returns `Flow::Exit` to end |
| `exiting` | after each event and each tick | says whether it is ending |
| `exit` | on a signal to end, the terminal gone, or `Flow::Exit` | marks itself ending |
| `tick` | each time the loop wakes | does its work as time passes (a save due, settings changed on disk); true when the screen changed |
| `minute` | when the clock's minute changes, with `HH:MM` | by default puts it on the bar |
| `notice` | each draw | text to show over the bar's last line, if any |
| `take_clipboard` | after each draw | text it copied, which the runner sends by OSC 52 |
| `take_browse` | after each draw | a URL to open in the system's browser |
| `save` | once, however the run ended | writes what it keeps |
| `waker` | once, as the loop starts | the `Waker` its background work holds; the runner sets what waking does |

`Flow` is `Continue` (goes on) or `Exit` (the person asked to leave).

The smallest application, from `make example NAME=tutorial-1`: a
manager, and whether it is ending. Every event goes to the manager;
what it asks of the application comes back as effects.

```rust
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
```

`Parts` is the application's `ctm::Components`: the names of what a
pane can open, and how to make each.

A component asks for a copy or a URL through the manager, as
`ctm::Effect::Copy(text)` and `ctm::Effect::Browse(url)`. To have the
runner do them, keep each in `event` and give it back when asked:

```rust
for effect in self.manager.update(event) {
    match effect {
        Effect::Exit => self.exiting = true,
        Effect::Copy(text) => self.copied = Some(text),
        Effect::Browse(url) => self.browse = Some(url),
        _ => {}
    }
}

// In the impl:
fn take_clipboard(&mut self) -> Option<String> {
    self.copied.take()
}

fn take_browse(&mut self) -> Option<String> {
    self.browse.take()
}
```

A session kept between runs is `save` writing `manager.state()`, and
`main` reading it back with `ctm::State::from_json` and
`manager.restore`, as `make example NAME=tutorial-7` does:

```rust
/// Writes the session as it ends: every workspace, its panes and
/// what each pane saved.
fn save(&mut self) {
    if let Some(text) = self.manager.state().to_json() {
        let _ = std::fs::write(session(), text);
    }
}
```

## run

```rust
pub fn run<T: Application>(app: &mut T) -> Result<(), RunError>
```

`run` checks that standard input and output are a terminal
(`RunError::NotATerminal` if not), then:

- sets the terminal up: the alternate screen and raw mode (by
  ratatui), mouse reports, bracketed paste, and a blinking bar for a
  cursor;
- watches SIGTERM, SIGINT and SIGHUP. The first ends the loop as a key
  to leave does (`exit`, then `save`); a second, if the loop has not
  ended (a hung draw or `save`), ends the process as the signal would.
  In the terminal Ctrl+C is a key, not a signal;
- ends the loop when the terminal goes away (hung up, closed), as a
  signal would;
- runs the loop below until `exiting` is true;
- calls `save`, then puts the terminal back, whatever ended the loop.
  A panic on the main thread puts the terminal back before it is
  reported; one on a background thread leaves the terminal alone.

`RunError::Terminal` is a terminal that could not be drawn on or read
from.

![run draws when something changed, then sleeps until a key, woken work, a frame, the minute or the slow look](../diagrams/crate-ctm-app-loop.svg)

The loop draws when something changed, when the manager animates, or
when a pane says it has more to show (`stale`). A draw is the manager's
view, then the application's `notice` over the bar's last line, then
`take_clipboard` and `take_browse`. Then it sleeps until something
wakes it:

| wakes the loop | after |
|---|---|
| a key, the mouse, a paste, a resize | at once: a thread reads the terminal |
| `Waker::wake()` | at once, when the application gave a `waker` |
| a motion drawn in steps | 16 ms |
| the clock's next minute | that minute, calling `minute` |
| nothing | 250 ms at most: the slow look, for work that has no waker |

Keys already waiting are taken for up to 12 ms before the next draw,
so a held key or a paste is answered by one frame, not one a key.
`tick` runs after every wake. While the manager's debug metrics
record, each frame adds `frame.draw+flush`, `key.to-frame` and, on
Linux, `memory.resident-mb`.

## testing: an application without a terminal

`ctm_app::testing` drives an application in a test: keys handed to it,
its screen drawn as text at a size, and a wait for the screen to show
something while background work goes on. It has no clock of its own;
the application is handed `Instant::now()` as the runner would.

| function | does |
|---|---|
| `key(app, code, mods)` | hands it one key with modifiers |
| `press(app, &[codes])` | hands it each key, no modifiers |
| `type_text(app, "text")` | types each character, a capital with Shift as a terminal sends it |
| `draw(app, width, height)` | its screen as text, a line a row, each trimmed at its end |
| `draw_marked(app, width, height)` | as `draw`, a row drawn reversed (a cursor's row) ending in ` ▸` |
| `until(app, draw, ready)` | ticks and draws until `ready` holds of the screen, for up to `PATIENCE` (30 s); panics with the last screen if it never does |

The keys are ratatui's `KeyCode` and `KeyModifiers`
(`ratatui::crossterm::event`). A test written against any application:

```rust
use ctm_app::Application;
use ctm_app::testing::{draw, type_text, until};

/// A test of any application: a table opened by its command.
fn opens_people<T: Application>(app: &mut T) {
    type_text(app, ":open people");
    let shown = until(app, |app| draw(app, 100, 24), |shown| shown.contains("NAME"));
    assert!(shown.contains("people"));
}
```

`until` waits on what the test checks, not on one draw, so a pane fed
in the background has time to fill.

## The examples

The crate's examples are ctm's: `make examples-list` lists them, and
`make example NAME=…` runs one.

| example | shows |
|---|---|
| `tutorial-1` … `tutorial-8` | the [tutorial](../ui-tutorial.rst)'s steps: one pane, tiling, keys, a widget, live data, commands, workspaces and the session, the theme |
| `gallery` | every widget of ctm-widgets, a tab each; `TAB=<name>` opens on one, and `tests/gallery.rs` holds each to a snapshot |
| `list`, `detail`, `items`, `input`, `display`, `files`, `charts` | widgets in panes |
| `borders`, `vertical-tabs`, `workspace-menu`, `menu-modes` | parts of the chrome |
| `browse` | a CSV and JSON browser (`FILE=data.csv`) |
| `tail` | files followed as they grow (`FILES="…"`) |
| `logs` | a log viewer: a live tail, a timeline, counts by level |
| `dashboard` | this machine's CPU, memory, disks, network and processes |
| `board` | a task board, its session kept |
| `news` | a news reader |

`tests/tutorial.rs` holds the tutorial page to the examples' code: each
code block there must read as the lines of the example it names.
