//! A feed pane: a pane an extension draws. What the extension writes to
//! the pane's `feed` (or `input`) stream is terminal output (text and
//! escapes), drawn as a terminal would; the keys pressed in the pane, its
//! clicks and its size come back as JSON lines on its `events` stream and
//! as the kernel's `pane.key` events.
//!
//! One contract, so any program can provide any kind of pane (a
//! dashboard, an agent's view, a fleet tree) without linking imux.

use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use i3tui_tiles::{Chord, Component, Outcome, PaneCtx, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};

use crate::shell::{Shell, TermEvent};

/// The component's name, as `pane.open {"kind": "feed"}` names it.
pub(crate) const NAME: &str = "feed";

/// What the pane and the writes to its stream share.
struct Screen {
    parser: Mutex<vt100::Parser>,
    dirty: AtomicBool,
}

/// Where a feed's bytes go: into the screen, the loop woken to draw it.
struct Feeding {
    screen: Arc<Screen>,
    shell: Arc<Shell>,
}

impl Write for Feeding {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut parser = self
            .screen
            .parser
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        process_guarded(&mut parser, bytes);
        drop(parser);
        if !self.screen.dirty.swap(true, Ordering::AcqRel) {
            self.shell.waker.wake();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A screen draws its bytes as they come, whichever connection sent
/// them: it has no lines to keep apart.
impl crate::streams::Input for Feeding {}

/// The fewest columns the screen is given: a pane narrower draws what
/// fits (the parser takes no fewer either).
const LEAST_COLS: u16 = 2;

/// A fault in the terminal parser (whatever an extension writes might
/// find one) costs the pane its screen, never the writer's thread: the
/// feed goes on, on a blank screen of the same size.
fn process_guarded(parser: &mut vt100::Parser, bytes: &[u8]) {
    let processed =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| parser.process(bytes)));
    if processed.is_err() {
        let (rows, cols) = parser.screen().size();
        *parser = vt100::Parser::new(rows, cols, 0);
    }
}

/// A pane drawn by an extension.
pub(crate) struct Feed {
    /// Its number among the session's terminals: its streams'.
    id: u64,
    /// Its name, its title.
    name: String,
    screen: Arc<Screen>,
    shell: Arc<Shell>,
    /// Its size, rows by columns, as last drawn.
    size: (u16, u16),
}

impl Feed {
    /// A feed pane named `name`, its streams made.
    pub(crate) fn new(name: Option<&str>, shell: &Arc<Shell>) -> Self {
        // A terminal's size until it is first drawn (no client attached).
        let (rows, cols) = (24, 80);
        let size = |n: u16| std::num::NonZeroU16::MIN.saturating_add(n - 1);
        let screen = Arc::new(Screen {
            parser: Mutex::new(vt100::Parser::new(size(rows), size(cols), 0)),
            dirty: AtomicBool::new(true),
        });
        let id = shell.next_id();
        shell.streams.add_terminal(
            id,
            Arc::new(Mutex::new(Box::new(Feeding {
                screen: Arc::clone(&screen),
                shell: Arc::clone(shell),
            }))),
        );
        Self {
            id,
            name: name.unwrap_or(NAME).to_owned(),
            screen,
            shell: Arc::clone(shell),
            size: (rows, cols),
        }
    }

    /// Tells the extension of the mouse: `kind`, at `at` of the pane.
    fn tell_mouse(&self, kind: &str, at: Position) {
        self.tell(&serde_json::json!({
            "event": "mouse", "kind": kind, "col": at.x, "row": at.y,
        }));
    }

    /// Tells the extension of `event` on the pane's `events` stream.
    fn tell(&self, event: &serde_json::Value) {
        self.shell.streams.event(self.id, event);
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.shell.streams.remove_terminal(self.id);
    }
}

impl Component for Feed {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.name)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        let mut parser = self
            .screen
            .parser
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Drawn elsewhere too (another view, the map's preview), it keeps the
        // size it has: cut to another, what was past its edge is lost, and
        // its extension would be told of two sizes in turn.
        let resized = (area.height, area.width) != self.size;
        if view.sizes && resized && area.height > 0 && area.width > 0 {
            self.size = (area.height, area.width);
            let rows = std::num::NonZeroU16::MIN.saturating_add(area.height - 1);
            let cols = std::num::NonZeroU16::MIN.saturating_add(area.width.max(LEAST_COLS) - 1);
            parser.set_size(rows, cols);
            self.shell.streams.event(
                self.id,
                &serde_json::json!({ "event": "resize", "cols": area.width, "rows": area.height }),
            );
        }
        self.screen.dirty.store(false, Ordering::Release);
        crate::term::draw_screen(parser.screen(), area, buf);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        let key = chord.to_string();
        self.tell(&serde_json::json!({ "event": "key", "key": key }));
        // In the cause of what typed it: a script's `pane send` heard
        // one deeper in its chain, so a listener answering keys stops.
        self.shell.push(TermEvent::Key {
            pane: pane.id.get(),
            key,
            cause: crate::script::cause_now(),
        });
        Outcome::Handled
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "key <keys>".to_owned(),
                "press keys in the pane, as if typed (its extension hears them)".to_owned(),
            ),
            (
                "send <text>".to_owned(),
                "type text in the pane, a key a character".to_owned(),
            ),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        // Text typed, a key a character (`\n` Return).
        if let Some(text) = line.trim_start().strip_prefix("send ") {
            for c in String::from_utf8_lossy(&crate::shell::unescape(text)).chars() {
                let key = match c {
                    '\r' | '\n' => i3tui_tiles::Key::Enter,
                    ' ' => i3tui_tiles::Key::Space,
                    c => i3tui_tiles::Key::Char(c),
                };
                self.key(Chord::plain(key), pane);
            }
            return Outcome::Handled;
        }
        let Some(keys) = line.trim().strip_prefix("key ") else {
            return Outcome::Ignored;
        };
        for key in keys.split_whitespace() {
            match key.parse::<Chord>() {
                Ok(chord) => {
                    self.key(chord, pane);
                }
                Err(_) => pane.say(format!("no key {key}")),
            }
        }
        Outcome::Handled
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        use ratatui::crossterm::event::MouseEventKind;
        let kind = match mouse.kind {
            MouseEventKind::Down(_) => "down",
            MouseEventKind::Up(_) => "up",
            MouseEventKind::Drag(_) => "drag",
            MouseEventKind::ScrollUp => "scroll-up",
            MouseEventKind::ScrollDown => "scroll-down",
            _ => return false,
        };
        self.tell_mouse(kind, Position::new(mouse.column, mouse.row));
        true
    }

    /// A click as it is given the focus: its press and its release, the
    /// click the person made.
    fn click(&mut self, at: Position, _double: bool, _: &mut PaneCtx<'_>) -> Outcome {
        for kind in ["down", "up"] {
            self.tell_mouse(kind, at);
        }
        Outcome::Handled
    }

    /// The wheel over it while another pane has the focus.
    fn scroll_at(
        &mut self,
        at: Position,
        down: bool,
        _lines: usize,
        _: &mut PaneCtx<'_>,
    ) -> Outcome {
        self.tell_mouse(if down { "scroll-down" } else { "scroll-up" }, at);
        Outcome::Handled
    }

    fn stale(&self) -> bool {
        self.screen.dirty.load(Ordering::Acquire)
    }

    fn text(&self, _: usize) -> Option<String> {
        let parser = self
            .screen
            .parser
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Some(parser.screen().contents())
    }

    fn report(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({
            "terminal": self.id,
            "kind": NAME,
            "rows": self.size.0,
            "cols": self.size.1,
        }))
    }

    fn min_size(&self) -> (u16, u16) {
        (1, 1)
    }

    fn save(&self) -> serde_json::Value {
        serde_json::json!({ "name": self.name })
    }
}
