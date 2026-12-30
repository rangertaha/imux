//! What a client's terminal can show, and each frame made to fit it:
//! colours brought down to the 256 or 16 it has, and symbols its font
//! lacks given a stand-in it has: those of Windows' core fonts (`basic`:
//! the console `cmd` and an SSH from it run in), or ASCII (a Linux or BSD
//! console, a VT100).
//!
//! The client works it out from its environment (`COLORTERM`, `TERM`,
//! `TERM_PROGRAM`); `IMUX_COLORS` (`truecolor`, `256`, `16`, `none`) and
//! `IMUX_GLYPHS` (`unicode`, `basic`, `ascii`; `IMUX_ASCII=1` is `ascii`)
//! say it outright. A terminal that does not say gets the config's
//! `glyphs` (`:set glyphs`), else its system's: `basic` on Windows.
//!
//! The system it types on, too (`nix`, `win`, `mac`): its own when imux
//! runs there, none over SSH (the config's `os` then, `:set os`);
//! `IMUX_OS` says it outright. Its keys are read as that system's
//! terminals send them ([`crate::os_keys`]).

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

/// The symbols a terminal shows: as [`i3tui_tiles::config::Glyphs`], said over
/// the socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Glyphs {
    /// Every one.
    Unicode,
    /// Those of Windows' core fonts (WGL4).
    Basic,
    /// ASCII.
    Ascii,
}

impl Glyphs {
    fn named(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "unicode" | "utf8" | "utf-8" => Some(Self::Unicode),
            "basic" | "wgl4" | "windows" => Some(Self::Basic),
            "ascii" => Some(Self::Ascii),
            _ => None,
        }
    }

    /// The config's set as this one.
    pub(crate) const fn of(set: i3tui_tiles::config::Glyphs) -> Self {
        match set {
            i3tui_tiles::config::Glyphs::Unicode => Self::Unicode,
            i3tui_tiles::config::Glyphs::Basic => Self::Basic,
            i3tui_tiles::config::Glyphs::Ascii => Self::Ascii,
        }
    }
}

/// The system a client types on: as [`i3tui_tiles::config::Os`], said over the
/// socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Os {
    Nix,
    Win,
    Mac,
}

impl Os {
    /// As the config's.
    pub(crate) const fn config(self) -> i3tui_tiles::config::Os {
        match self {
            Self::Nix => i3tui_tiles::config::Os::Nix,
            Self::Win => i3tui_tiles::config::Os::Win,
            Self::Mac => i3tui_tiles::config::Os::Mac,
        }
    }

    const fn of(os: i3tui_tiles::config::Os) -> Self {
        match os {
            i3tui_tiles::config::Os::Nix => Self::Nix,
            i3tui_tiles::config::Os::Win => Self::Win,
            i3tui_tiles::config::Os::Mac => Self::Mac,
        }
    }

    /// The system this runs on, if it can tell: none over SSH (into a
    /// Mac, a Windows OpenSSH server, a Linux box alike), where the
    /// person types on another. WSL is Windows: its terminal is
    /// Windows' (`set` says whether a variable is, not empty).
    fn here(over_ssh: bool, set: impl Fn(&str) -> bool) -> Option<Self> {
        if over_ssh {
            None
        } else if cfg!(windows) || wsl(&set) {
            Some(Self::Win)
        } else if cfg!(target_os = "macos") {
            Some(Self::Mac)
        } else {
            Some(Self::Nix)
        }
    }

    /// The system the server runs on: the config's `os` when the config
    /// does not say (WSL's Windows).
    pub(crate) fn server() -> i3tui_tiles::config::Os {
        Self::here(false, env_set).map_or(i3tui_tiles::config::Os::Nix, Self::config)
    }
}

/// Whether variable `name` is set, and not empty.
fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// The colours a person asked for: `IMUX_COLORS`, else none when
/// `NO_COLOR` is set and not empty (no-color.org), else nothing said.
fn colors_said<'a>(imux_colors: &'a str, no_color: &str) -> &'a str {
    if imux_colors.is_empty() && !no_color.is_empty() {
        "none"
    } else {
        imux_colors
    }
}

/// Whether this is Linux under WSL, typed on from Windows: its
/// distribution named (`WSL_DISTRO_NAME`), or Windows Terminal's
/// session (`WT_SESSION`) on Linux.
fn wsl(set: impl Fn(&str) -> bool) -> bool {
    cfg!(target_os = "linux") && (set("WSL_DISTRO_NAME") || set("WT_SESSION"))
}

/// The terminals that say they are not Windows' own console.
const NOT_THE_CONSOLE: [&str; 4] = [
    "WT_SESSION",
    "TERM_PROGRAM",
    "WEZTERM_PANE",
    "ALACRITTY_WINDOW_ID",
];

/// What a client's terminal can show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Caps {
    /// Its colours.
    pub(crate) colors: Colors,
    /// ASCII alone: what a client before `glyphs` said, and says still
    /// for a session from before it.
    pub(crate) ascii: bool,
    /// Its symbols, when it says: else the config's.
    #[serde(default)]
    pub(crate) glyphs: Option<Glyphs>,
    /// The system it types on, when it can tell: else the config's.
    #[serde(default)]
    pub(crate) os: Option<Os>,
}

impl Caps {
    /// What the terminal this runs in can show, by its environment.
    pub(crate) fn detect() -> Self {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        Self::of(
            &var("TERM"),
            &var("COLORTERM"),
            &var("TERM_PROGRAM"),
            colors_said(&var("IMUX_COLORS"), &var("NO_COLOR")),
            &var("IMUX_ASCII"),
        )
        .with_glyphs(&var("IMUX_GLYPHS"), Self::console_host(env_set))
        .with_os(
            &var("IMUX_OS"),
            ["SSH_CONNECTION", "SSH_TTY", "SSH_CLIENT"]
                .iter()
                .any(|name| std::env::var_os(name).is_some()),
            env_set,
        )
    }

    /// These caps with the system `os` names (`IMUX_OS`), else the one
    /// this runs on, unless `over_ssh` (`set` says whether a variable is,
    /// not empty). On Windows (WSL's too), a terminal not its console
    /// (Windows Terminal) shows every symbol: said so, over the system's
    /// `basic`.
    pub(crate) fn with_os(mut self, os: &str, over_ssh: bool, set: impl Fn(&str) -> bool) -> Self {
        let here = Os::here(over_ssh, set);
        self.os = i3tui_tiles::config::Os::named(os).map(Os::of).or(here);
        if here == Some(Os::Win) && self.glyphs.is_none() && os.is_empty() {
            self.glyphs = Some(Glyphs::Unicode);
        }
        self
    }

    /// The system this client types on: its own, else the config's.
    pub(crate) fn os(self, config: &i3tui_tiles::config::Config) -> Os {
        self.os.unwrap_or(Os::of(config.os))
    }

    /// The symbols a terminal that does not say is sent: the config's
    /// `glyphs`, else this client's system's.
    pub(crate) fn default_glyphs(self, config: &i3tui_tiles::config::Config) -> Glyphs {
        Glyphs::of(
            config
                .glyphs
                .unwrap_or_else(|| self.os(config).config().glyphs()),
        )
    }

    /// Whether this runs in Windows' own console (`cmd`, PowerShell in
    /// conhost), whose fonts lack most symbols: Windows, no `TERM` (an
    /// SSH session, MSYS, Cygwin say one), and no terminal that says it
    /// is another (Windows Terminal, VS Code, `WezTerm`); or a WSL shell
    /// in that console (WSL's `TERM` is its own, whatever shows it).
    fn console_host(set: impl Fn(&str) -> bool) -> bool {
        let other = NOT_THE_CONSOLE.iter().any(|name| set(name));
        !other
            && ((cfg!(windows) && !set("TERM"))
                || (cfg!(target_os = "linux") && set("WSL_DISTRO_NAME")))
    }

    /// These caps with the symbols `glyphs` says (`IMUX_GLYPHS`), else
    /// `basic` in Windows' console, else as they are.
    pub(crate) fn with_glyphs(mut self, glyphs: &str, console_host: bool) -> Self {
        let said = Glyphs::named(glyphs);
        if said.is_some() {
            self.glyphs = said;
        } else if console_host && !self.ascii {
            self.glyphs = Some(Glyphs::Basic);
        }
        // A session from before `glyphs` reads `ascii` alone.
        self.ascii = self.glyphs == Some(Glyphs::Ascii) || (said.is_none() && self.ascii);
        self
    }

    /// The symbols this terminal is sent: its own, else `default`.
    pub(crate) fn glyphs(self, default: Glyphs) -> Glyphs {
        match self.glyphs {
            Some(glyphs) => glyphs,
            None if self.ascii => Glyphs::Ascii,
            None => default,
        }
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
            "1" | "yes" | "true" | "on" => Some(true),
            "0" | "no" | "false" | "off" => Some(false),
            _ => None,
        };
        let glyphs = match ascii {
            Some(true) => Some(Glyphs::Ascii),
            Some(false) => Some(Glyphs::Unicode),
            None if console => Some(Glyphs::Ascii),
            None => None,
        };
        Self {
            colors,
            ascii: glyphs == Some(Glyphs::Ascii),
            glyphs,
            os: None,
        }
    }

    /// Brings every cell of `buf` within what the terminal can show, its
    /// symbols the terminal's own set, else `default` (the config's).
    pub(crate) fn fit(self, buf: &mut Buffer, default: Glyphs) {
        let glyphs = self.glyphs(default);
        if self.colors == Colors::True && glyphs == Glyphs::Unicode {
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
            let plain = match glyphs {
                Glyphs::Unicode => None,
                Glyphs::Basic => basic(cell.symbol()),
                Glyphs::Ascii => ascii(cell.symbol()),
            };
            if let Some(plain) = plain {
                cell.set_symbol(plain);
            }
        }
    }

    /// A frame's `bytes`, a colour of the first sixteen said as a
    /// terminal of sixteen reads it (`31`, `94`): crossterm says each
    /// `38;5;N`, whose parts such a one takes alone (5, blinking).
    pub(crate) fn sixteen(self, bytes: Vec<u8>) -> Vec<u8> {
        if self.colors != Colors::Ansi || !bytes.windows(3).any(|part| part == b"8;5") {
            return bytes;
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut rest = bytes.as_slice();
        while let Some(at) = rest.windows(2).position(|pair| pair == b"\x1b[") {
            let (before, from) = rest.split_at(at + 2);
            out.extend_from_slice(before);
            let len = from
                .iter()
                .take_while(|byte| matches!(byte, b'0'..=b'9' | b';'))
                .count();
            let (codes, after) = from.split_at(len);
            match (std::str::from_utf8(codes), after.first()) {
                (Ok(codes), Some(b'm')) => out.extend_from_slice(sgr_of_16(codes).as_bytes()),
                _ => out.extend_from_slice(codes),
            }
            rest = after;
        }
        out.extend_from_slice(rest);
        out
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

/// The codes of an SGR, `38;5;N` and `48;5;N` of the first sixteen in
/// their own codes.
fn sgr_of_16(codes: &str) -> String {
    let all: Vec<&str> = codes.split(';').collect();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0;
    while at < all.len() {
        let base = match all[at] {
            "38" => Some(30),
            "48" => Some(40),
            _ => None,
        };
        let n = all.get(at + 2).and_then(|n| n.parse::<u8>().ok());
        if let (Some(base), Some(&"5"), Some(n @ 0..16)) = (base, all.get(at + 1), n) {
            let code = if n < 8 { base + n } else { base + 52 + n };
            out.push(code.to_string());
            at += 3;
        } else {
            out.push(all[at].to_owned());
            at += 1;
        }
    }
    out.join(";")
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

/// `symbol`'s one character, when it is one and not ASCII: a variation
/// selector after it (`✔` and U+FE0F, its emoji) not counted.
fn lone(symbol: &str) -> Option<char> {
    let mut chars = symbol
        .chars()
        .filter(|c| !matches!(c, '\u{fe0e}' | '\u{fe0f}'));
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_ascii()).then_some(c)
}

/// A stand-in for `symbol` among the symbols of Windows' core fonts
/// (WGL4: Consolas, Lucida Console, Courier New, the console's raster
/// font), if it is one they lack: heavy, dashed and rounded lines light
/// and square, the eighths a half or a line, the shapes and marks
/// their nearest. Those fonts have the light and double lines and their
/// joins, `█ ▀ ▄ ▌ ▐ ░ ▒ ▓`, `■ □ ▪ ▫ ▲ ► ▼ ◄ ○ ● ◊ ♦`, the arrows `← ↑ → ↓
/// ↔ ↕`, `√ • … ‹ › « » ⌂ ≡`.
fn basic(symbol: &str) -> Option<&'static str> {
    Some(match lone(symbol)? {
        '━' | '┄' | '┅' | '┈' | '┉' | '╌' | '╍' | '╴' | '╶' | '╸' | '╺' | '╼' | '╾' => {
            "─"
        }
        '┃' | '┆' | '┇' | '┊' | '┋' | '╎' | '╏' | '╵' | '╷' | '╹' | '╻' | '╽' | '╿' | '▏' | '▎'
        | '▕' => "│",
        '┍'..='┏' | '╭' => "┌",
        '┑'..='┓' | '╮' => "┐",
        '┕'..='┗' | '╰' => "└",
        '┙'..='┛' | '╯' => "┘",
        '┝'..='┣' => "├",
        '┥'..='┫' => "┤",
        '┭'..='┳' => "┬",
        '┵'..='┻' => "┴",
        '┽'..='╋' => "┼",
        '╱' => "/",
        '╲' => "\\",
        '╳' => "X",
        '▍' | '▋' => "▌",
        '▉' | '▊' | '▅' | '▆' | '▇' | '▙' | '▛' | '▜' | '▟' | '▚' | '▞' => {
            "█"
        }
        '▁' => "_",
        '▂' | '▃' | '▖' | '▗' => "▄",
        '▔' | '▘' | '▝' => "▀",
        '▶' | '▸' | '▹' | '▷' | '⏵' => "►",
        '◀' | '◂' | '◃' | '◁' | '⏴' | '⏎' | '↵' | '↩' => "◄",
        '▾' | '▿' | '▽' | '⏷' => "▼",
        '▴' | '▵' | '△' | '⏶' => "▲",
        '◆' | '◈' | '❖' => "♦",
        '◇' => "◊",
        '◎' | '◯' | '❍' => "○",
        '◉' | '⬤' | '⏺' => "●",
        '✓' | '✔' | '🗸' => "√",
        '✗' | '✘' | '✕' | '✖' => "x",
        '⚑' | '⚐' => "!",
        '✎' | '✏' => "»",
        '⇄' | '⇆' | '⟷' => "↔",
        '⇅' => "↕",
        '⇒' | '⟶' | '➜' | '➔' => "→",
        '⇐' | '⟵' => "←",
        '⏱' | '⌚' | '⏲' => "°",
        '‖' => "║",
        '⋯' | '⋮' => "…",
        _ => return None,
    })
}

/// A line or mark drawn in ASCII, if `symbol` is one that needs it: the
/// basic set's stand-in (or itself) brought down to ASCII. Latin-1
/// (U+00A0 to U+00FF: `°`, `×`, `«`), which the Linux console shows, is
/// kept.
fn ascii(symbol: &str) -> Option<&'static str> {
    let basic = basic(symbol);
    if let Some(plain) = basic.filter(|plain| plain.is_ascii()) {
        return Some(plain);
    }
    let c = lone(basic.unwrap_or(symbol))?;
    if ('\u{a0}'..='\u{ff}').contains(&c) {
        return basic;
    }
    Some(match c {
        '─' | '═' => "-",
        '│' | '║' | '↕' => "|",
        '┌'..='┼' | '╒'..='╬' => "+",
        '›' | '►' | '→' => ">",
        '‹' | '◄' | '←' => "<",
        '…' => ".",
        '●' | '•' | '♦' | '■' | '▪' | '◘' | '◙' => "*",
        '○' | '◊' | '□' | '▫' | '◦' => "o",
        '█' | '▓' | '▒' | '░' | '▀' | '▄' | '▌' | '▐' => "#",
        '↑' | '▲' => "^",
        '↓' | '▼' | '√' => "v",
        '↔' | '≡' => "=",
        '⌂' => "~",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_of_16_colours_is_sent_their_own_codes() {
        let caps = |colors| Caps::of("xterm", "", "", colors, "");
        let frame = b"\x1b[2;3H\x1b[38;5;9;48;5;4mred 38;5;9\x1b[0m\x1b[39;49m".to_vec();
        assert_eq!(
            caps("").sixteen(frame.clone()),
            b"\x1b[2;3H\x1b[91;44mred 38;5;9\x1b[0m\x1b[39;49m"
        );
        assert_eq!(caps("256").sixteen(frame.clone()), frame);
    }

    #[test]
    fn no_color_means_none_unless_imux_colors_says() {
        let caps = |colors, no_color| {
            Caps::of(
                "xterm-256color",
                "truecolor",
                "",
                colors_said(colors, no_color),
                "",
            )
            .colors
        };
        assert_eq!(caps("", "1"), Colors::None);
        assert_eq!(caps("", ""), Colors::True, "an empty NO_COLOR is unset");
        assert_eq!(caps("256", "1"), Colors::Indexed, "IMUX_COLORS says first");
    }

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
                ascii: true,
                glyphs: Some(Glyphs::Ascii),
                os: None,
            }
        );
        // Unsaid, the config's; said, the terminal's own.
        let plain = caps("xterm-256color", "", "");
        assert_eq!(plain.glyphs(Glyphs::Basic), Glyphs::Basic);
        let said = plain.with_glyphs("basic", false);
        assert_eq!(said.glyphs(Glyphs::Unicode), Glyphs::Basic);
        assert!(!said.ascii);
        assert_eq!(
            plain.with_glyphs("ascii", false).glyphs(Glyphs::Unicode),
            Glyphs::Ascii
        );
        // Windows' console, unsaid: basic; said, as said.
        assert_eq!(
            plain.with_glyphs("", true).glyphs(Glyphs::Unicode),
            Glyphs::Basic
        );
        assert_eq!(
            plain.with_glyphs("unicode", true).glyphs(Glyphs::Basic),
            Glyphs::Unicode
        );
        // A client from before `glyphs`: its `ascii` alone.
        let Ok(old) = serde_json::from_str::<Caps>(r#"{"colors":"True","ascii":true}"#) else {
            panic!("a client from before reads")
        };
        assert_eq!(old.glyphs(Glyphs::Unicode), Glyphs::Ascii);
    }

    #[test]
    fn a_clients_system_is_its_own_else_the_configs() {
        let config = |text: &str| i3tui_tiles::config::Config::parse(text).unwrap_or_default();
        let plain = Caps::of("xterm-256color", "", "", "", "");
        // Over SSH, unsaid: the config's system, and its symbols.
        let ssh = plain.with_os("", true, |_: &str| false);
        assert_eq!(ssh.os(&config("os win\n")), Os::Win);
        assert_eq!(ssh.default_glyphs(&config("os win\n")), Glyphs::Basic);
        assert_eq!(ssh.default_glyphs(&config("os mac\n")), Glyphs::Unicode);
        // The config's `glyphs` over its system's.
        assert_eq!(
            ssh.default_glyphs(&config("os win\nglyphs unicode\n")),
            Glyphs::Unicode
        );
        // Said: over the config's.
        let mac = plain.with_os("mac", true, |_: &str| false);
        assert_eq!(mac.os(&config("os win\n")), Os::Mac);
        assert_eq!(mac.default_glyphs(&config("os win\n")), Glyphs::Unicode);
        // Here, not over SSH: this system's own.
        let none = |_: &str| false;
        if cfg!(target_os = "linux") {
            assert_eq!(
                plain.with_os("", false, none).os(&config("os win\n")),
                Os::Nix
            );
        }
    }

    #[test]
    fn over_ssh_no_system_is_here_and_wsl_is_windows() {
        let none = |_: &str| false;
        // Over SSH, on every system: none of its own.
        assert_eq!(Os::here(true, none), None);
        let wsl = |name: &str| name == "WSL_DISTRO_NAME";
        assert_eq!(Os::here(true, wsl), None);
        if cfg!(target_os = "linux") {
            assert_eq!(Os::here(false, none), Some(Os::Nix));
            assert_eq!(Os::here(false, wsl), Some(Os::Win));
            assert_eq!(
                Os::here(false, |name: &str| name == "WT_SESSION"),
                Some(Os::Win)
            );
            // WSL in Windows Terminal: every symbol; in conhost: basic.
            let plain = Caps::of("xterm-256color", "", "", "", "");
            let in_wt = |name: &str| matches!(name, "WSL_DISTRO_NAME" | "WT_SESSION");
            let shown = plain
                .with_glyphs("", Caps::console_host(in_wt))
                .with_os("", false, in_wt);
            assert_eq!(shown.glyphs(Glyphs::Basic), Glyphs::Unicode);
            let in_conhost = plain
                .with_glyphs("", Caps::console_host(wsl))
                .with_os("", false, wsl);
            assert_eq!(in_conhost.glyphs(Glyphs::Unicode), Glyphs::Basic);
            // Plain Linux is no console host.
            assert!(!Caps::console_host(none));
        }
        // A `TERM` says it is not Windows' console (an SSH session).
        assert!(!Caps::console_host(|name: &str| name == "TERM"));
    }

    #[test]
    fn basic_keeps_what_windows_fonts_have() {
        let fitted = |glyphs, symbol: &str| {
            let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 1, 1));
            buf[(0, 0)].set_symbol(symbol);
            Caps {
                glyphs: Some(glyphs),
                ..Caps::default()
            }
            .fit(&mut buf, Glyphs::Unicode);
            buf[(0, 0)].symbol().to_owned()
        };
        for (symbol, basic, ascii) in [
            ("╭", "┌", "+"),
            ("┏", "┌", "+"),
            ("━", "─", "-"),
            ("╬", "╬", "+"),
            ("▸", "►", ">"),
            ("▾", "▼", "v"),
            ("⚑", "!", "!"),
            ("✓", "√", "v"),
            ("✗", "x", "x"),
            ("⇄", "↔", "="),
            ("⌂", "⌂", "~"),
            ("≡", "≡", "="),
            ("⏎", "◄", "<"),
            ("▏", "│", "|"),
            ("█", "█", "#"),
            ("…", "…", "."),
            ("é", "é", "é"),
            ("日", "日", "日"),
            // Latin-1, the Linux console's: kept.
            ("°", "°", "°"),
            ("×", "×", "×"),
            ("·", "·", "·"),
            ("«", "«", "«"),
            ("»", "»", "»"),
            ("⏱", "°", "°"),
            ("✎", "»", "»"),
            // An emoji's variation selector: as the symbol alone.
            ("✔\u{fe0f}", "√", "v"),
            ("✓\u{fe0e}", "√", "v"),
        ] {
            assert_eq!(fitted(Glyphs::Basic, symbol), basic, "{symbol} basic");
            assert_eq!(fitted(Glyphs::Ascii, symbol), ascii, "{symbol} ascii");
            assert_eq!(fitted(Glyphs::Unicode, symbol), symbol, "{symbol} as it is");
        }
    }

    #[test]
    fn an_emojis_stand_in_keeps_the_row_in_line() {
        let area = ratatui::layout::Rect::new(0, 0, 4, 1);
        let mut buf = Buffer::empty(area);
        buf.set_string(0, 0, "✔\u{fe0f}xy", ratatui::style::Style::default());
        let before: String = buf
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        Caps {
            glyphs: Some(Glyphs::Basic),
            ..Caps::default()
        }
        .fit(&mut buf, Glyphs::Unicode);
        let symbols: Vec<&str> = buf
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect();
        // The emoji took two cells: its stand-in one, a space the other,
        // so `x` stays where it was.
        assert_eq!(symbols, ["√", " ", "x", "y"], "from {before:?}");
        // Over a row that held other text: the space drawn too.
        let mut was = Buffer::empty(area);
        was.set_string(0, 0, "abcd", ratatui::style::Style::default());
        let drawn: Vec<(u16, String)> = was
            .diff(&buf)
            .into_iter()
            .map(|(x, _, cell)| (x, cell.symbol().to_owned()))
            .collect();
        assert!(
            drawn.contains(&(2, "x".to_owned())) && drawn.contains(&(1, " ".to_owned())),
            "{drawn:?}"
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
            glyphs: None,
            os: None,
        }
        .fit(&mut buf, Glyphs::Unicode);
        assert_eq!(buf[(0, 0)].symbol(), "+");
        assert_eq!(buf[(0, 0)].fg, Color::LightRed);
        assert_eq!(buf[(1, 0)].symbol(), "-");
        assert_eq!(buf[(1, 0)].bg, Color::Blue);
        assert_eq!(buf[(2, 0)].symbol(), "x");
    }
}
