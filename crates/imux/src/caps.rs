//! What a client's terminal can show, and each frame made to fit it:
//! colours brought down to the 256 or 16 it has, and lines drawn in ASCII
//! for a console without box-drawing characters.
//!
//! The client works it out from its environment (`COLORTERM`, `TERM`,
//! `TERM_PROGRAM`); `IMUX_COLORS` (`truecolor`, `256`, `16`, `none`) and
//! `IMUX_ASCII=1` say it outright.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use serde::{Deserialize, Serialize};

/// How many colours a terminal shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Colors {
    /// None: reverse video only.
    None,
    /// The 16 ANSI colours.
    Ansi,
    /// xterm's 256.
    Indexed,
    /// 24-bit.
    #[default]
    True,
}

/// What a client's terminal can show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Caps {
    /// Its colours.
    pub(crate) colors: Colors,
    /// Lines and marks in ASCII.
    pub(crate) ascii: bool,
}

impl Caps {
    /// What the terminal this runs in can show, by its environment.
    pub(crate) fn detect() -> Self {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        Self::of(
            &var("TERM"),
            &var("COLORTERM"),
            &var("TERM_PROGRAM"),
            &var("IMUX_COLORS"),
            &var("IMUX_ASCII"),
        )
    }

    /// What a terminal of `term`, `colorterm` and `program` can show,
    /// `colors` and `ascii` saying it outright when set.
    pub(crate) fn of(
        term: &str,
        colorterm: &str,
        program: &str,
        colors: &str,
        ascii: &str,
    ) -> Self {
        let term = term.to_lowercase();
        let detected = if matches!(colorterm, "truecolor" | "24bit") {
            Colors::True
        } else if program == "Apple_Terminal" {
            // Apple's Terminal says xterm-256color, and shows 256.
            Colors::Indexed
        } else if [
            "kitty",
            "alacritty",
            "wezterm",
            "foot",
            "ghostty",
            "iterm",
            "konsole",
            "contour",
            "rio",
            "st-",
        ]
        .iter()
        .any(|name| term.contains(name))
            || matches!(
                program,
                "iTerm.app" | "WezTerm" | "vscode" | "ghostty" | "Hyper" | "Tabby"
            )
        {
            Colors::True
        } else if term.contains("256") {
            Colors::Indexed
        } else if term.is_empty() || term == "dumb" {
            Colors::None
        } else {
            Colors::Ansi
        };
        let colors = match colors.to_lowercase().as_str() {
            "truecolor" | "24bit" | "true" => Colors::True,
            "256" => Colors::Indexed,
            "16" | "8" | "ansi" => Colors::Ansi,
            "none" | "0" | "mono" => Colors::None,
            _ => detected,
        };
        // The Linux and BSD consoles, and a VT100, have no box drawing
        // in every font.
        let console = matches!(
            term.as_str(),
            "linux" | "vt100" | "vt102" | "vt220" | "cons25" | "wsvt25" | "pccon" | "dumb"
        );
        let ascii = match ascii {
            "1" | "yes" | "true" | "on" => true,
            "0" | "no" | "false" | "off" => false,
            _ => console,
        };
        Self { colors, ascii }
    }

    /// Brings every cell of `buf` within what the terminal can show.
    pub(crate) fn fit(self, buf: &mut Buffer) {
        if self.colors == Colors::True && !self.ascii {
            return;
        }
        for cell in &mut buf.content {
            if self.colors != Colors::True {
                let (fg, bg) = (self.color(cell.fg), self.color(cell.bg));
                if self.colors == Colors::None && (cell.bg != Color::Reset) {
                    // Shown by reverse video, where colour was all it had.
                    cell.modifier |= Modifier::REVERSED;
                }
                cell.fg = fg;
                cell.bg = bg;
            }
            if self.ascii
                && let Some(plain) = ascii(cell.symbol())
            {
                cell.set_symbol(plain);
            }
        }
    }

    /// `color` as the terminal can show it.
    fn color(self, color: Color) -> Color {
        match self.colors {
            Colors::True => color,
            Colors::None => Color::Reset,
            Colors::Indexed => match color {
                Color::Rgb(r, g, b) => Color::Indexed(to_256(r, g, b)),
                other => other,
            },
            Colors::Ansi => match color {
                Color::Rgb(r, g, b) => to_16(r, g, b),
                Color::Indexed(n) => {
                    let (r, g, b) = rgb_of(n);
                    to_16(r, g, b)
                }
                other => other,
            },
        }
    }
}

/// The levels of xterm's 6×6×6 colour cube.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The nearest of xterm's 256 colours to `r g b`: the cube's or the
/// grey ramp's, whichever is nearer.
pub(crate) fn to_256(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| {
        CUBE.iter()
            .enumerate()
            .min_by_key(|(_, c)| (i32::from(**c) - i32::from(v)).abs())
            .map_or(0, |(n, _)| u8::try_from(n).unwrap_or(0))
    };
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = 16 + 36 * ri + 6 * gi + bi;
    let average = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
    let grey_n = u8::try_from(((average.saturating_sub(8)) / 10).min(23)).unwrap_or(23);
    let grey = 232 + grey_n;
    if distance((r, g, b), rgb_of(grey)) < distance((r, g, b), rgb_of(cube)) {
        grey
    } else {
        cube
    }
}

/// The 16 ANSI colours as xterm draws them.
const ANSI: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (205, 0, 0),
    (0, 205, 0),
    (205, 205, 0),
    (0, 0, 238),
    (205, 0, 205),
    (0, 205, 205),
    (229, 229, 229),
    (127, 127, 127),
    (255, 0, 0),
    (0, 255, 0),
    (255, 255, 0),
    (92, 92, 255),
    (255, 0, 255),
    (0, 255, 255),
    (255, 255, 255),
];

/// The red, green and blue of xterm's colour `n`.
pub(crate) fn rgb_of(n: u8) -> (u8, u8, u8) {
    match n {
        0..16 => ANSI[usize::from(n)],
        16..232 => {
            let n = n - 16;
            (
                CUBE[usize::from(n / 36)],
                CUBE[usize::from(n / 6 % 6)],
                CUBE[usize::from(n % 6)],
            )
        }
        _ => {
            let v = 8 + 10 * (n - 232);
            (v, v, v)
        }
    }
}

fn distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> u32 {
    let d = |x: u8, y: u8| (i32::from(x) - i32::from(y)).unsigned_abs().pow(2);
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)
}

/// The nearest of the 16 ANSI colours to `r g b`.
fn to_16(r: u8, g: u8, b: u8) -> Color {
    const NAMES: [Color; 16] = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    let nearest = ANSI
        .iter()
        .enumerate()
        .min_by_key(|(_, ansi)| distance((r, g, b), **ansi))
        .map_or(0, |(n, _)| n);
    NAMES[nearest]
}

/// A line or mark drawn in ASCII, if `symbol` is one that needs it.
fn ascii(symbol: &str) -> Option<&'static str> {
    let mut chars = symbol.chars();
    let c = chars.next()?;
    if chars.next().is_some() || c.is_ascii() {
        return None;
    }
    Some(match c {
        '─' | '━' | '═' | '┄' | '┅' | '╌' | '╍' | '╴' | '╶' | '╸' | '╺' => {
            "-"
        }
        '│' | '┃' | '║' | '┆' | '┇' | '╎' | '╏' | '╵' | '╷' | '╹' | '╻' | '╿' | '╽' => {
            "|"
        }
        '┌'..='╋' | '╒'..='╬' | '╭'..='╰' => "+",
        '›' | '»' | '▶' | '▸' | '→' => ">",
        '‹' | '«' | '◀' | '◂' | '←' => "<",
        '…' => ".",
        '●' | '•' | '◆' | '■' => "*",
        '○' | '◇' | '□' => "o",
        '█' | '▓' | '▒' | '░' | '▀' | '▄' | '▌' | '▐' => "#",
        '↑' => "^",
        '↓' | '✓' | '✔' => "v",
        '✗' | '✘' | '×' => "x",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_are_read_from_their_environment() {
        let caps = |term, colorterm, program| Caps::of(term, colorterm, program, "", "");
        assert_eq!(caps("xterm-256color", "truecolor", "").colors, Colors::True);
        assert_eq!(
            caps("xterm-256color", "", "Apple_Terminal").colors,
            Colors::Indexed
        );
        assert_eq!(caps("xterm-kitty", "", "").colors, Colors::True);
        assert_eq!(caps("screen-256color", "", "").colors, Colors::Indexed);
        assert_eq!(caps("xterm", "", "").colors, Colors::Ansi);
        assert_eq!(caps("dumb", "", "").colors, Colors::None);
        let linux = caps("linux", "", "");
        assert_eq!((linux.colors, linux.ascii), (Colors::Ansi, true));
        assert!(!caps("xterm-256color", "", "").ascii);
        assert_eq!(
            Caps::of("xterm", "", "", "truecolor", "1"),
            Caps {
                colors: Colors::True,
                ascii: true
            }
        );
    }

    #[test]
    fn colours_come_down_to_the_nearest() {
        assert_eq!(to_256(255, 0, 0), 196);
        assert_eq!(to_256(0, 0, 0), 16);
        assert_eq!(to_256(128, 128, 128), 244);
        assert_eq!(to_16(250, 10, 10), Color::LightRed);
        assert_eq!(to_16(10, 10, 10), Color::Black);
        for n in 16..=255 {
            let (r, g, b) = rgb_of(n);
            assert_eq!(
                rgb_of(to_256(r, g, b)),
                (r, g, b),
                "colour {n} is its own nearest"
            );
        }
    }

    #[test]
    fn a_frame_is_made_to_fit() {
        let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 3, 1));
        buf[(0, 0)].set_symbol("┏").set_fg(Color::Rgb(255, 0, 0));
        buf[(1, 0)].set_symbol("━").set_bg(Color::Indexed(21));
        buf[(2, 0)].set_symbol("x");
        Caps {
            colors: Colors::Ansi,
            ascii: true,
        }
        .fit(&mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "+");
        assert_eq!(buf[(0, 0)].fg, Color::LightRed);
        assert_eq!(buf[(1, 0)].symbol(), "-");
        assert_eq!(buf[(1, 0)].bg, Color::Blue);
        assert_eq!(buf[(2, 0)].symbol(), "x");
    }
}
