//! The table's colour code: what each [`Tone`] looks like, one palette
//! for every table, so a price that rose, a bid or an alert reads the
//! same in any pane. It follows what trading screens use:
//!
//! * **up green, down red** (the Western convention; a schema's
//!   `"colours": "red-up"` swaps them, as China, Japan and Korea draw
//!   them);
//! * a price that **ticks** shows ▲ or ▼ after it, in its colour, and its
//!   cell **flashes** (a strong ground of that colour) for [`FLASH`];
//! * **buy and bid** in green tints, **sell and ask** (offer) in red
//!   tints, kept apart from up and down by being a row's or a column's
//!   tone rather than a move;
//! * **amber warns**, **white on red** is an alert that wants action,
//!   **blue** is yours or working, **grey** is done or stale.
//!
//! Text keeps the terminal's own ground (a table is drawn on whatever is
//! behind it): only a flash, a highlighted row and the cursor's row lay
//! a ground. The colours are given as RGB and the terminal maps them to
//! what it can show. `docs/table.md` shows the code with examples.

use std::time::Duration;

use ratatui::style::{Color, Modifier, Style};

use super::model::Tone;

/// How long a ticked cell flashes.
pub const FLASH: Duration = Duration::from_millis(800);

/// Up: a gain, a price that ticked up.
pub const UP: Color = Color::Rgb(0x00, 0xc8, 0x53);
/// Down: a loss, a price that ticked down.
pub const DOWN: Color = Color::Rgb(0xff, 0x45, 0x45);
/// The ground of a cell flashing up.
pub const FLASH_UP: Color = Color::Rgb(0x00, 0x6b, 0x2d);
/// The ground of a cell flashing down.
pub const FLASH_DOWN: Color = Color::Rgb(0x8b, 0x1a, 0x1a);
/// The buy side's text (a bid, a buy fill).
pub const BUY: Color = Color::Rgb(0x4a, 0xde, 0x80);
/// The buy side's row ground.
pub const BUY_GROUND: Color = Color::Rgb(0x0c, 0x2b, 0x1a);
/// The sell side's text (an ask, a sell fill).
pub const SELL: Color = Color::Rgb(0xf8, 0x71, 0x71);
/// The sell side's row ground.
pub const SELL_GROUND: Color = Color::Rgb(0x33, 0x10, 0x12);
/// A warning's text.
pub const WARN: Color = Color::Rgb(0xff, 0xb0, 0x20);
/// A warning's row ground.
pub const WARN_GROUND: Color = Color::Rgb(0x3a, 0x2a, 0x00);
/// An alert's text: white, bold.
pub const ALERT: Color = Color::Rgb(0xff, 0xff, 0xff);
/// An alert's row ground.
pub const ALERT_GROUND: Color = Color::Rgb(0xb7, 0x1c, 0x1c);
/// Yours or working: text.
pub const INFO: Color = Color::Rgb(0x4f, 0xc3, 0xf7);
/// Yours or working: row ground.
pub const INFO_GROUND: Color = Color::Rgb(0x0d, 0x26, 0x38);
/// Done or stale: text.
pub const MUTED: Color = Color::Rgb(0x80, 0x80, 0x80);
/// The headings' ground: a slate band across the table's top, as desks
/// draw a blotter's header strip, its names bold and light on it.
pub const HEADING_GROUND: Color = Color::Rgb(0x26, 0x32, 0x40);
/// The headings' text on [`HEADING_GROUND`].
pub const HEADING: Color = Color::Rgb(0xe6, 0xed, 0xf3);
/// A depth ladder's bid size bar (behind its number).
pub const BID_BAR: Color = Color::Rgb(0x14, 0x5a, 0x32);
/// A depth ladder's ask size bar.
pub const ASK_BAR: Color = Color::Rgb(0x6b, 0x1d, 0x1d);
/// Volume under candles, up and down: quieter than the candles.
pub const VOLUME_UP: Color = Color::Rgb(0x1f, 0x6f, 0x46);
/// Volume under a down candle.
pub const VOLUME_DOWN: Color = Color::Rgb(0x7f, 0x2a, 0x2a);

/// The text colour of `tone` (up and down swapped when `red_up`).
#[must_use]
pub const fn text(tone: Tone, red_up: bool) -> Color {
    match (tone, red_up) {
        (Tone::Up, false) | (Tone::Down, true) => UP,
        (Tone::Down, false) | (Tone::Up, true) => DOWN,
        (Tone::Buy, _) => BUY,
        (Tone::Sell, _) => SELL,
        (Tone::Warn, _) => WARN,
        (Tone::Alert, _) => ALERT,
        (Tone::Info, _) => INFO,
        (Tone::Muted, _) => MUTED,
    }
}

/// A cell in `tone`: its text coloured, the ground left as it is.
#[must_use]
pub fn cell(tone: Tone, red_up: bool) -> Style {
    Style::default().fg(text(tone, red_up))
}

/// A row highlighted in `tone`: a ground of its own, and its text.
#[must_use]
pub fn row(tone: Tone, red_up: bool) -> Style {
    let ground = match tone {
        Tone::Up | Tone::Buy => {
            if red_up {
                SELL_GROUND
            } else {
                BUY_GROUND
            }
        }
        Tone::Down | Tone::Sell => {
            if red_up {
                BUY_GROUND
            } else {
                SELL_GROUND
            }
        }
        Tone::Warn => WARN_GROUND,
        Tone::Alert => ALERT_GROUND,
        Tone::Info => INFO_GROUND,
        Tone::Muted => Color::Reset,
    };
    let style = Style::default().fg(text(tone, red_up)).bg(ground);
    if tone == Tone::Alert {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

/// A cell flashing after a tick up (`up`) or down.
#[must_use]
pub fn flash(up: bool, red_up: bool) -> Style {
    let ground = if up == red_up { FLASH_DOWN } else { FLASH_UP };
    Style::default()
        .fg(Color::Rgb(0xff, 0xff, 0xff))
        .bg(ground)
        .add_modifier(Modifier::BOLD)
}

/// The mark after a ticked price.
#[must_use]
pub const fn arrow(up: bool) -> &'static str {
    if up { "▲" } else { "▼" }
}
