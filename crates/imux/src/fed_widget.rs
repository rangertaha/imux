//! Panes a source fills with JSON lines, as it fills a table, for the
//! widgets that are not tables: a candlestick chart (`candles`) and a
//! depth ladder (`ladder`). The source writes to the pane's `feed`
//! stream and hears what is done in it on its `events` stream, as a
//! table's source does; one piece of plumbing, [`FedPane`], serves each
//! widget through [`Fed`].
//!
//! Lines are parsed on the writer's thread before the widget is locked,
//! so a frame waits on no parsing, and read with no client drawing.

use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_tiles::{Chord, Component, Outcome, PaneCtx, PaneView, Theme};
use imux_widgets::candles::{self, CandleChart};
use imux_widgets::ladder::{self, Ladder};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};

use crate::shell::Shell;
use crate::table::Partial;

/// A widget a source fills: what [`FedPane`] needs of it.
pub(crate) trait Fed: Send + 'static {
    /// The kind of pane, as `pane.open {"kind": ...}` names it.
    const NAME: &'static str;

    /// An empty one.
    fn new(theme: Theme) -> Self;
    /// Takes one line from its source.
    fn apply(&mut self, line: &Value) -> Result<(), String>;
    /// Its title, as its source said.
    fn title(&self) -> Option<&str>;
    fn render(&mut self, area: Rect, buf: &mut Buffer);
    /// Takes a key: whether it was the widget's.
    fn key(&mut self, chord: Chord) -> bool;
    /// A wheel's turn, down or up.
    fn scroll(&mut self, down: bool);
    /// What the person did since last asked, as the source hears it.
    fn take_events(&mut self) -> Vec<Value>;
    /// It as text (`pane.read`, a search).
    fn text(&self) -> String;
    /// What `pane.list` says of it, past its kind and title.
    fn report(&self) -> Value;
    /// Its pane's commands, past `key KEYS`.
    fn commands() -> Vec<(String, String)>;
    /// Runs one of its commands: whether it was one.
    fn run(&mut self, line: &str) -> bool;
}

/// The most candles `pane.read` gives.
const MOST_TEXT_CANDLES: usize = 2000;

impl Fed for CandleChart {
    const NAME: &'static str = "candles";

    fn new(theme: Theme) -> Self {
        Self::new(theme)
    }

    fn apply(&mut self, line: &Value) -> Result<(), String> {
        Self::apply(self, line)
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        Self::render(self, area, buf);
    }

    fn key(&mut self, chord: Chord) -> bool {
        Self::key(self, chord)
    }

    fn scroll(&mut self, down: bool) {
        // Down goes back in time, as a chart's wheel does.
        Self::scroll(self, down);
    }

    fn take_events(&mut self) -> Vec<Value> {
        Self::take_events(self)
            .into_iter()
            .map(|event| match event {
                candles::Event::Pick(c) => json!({
                    "event": "pick", "time": c.time, "open": c.open, "high": c.high,
                    "low": c.low, "close": c.close, "volume": c.volume,
                }),
            })
            .collect()
    }

    fn text(&self) -> String {
        self.as_text(MOST_TEXT_CANDLES)
    }

    fn report(&self) -> Value {
        json!({ "candles": self.candles().len(), "last": self.last() })
    }

    fn commands() -> Vec<(String, String)> {
        vec![(
            "newest".to_owned(),
            "follow the newest candle again".to_owned(),
        )]
    }

    fn run(&mut self, line: &str) -> bool {
        line.trim() == "newest" && Self::key(self, Chord::plain(i3tui_tiles::Key::Char('G')))
    }
}

impl Fed for Ladder {
    const NAME: &'static str = "ladder";

    fn new(theme: Theme) -> Self {
        Self::new(theme)
    }

    fn apply(&mut self, line: &Value) -> Result<(), String> {
        Self::apply(self, line)
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        Self::render(self, area, buf);
    }

    fn key(&mut self, chord: Chord) -> bool {
        Self::key(self, chord)
    }

    fn scroll(&mut self, down: bool) {
        Self::scroll(self, down);
    }

    fn take_events(&mut self) -> Vec<Value> {
        Self::take_events(self)
            .into_iter()
            .map(|event| match event {
                ladder::Event::Order { side, price } => {
                    json!({ "event": "order", "side": side.name(), "price": price })
                }
                ladder::Event::Cancel { price } => json!({ "event": "cancel", "price": price }),
                ladder::Event::Pick { price } => json!({ "event": "pick", "price": price }),
            })
            .collect()
    }

    fn text(&self) -> String {
        self.as_text()
    }

    fn report(&self) -> Value {
        let (bid, ask) = self.inside();
        json!({
            "bid": bid.map(|level| level.0),
            "ask": ask.map(|level| level.0),
            "orders": self.orders().len(),
        })
    }

    fn commands() -> Vec<(String, String)> {
        vec![(
            "centre".to_owned(),
            "centre the ladder on the inside market".to_owned(),
        )]
    }

    fn run(&mut self, line: &str) -> bool {
        line.trim() == "centre" && Self::key(self, Chord::plain(i3tui_tiles::Key::Char('c')))
    }
}

/// The widget and what is said of its lines.
struct State<W> {
    widget: W,
    lines: u64,
    last_error: Option<String>,
}

/// What the pane and the writes to its `feed` stream share.
struct Shared<W> {
    state: Mutex<State<W>>,
    dirty: AtomicBool,
}

impl<W> Shared<W> {
    fn state(&self) -> MutexGuard<'_, State<W>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The pane's `feed` stream: what is written there, read into lines and
/// applied.
struct Feeding<W> {
    shared: Arc<Shared<W>>,
    shell: Arc<Shell>,
    /// What each writer sent of a line not yet ended.
    partial: Partial,
}

impl<W: Fed> Write for Feeding<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.take(0, bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W: Fed> crate::streams::Input for Feeding<W> {
    fn write_from(&mut self, from: u64, bytes: &[u8]) -> io::Result<()> {
        self.take(from, bytes);
        Ok(())
    }

    fn ended(&mut self, from: u64) {
        self.partial.ended(from);
    }
}

impl<W: Fed> Feeding<W> {
    /// `bytes` from connection `from`: the lines they end applied.
    fn take(&mut self, from: u64, bytes: &[u8]) {
        let read = self.partial.read(from, bytes);
        if !read.is_empty() {
            {
                let mut state = self.shared.state();
                for line in read {
                    state.lines += 1;
                    if let Err(why) = line.and_then(|line| state.widget.apply(&line)) {
                        state.last_error = Some(why);
                    }
                }
            }
            if !self.shared.dirty.swap(true, Ordering::AcqRel) {
                self.shell.waker.wake();
            }
        }
    }
}

/// A pane holding a widget its source fills.
pub(crate) struct FedPane<W> {
    /// Its number among the session's terminals: its streams'.
    id: u64,
    /// Its name: its title until the source gives one.
    name: String,
    shared: Arc<Shared<W>>,
    shell: Arc<Shell>,
    /// Its size as last drawn: a change is told to the source.
    size: (u16, u16),
}

/// The candlestick chart pane.
pub(crate) type CandlesPane = FedPane<CandleChart>;
/// The depth ladder pane.
pub(crate) type LadderPane = FedPane<Ladder>;

impl<W: Fed> FedPane<W> {
    /// A pane, its streams made; `saved` its name as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                widget: W::new(Theme::default()),
                lines: 0,
                last_error: None,
            }),
            dirty: AtomicBool::new(true),
        });
        let id = shell.next_id();
        shell.streams.add_terminal(
            id,
            Arc::new(Mutex::new(Box::new(Feeding {
                shared: Arc::clone(&shared),
                shell: Arc::clone(shell),
                partial: Partial::default(),
            }))),
        );
        let name = saved
            .and_then(|saved| saved["name"].as_str())
            .unwrap_or(W::NAME)
            .to_owned();
        Self {
            id,
            name,
            shared,
            shell: Arc::clone(shell),
            size: (0, 0),
        }
    }

    /// Tells the source of what the widget did.
    fn tell_events(&self) {
        let events = self.shared.state().widget.take_events();
        for event in &events {
            self.shell.streams.event(self.id, event);
        }
    }
}

impl<W> Drop for FedPane<W> {
    fn drop(&mut self) {
        self.shell.streams.remove_terminal(self.id);
    }
}

impl<W: Fed> Component for FedPane<W> {
    fn title(&self) -> Cow<'_, str> {
        match self.shared.state().widget.title() {
            Some(title) => Cow::Owned(title.to_owned()),
            None => Cow::Borrowed(&self.name),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _: &PaneView<'_>) {
        self.shared.dirty.store(false, Ordering::Release);
        if (area.height, area.width) != self.size && !area.is_empty() {
            self.size = (area.height, area.width);
            self.shell.streams.event(
                self.id,
                &json!({ "event": "resize", "cols": area.width, "rows": area.height }),
            );
        }
        self.shared.state().widget.render(area, buf);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        if !self.shared.state().widget.key(chord) {
            // Not the widget's: the source's.
            self.shell.streams.event(
                self.id,
                &json!({ "event": "key", "key": chord.to_string() }),
            );
        }
        self.tell_events();
        Outcome::Handled
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        use ratatui::crossterm::event::MouseEventKind;
        let down = match mouse.kind {
            MouseEventKind::ScrollDown => true,
            MouseEventKind::ScrollUp => false,
            _ => return false,
        };
        self.shared.state().widget.scroll(down);
        true
    }

    fn stale(&self) -> bool {
        self.shared.dirty.load(Ordering::Acquire)
    }

    fn text(&self, _: usize) -> Option<String> {
        Some(self.shared.state().widget.text())
    }

    fn report(&self) -> Option<Value> {
        let state = self.shared.state();
        let mut report = json!({
            "terminal": self.id,
            "kind": W::NAME,
            "title": state.widget.title(),
            "lines": state.lines,
            "last_error": state.last_error,
        });
        if let (Some(report), Value::Object(more)) = (report.as_object_mut(), state.widget.report())
        {
            report.extend(more);
        }
        Some(report)
    }

    fn commands(&self) -> Vec<(String, String)> {
        let mut commands = W::commands();
        commands.push((
            "key <keys>".to_owned(),
            "press keys in the pane, as if typed".to_owned(),
        ));
        commands
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        if let Some(keys) = line.trim().strip_prefix("key ") {
            for key in keys.split_whitespace() {
                match key.parse::<Chord>() {
                    Ok(chord) => {
                        self.key(chord, pane);
                    }
                    Err(_) => pane.say(format!("no key {key}")),
                }
            }
            return Outcome::Handled;
        }
        if self.shared.state().widget.run(line) {
            Outcome::Handled
        } else {
            Outcome::Ignored
        }
    }

    fn min_size(&self) -> (u16, u16) {
        (20, 6)
    }

    fn save(&self) -> Value {
        json!({ "name": self.name })
    }
}

#[cfg(test)]
mod tests {
    use super::{CandleChart, Fed, Ladder};
    use i3tui_tiles::{Chord, Key, Theme};
    use serde_json::json;

    #[test]
    fn the_widgets_events_are_told_as_json() {
        let mut ladder = <Ladder as Fed>::new(Theme::default());
        let book = json!({"bids": [[99.5, 10]], "asks": [[100.0, 4]], "tick": 0.5});
        assert_eq!(Fed::apply(&mut ladder, &book), Ok(()));
        assert!(Fed::key(&mut ladder, Chord::plain(Key::Char('b'))));
        assert_eq!(
            Fed::take_events(&mut ladder),
            vec![json!({"event": "order", "side": "buy", "price": 99.5})]
        );
        let mut chart = <CandleChart as Fed>::new(Theme::default());
        let candle = json!({"candle": {"time": "09:30", "o": 1, "h": 2, "l": 1, "c": 2}});
        assert_eq!(Fed::apply(&mut chart, &candle), Ok(()));
        assert!(Fed::key(&mut chart, Chord::plain(Key::Enter)));
        let told = Fed::take_events(&mut chart);
        assert_eq!(told[0]["event"], "pick");
        assert_eq!(told[0]["close"], 2.0);
        assert_eq!(Fed::report(&chart)["candles"], 1);
    }
}
