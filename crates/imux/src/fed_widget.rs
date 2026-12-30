//! Panes a source fills with JSON lines, as it fills a table, for the
//! widgets that are not tables: a candlestick chart (`candles`) and a
//! depth ladder (`ladder`), drawn by i3tui's `Candles` and `Ladder`. The
//! source writes to the pane's `feed` stream and hears what is done in it
//! on its `events` stream, as a table's source does; one piece of
//! plumbing, [`FedPane`], serves each widget through [`Fed`].
//!
//! The source's lines are imux's, as `docs/charts.md` gives them. Each widget reads them on the writer's thread,
//! keeps what `pane.read` and `pane.list` say, and sends the component
//! what changed, in the component's own terms.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use i3tui_components::ComponentEvent;
use i3tui_components::ladder::{OrderCancelRequested, OrderRequested, PricePicked};
use i3tui_components::{Candles, Feed, FeedSender, FeedStream, Ladder, feed_channel};
use i3tui_kernel::{Element, Handled};
use i3tui_tiles::{Chord, Component, ComponentPane, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Map, Value, json};

use crate::shell::Shell;
use crate::table::Partial;

/// What the pane's component tells, as its source hears it.
type Told = Rc<RefCell<Vec<Value>>>;

/// A widget a source fills: what [`FedPane`] needs of it.
pub(crate) trait Fed: Send + 'static {
    /// The kind of pane, as `pane.open {"kind": ...}` names it.
    const NAME: &'static str;

    /// An empty one.
    fn new() -> Self;
    /// Takes one line from its source, and sends the component what
    /// changed.
    fn apply(&mut self, line: &Value, out: &FeedSender) -> Result<(), String>;
    /// Its title, as its source said.
    fn title(&self) -> Option<&str>;
    /// The component, fed by `changes`, telling what's done in it on
    /// `told`.
    fn element(changes: FeedStream, told: &Told) -> Element;
    /// It as text (`pane.read`, a search).
    fn text(&self) -> String;
    /// What `pane.list` says of it, past its kind and title.
    fn report(&self) -> Value;
    /// Its pane's commands, past `key KEYS`.
    fn commands() -> Vec<(String, String)>;
    /// The key one of its commands presses.
    fn command_key(line: &str) -> Option<Chord>;
}

/// The most candles kept, and `pane.read` gives.
const MOST_CANDLES: usize = 2000;

/// One candle as its source named it.
#[derive(Clone, Debug, PartialEq)]
struct Candle {
    /// Its period, as its source names it (`09:31`, `2026-12-13`).
    time: String,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

/// A number, from a number or text that reads as one.
fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64().filter(|n| n.is_finite()),
        Value::String(s) => s.trim().parse().ok().filter(|n: &f64| n.is_finite()),
        _ => None,
    }
}

/// A candle as a source sends it: `{"time", "open", "high", "low",
/// "close", "volume"}`, `t o h l c v` too, or `[time, open, high, low,
/// close, volume]`.
fn candle_of(value: &Value) -> Result<Candle, String> {
    let field = |long: &str, short: &str, at: usize| match value {
        Value::Array(parts) => parts.get(at),
        Value::Object(fields) => fields.get(long).or_else(|| fields.get(short)),
        _ => None,
    };
    let time = match field("time", "t", 0) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err("a candle has a time".to_owned()),
    };
    let price = |long: &str, short: &str, at: usize| {
        number(field(long, short, at)).ok_or_else(|| format!("a candle has a number {long}"))
    };
    Ok(Candle {
        time,
        open: price("open", "o", 1)?,
        high: price("high", "h", 2)?,
        low: price("low", "l", 3)?,
        close: price("close", "c", 4)?,
        volume: number(field("volume", "v", 5)).unwrap_or(0.0),
    })
}

/// The candles of a `candles` pane, as its source sent them, oldest
/// first.
pub(crate) struct CandleFeed {
    candles: VecDeque<Candle>,
    last: Option<f64>,
    title: Option<String>,
    /// The time each period is drawn at, by its name: the name read as a
    /// time when it is one, else the next minute after the last.
    times: HashMap<String, String>,
    next: u32,
}

impl CandleFeed {
    /// Where period `name` goes along the time axis.
    fn time_of(&mut self, name: &str) -> String {
        if let Some(time) = self.times.get(name) {
            return time.clone();
        }
        let time = read_time(name).unwrap_or_else(|| {
            self.next += 1;
            let minutes = self.next;
            format!(
                "2000-01-01T{:02}:{:02}:00",
                (minutes / 60) % 24,
                minutes % 60
            )
        });
        if self.times.len() > MOST_CANDLES * 2 {
            self.times.clear();
        }
        self.times.insert(name.to_owned(), time.clone());
        time
    }

    /// A candle as the chart's row.
    fn row(&mut self, c: &Candle) -> Value {
        let time = self.time_of(&c.time);
        json!({"key": c.time, "time": time, "open": c.open, "high": c.high,
               "low": c.low, "close": c.close, "volume": c.volume})
    }
}

/// A period's name as a time the chart orders by: a date and time, a
/// date (its midnight), or a time of day (today's).
fn read_time(name: &str) -> Option<String> {
    use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
    let name = name.trim();
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(at) = NaiveDateTime::parse_from_str(name, format) {
            return Some(at.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    if let Ok(day) = NaiveDate::parse_from_str(name, "%Y-%m-%d") {
        return Some(format!("{day}T00:00:00"));
    }
    let today = chrono::Local::now().date_naive();
    ["%H:%M:%S", "%H:%M"]
        .iter()
        .find_map(|format| NaiveTime::parse_from_str(name, format).ok())
        .map(|time| today.and_time(time).format("%Y-%m-%dT%H:%M:%S").to_string())
}

impl Fed for CandleFeed {
    const NAME: &'static str = "candles";

    fn new() -> Self {
        Self {
            candles: VecDeque::new(),
            last: None,
            title: None,
            times: HashMap::new(),
            next: 0,
        }
    }

    fn apply(&mut self, line: &Value, out: &FeedSender) -> Result<(), String> {
        let Some(fields) = line.as_object() else {
            return Err("a line is a JSON object".to_owned());
        };
        if let Some(title) = fields.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        if fields.get("clear").is_some() {
            self.candles.clear();
            self.last = None;
            out.send(json!({"rows": []}));
        }
        if let Some(all) = fields.get("candles") {
            let all = all.as_array().ok_or("candles is a list")?;
            let read: Vec<Candle> = all.iter().map(candle_of).collect::<Result<_, _>>()?;
            self.candles = read.into_iter().collect();
            while self.candles.len() > MOST_CANDLES {
                self.candles.pop_front();
            }
            let candles: Vec<Candle> = self.candles.iter().cloned().collect();
            let rows: Vec<Value> = candles.iter().map(|c| self.row(c)).collect();
            out.send(json!({ "rows": rows }));
        }
        if let Some(one) = fields.get("candle") {
            let one = candle_of(one)?;
            match self.candles.back_mut() {
                // The same period again: the one still forming.
                Some(newest) if newest.time == one.time => *newest = one.clone(),
                _ => self.candles.push_back(one.clone()),
            }
            if self.candles.len() > MOST_CANDLES {
                self.candles.pop_front();
            }
            let row = self.row(&one);
            out.send(json!({ "upsert": [row] }));
        }
        if let Some(last) = fields.get("last") {
            self.last = number(Some(last));
        }
        Ok(())
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn element(changes: FeedStream, told: &Told) -> Element {
        let told = Rc::clone(told);
        Candles::feed(Feed::stream(changes))
            .volume(true)
            .autofocus(true)
            .on_event(move |event: &ComponentEvent| {
                if event.event == "submit" {
                    let mut said = event.value.clone();
                    if let Some(fields) = said.as_object_mut() {
                        fields.insert("event".to_owned(), json!("pick"));
                    }
                    told.borrow_mut().push(said);
                }
            })
            .into()
    }

    fn text(&self) -> String {
        let title = self.title.as_deref().unwrap_or("");
        let mut text = match self.candles.back() {
            None => format!("{title}  waiting for candles"),
            Some(c) => format!(
                "{title}  {}  O {} H {} L {} C {}",
                c.time, c.open, c.high, c.low, c.close
            ),
        };
        for c in &self.candles {
            let _ = write!(
                text,
                "\n{}\t{}\t{}\t{}\t{}\t{}",
                c.time, c.open, c.high, c.low, c.close, c.volume
            );
        }
        text
    }

    fn report(&self) -> Value {
        let last = self.last.or_else(|| self.candles.back().map(|c| c.close));
        json!({ "candles": self.candles.len(), "last": last })
    }

    fn commands() -> Vec<(String, String)> {
        vec![(
            "newest".to_owned(),
            "follow the newest candle again".to_owned(),
        )]
    }

    fn command_key(line: &str) -> Option<Chord> {
        (line.trim() == "newest").then(|| Chord::plain(i3tui_tiles::Key::Char('G')))
    }
}

/// A side's levels as a source sends them: `[[price, size], …]` or
/// `[{"price", "size"}, …]`.
fn levels_of(value: &Value) -> Result<Vec<(f64, f64)>, String> {
    let levels = value.as_array().ok_or("a side is a list of levels")?;
    levels
        .iter()
        .map(|level| {
            let (price, size) = match level {
                Value::Array(parts) => (parts.first(), parts.get(1)),
                Value::Object(fields) => (fields.get("price"), fields.get("size")),
                _ => (None, None),
            };
            Ok((
                number(price).ok_or("a level has a number price")?,
                number(size).ok_or("a level has a number size")?,
            ))
        })
        .collect()
}

/// The book of a `ladder` pane, as its source sent it.
pub(crate) struct LadderFeed {
    bids: Vec<(f64, f64)>,
    asks: Vec<(f64, f64)>,
    orders: Vec<Value>,
    last: Option<(f64, f64)>,
    title: Option<String>,
}

impl LadderFeed {
    /// Both sides, as the ladder's `book` takes them.
    fn book(&self) -> Value {
        let side = |levels: &[(f64, f64)]| -> Vec<Value> {
            levels.iter().map(|(p, s)| json!([p, s])).collect()
        };
        json!({"book": {"bids": side(&self.bids), "asks": side(&self.asks)}})
    }

    /// The best bid and the best ask.
    fn inside(&self) -> (Option<f64>, Option<f64>) {
        let best = |levels: &[(f64, f64)], higher: bool| {
            levels
                .iter()
                .map(|(p, _)| *p)
                .reduce(|a, b| if (b > a) == higher { b } else { a })
        };
        (best(&self.bids, true), best(&self.asks, false))
    }
}

impl Fed for LadderFeed {
    const NAME: &'static str = "ladder";

    fn new() -> Self {
        Self {
            bids: Vec::new(),
            asks: Vec::new(),
            orders: Vec::new(),
            last: None,
            title: None,
        }
    }

    fn apply(&mut self, line: &Value, out: &FeedSender) -> Result<(), String> {
        let Some(fields) = line.as_object() else {
            return Err("a line is a JSON object".to_owned());
        };
        if let Some(title) = fields.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        if fields.get("clear").is_some() {
            self.bids.clear();
            self.asks.clear();
            self.orders.clear();
            self.last = None;
            out.send(self.book());
            out.send(json!({"orders": []}));
        }
        let mut book = false;
        if let Some(bids) = fields.get("bids") {
            self.bids = levels_of(bids)?;
            book = true;
        }
        if let Some(asks) = fields.get("asks") {
            self.asks = levels_of(asks)?;
            book = true;
        }
        if book {
            out.send(self.book());
        }
        if let Some(tick) = number(fields.get("tick")) {
            out.send(json!({ "tick": tick }));
        }
        if let Some(last) = number(fields.get("last")) {
            let size = number(fields.get("last_size")).unwrap_or(0.0);
            self.last = Some((last, size));
            out.send(json!({"trade": {"price": last, "size": size}}));
        }
        if let Some(orders) = fields.get("orders") {
            let orders = orders.as_array().ok_or("orders is a list")?;
            self.orders = orders
                .iter()
                .enumerate()
                .map(|(i, order)| {
                    let mut order: Map<String, Value> =
                        order.as_object().cloned().unwrap_or_default();
                    order
                        .entry("id".to_owned())
                        .or_insert_with(|| json!(format!("o{}", i + 1)));
                    Value::Object(order)
                })
                .collect();
            out.send(json!({ "orders": self.orders }));
        }
        Ok(())
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn element(changes: FeedStream, told: &Told) -> Element {
        let (orders, cancels, picks) = (Rc::clone(told), Rc::clone(told), Rc::clone(told));
        Element::from(Ladder::new("").stream(changes).autofocus(true))
            .on(move |order: &OrderRequested| {
                let side = match order.side {
                    i3tui_components::ladder::Side::Buy => "buy",
                    i3tui_components::ladder::Side::Sell => "sell",
                };
                orders
                    .borrow_mut()
                    .push(json!({"event": "order", "side": side,
                    "price": order.price.get(), "qty": order.qty}));
                Handled::Yes
            })
            .on(move |cancel: &OrderCancelRequested| {
                cancels
                    .borrow_mut()
                    .push(json!({"event": "cancel", "price": cancel.price.get()}));
                Handled::Yes
            })
            .on(move |pick: &PricePicked| {
                picks
                    .borrow_mut()
                    .push(json!({"event": "pick", "price": pick.price.get()}));
                Handled::Yes
            })
    }

    fn text(&self) -> String {
        let mut prices: Vec<f64> = self.bids.iter().chain(&self.asks).map(|l| l.0).collect();
        prices.sort_by(|a, b| b.total_cmp(a));
        prices.dedup();
        let mut text = String::from("Bid\tPrice\tAsk");
        for price in prices {
            let size = |side: &[(f64, f64)]| {
                side.iter()
                    .find(|level| level.0.total_cmp(&price).is_eq())
                    .map_or_else(String::new, |level| level.1.to_string())
            };
            let _ = write!(
                text,
                "\n{}\t{price}\t{}",
                size(&self.bids),
                size(&self.asks)
            );
        }
        text
    }

    fn report(&self) -> Value {
        let (bid, ask) = self.inside();
        json!({ "bid": bid, "ask": ask, "orders": self.orders.len() })
    }

    fn commands() -> Vec<(String, String)> {
        vec![(
            "centre".to_owned(),
            "centre the ladder on the inside market".to_owned(),
        )]
    }

    fn command_key(line: &str) -> Option<Chord> {
        (line.trim() == "centre").then(|| Chord::plain(i3tui_tiles::Key::Char('c')))
    }
}

/// The widget and what is said of its lines.
struct State<W> {
    widget: W,
    /// Where the component's changes go.
    out: FeedSender,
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
                let State {
                    widget,
                    out,
                    lines,
                    last_error,
                } = &mut *state;
                for line in read {
                    *lines += 1;
                    if let Err(why) = line.and_then(|line| widget.apply(&line, out)) {
                        *last_error = Some(why);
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
    /// The component, in a kernel of its own.
    inner: ComponentPane,
    /// What the component did, for the source.
    told: Told,
    /// Its size as last drawn: a change is told to the source.
    size: (u16, u16),
    /// How many lines had come as last taken in unseen.
    taken: u64,
}

/// The candlestick chart pane.
pub(crate) type CandlesPane = FedPane<CandleFeed>;
/// The depth ladder pane.
pub(crate) type LadderPane = FedPane<LadderFeed>;

impl<W: Fed> FedPane<W> {
    /// A pane, its streams made; `saved` its name as kept.
    pub(crate) fn new(saved: Option<&Value>, shell: &Arc<Shell>) -> Self {
        let (out, changes) = feed_channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                widget: W::new(),
                out,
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
        let told: Told = Rc::default();
        let waking = Arc::clone(shell);
        let inner = ComponentPane::new(name.clone(), W::element(changes, &told))
            .tree_keys(false)
            .with_waker(Arc::new(move || waking.waker.wake()));
        Self {
            id,
            name,
            shared,
            shell: Arc::clone(shell),
            inner,
            told,
            size: (0, 0),
            taken: 0,
        }
    }

    /// Tells the source of what the component did.
    fn tell_events(&self) {
        let told = std::mem::take(&mut *self.told.borrow_mut());
        for event in &told {
            self.shell.streams.event(self.id, event);
        }
    }

    /// What came since it was last drawn taken in, with no client drawing
    /// it: laid out at a terminal's usual size when it has none yet.
    fn catch_up(&mut self) {
        let (rows, cols) = match self.size {
            (0, _) | (_, 0) => (24, 80),
            size => size,
        };
        self.inner.draw_unseen(cols, rows);
        self.tell_events();
    }

    /// Hands `chord` to the component, and what it doesn't take to the
    /// source.
    fn press(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        let outcome = <ComponentPane as Component>::key(&mut self.inner, chord, pane);
        if !self.inner.take_unheard().is_empty() {
            self.shell.streams.event(
                self.id,
                &json!({ "event": "key", "key": chord.to_string() }),
            );
        }
        self.tell_events();
        outcome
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

    fn render(&mut self, area: Rect, buf: &mut Buffer, view: &PaneView<'_>) {
        self.shared.dirty.store(false, Ordering::Release);
        if (area.height, area.width) != self.size && !area.is_empty() {
            self.size = (area.height, area.width);
            self.shell.streams.event(
                self.id,
                &json!({ "event": "resize", "cols": area.width, "rows": area.height }),
            );
        }
        <ComponentPane as Component>::render(&mut self.inner, area, buf, view);
    }

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        self.press(chord, pane)
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        let taken = <ComponentPane as Component>::mouse(&mut self.inner, mouse);
        self.tell_events();
        taken
    }

    fn asked(&mut self) -> Outcome {
        <ComponentPane as Component>::asked(&mut self.inner)
    }

    fn click(&mut self, at: Position, double: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let clicked = <ComponentPane as Component>::click(&mut self.inner, at, double, pane);
        self.tell_events();
        clicked
    }

    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        <ComponentPane as Component>::scroll(&mut self.inner, down, lines, pane)
    }

    fn stale(&self) -> bool {
        // Asked first, always: out of sight, what came is taken there.
        <ComponentPane as Component>::stale(&self.inner)
            || self.shared.dirty.load(Ordering::Acquire)
    }

    fn due(&self) -> Option<std::time::Duration> {
        <ComponentPane as Component>::due(&self.inner)
    }

    fn focus_lost(&mut self) {
        <ComponentPane as Component>::focus_lost(&mut self.inner);
    }

    fn set_keymap(&mut self, keymap: &i3tui_kernel::Keymap) {
        <ComponentPane as Component>::set_keymap(&mut self.inner, keymap);
    }

    fn set_theme(&mut self, theme: &Theme) {
        <ComponentPane as Component>::set_theme(&mut self.inner, theme);
    }

    fn cursor(&self) -> Option<Position> {
        <ComponentPane as Component>::cursor(&self.inner)
    }

    /// What it is doing with the keys, for the bar's mode.
    fn shown_mode(&self) -> i3tui_kernel::KeyMode {
        self.inner.key_mode()
    }

    fn own_keys(&self) -> Vec<(String, String)> {
        <ComponentPane as Component>::own_keys(&self.inner)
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
        if line == crate::table::TAKE_FED {
            let lines = self.shared.state().lines;
            if self.shared.dirty.load(Ordering::Acquire) && lines != self.taken {
                self.taken = lines;
                self.catch_up();
            }
            return Outcome::Handled;
        }
        if let Some(keys) = line.trim().strip_prefix("key ") {
            for key in keys.split_whitespace() {
                match key.parse::<Chord>() {
                    Ok(chord) => {
                        let _ = self.press(chord, pane);
                    }
                    Err(_) => pane.say(format!("no key {key}")),
                }
            }
            return Outcome::Handled;
        }
        match W::command_key(line) {
            Some(chord) => self.press(chord, pane),
            None => Outcome::Ignored,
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
    use super::{CandleFeed, Fed, LadderFeed};
    use i3tui_components::feed_channel;
    use serde_json::json;

    #[test]
    fn a_sources_lines_become_the_components_changes() {
        let (out, _changes) = feed_channel();
        let mut ladder = LadderFeed::new();
        let book = json!({"bids": [[99.5, 10]], "asks": [[100.0, 4]], "tick": 0.5});
        assert_eq!(ladder.apply(&book, &out), Ok(()));
        assert_eq!(ladder.report()["bid"], 99.5);
        assert_eq!(ladder.report()["ask"], 100.0);
        assert!(ladder.text().contains("10\t99.5\t"));
        let mut chart = CandleFeed::new();
        let candle = json!({"candle": {"time": "09:30", "o": 1, "h": 2, "l": 1, "c": 2}});
        assert_eq!(chart.apply(&candle, &out), Ok(()));
        let again = json!({"candle": {"time": "09:30", "o": 1, "h": 3, "l": 1, "c": 3}});
        assert_eq!(chart.apply(&again, &out), Ok(()));
        assert_eq!(chart.report()["candles"], 1);
        assert_eq!(chart.report()["last"], 3.0);
        assert!(chart.apply(&json!({"candle": {"o": 1}}), &out).is_err());
    }
}
