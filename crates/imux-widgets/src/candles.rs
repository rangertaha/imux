//! A candlestick chart: each period's open, high, low and close as a
//! candle (its body from open to close, its wick from low to high), the
//! volume under them, the last price as a line across with its label on
//! the price axis, and a crosshair whose candle the top line reads out.
//!
//! The colours are the table's colour code ([`crate::table::colours`]):
//! a candle that closed at or above its open in the up colour, below in
//! the down colour (`"colours": "red-up"` swaps them).
//!
//! Its source sends JSON objects ([`CandleChart::apply`]):
//!
//! * `candles`: every candle, in place of those there, oldest first;
//! * `candle`: one: the newest again (the same `time`, a period still
//!   forming) or the next;
//! * `last`: the last price (else the newest close);
//! * `title`, `decimals` (the prices' places), `colours`, `clear`.
//!
//! A candle is `{"time", "open", "high", "low", "close", "volume"}`
//! (`t o h l c v` too), or `[time, open, high, low, close, volume]`.
//!
//! Keys: `h` `l` move the crosshair, `g` `G` to the first and the
//! newest, `+` `-` zoom (a candle one, two or three cells apart), Esc
//! follows the newest again, Enter picks the candle under it.

use std::collections::VecDeque;
use std::fmt::Write as _;

use i3tui_tiles::{Chord, Key, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde_json::Value;

use crate::table::colours;
use crate::table::model::Tone;

/// The most candles kept: the oldest go.
pub const MOST_CANDLES: usize = 20_000;

/// One period.
#[derive(Debug, Clone, PartialEq)]
pub struct Candle {
    /// Its period, as its source names it (`09:31`, `2026-12-13`).
    pub time: String,
    /// Its first price.
    pub open: f64,
    /// Its highest.
    pub high: f64,
    /// Its lowest.
    pub low: f64,
    /// Its last.
    pub close: f64,
    /// What traded in it.
    pub volume: f64,
}

impl Candle {
    /// Whether it closed at or above its open.
    #[must_use]
    pub fn up(&self) -> bool {
        self.close >= self.open
    }
}

/// What the person did, for the source.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Enter on a candle.
    Pick(Candle),
}

/// A candlestick chart, its model and how it is looked at.
#[derive(Debug)]
pub struct CandleChart {
    theme: Theme,
    /// Its title, as its source said.
    pub title: Option<String>,
    candles: VecDeque<Candle>,
    last: Option<f64>,
    decimals: Option<usize>,
    red_up: bool,
    /// The candle under the crosshair; none: following the newest.
    cursor: Option<usize>,
    /// Cells from one candle to the next: 1 to 3.
    step: u16,
    events: Vec<Event>,
}

/// A number from a JSON value, read as a number or as text.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// A candle as a source writes it.
fn candle_of(value: &Value) -> Result<Candle, String> {
    let field = |long: &str, short: &str, at: usize| -> Option<&Value> {
        match value {
            Value::Object(object) => object.get(long).or_else(|| object.get(short)),
            Value::Array(items) => items.get(at),
            _ => None,
        }
    };
    let price = |long: &str, short: &str, at: usize| {
        field(long, short, at)
            .and_then(number)
            .ok_or_else(|| format!("a candle has a number {long}"))
    };
    let time = match field("time", "t", 0) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err("a candle has a time".to_owned()),
    };
    let candle = Candle {
        time,
        open: price("open", "o", 1)?,
        high: price("high", "h", 2)?,
        low: price("low", "l", 3)?,
        close: price("close", "c", 4)?,
        volume: field("volume", "v", 5).and_then(number).unwrap_or(0.0),
    };
    if candle.high < candle.open.max(candle.close) || candle.low > candle.open.min(candle.close) {
        return Err(format!(
            "candle {}: its high and low hold its open and close",
            candle.time
        ));
    }
    Ok(candle)
}

/// `price` with `decimals` places.
fn said(price: f64, decimals: usize) -> String {
    format!("{price:.decimals$}")
}

/// A volume, short: 12.3k, 4.5M.
fn volume_said(volume: f64) -> String {
    match volume.abs() {
        v if v >= 1e9 => format!("{:.1}B", volume / 1e9),
        v if v >= 1e6 => format!("{:.1}M", volume / 1e6),
        v if v >= 1e3 => format!("{:.1}k", volume / 1e3),
        _ => format!("{volume:.0}"),
    }
}

impl CandleChart {
    /// An empty chart, drawn in `theme`.
    #[must_use]
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            title: None,
            candles: VecDeque::new(),
            last: None,
            decimals: None,
            red_up: false,
            cursor: None,
            step: 2,
            events: Vec::new(),
        }
    }

    /// Its candles, oldest first.
    #[must_use]
    pub const fn candles(&self) -> &VecDeque<Candle> {
        &self.candles
    }

    /// The last price: as said, else the newest close.
    #[must_use]
    pub fn last(&self) -> Option<f64> {
        self.last.or_else(|| self.candles.back().map(|c| c.close))
    }

    /// The candle under the crosshair, else the newest.
    #[must_use]
    pub fn shown(&self) -> Option<&Candle> {
        self.cursor
            .and_then(|at| self.candles.get(at))
            .or_else(|| self.candles.back())
    }

    /// Takes one message from its source.
    ///
    /// # Errors
    ///
    /// Why it does not read: nothing of it is taken then.
    pub fn apply(&mut self, message: &Value) -> Result<(), String> {
        let object = message.as_object().ok_or("a message is an object")?;
        let all = match object.get("candles") {
            Some(Value::Array(items)) => {
                Some(items.iter().map(candle_of).collect::<Result<Vec<_>, _>>()?)
            }
            Some(_) => return Err("candles is a list".to_owned()),
            None => None,
        };
        let one = object.get("candle").map(candle_of).transpose()?;
        let red_up = match object.get("colours").and_then(Value::as_str) {
            None => self.red_up,
            Some("green-up") => false,
            Some("red-up") => true,
            Some(other) => return Err(format!("colours {other}: green-up or red-up")),
        };
        self.red_up = red_up;
        if object.get("clear").and_then(Value::as_bool) == Some(true) {
            self.candles.clear();
            self.last = None;
            self.cursor = None;
        }
        if let Some(all) = all {
            self.candles = all.into_iter().collect();
            self.trim();
            self.cursor = self.cursor.filter(|at| *at < self.candles.len());
        }
        if let Some(one) = one {
            match self.candles.back_mut() {
                Some(newest) if newest.time == one.time => *newest = one,
                _ => {
                    self.candles.push_back(one);
                    self.trim();
                }
            }
        }
        if let Some(last) = object.get("last") {
            self.last = number(last);
        }
        if let Some(title) = object.get("title") {
            self.title = title.as_str().map(str::to_owned);
        }
        if let Some(decimals) = object.get("decimals").and_then(Value::as_u64) {
            self.decimals = usize::try_from(decimals.min(10)).ok();
        }
        Ok(())
    }

    /// The oldest dropped past [`MOST_CANDLES`], the crosshair kept on
    /// its candle.
    fn trim(&mut self) {
        while self.candles.len() > MOST_CANDLES {
            self.candles.pop_front();
            self.cursor = self.cursor.and_then(|at| at.checked_sub(1));
        }
    }

    /// The places its prices are said with: as said, else from the
    /// prices' size.
    fn places(&self) -> usize {
        self.decimals
            .unwrap_or_else(|| match self.last().map(f64::abs) {
                Some(p) if p < 10.0 => 4,
                Some(p) if p < 10_000.0 => 2,
                _ => 0,
            })
    }

    /// What the person did since last asked.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Takes a key: whether it was the chart's.
    pub fn key(&mut self, chord: Chord) -> bool {
        if chord.ctrl || chord.alt {
            return false;
        }
        let len = self.candles.len();
        let newest = len.saturating_sub(1);
        let at = self.cursor.unwrap_or(newest);
        match chord.key {
            Key::Char('h') | Key::Left => self.cursor = Some(at.saturating_sub(1)),
            // Onto the newest: following it again.
            Key::Char('l') | Key::Right => self.cursor = (at + 1 < newest).then_some(at + 1),
            Key::Char('g') | Key::Home => self.cursor = (len > 0).then_some(0),
            Key::Char('G') | Key::End | Key::Esc => self.cursor = None,
            Key::Char('+' | '=') => self.step = self.step.saturating_sub(1).max(1),
            Key::Char('-') => self.step = (self.step + 1).min(3),
            Key::Enter => {
                if let Some(candle) = self.shown().cloned() {
                    self.events.push(Event::Pick(candle));
                }
            }
            _ => return false,
        }
        true
    }

    /// Moves the crosshair by a wheel's turn.
    pub fn scroll(&mut self, back: bool) {
        let key = if back { Key::Char('h') } else { Key::Char('l') };
        self.key(Chord::plain(key));
    }

    /// The chart as text: the shown candle's readout, then each candle
    /// in sight, newest last (what a search or `pane.read` reads).
    #[must_use]
    pub fn as_text(&self, most: usize) -> String {
        let d = self.places();
        let mut text = self.readout();
        let skip = self.candles.len().saturating_sub(most);
        for c in self.candles.iter().skip(skip) {
            let _ = write!(
                text,
                "\n{}\t{}\t{}\t{}\t{}\t{}",
                c.time,
                said(c.open, d),
                said(c.high, d),
                said(c.low, d),
                said(c.close, d),
                volume_said(c.volume)
            );
        }
        text
    }

    /// The top line: the title, and the shown candle's prices.
    fn readout(&self) -> String {
        let d = self.places();
        let title = self.title.as_deref().unwrap_or("");
        match self.shown() {
            None => format!("{title}  waiting for candles"),
            Some(c) => {
                let change = if c.open == 0.0 {
                    0.0
                } else {
                    (c.close / c.open - 1.0) * 100.0
                };
                format!(
                    "{title}  {}  O {}  H {}  L {}  C {}  {change:+.2}%  V {}",
                    c.time,
                    said(c.open, d),
                    said(c.high, d),
                    said(c.low, d),
                    said(c.close, d),
                    volume_said(c.volume)
                )
                .trim_start()
                .to_owned()
            }
        }
    }

    /// The up or down tone of a candle.
    fn tone(&self, up: bool) -> Color {
        colours::text(if up { Tone::Up } else { Tone::Down }, self.red_up)
    }

    /// Draws it in `area`.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        let _span = i3tui_tiles::trace::span("candles.draw");
        ratatui::widgets::Widget::render(ratatui::widgets::Clear, area, buf);
        if area.width < 16 || area.height < 6 {
            return;
        }
        let plain = Style::default().fg(self.theme.text.colour());
        // The top line: the readout, the shown candle's change coloured.
        let readout = self.readout();
        let tone = self.shown().map_or(self.theme.text, |c| {
            i3tui_tiles::theme::Fg::new(self.tone(c.up()))
        });
        crate::put_in(
            buf,
            area,
            (area.x, area.y),
            &readout,
            usize::from(area.width),
            plain.fg(tone.colour()).add_modifier(Modifier::BOLD),
        );
        if self.candles.is_empty() {
            return;
        }
        let (frame, start, end) = self.frame(area);
        let sight: Vec<&Candle> = self.candles.range(start..end).collect();
        self.draw_axis(&frame, buf);
        if let Some(last) = self.last() {
            let up = sight.last().is_none_or(|c| last >= c.open);
            self.draw_last(&frame, last, up, buf);
        }
        let most_volume = sight.iter().map(|c| c.volume).fold(0.0, f64::max);
        let crosshair = self.cursor.map(|at| at - start);
        for (n, candle) in sight.iter().enumerate() {
            let x = frame.plot.x + u16::try_from(n).unwrap_or(0) * self.step;
            if x >= frame.plot.right() {
                break;
            }
            if crosshair == Some(n) {
                for y in frame.plot.y..frame.plot.y + frame.price_rows {
                    buf[(x, y)].set_symbol("┊").set_style(self.theme.dim());
                }
            }
            self.draw_candle(&frame, x, candle, buf);
            if frame.volume_rows > 0 && most_volume > 0.0 {
                self.draw_volume(&frame, x, candle.volume / most_volume, candle.up(), buf);
            }
        }
        self.draw_times(&frame, sight.first().copied(), crosshair, buf);
    }

    /// Where its parts go in `area`, and the candles in sight (from,
    /// to): those ending at the crosshair's, or the newest.
    fn frame(&self, area: Rect) -> (Frame, usize, usize) {
        let d = self.places();
        // The price axis on the right, as wide as its labels.
        let widest = self
            .candles
            .iter()
            .map(|c| said(c.high, d).len())
            .max()
            .unwrap_or(4)
            + 2;
        let axis = u16::try_from(widest).unwrap_or(10).min(area.width / 3);
        let plot = Rect::new(area.x, area.y + 1, area.width - axis, area.height - 2);
        let volume_rows = if self.candles.iter().any(|c| c.volume > 0.0) {
            (plot.height / 5).max(1)
        } else {
            0
        };
        let fits = usize::from(plot.width / self.step).max(1);
        let len = self.candles.len();
        let end = self.cursor.map_or(len, |at| (at + 1).max(fits.min(len)));
        let start = end.saturating_sub(fits);
        let (mut low, mut high) = self
            .candles
            .range(start..end)
            .fold((f64::MAX, f64::MIN), |(lo, hi), c| {
                (lo.min(c.low), hi.max(c.high))
            });
        if let Some(last) = self.last() {
            (low, high) = (low.min(last), high.max(last));
        }
        let pad = ((high - low) * 0.05).max(high.abs() * 1e-6).max(1e-9);
        let frame = Frame {
            area,
            plot,
            axis,
            price_rows: plot.height - volume_rows,
            volume_rows,
            low: low - pad,
            high: high + pad,
            decimals: d,
        };
        (frame, start, end)
    }

    /// The axis's labels: one every third row.
    fn draw_axis(&self, frame: &Frame, buf: &mut Buffer) {
        let (low, high, rows) = (frame.low, frame.high, frame.price_rows);
        for row in (0..rows).step_by(3) {
            let price = high - (f64::from(row) + 0.5) / f64::from(rows) * (high - low);
            crate::put_in(
                buf,
                frame.area,
                (frame.plot.right() + 1, frame.plot.y + row),
                &said(price, frame.decimals),
                usize::from(frame.axis - 1),
                self.theme.dim(),
            );
        }
    }

    /// The last price: a line across, its label boxed on the axis.
    fn draw_last(&self, frame: &Frame, last: f64, up: bool, buf: &mut Buffer) {
        let tone = self.tone(up);
        let plot = frame.plot;
        let y = plot.y + u16::try_from(frame.half_of(last) / 2).unwrap_or(0);
        for x in plot.x..plot.right() {
            buf[(x, y)]
                .set_symbol("┄")
                .set_style(Style::default().fg(tone));
        }
        crate::put_in(
            buf,
            frame.area,
            (plot.right(), y),
            &format!(" {} ", said(last, frame.decimals)),
            usize::from(frame.axis),
            Style::default()
                .fg(Color::Rgb(0, 0, 0))
                .bg(tone)
                .add_modifier(Modifier::BOLD),
        );
    }

    /// A candle at `x`: its body in half blocks, its wick a line.
    fn draw_candle(&self, frame: &Frame, x: u16, candle: &Candle, buf: &mut Buffer) {
        let tone = Style::default().fg(self.tone(candle.up()));
        let (body_top, body_bottom) = (
            frame.half_of(candle.open.max(candle.close)),
            frame.half_of(candle.open.min(candle.close)),
        );
        let (wick_top, wick_bottom) = (frame.half_of(candle.high), frame.half_of(candle.low));
        let body = |half: i64| (body_top..=body_bottom).contains(&half);
        let wick = |half: i64| (wick_top..=wick_bottom).contains(&half);
        for row in wick_top / 2..=wick_bottom / 2 {
            let (upper, lower) = (row * 2, row * 2 + 1);
            let symbol = match (body(upper), body(lower)) {
                (true, true) => "█",
                (true, false) => "▀",
                (false, true) => "▄",
                (false, false) if wick(upper) || wick(lower) => "│",
                _ => continue,
            };
            let y = frame.plot.y + u16::try_from(row).unwrap_or(0);
            buf[(x, y)].set_symbol(symbol).set_style(tone);
        }
    }

    /// A candle's volume at `x`, `share` of the most in sight, in
    /// eighths of a row.
    fn draw_volume(&self, frame: &Frame, x: u16, share: f64, up: bool, buf: &mut Buffer) {
        let eighths = (share * f64::from(frame.volume_rows) * 8.0).round();
        #[expect(clippy::cast_possible_truncation, reason = "a few rows' eighths")]
        let mut left = eighths as i64;
        let colour = if up == self.red_up {
            colours::VOLUME_DOWN
        } else {
            colours::VOLUME_UP
        };
        let plot = frame.plot;
        let mut y = plot.y + plot.height - 1;
        while left > 0 && y >= plot.y + frame.price_rows {
            let symbol = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"]
                [usize::try_from(left.min(8) - 1).unwrap_or(0)];
            buf[(x, y)]
                .set_symbol(symbol)
                .set_style(Style::default().fg(colour));
            left -= 8;
            y -= 1;
        }
    }

    /// The time along the bottom: the shown candle's, under it, and the
    /// first in sight when there is room for both.
    fn draw_times(
        &self,
        frame: &Frame,
        first: Option<&Candle>,
        crosshair: Option<usize>,
        buf: &mut Buffer,
    ) {
        let (area, plot) = (frame.area, frame.plot);
        let bottom = area.y + area.height - 1;
        let mut shown_at = None;
        if let Some(c) = self.shown() {
            let room = u16::try_from(c.time.len()).unwrap_or(0);
            let x = match crosshair {
                Some(n) => plot.x + u16::try_from(n).unwrap_or(0) * self.step,
                None => plot.right().saturating_sub(room),
            };
            let x = x.min(plot.right().saturating_sub(room));
            shown_at = Some(x);
            let plain = Style::default().fg(self.theme.text.colour());
            crate::put_in(buf, area, (x, bottom), &c.time, usize::from(room), plain);
        }
        if let Some(first) = first {
            let room = u16::try_from(first.time.len()).unwrap_or(0) + 1;
            if shown_at.is_none_or(|x| x >= plot.x + room) && crosshair != Some(0) {
                crate::put_in(
                    buf,
                    area,
                    (plot.x, bottom),
                    &first.time,
                    usize::from(room),
                    self.theme.dim(),
                );
            }
        }
    }
}

/// Where a chart's parts are drawn, and its prices' span.
struct Frame {
    area: Rect,
    /// Where the candles and volume go.
    plot: Rect,
    /// The price axis's width, right of the plot.
    axis: u16,
    price_rows: u16,
    volume_rows: u16,
    low: f64,
    high: f64,
    decimals: usize,
}

impl Frame {
    /// A price's place down the plot, in half rows from its top.
    fn half_of(&self, price: f64) -> i64 {
        let halves = f64::from(self.price_rows) * 2.0;
        let at = (self.high - price) / (self.high - self.low) * halves;
        #[expect(clippy::cast_possible_truncation, reason = "within the plot's rows")]
        {
            at.floor().clamp(0.0, halves - 1.0) as i64
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CandleChart, Event, MOST_CANDLES};
    use i3tui_tiles::{Chord, Key, Theme};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use serde_json::json;

    fn chart() -> CandleChart {
        let mut chart = CandleChart::new(Theme::default());
        let ok = chart.apply(&json!({"title": "AAPL 1m", "decimals": 2, "candles": [
            {"time": "09:30", "open": 100, "high": 104, "low": 99, "close": 103, "volume": 1000},
            ["09:31", 103, 103.5, 98, 99, 3000],
            {"t": "09:32", "o": 99, "h": 101, "l": 98.5, "c": 100.5, "v": 500},
        ]}));
        assert_eq!(ok, Ok(()));
        chart
    }

    fn screen(chart: &mut CandleChart) -> (Vec<String>, Buffer) {
        let area = Rect::new(0, 0, 72, 14);
        let mut buf = Buffer::empty(area);
        chart.render(area, &mut buf);
        let lines = (0..area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        (lines, buf)
    }

    #[test]
    fn candles_are_read_in_three_shapes_and_checked() {
        let chart = chart();
        assert_eq!(chart.candles().len(), 3);
        assert_eq!(chart.last(), Some(100.5), "the newest close");
        let mut chart = chart;
        assert!(
            chart
                .apply(
                    &json!({"candle": {"time": "x", "open": 5, "high": 4, "low": 1, "close": 2}})
                )
                .is_err(),
            "a high under its open"
        );
        // The same time again: the forming candle, changed in place.
        let forming = json!({"candle": ["09:32", 99, 102, 98.5, 101.8, 900]});
        assert_eq!(chart.apply(&forming), Ok(()));
        assert_eq!(chart.candles().len(), 3);
        assert_eq!(chart.shown().map(|c| c.close), Some(101.8));
        assert_eq!(
            chart.apply(&json!({"candle": ["09:33", 101.8, 102, 101, 101.5]})),
            Ok(())
        );
        assert_eq!(chart.candles().len(), 4);
        assert_eq!(chart.apply(&json!({"last": 101.2})), Ok(()));
        assert_eq!(chart.last(), Some(101.2));
    }

    #[test]
    fn it_draws_candles_in_the_colour_code_with_a_last_price_line() {
        use crate::table::colours;
        let mut chart = chart();
        let (lines, buf) = screen(&mut chart);
        assert!(
            lines[0].contains("AAPL 1m") && lines[0].contains("C 100.50"),
            "{lines:?}"
        );
        // The first candle up (green), the second down (red).
        let colour_in = |x: u16| {
            (1..14u16)
                .map(|y| &buf[(x, y)])
                .find(|cell| ["█", "▀", "▄"].contains(&cell.symbol()))
                .map(|cell| cell.fg)
        };
        assert_eq!(colour_in(0), Some(colours::UP), "{lines:?}");
        assert_eq!(colour_in(2), Some(colours::DOWN), "{lines:?}");
        assert!(
            lines.iter().any(|line| line.contains('┄')),
            "the last price's line"
        );
        assert!(
            lines.iter().any(|line| line.contains("100.50")),
            "its label"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains('▁') || line.contains('█')),
            "volume"
        );
    }

    #[test]
    fn the_crosshair_reads_out_its_candle_and_enter_picks_it() {
        let mut chart = chart();
        assert!(chart.key(Chord::plain(Key::Char('h'))));
        assert_eq!(chart.shown().map(|c| c.time.as_str()), Some("09:31"));
        let (lines, _) = screen(&mut chart);
        assert!(
            lines[0].contains("09:31") && lines[0].contains("-3.88%"),
            "{lines:?}"
        );
        assert!(chart.key(Chord::plain(Key::Enter)));
        assert!(matches!(&chart.take_events()[..], [Event::Pick(c)] if c.time == "09:31"));
        assert!(chart.key(Chord::plain(Key::Esc)));
        assert_eq!(
            chart.shown().map(|c| c.time.as_str()),
            Some("09:32"),
            "following again"
        );
        assert!(!chart.key(Chord::plain(Key::Char('q'))), "not the chart's");
    }

    #[test]
    fn it_keeps_at_most_its_most_candles() {
        let mut chart = CandleChart::new(Theme::default());
        let candles: Vec<_> = (0..MOST_CANDLES + 5)
            .map(|n| json!([n.to_string(), 1, 2, 0.5, 1.5]))
            .collect();
        assert_eq!(chart.apply(&json!({ "candles": candles })), Ok(()));
        assert_eq!(chart.candles().len(), MOST_CANDLES);
        assert_eq!(chart.candles().front().map(|c| c.time.as_str()), Some("5"));
    }
}
