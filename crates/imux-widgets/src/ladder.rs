//! A depth ladder (a DOM, depth of market): prices down the middle, the
//! highest at the top; the size bid at each on the left and the size
//! offered on the right, each over a bar as long as its share of the
//! biggest; the inside market (the best bid and ask) marked, the last
//! trade's price pointed at, and your working orders beside their
//! prices. The cursor is on a price: `b` buys there, `s` sells, `x`
//! cancels what you have there, each told to the source.
//!
//! The colours are the table's colour code ([`crate::table::colours`]):
//! bids in the buy tone, asks in the sell tone, your orders in info.
//!
//! Its source sends JSON objects ([`Ladder::apply`]):
//!
//! * `bids`, `asks`: every level of the side, in place of those there:
//!   `[[price, size], …]` or `[{"price", "size"}, …]`;
//! * `last`: the last trade's price (and `last_size`);
//! * `orders`: your working orders, in place of those there:
//!   `[{"price", "side": "buy" | "sell", "qty"}]`;
//! * `tick`: the price step: with it, every price between the levels has
//!   a row (a level with nothing at it shown empty), as a ladder does;
//! * `title`, `decimals`, `clear`.
//!
//! Keys: `j` `k` move, `c` (or Esc) centres on the inside market and
//! keeps it there, `b` `s` buy and sell at the cursor's price, `x`
//! cancels there, Enter picks the price.

use std::fmt::Write as _;

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use serde_json::Value;

use crate::table::colours;
use crate::table::model::Tone;

/// The most levels a side keeps, and the most rows a ladder makes
/// between its top and bottom levels when it fills in the ticks.
pub const MOST_LEVELS: usize = 1000;

/// Which side of the market.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Buying: a bid.
    Buy,
    /// Selling: an ask, an offer.
    Sell,
}

impl Side {
    /// Its name, as a source writes it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
        }
    }
}

/// One of your orders, working.
#[derive(Debug, Clone, PartialEq)]
pub struct Order {
    /// Its price.
    pub price: f64,
    /// Buying or selling.
    pub side: Side,
    /// How much.
    pub qty: f64,
}

/// What the person did, for the source.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// `b` or `s`: an order asked for at `price`.
    Order {
        /// Buying or selling.
        side: Side,
        /// At this price.
        price: f64,
    },
    /// `x`: your orders at `price` to cancel.
    Cancel {
        /// At this price.
        price: f64,
    },
    /// Enter on a price.
    Pick {
        /// The price.
        price: f64,
    },
}

/// A price level: its price and the size there.
pub type Level = (f64, f64);

/// A depth ladder.
#[derive(Debug)]
pub struct Ladder {
    theme: Theme,
    /// Its title, as its source said.
    pub title: Option<String>,
    /// The bids, the best (highest) first.
    bids: Vec<(f64, f64)>,
    /// The asks, the best (lowest) first.
    asks: Vec<(f64, f64)>,
    last: Option<f64>,
    last_size: Option<f64>,
    orders: Vec<Order>,
    tick: Option<f64>,
    decimals: Option<usize>,
    /// The price the cursor is on; none: centred on the inside market,
    /// kept there as it moves.
    cursor: Option<f64>,
    events: Vec<Event>,
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// A side's levels as a source writes them.
fn levels_of(value: &Value, name: &str) -> Result<Vec<(f64, f64)>, String> {
    let items = value
        .as_array()
        .ok_or_else(|| format!("{name} is a list of [price, size]"))?;
    if items.len() > MOST_LEVELS {
        return Err(format!("more than {MOST_LEVELS} {name}"));
    }
    items
        .iter()
        .map(|level| {
            let (price, size) = match level {
                Value::Array(pair) => (pair.first(), pair.get(1)),
                Value::Object(object) => (object.get("price"), object.get("size")),
                _ => (None, None),
            };
            match (price.and_then(number), size.and_then(number)) {
                (Some(price), Some(size)) => Ok((price, size)),
                _ => Err(format!("a level of {name} is [price, size]")),
            }
        })
        .collect()
}

/// Your orders as a source writes them.
fn orders_of(value: &Value) -> Result<Vec<Order>, String> {
    let items = value.as_array().ok_or("orders is a list")?;
    items
        .iter()
        .take(MOST_LEVELS)
        .map(|order| {
            let price = order.get("price").and_then(number);
            let qty = order.get("qty").and_then(number).unwrap_or(0.0);
            let side = match order
                .get("side")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
            {
                Some(side) if side == "buy" || side == "bid" => Side::Buy,
                Some(side) if side == "sell" || side == "ask" => Side::Sell,
                _ => return Err("an order's side is buy or sell".to_owned()),
            };
            price
                .map(|price| Order { price, side, qty })
                .ok_or_else(|| "an order has a price".to_owned())
        })
        .collect()
}

/// Two prices the same, to a hair (prices come as text and floats).
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= a.abs().max(b.abs()).max(1.0) * 1e-9
}

/// A size, short.
fn size_said(size: f64) -> String {
    match size.abs() {
        s if s >= 1e6 => format!("{:.1}M", size / 1e6),
        s if s >= 1e4 => format!("{:.0}k", size / 1e3),
        _ if size.fract() == 0.0 => format!("{size:.0}"),
        _ => format!("{size:.2}"),
    }
}

impl Ladder {
    /// An empty ladder, drawn in `theme`.
    #[must_use]
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            title: None,
            bids: Vec::new(),
            asks: Vec::new(),
            last: None,
            last_size: None,
            orders: Vec::new(),
            tick: None,
            decimals: None,
            cursor: None,
            events: Vec::new(),
        }
    }

    /// The best bid and the best ask.
    #[must_use]
    pub fn inside(&self) -> (Option<Level>, Option<Level>) {
        (self.bids.first().copied(), self.asks.first().copied())
    }

    /// Your working orders.
    #[must_use]
    pub fn orders(&self) -> &[Order] {
        &self.orders
    }

    /// The price the cursor is on: as moved, else the best bid (else the
    /// best ask, the last price).
    #[must_use]
    pub fn cursor_price(&self) -> Option<f64> {
        self.cursor
            .or_else(|| self.bids.first().map(|level| level.0))
            .or_else(|| self.asks.first().map(|level| level.0))
            .or(self.last)
    }

    /// Takes one message from its source.
    ///
    /// # Errors
    ///
    /// Why it does not read: nothing of it is taken then.
    pub fn apply(&mut self, message: &Value) -> Result<(), String> {
        let object = message.as_object().ok_or("a message is an object")?;
        let bids = object
            .get("bids")
            .map(|b| levels_of(b, "bids"))
            .transpose()?;
        let asks = object
            .get("asks")
            .map(|a| levels_of(a, "asks"))
            .transpose()?;
        let orders = object.get("orders").map(orders_of).transpose()?;
        let tick = match object.get("tick") {
            None => self.tick,
            Some(Value::Null) => None,
            Some(tick) => Some(
                number(tick)
                    .filter(|t| *t > 0.0)
                    .ok_or("tick is a price step above nought")?,
            ),
        };
        if object.get("clear").and_then(Value::as_bool) == Some(true) {
            self.bids.clear();
            self.asks.clear();
            self.orders.clear();
            self.last = None;
            self.last_size = None;
            self.cursor = None;
        }
        self.tick = tick;
        if let Some(mut bids) = bids {
            bids.sort_by(|a, b| b.0.total_cmp(&a.0));
            self.bids = bids;
        }
        if let Some(mut asks) = asks {
            asks.sort_by(|a, b| a.0.total_cmp(&b.0));
            self.asks = asks;
        }
        if let Some(orders) = orders {
            self.orders = orders;
        }
        if let Some(last) = object.get("last") {
            self.last = number(last);
        }
        if let Some(size) = object.get("last_size") {
            self.last_size = number(size);
        }
        if let Some(title) = object.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        if let Some(decimals) = object.get("decimals").and_then(Value::as_u64) {
            self.decimals = usize::try_from(decimals.min(10)).ok();
        }
        Ok(())
    }

    /// The prices it has rows for, the highest first: every level's, the
    /// last price's and your orders', and with a tick every step between
    /// the lowest and the highest (at most [`MOST_LEVELS`]).
    #[must_use]
    pub fn prices(&self) -> Vec<f64> {
        let mut prices: Vec<f64> = self
            .bids
            .iter()
            .chain(&self.asks)
            .map(|level| level.0)
            .chain(self.last)
            .chain(self.orders.iter().map(|order| order.price))
            .collect();
        if let Some(tick) = self.tick
            && let (Some(low), Some(high)) = (
                prices.iter().copied().reduce(f64::min),
                prices.iter().copied().reduce(f64::max),
            )
        {
            let steps = ((high - low) / tick).round();
            #[expect(clippy::cast_precision_loss, reason = "a thousand")]
            let most = MOST_LEVELS as f64;
            if steps.is_finite() && steps < most {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "under MOST_LEVELS"
                )]
                let steps = steps as usize;
                prices.extend(
                    (0..=steps)
                        .map(|n| {
                            #[expect(clippy::cast_precision_loss, reason = "under MOST_LEVELS")]
                            let n = n as f64;
                            (low + n * tick) / tick
                        })
                        .map(|units| units.round() * tick),
                );
            }
        }
        prices.sort_by(|a, b| b.total_cmp(a));
        prices.dedup_by(|a, b| same(*a, *b));
        prices
    }

    fn places(&self) -> usize {
        self.decimals.unwrap_or_else(|| {
            self.tick.map_or(2, |tick| {
                let text = format!("{tick}");
                text.split_once('.').map_or(0, |(_, places)| places.len())
            })
        })
    }

    /// What the person did since last asked.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Takes a key: whether it was the ladder's.
    pub fn key(&mut self, chord: Chord) -> bool {
        if chord.ctrl || chord.alt {
            return false;
        }
        let prices = self.prices();
        let at = self
            .cursor_price()
            .and_then(|price| prices.iter().position(|p| same(*p, price)));
        let price = self.cursor_price();
        match chord.key {
            Key::Char('j') | Key::Down => {
                self.cursor = at.and_then(|at| prices.get(at + 1).or(prices.get(at)).copied());
            }
            Key::Char('k') | Key::Up => {
                self.cursor = at.and_then(|at| prices.get(at.saturating_sub(1)).copied());
            }
            Key::Char('c') | Key::Esc => self.cursor = None,
            Key::Char(c @ ('b' | 's')) => {
                if let Some(price) = price {
                    let side = if c == 'b' { Side::Buy } else { Side::Sell };
                    self.events.push(Event::Order { side, price });
                }
            }
            Key::Char('x') => {
                if let Some(price) = price {
                    self.events.push(Event::Cancel { price });
                }
            }
            Key::Enter => {
                if let Some(price) = price {
                    self.events.push(Event::Pick { price });
                }
            }
            _ => return false,
        }
        true
    }

    /// Moves the cursor a row by a wheel's turn.
    pub fn scroll(&mut self, down: bool) {
        self.key(Chord::plain(if down {
            Key::Char('j')
        } else {
            Key::Char('k')
        }));
    }

    /// The ladder as text: a row a price, bid size, price, ask size
    /// (what a search or `pane.read` reads).
    #[must_use]
    pub fn as_text(&self) -> String {
        let d = self.places();
        let mut text = String::from("Bid\tPrice\tAsk");
        for price in self.prices() {
            let size = |side: &[(f64, f64)]| {
                side.iter()
                    .find(|level| same(level.0, price))
                    .map_or_else(String::new, |level| size_said(level.1))
            };
            let _ = write!(
                text,
                "\n{}\t{price:.d$}\t{}",
                size(&self.bids),
                size(&self.asks)
            );
        }
        text
    }

    /// Draws it in `area`.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        let _span = i3tui_tiles::trace::span("ladder.draw");
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, buf);
        if area.width < 20 || area.height < 4 {
            return;
        }
        let dim = self.theme.dim();
        self.draw_head(area, buf);
        let prices = self.prices();
        let cols = self.columns(area, &prices);
        // The headings.
        let y = area.y + 1;
        let side = usize::from(cols.side);
        let bid = format!("{:>side$}", "Bid");
        crate::put_in(buf, area, (cols.bid, y), &bid, side, dim);
        let width = usize::from(cols.price_width);
        let price = format!("{:^width$}", "Price");
        crate::put_in(buf, area, (cols.price, y), &price, width, dim);
        crate::put_in(buf, area, (cols.ask, y), "Ask", side, dim);
        if prices.is_empty() {
            let width = usize::from(area.width);
            crate::put_in(
                buf,
                area,
                (area.x, y + 1),
                "waiting for the book",
                width,
                dim,
            );
            return;
        }
        // The rows in sight: the cursor's (or the inside market's) in the
        // middle.
        let rows = usize::from(area.height - 2);
        let (best_bid, best_ask) = self.inside();
        let centre = self
            .cursor
            .or_else(|| match (best_bid, best_ask) {
                (Some(bid), Some(ask)) => Some(f64::midpoint(bid.0, ask.0)),
                (bid, ask) => bid.or(ask).map(|level| level.0).or(self.last),
            })
            .and_then(|price| prices.iter().position(|p| *p < price || same(*p, price)))
            .unwrap_or(0);
        let top = centre
            .saturating_sub(rows / 2)
            .min(prices.len().saturating_sub(rows));
        let most = self
            .bids
            .iter()
            .chain(&self.asks)
            .map(|level| level.1)
            .fold(0.0, f64::max);
        for (line, price) in prices.iter().skip(top).take(rows).enumerate() {
            let y = area.y + 2 + u16::try_from(line).unwrap_or(0);
            let row = Row {
                area,
                y,
                price: *price,
            };
            let level = |side: &[Level]| side.iter().find(|l| same(l.0, *price)).map(|l| l.1);
            let (bid, ask) = (level(&self.bids), level(&self.asks));
            if let Some(size) = bid {
                draw_size(&row, &cols, Side::Buy, size / most, size, buf);
            }
            if let Some(size) = ask {
                draw_size(&row, &cols, Side::Sell, size / most, size, buf);
            }
            self.draw_price(&row, &cols, bid.is_some() || ask.is_some(), buf);
            self.draw_orders(&row, &cols, buf);
        }
    }

    /// The top line: the title, the spread, the sizes each side.
    fn draw_head(&self, area: Rect, buf: &mut Buffer) {
        let d = self.places();
        let total = |side: &[Level]| side.iter().map(|level| level.1).sum::<f64>();
        let spread = match self.inside() {
            (Some(bid), Some(ask)) => format!("spread {:.d$}", ask.0 - bid.0),
            _ => String::new(),
        };
        let head = format!(
            "{}  {spread}  bids {}  asks {}",
            self.title.as_deref().unwrap_or(""),
            size_said(total(&self.bids)),
            size_said(total(&self.asks))
        );
        crate::put_in(
            buf,
            area,
            (area.x, area.y),
            head.trim_start(),
            usize::from(area.width),
            Style::default()
                .fg(self.theme.text.colour())
                .add_modifier(Modifier::BOLD),
        );
    }

    /// Where its columns go: orders, bid size, price, ask size, orders.
    fn columns(&self, area: Rect, prices: &[f64]) -> Columns {
        let d = self.places();
        let price_width = prices
            .iter()
            .map(|p| format!("{p:.d$}").len())
            .max()
            .unwrap_or(6)
            + 3;
        let price_width = u16::try_from(price_width).unwrap_or(10);
        let orders = 7.min((area.width.saturating_sub(price_width)) / 6);
        let side = (area.width.saturating_sub(price_width + orders * 2)) / 2;
        let bid = area.x + orders;
        let price = bid + side;
        let ask = price + price_width;
        Columns {
            left_orders: area.x,
            bid,
            price,
            ask,
            right_orders: ask + side,
            side,
            price_width,
            orders,
        }
    }

    /// A row's price: the inside market's in its side's colours, the last
    /// trade's pointed at, the cursor's reversed, one with no size dim.
    fn draw_price(&self, row: &Row, cols: &Columns, sized: bool, buf: &mut Buffer) {
        let (price, d) = (row.price, self.places());
        let (best_bid, best_ask) = self.inside();
        let plain = Style::default().fg(self.theme.text.colour());
        let mut style = if best_bid.is_some_and(|b| same(b.0, price)) {
            colours::row(Tone::Buy, false).add_modifier(Modifier::BOLD)
        } else if best_ask.is_some_and(|a| same(a.0, price)) {
            colours::row(Tone::Sell, false).add_modifier(Modifier::BOLD)
        } else if sized {
            plain
        } else {
            self.theme.dim()
        };
        if self.cursor_price().is_some_and(|c| same(c, price)) {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let text = format!(
            " {:^w$} ",
            format!("{price:.d$}"),
            w = usize::from(cols.price_width - 2)
        );
        let width = usize::from(cols.price_width);
        crate::put_in(buf, row.area, (cols.price, row.y), &text, width, style);
        if self.last.is_some_and(|l| same(l, price)) {
            let mark = plain.fg(colours::INFO).add_modifier(Modifier::BOLD);
            crate::put_in(buf, row.area, (cols.price, row.y), "▶", 1, mark);
        }
    }

    /// Your orders at a row's price, beside their side.
    fn draw_orders(&self, row: &Row, cols: &Columns, buf: &mut Buffer) {
        if cols.orders <= 1 {
            return;
        }
        let width = usize::from(cols.orders - 1);
        for (side, x) in [
            (Side::Buy, cols.left_orders),
            (Side::Sell, cols.right_orders),
        ] {
            let qty: f64 = self
                .orders
                .iter()
                .filter(|o| o.side == side && same(o.price, row.price))
                .map(|o| o.qty)
                .sum();
            if qty > 0.0 {
                let text = format!("{:^width$}", size_said(qty));
                let style = colours::row(Tone::Info, false);
                crate::put_in(buf, row.area, (x, row.y), &text, width, style);
            }
        }
    }
}

/// A side's size at a row: a bar `share` of the side's width growing
/// out from the price, the size on it.
fn draw_size(row: &Row, cols: &Columns, side: Side, share: f64, amount: f64, buf: &mut Buffer) {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "within the side's cells"
    )]
    let cells = ((share.max(0.0) * f64::from(cols.side)).round() as u16).min(cols.side);
    let (text_colour, ground) = match side {
        Side::Buy => (colours::BUY, colours::BID_BAR),
        Side::Sell => (colours::SELL, colours::ASK_BAR),
    };
    let style = Style::default().fg(text_colour).bg(ground);
    let (bar, text) = match side {
        Side::Buy => (
            cols.price - cells..cols.price,
            format!("{} ", size_said(amount)),
        ),
        Side::Sell => (
            cols.ask..cols.ask + cells,
            format!(" {}", size_said(amount)),
        ),
    };
    for x in bar {
        buf[(x, row.y)].set_symbol(" ").set_style(style);
    }
    let w = u16::try_from(text.len()).unwrap_or(0).min(cols.side);
    let x = match side {
        Side::Buy => cols.price - w,
        Side::Sell => cols.ask,
    };
    let on = if cells >= w {
        style
    } else {
        Style::default().fg(text_colour)
    };
    crate::put_in(
        buf,
        row.area,
        (x, row.y),
        &text,
        usize::from(w),
        on.add_modifier(Modifier::BOLD),
    );
}

/// Where a ladder's columns start, and their widths.
struct Columns {
    left_orders: u16,
    bid: u16,
    price: u16,
    ask: u16,
    right_orders: u16,
    /// A side's size column's width.
    side: u16,
    price_width: u16,
    /// An orders column's width.
    orders: u16,
}

/// A row being drawn: where, and its price.
struct Row {
    area: Rect,
    y: u16,
    price: f64,
}

#[cfg(test)]
mod tests {
    use super::{Event, Ladder, Side};
    use i3tui_tiles::{Chord, Key, Theme};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use serde_json::json;

    fn ladder() -> Ladder {
        let mut ladder = Ladder::new(Theme::default());
        let ok = ladder.apply(&json!({
            "title": "AAPL", "tick": 0.01,
            "bids": [[190.48, 300], [190.50, 500], {"price": 190.47, "size": 1200}],
            "asks": [[190.53, 400], [190.52, 100]],
            "last": 190.52,
            "orders": [{"price": 190.48, "side": "buy", "qty": 100}],
        }));
        assert_eq!(ok, Ok(()));
        ladder
    }

    fn screen(ladder: &mut Ladder) -> (Vec<String>, Buffer) {
        let area = Rect::new(0, 0, 48, 12);
        let mut buf = Buffer::empty(area);
        ladder.render(area, &mut buf);
        let lines = (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        (lines, buf)
    }

    #[test]
    fn its_rows_are_every_tick_between_the_levels_highest_first() {
        let mut ladder = ladder();
        let prices: Vec<String> = ladder.prices().iter().map(|p| format!("{p:.2}")).collect();
        assert_eq!(
            prices,
            [
                "190.53", "190.52", "190.51", "190.50", "190.49", "190.48", "190.47"
            ]
        );
        assert_eq!(
            ladder.inside(),
            (Some((190.50, 500.0)), Some((190.52, 100.0))),
            "sorted"
        );
        assert!(
            ladder.apply(&json!({"bids": [[1]]})).is_err(),
            "a level has a size"
        );
    }

    #[test]
    fn it_draws_bids_and_asks_in_their_tones_around_the_prices() {
        use crate::table::colours;
        let mut ladder = ladder();
        let (lines, buf) = screen(&mut ladder);
        assert!(lines[0].contains("spread 0.02"), "{lines:?}");
        let row = |price: &str| {
            lines
                .iter()
                .position(|line| line.contains(price))
                .unwrap_or(0)
        };
        let (ask, bid) = (row("190.53"), row("190.50"));
        assert!(ask < bid, "the highest at the top: {lines:?}");
        assert!(lines[bid].contains("500"), "{lines:?}");
        assert!(
            lines[row("190.52")].contains('▶'),
            "the last trade: {lines:?}"
        );
        // The bid's bar in its tone, behind its size.
        let y = u16::try_from(bid).unwrap_or(0);
        assert!(
            (0..48).any(|x| buf[(x, y)].bg == colours::BID_BAR),
            "{lines:?}"
        );
        let y = u16::try_from(ask).unwrap_or(0);
        assert!(
            (0..48).any(|x| buf[(x, y)].bg == colours::ASK_BAR),
            "{lines:?}"
        );
        // Your order beside its price, in info.
        let y = u16::try_from(row("190.48")).unwrap_or(0);
        assert!(
            (0..48).any(|x| buf[(x, y)].bg == colours::INFO_GROUND),
            "{lines:?}"
        );
    }

    #[test]
    fn keys_move_buy_sell_and_cancel_at_the_cursors_price() {
        let mut ladder = ladder();
        assert_eq!(ladder.cursor_price(), Some(190.50), "the best bid");
        assert!(ladder.key(Chord::plain(Key::Char('k'))));
        assert!(ladder.key(Chord::plain(Key::Char('k'))));
        assert!(ladder.key(Chord::plain(Key::Char('s'))));
        assert!(ladder.key(Chord::plain(Key::Char('j'))));
        assert!(ladder.key(Chord::plain(Key::Char('j'))));
        assert!(ladder.key(Chord::plain(Key::Char('j'))));
        assert!(ladder.key(Chord::plain(Key::Char('b'))));
        assert!(ladder.key(Chord::plain(Key::Char('x'))));
        let events = ladder.take_events();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            matches!(events[0], Event::Order { side: Side::Sell, price } if near(price, 190.52)),
            "{events:?}"
        );
        assert!(
            matches!(events[1], Event::Order { side: Side::Buy, price } if near(price, 190.49)),
            "{events:?}"
        );
        assert!(
            matches!(events[2], Event::Cancel { price } if near(price, 190.49)),
            "{events:?}"
        );
        assert!(ladder.key(Chord::plain(Key::Char('c'))));
        assert_eq!(
            ladder.cursor_price(),
            Some(190.50),
            "back on the inside market"
        );
    }
}
