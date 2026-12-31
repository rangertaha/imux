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
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use i3tui_components::ComponentEvent;
use i3tui_components::ladder::{OrderCancelRequested, OrderRequested, PricePicked};
use i3tui_components::{Candles, Feed, FeedSender, FeedStream, Ladder, feed_channel};
use i3tui_kernel::{Cx, Element, Handled, Stream, StreamSender, component};
use i3tui_tiles::{Chord, Component, ComponentPane, Outcome, PaneCtx, PaneView, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use serde_json::{Map, Value, json};

use crate::shell::Shell;
use crate::table::Partial;

/// What the pane's component tells, as its source hears it.
type Told = Rc<RefCell<Vec<Value>>>;

/// How a source asks for its prices to be drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    /// The places they are said with, none by their size or the tick.
    decimals: Option<usize>,
    /// Gains red and losses green.
    red_up: bool,
    /// The last price, none the newest candle's.
    last: Option<f64>,
}

impl Look {
    /// `fields`' `decimals` and `colours`, those it has: null is the
    /// default again.
    fn read(mut self, fields: &Map<String, Value>) -> Result<Self, String> {
        match fields.get("decimals") {
            None => {}
            Some(Value::Null) => self.decimals = None,
            Some(places) => {
                let places = number(Some(places)).filter(|n| (0.0..=10.0).contains(n));
                let places = places.filter(|n| n.fract() == 0.0);
                // Whole, and 10 at most.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let places = places.map(|n| n as usize);
                self.decimals = Some(places.ok_or("decimals is a whole number, 0 to 10")?);
            }
        }
        match fields.get("colours").map(Value::as_str) {
            None => {}
            Some(Some("red-up")) => self.red_up = true,
            Some(Some("green-up")) => self.red_up = false,
            Some(_) => return Err("colours is \"red-up\" or \"green-up\"".to_owned()),
        }
        Ok(self)
    }
}

/// The look as it is now, and what draws the component again when it
/// changes.
#[derive(Default)]
pub(crate) struct Looks(Mutex<(Look, Option<StreamSender<()>>)>);

impl Looks {
    fn held(&self) -> MutexGuard<'_, (Look, Option<StreamSender<()>>)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `look` from now on.
    fn set(&self, look: Look) {
        let mut held = self.held();
        if held.0 != look {
            held.0 = look;
            if let Some(drawn) = &held.1 {
                let _ = drawn.send(());
            }
        }
    }
}

/// A component drawn with the look of the moment.
#[derive(Clone)]
struct Looking {
    looks: Arc<Looks>,
    draw: Rc<dyn Fn(Look) -> Element>,
}

impl PartialEq for Looking {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.looks, &other.looks) && Rc::ptr_eq(&self.draw, &other.draw)
    }
}

/// What `draw` makes of `looks`, made again at each change.
fn looking(looks: &Arc<Looks>, draw: impl Fn(Look) -> Element + 'static) -> Element {
    fn drawn(cx: &mut Cx, looking: &Looking) -> Element {
        let (changed, _) = cx.use_stream::<()>(Stream::default());
        let look = {
            let mut held = looking.looks.held();
            held.1 = Some(changed);
            held.0
        };
        (looking.draw)(look)
    }
    let looks = Arc::clone(looks);
    let draw = Rc::new(draw);
    component(drawn, Looking { looks, draw })
}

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
    /// How its source asks for its prices to be drawn.
    fn look(&self) -> Look;
    /// The component, fed by `changes`, telling what's done in it on
    /// `told`, drawn as `looks` says.
    fn element(changes: FeedStream, told: &Told, looks: &Arc<Looks>) -> Element;
    /// It as text (`pane.read`, a search).
    fn text(&self) -> String;
    /// What `pane.list` says of it, past its kind and title.
    fn report(&self) -> Value;
    /// `event`, done in the component, as its source is to hear it.
    fn told(&self, event: &mut Value) {
        let _ = event;
    }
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
    let candle = Candle {
        time,
        open: price("open", "o", 1)?,
        high: price("high", "h", 2)?,
        low: price("low", "l", 3)?,
        close: price("close", "c", 4)?,
        volume: number(field("volume", "v", 5)).unwrap_or(0.0),
    };
    if candle.low > candle.open.min(candle.close) || candle.high < candle.open.max(candle.close) {
        return Err("a candle's high and low hold its open and close".to_owned());
    }
    Ok(candle)
}

/// The candles of a `candles` pane, as its source sent them, oldest
/// first.
pub(crate) struct CandleFeed {
    candles: VecDeque<Placed>,
    look: Look,
    title: Option<String>,
    /// How many candles were ever added: the newest one's key.
    added: u64,
}

/// A candle where the chart has it.
#[derive(Clone, Debug)]
struct Placed {
    candle: Candle,
    /// Its row's key: two days' `09:30` are two candles.
    key: u64,
    /// Where it goes along the time axis ([`placed_at`]).
    at: NaiveDateTime,
}

impl Placed {
    /// It as the chart's row.
    fn row(&self) -> Value {
        let c = &self.candle;
        json!({"key": self.key.to_string(), "time": self.at.format(AXIS).to_string(),
               "open": c.open, "high": c.high, "low": c.low, "close": c.close,
               "volume": c.volume})
    }
}

/// How the chart reads and says a time.
const AXIS: &str = "%Y-%m-%dT%H:%M:%S";

impl CandleFeed {
    /// `one` in place of the candle it is: the newest, still forming, or
    /// one before it whose name is a full date and time. A time of day
    /// before the newest's is the next day's. Its row, if it was here.
    fn replace(&mut self, one: &Candle) -> Option<Value> {
        let newest = self.candles.len().checked_sub(1)?;
        let at = if self.candles[newest].candle.time == one.time {
            newest
        } else {
            let at = read_time(&one.time)?;
            self.candles.iter().rposition(|placed| placed.at == at)?
        };
        self.candles[at].candle = one.clone();
        Some(self.candles[at].row())
    }

    /// `candle` added after the newest, the oldest let go past
    /// [`MOST_CANDLES`]: its key, for the chart to let go too.
    fn add(&mut self, candle: Candle) -> Option<u64> {
        let at = placed_at(&candle.time, self.candles.back().map(|last| last.at));
        self.added += 1;
        self.candles.push_back(Placed {
            candle,
            key: self.added,
            at,
        });
        if self.candles.len() > MOST_CANDLES {
            return self.candles.pop_front().map(|oldest| oldest.key);
        }
        None
    }
}

/// Where a period named `name` goes along the time axis, after the
/// candle at `last`: at the date and time it names, or its date's
/// midnight; a time of day at the first one after `last` (today's for a
/// first candle), so a night's `00:00` follows its `23:59`; any other
/// name a minute after `last`.
fn placed_at(name: &str, last: Option<NaiveDateTime>) -> NaiveDateTime {
    if let Some(at) = read_time(name) {
        return at;
    }
    let today = chrono::Local::now().date_naive();
    let of_day = ["%H:%M:%S", "%H:%M"]
        .iter()
        .find_map(|format| NaiveTime::parse_from_str(name.trim(), format).ok());
    match (of_day, last) {
        (Some(time), None) => today.and_time(time),
        (Some(time), Some(last)) => {
            let at = last.date().and_time(time);
            if at > last {
                at
            } else {
                at.checked_add_signed(chrono::Duration::days(1))
                    .unwrap_or(last)
            }
        }
        (None, None) => today.and_time(NaiveTime::MIN),
        // The last time there is, for one past it.
        (None, Some(last)) => last
            .checked_add_signed(chrono::Duration::minutes(1))
            .unwrap_or(last),
    }
}

/// The date and time `name` is, or its date's midnight.
fn read_time(name: &str) -> Option<NaiveDateTime> {
    let name = name.trim();
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(at) = NaiveDateTime::parse_from_str(name, format) {
            return Some(at);
        }
    }
    let day = NaiveDate::parse_from_str(name, "%Y-%m-%d").ok()?;
    Some(day.and_time(NaiveTime::MIN))
}

impl Fed for CandleFeed {
    const NAME: &'static str = "candles";

    fn new() -> Self {
        Self {
            candles: VecDeque::new(),
            look: Look::default(),
            title: None,
            added: 0,
        }
    }

    fn apply(&mut self, line: &Value, out: &FeedSender) -> Result<(), String> {
        let Some(fields) = line.as_object() else {
            return Err("a line is a JSON object".to_owned());
        };
        // All of it read before any is taken: a line is, or is not.
        let look = self.look.read(fields)?;
        let all: Option<Vec<Candle>> = match fields.get("candles") {
            Some(all) => {
                let all = all.as_array().ok_or("candles is a list")?;
                Some(all.iter().map(candle_of).collect::<Result<_, _>>()?)
            }
            None => None,
        };
        let one = fields.get("candle").map(candle_of).transpose()?;
        self.look = look;
        if let Some(title) = fields.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        if fields.get("clear") == Some(&Value::Bool(true)) {
            self.candles.clear();
            self.look.last = None;
            out.send(json!({"rows": []}));
        }
        if let Some(read) = all {
            self.candles.clear();
            for candle in read {
                if self.replace(&candle).is_none() {
                    self.add(candle);
                }
            }
            let rows: Vec<Value> = self.candles.iter().map(Placed::row).collect();
            out.send(json!({ "rows": rows }));
        }
        if let Some(one) = one {
            if let Some(row) = self.replace(&one) {
                out.send(json!({ "upsert": [row] }));
            } else {
                if let Some(gone) = self.add(one) {
                    out.send(json!({ "remove": [gone.to_string()] }));
                }
                if let Some(newest) = self.candles.back() {
                    out.send(json!({ "upsert": [newest.row()] }));
                }
            }
        }
        if let Some(last) = fields.get("last") {
            self.look.last = number(Some(last));
        }
        Ok(())
    }

    fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    fn look(&self) -> Look {
        self.look
    }

    fn element(changes: FeedStream, told: &Told, looks: &Arc<Looks>) -> Element {
        let told = Rc::clone(told);
        let chart = Candles::feed(Feed::stream(changes))
            .volume(true)
            .last_line(true)
            .autofocus(true)
            .on_event(move |event: &ComponentEvent| {
                if event.event == "submit" {
                    let mut said = event.value.clone();
                    if let Some(fields) = said.as_object_mut() {
                        fields.insert("event".to_owned(), json!("pick"));
                    }
                    told.borrow_mut().push(said);
                }
            });
        looking(looks, move |look| {
            let chart = chart.clone().last(look.last).red_up(look.red_up);
            chart.decimals(look.decimals).into()
        })
    }

    fn text(&self) -> String {
        let title = self.title.as_deref().unwrap_or("");
        let mut text = match self.candles.back() {
            None => format!("{title}  waiting for candles"),
            Some(Placed { candle: c, .. }) => format!(
                "{title}  {}  O {} H {} L {} C {}",
                c.time, c.open, c.high, c.low, c.close
            ),
        };
        for Placed { candle: c, .. } in &self.candles {
            let _ = write!(
                text,
                "\n{}\t{}\t{}\t{}\t{}\t{}",
                c.time, c.open, c.high, c.low, c.close, c.volume
            );
        }
        text
    }

    fn report(&self) -> Value {
        let last = self
            .look
            .last
            .or_else(|| self.candles.back().map(|c| c.candle.close));
        json!({ "candles": self.candles.len(), "last": last })
    }

    /// A pick says the candle's time as its source does, not where the
    /// chart has it.
    fn told(&self, event: &mut Value) {
        let picked = event["time"]
            .as_str()
            .and_then(|at| NaiveDateTime::parse_from_str(at, AXIS).ok())
            .and_then(|at| self.candles.iter().rev().find(|placed| placed.at == at));
        if let Some(placed) = picked {
            event["time"] = json!(placed.candle.time);
        }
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

/// How many levels a side of the ladder takes.
const MOST_LEVELS: usize = 1000;

/// A side's levels as a source sends them: `[[price, size], …]` or
/// `[{"price", "size"}, …]`.
fn levels_of(value: &Value) -> Result<Vec<(f64, f64)>, String> {
    let levels = value.as_array().ok_or("a side is a list of levels")?;
    if levels.len() > MOST_LEVELS {
        return Err(format!("a side has at most {MOST_LEVELS} levels"));
    }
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
    look: Look,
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
            look: Look::default(),
            title: None,
        }
    }

    fn apply(&mut self, line: &Value, out: &FeedSender) -> Result<(), String> {
        let Some(fields) = line.as_object() else {
            return Err("a line is a JSON object".to_owned());
        };
        // All of it read before any is taken: a line is, or is not.
        let look = self.look.read(fields)?;
        let bids = fields.get("bids").map(levels_of).transpose()?;
        let asks = fields.get("asks").map(levels_of).transpose()?;
        let orders = match fields.get("orders") {
            Some(orders) => Some(orders.as_array().ok_or("orders is a list")?),
            None => None,
        };
        self.look = look;
        if let Some(title) = fields.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        // The last trade forgotten: the ladder is centred on it.
        let forget = json!({"remove": ["trade"]});
        if fields.get("clear") == Some(&Value::Bool(true)) {
            self.bids.clear();
            self.asks.clear();
            self.orders.clear();
            self.last = None;
            out.send(self.book());
            out.send(json!({"orders": []}));
            out.send(forget.clone());
        }
        let book = bids.is_some() || asks.is_some();
        self.bids = bids.unwrap_or_else(|| std::mem::take(&mut self.bids));
        self.asks = asks.unwrap_or_else(|| std::mem::take(&mut self.asks));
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
        } else if fields.get("last") == Some(&Value::Null) {
            self.last = None;
            out.send(forget);
        }
        if let Some(orders) = orders {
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

    fn look(&self) -> Look {
        self.look
    }

    fn element(changes: FeedStream, told: &Told, looks: &Arc<Looks>) -> Element {
        let (orders, cancels, picks) = (Rc::clone(told), Rc::clone(told), Rc::clone(told));
        let ladder = Ladder::new("").stream(changes).autofocus(true);
        let ladder = move |look: Look| ladder.clone().decimals(look.decimals).into();
        looking(looks, ladder)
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
            "centre the ladder on the last trade again".to_owned(),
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
    /// How it's drawn, as the source asks.
    looks: Arc<Looks>,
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
                    looks,
                    lines,
                    last_error,
                } = &mut *state;
                for line in read {
                    *lines += 1;
                    if let Err(why) = line.and_then(|line| widget.apply(&line, out)) {
                        *last_error = Some(why);
                    }
                }
                looks.set(widget.look());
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
        let looks = Arc::<Looks>::default();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                widget: W::new(),
                out,
                looks: Arc::clone(&looks),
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
        let inner = ComponentPane::new(name.clone(), W::element(changes, &told, &looks))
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
        for mut event in told {
            self.shared.state().widget.told(&mut event);
            self.shell.streams.event(self.id, &event);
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
        if view.sizes && (area.height, area.width) != self.size && !area.is_empty() {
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
        let outside = json!({"candle": {"time": "09:31", "o": 1, "h": 2, "l": 1, "c": 5}});
        assert!(chart.apply(&outside, &out).is_err());
        assert_eq!(chart.apply(&json!({"clear": false}), &out), Ok(()));
        assert_eq!(chart.report()["candles"], 1);
        assert_eq!(chart.apply(&json!({"clear": true}), &out), Ok(()));
        assert_eq!(chart.report()["candles"], 0);
        let deep: Vec<serde_json::Value> = (0..1001).map(|n| json!([n, 1])).collect();
        assert!(ladder.apply(&json!({ "bids": deep }), &out).is_err());
        // Past the last time there is, a candle is put at it.
        let mut candles = CandleFeed::new();
        for time in ["+262142-12-31T23:59:59", "next", "00:00"] {
            let one = json!({ "candle": [time, 1, 2, 0.5, 1.5, 10] });
            let _ = candles.apply(&one, &out);
        }
        // How it's drawn: a setting it doesn't have refuses the line.
        let look = json!({"decimals": 3, "colours": "red-up", "last": 7.5});
        assert_eq!(candles.apply(&look, &out), Ok(()));
        let read = candles.look();
        assert_eq!(
            (read.decimals, read.red_up, read.last),
            (Some(3), true, Some(7.5))
        );
        for bad in [
            json!({"decimals": 1.5}),
            json!({"decimals": 11}),
            json!({"colours": "blue"}),
        ] {
            assert!(candles.apply(&bad, &out).is_err(), "{bad}");
        }
        assert_eq!(candles.look(), read);
        let plain = json!({"decimals": null, "colours": "green-up"});
        assert_eq!(candles.apply(&plain, &out), Ok(()));
        assert_eq!(
            (candles.look().decimals, candles.look().red_up),
            (None, false)
        );
        // One side wrong: neither taken.
        let half = json!({ "bids": [[1.5, 99]], "asks": "bad" });
        let bid = ladder.report()["bid"].clone();
        assert!(ladder.apply(&half, &out).is_err());
        assert_eq!(ladder.report()["bid"], bid);
    }

    /// A line refused changes nothing: no title, no setting, nothing
    /// cleared.
    #[test]
    fn a_line_refused_is_not_taken_in_part() {
        let (out, _changes) = feed_channel();
        let mut chart = CandleFeed::new();
        let kept = json!({"title": "kept", "candle": ["1", 1, 2, 0.5, 1.5]});
        assert_eq!(chart.apply(&kept, &out), Ok(()));
        for bad in [
            json!({"title": "X", "clear": true, "decimals": 4, "candles": "bad"}),
            json!({"title": "X", "clear": true, "candles": [["1", 5, 4, 3, 2]]}),
            json!({"title": "X", "candles": [], "candle": ["1", 5, 4, 3, 2]}),
        ] {
            assert!(chart.apply(&bad, &out).is_err(), "{bad}");
            assert_eq!(chart.title(), Some("kept"));
            assert_eq!(chart.report()["candles"], 1);
            assert_eq!(chart.look().decimals, None);
        }
        let mut ladder = LadderFeed::new();
        let kept = json!({"title": "kept", "bids": [[1, 2]], "last": 1});
        assert_eq!(ladder.apply(&kept, &out), Ok(()));
        for bad in [
            json!({"title": "X", "clear": true, "bids": "x"}),
            json!({"title": "X", "clear": true, "orders": "x"}),
        ] {
            assert!(ladder.apply(&bad, &out).is_err(), "{bad}");
            assert_eq!(ladder.title(), Some("kept"));
            assert_eq!(ladder.report()["bid"], 1.0);
        }
        // The last trade goes with the rest, or on its own.
        assert_eq!(ladder.apply(&json!({"clear": true}), &out), Ok(()));
        assert_eq!(ladder.last, None);
        assert_eq!(ladder.apply(&kept, &out), Ok(()));
        assert_eq!(ladder.apply(&json!({"last": null}), &out), Ok(()));
        assert_eq!(ladder.last, None);
    }

    /// The candles `times` name, one a line, as the chart orders them.
    fn placed(times: &[&str]) -> CandleFeed {
        let (out, _changes) = feed_channel();
        let mut chart = CandleFeed::new();
        for time in times {
            let line = json!({"candle": [time, 1, 2, 1, 2]});
            assert_eq!(chart.apply(&line, &out), Ok(()));
        }
        chart
    }

    #[test]
    fn candles_past_midnight_follow_the_night_s() {
        let chart = placed(&["23:58", "23:59", "00:00", "00:01", "23:58"]);
        assert!(chart.candles.iter().is_sorted_by(|a, b| a.at < b.at));
        assert_eq!(chart.report()["candles"], 5, "two 23:58s, a day apart");
    }

    #[test]
    fn a_period_twice_in_a_history_is_one_candle() {
        let (out, _changes) = feed_channel();
        let mut chart = CandleFeed::new();
        let line = json!({"candles": [["09:30", 1, 2, 1, 2], ["09:31", 1, 2, 1, 2], ["09:31", 1, 3, 1, 3]]});
        assert_eq!(chart.apply(&line, &out), Ok(()));
        assert_eq!(chart.report()["candles"], 2);
        assert_eq!(chart.report()["last"], 3.0);
    }

    #[test]
    fn a_dated_candle_said_again_is_corrected_where_it_is() {
        let mut chart = placed(&["2026-12-19T09:30", "2026-12-19T09:31"]);
        let (out, _changes) = feed_channel();
        let line = json!({"candle": ["2026-12-19T09:30", 1, 9, 1, 2]});
        assert_eq!(chart.apply(&line, &out), Ok(()));
        assert_eq!(chart.report()["candles"], 2);
        assert!((chart.candles[0].candle.high - 9.0).abs() < f64::EPSILON);
    }

    #[test]
    fn numbered_candles_stay_in_order_past_a_day_of_them() {
        let names: Vec<String> = (0..1500).map(|n| n.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let chart = placed(&names);
        assert!(chart.candles.iter().is_sorted_by(|a, b| a.at < b.at));
        // Picked, a candle is said by its source's name for it.
        let mut event = json!({"event": "pick", "time": chart.candles[7].row()["time"]});
        chart.told(&mut event);
        assert_eq!(event["time"], "7");
    }
}
