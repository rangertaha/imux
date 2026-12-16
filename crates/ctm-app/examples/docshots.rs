//! The book's pictures of ctm, as SVG: every widget of the gallery and
//! the parts of the screen around the panes (the bar, the status line,
//! the leader, help, the picker, the map, the menu, the command line,
//! the settings), each drawn by ctm itself at a fixed size and written
//! to `docs/img/ctm/NAME.svg`.
//!
//! `make ctm-shots`, or `cargo run -q -p ctm-app --example docshots
//! [NAME...]`. Drawn from the code, with no terminal and no clock of
//! their own, so they come out the same each time and change only when
//! the drawing does.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]
#![allow(dead_code, unreachable_pub)]

#[path = "gallery/parts.rs"]
mod parts;

use std::fmt::Write as _;
use std::path::PathBuf;

use ctm::{Component, Components, Config, Event, Manager};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier};

/// A cell's size and the font, as the screenshots of imux have them.
const CELL_W: f64 = 8.6;
const CELL_H: f64 = 18.0;
const FONT: f64 = 14.2;
const PAD: f64 = 18.0;
const BAR: f64 = 34.0;
const GROUND: &str = "#0b0f14";
const TEXT: &str = "#c9d1d9";
const FRAME: &str = "#161b22";

/// xterm's sixteen colours, as a dark theme draws them.
const BASIC: [&str; 16] = [
    "#1b1f24", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
    "#6e7681", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#ffffff",
];

/// The gallery's parts, by name, as the gallery opens them.
struct Gallery;

impl Components for Gallery {
    fn names(&self) -> Vec<String> {
        parts::TABS
            .iter()
            .map(|(name, _)| (*name).to_owned())
            .collect()
    }

    fn default_name(&self) -> String {
        "list".to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        parts::TABS
            .iter()
            .find(|(tab, _)| *tab == name)
            .map(|(tab, _)| (*tab).to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        _saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        parts::part(name)
    }
}

/// A picture: its name, what it shows, its size, and how it is set up
/// (commands run, then keys typed).
struct Shot {
    name: String,
    title: String,
    width: u16,
    height: u16,
    commands: Vec<String>,
    keys: Vec<KeyEvent>,
    /// The component alone: drawn in a pane, then cut out of the
    /// screen (no bar, no line under it, no blank edges) and shown with
    /// no window around it.
    alone: bool,
}

impl Shot {
    fn new(name: &str, title: &str, width: u16, height: u16, commands: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            title: title.to_owned(),
            width,
            height,
            commands: commands.iter().map(|line| (*line).to_owned()).collect(),
            keys: Vec::new(),
            alone: false,
        }
    }

    fn typed(mut self, text: &str) -> Self {
        self.keys.extend(
            text.chars()
                .map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)),
        );
        self
    }

    fn key(mut self, code: KeyCode) -> Self {
        self.keys.push(KeyEvent::new(code, KeyModifiers::NONE));
        self
    }
}

/// The screen's parts, over three panes (a list, a chart and a log):
/// each its name, what it shows, its size, the commands after those
/// that open the three, and what is typed after.
/// A scene: name, title, width, height, commands, what is typed.
type Scene = (
    &'static str,
    &'static str,
    u16,
    u16,
    &'static [&'static str],
    &'static str,
);

const SCREENS: [Scene; 15] = [
    (
        "screen",
        "the bar, three panes, each with its frame and status line",
        100,
        26,
        &[],
        "",
    ),
    (
        "tabbed",
        "a tabbed container",
        100,
        20,
        &["layout tabbed"],
        "",
    ),
    (
        "stacked",
        "a stacking container",
        100,
        20,
        &["layout stacking"],
        "",
    ),
    (
        "floating",
        "a floating pane over the tiling",
        100,
        26,
        &["floating toggle"],
        "",
    ),
    (
        "explode",
        "explode: every pane, the tree's shape shown",
        100,
        26,
        &["explode toggle"],
        "",
    ),
    (
        "leader",
        "the leader's which-key panel",
        100,
        26,
        &["leader"],
        "",
    ),
    (
        "leader-layout",
        "the leader's layout group",
        100,
        26,
        &["leader"],
        "l",
    ),
    (
        "help",
        "help: every key and command",
        110,
        30,
        &["help"],
        "",
    ),
    ("picker", "the picker", 110, 30, &["picker launch"], ""),
    (
        "commands",
        "the picker's commands",
        110,
        30,
        &["picker commands"],
        "",
    ),
    (
        "map",
        "the map of every workspace's tree",
        110,
        30,
        &["map"],
        "",
    ),
    ("menu", "the menu", 100, 26, &["menu"], ""),
    (
        "cmdline",
        "the command line and its completions",
        100,
        26,
        &["cmdline"],
        "lay",
    ),
    (
        "settings",
        "the settings of the focused pane",
        110,
        30,
        &["settings"],
        "",
    ),
    // Tab: the settings' second tab.
    (
        "colours",
        "the settings' colours",
        110,
        30,
        &["settings"],
        "\t",
    ),
];

/// Every picture: a widget each, alone, then the screen's parts.
fn shots() -> Vec<Shot> {
    let widgets = parts::TABS
        .iter()
        .filter(|(name, _)| *name != "spinner")
        .map(|(name, what)| {
            let mut shot = Shot::new(
                &format!("widget-{name}"),
                what,
                72,
                16,
                &[&format!("open {name}")],
            );
            shot.alone = true;
            shot
        });
    let three = ["open list", "open chart", "split v", "open log"];
    let screens = SCREENS
        .iter()
        .map(|(name, title, width, height, more, typed)| {
            let commands: Vec<&str> = three.iter().chain(more.iter()).copied().collect();
            let shot = Shot::new(name, title, *width, *height, &commands);
            if *typed == "\t" {
                shot.key(KeyCode::Tab)
            } else {
                shot.typed(typed)
            }
        });
    widgets.chain(screens).collect()
}

/// `shot` drawn: its buffer.
fn draw(shot: &Shot) -> Buffer {
    let config = if shot.alone {
        Config {
            mode_chip: false,
            ..Config::default()
        }
    } else {
        Config::default()
    };
    let mut manager = Manager::new(config, Box::new(Gallery));
    for line in &shot.commands {
        if let Err(why) = manager.command(line) {
            eprintln!("{}: `{line}`: {why}", shot.name);
        }
    }
    let Ok(mut terminal) = ratatui::Terminal::new(TestBackend::new(shot.width, shot.height));
    // Drawn once before the keys, as a person sees the screen first.
    let _ = terminal.draw(|frame| manager.view(frame));
    for key in &shot.keys {
        let _ = manager.update(Event::Key(*key));
    }
    let _ = terminal.draw(|frame| manager.view(frame));
    let screen = terminal.backend().buffer().clone();
    if shot.alone {
        component_only(&screen)
    } else {
        screen
    }
}

/// The component in `screen`, a pane filling it under the bar: the rows
/// between the bar and the line under the pane, less the blank rows and
/// columns at its edges (blank: no glyph, on the pane's own ground).
fn component_only(screen: &Buffer) -> Buffer {
    let (cols, rows) = (screen.area.width, screen.area.height);
    if rows < 3 {
        return screen.clone();
    }
    let (top, bottom) = (1, rows - 1);
    // The pane's ground: its most common background.
    let mut grounds: Vec<(Option<String>, usize)> = Vec::new();
    for y in top..bottom {
        for x in 0..cols {
            let bg = look(&screen[(x, y)]).bg;
            match grounds.iter_mut().find(|(seen, _)| *seen == bg) {
                Some((_, count)) => *count += 1,
                None => grounds.push((bg, 1)),
            }
        }
    }
    let ground = grounds
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .and_then(|(bg, _)| bg);
    let blank = |x: u16, y: u16| {
        let cell = &screen[(x, y)];
        matches!(cell.symbol(), " " | "") && look(cell).bg == ground
    };
    let row_blank = |y: u16| (0..cols).all(|x| blank(x, y));
    let col_blank = |x: u16, from: u16, to: u16| (from..to).all(|y| blank(x, y));
    let mut first = top;
    let mut last = bottom;
    while first < last && row_blank(first) {
        first += 1;
    }
    while last > first && row_blank(last - 1) {
        last -= 1;
    }
    let mut left = 0;
    let mut right = cols;
    while left < right && col_blank(left, first, last) {
        left += 1;
    }
    while right > left && col_blank(right - 1, first, last) {
        right -= 1;
    }
    let area = ratatui::layout::Rect::new(0, 0, right - left, last - first);
    let mut out = Buffer::empty(area);
    for y in 0..area.height {
        for x in 0..area.width {
            out[(x, y)] = screen[(left + x, first + y)].clone();
        }
    }
    out
}

fn xterm256(n: u8) -> String {
    if n < 16 {
        return BASIC[usize::from(n)].to_owned();
    }
    if n < 232 {
        let n = n - 16;
        let steps = [0, 95, 135, 175, 215, 255];
        return format!(
            "#{:02x}{:02x}{:02x}",
            steps[usize::from(n / 36)],
            steps[usize::from((n / 6) % 6)],
            steps[usize::from(n % 6)]
        );
    }
    let grey = 8 + (n - 232) * 10;
    format!("#{grey:02x}{grey:02x}{grey:02x}")
}

/// A colour as SVG has it, `None` for the terminal's own.
fn hex(color: Color) -> Option<String> {
    let basic = |n: u8| Some(BASIC[usize::from(n)].to_owned());
    match color {
        Color::Reset => None,
        Color::Black => basic(0),
        Color::Red => basic(1),
        Color::Green => basic(2),
        Color::Yellow => basic(3),
        Color::Blue => basic(4),
        Color::Magenta => basic(5),
        Color::Cyan => basic(6),
        Color::Gray => basic(7),
        Color::DarkGray => basic(8),
        Color::LightRed => basic(9),
        Color::LightGreen => basic(10),
        Color::LightYellow => basic(11),
        Color::LightBlue => basic(12),
        Color::LightMagenta => basic(13),
        Color::LightCyan => basic(14),
        Color::White => basic(15),
        Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        Color::Indexed(n) => Some(xterm256(n)),
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A cell's look: its text's colour and background, bold, italic,
/// underlined, dim.
#[derive(Clone, PartialEq, Eq)]
struct Look {
    fg: String,
    bg: Option<String>,
    /// Bold, italic, underlined and dim: those an SVG draws.
    style: Modifier,
}

fn look(cell: &ratatui::buffer::Cell) -> Look {
    let mut fg = hex(cell.fg);
    let mut bg = hex(cell.bg);
    if cell.modifier.contains(Modifier::REVERSED) {
        std::mem::swap(&mut fg, &mut bg);
        fg = fg.or_else(|| Some(GROUND.to_owned()));
        bg = bg.or_else(|| Some(TEXT.to_owned()));
    }
    Look {
        fg: fg.unwrap_or_else(|| TEXT.to_owned()),
        bg,
        style: cell.modifier
            & (Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED | Modifier::DIM),
    }
}

/// `buffer` as an SVG: a terminal window's frame, its title `title`, the
/// cells on a grid (each run of one look a `<text>` whose glyphs sit at
/// their cells' columns).
fn svg(buffer: &Buffer, title: &str, alone: bool) -> String {
    if alone {
        return bare_svg(buffer, title);
    }
    let (cols, rows) = (buffer.area.width, buffer.area.height);
    let width = f64::from(cols).mul_add(CELL_W, PAD * 2.0);
    let height = f64::from(rows).mul_add(CELL_H, PAD.mul_add(2.0, BAR));
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" width="{width:.0}" height="{height:.0}" role="img" aria-label="{title}"><defs><filter id="shadow" x="-5%" y="-5%" width="110%" height="115%"><feDropShadow dx="0" dy="8" stdDeviation="10" flood-opacity="0.45"/></filter></defs><rect x="4" y="4" width="{inner_w:.0}" height="{inner_h:.0}" rx="12" fill="{GROUND}" filter="url(#shadow)"/><path d="M4 16 a12 12 0 0 1 12 -12 h{top_w:.0} a12 12 0 0 1 12 12 v{bar_h} h-{inner_w:.0} z" fill="{FRAME}"/>"#,
        title = escape(title),
        inner_w = width - 8.0,
        inner_h = height - 12.0,
        top_w = width - 32.0,
        bar_h = BAR - 12.0,
    );
    for (i, light) in ["#ff5f57", "#febc2e", "#28c840"].iter().enumerate() {
        let x = 26.0 + 20.0 * f64::from(u8::try_from(i).unwrap_or(0));
        let _ = write!(
            out,
            r#"<circle cx="{x}" cy="{:.0}" r="6" fill="{light}"/>"#,
            4.0 + BAR / 2.0
        );
    }
    let _ = write!(
        out,
        r##"<text x="{:.0}" y="{:.0}" text-anchor="middle" font-family="ui-sans-serif, system-ui, sans-serif" font-size="13" fill="#8b949e">{}</text>"##,
        width / 2.0,
        4.0 + BAR / 2.0 + 5.0,
        escape(title),
    );
    let _ = write!(
        out,
        r#"<g font-family="'JetBrains Mono','SF Mono',ui-monospace,Menlo,Consolas,monospace" font-size="{FONT}" xml:space="preserve">"#
    );
    cells(&mut out, buffer, PAD, BAR + PAD);
    out.push_str("</g></svg>\n");
    out
}

/// `buffer`, a component alone, as an SVG: its cells on the ground with
/// a small margin, nothing around them.
fn bare_svg(buffer: &Buffer, title: &str) -> String {
    const MARGIN: f64 = 10.0;
    let (cols, rows) = (buffer.area.width, buffer.area.height);
    let width = f64::from(cols).mul_add(CELL_W, MARGIN * 2.0);
    let height = f64::from(rows).mul_add(CELL_H, MARGIN * 2.0);
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0} {height:.0}" width="{width:.0}" height="{height:.0}" role="img" aria-label="{title}"><rect width="{width:.0}" height="{height:.0}" rx="8" fill="{GROUND}"/>"#,
        title = escape(title),
    );
    let _ = write!(
        out,
        r#"<g font-family="'JetBrains Mono','SF Mono',ui-monospace,Menlo,Consolas,monospace" font-size="{FONT}" xml:space="preserve">"#
    );
    cells(&mut out, buffer, MARGIN, MARGIN);
    out.push_str("</g></svg>\n");
    out
}

/// `buffer`'s cells into `out`, its first column at `left` and its
/// first row at `top`.
fn cells(out: &mut String, buffer: &Buffer, left: f64, top: f64) {
    let (cols, rows) = (buffer.area.width, buffer.area.height);
    for y in 0..rows {
        let base = f64::from(y).mul_add(CELL_H, top);
        // Backgrounds: runs of one colour.
        let mut x = 0;
        while x < cols {
            let bg = look(&buffer[(x, y)]).bg;
            let start = x;
            while x < cols && look(&buffer[(x, y)]).bg == bg {
                x += 1;
            }
            if let Some(bg) = bg {
                let _ = write!(
                    *out,
                    r#"<rect x="{:.1}" y="{base:.1}" width="{:.1}" height="{CELL_H}" fill="{bg}"/>"#,
                    f64::from(start).mul_add(CELL_W, left),
                    f64::from(x - start) * CELL_W,
                );
            }
        }
        // Text: runs of one look, each word at its own cell and spread
        // over its cells, so a font a little off the grid never drifts.
        let mut x = 0;
        while x < cols {
            let first = look(&buffer[(x, y)]);
            let start = x;
            while x < cols && look(&buffer[(x, y)]) == first {
                x += 1;
            }
            let mut style = String::new();
            if first.style.contains(Modifier::BOLD) {
                style.push_str(r#" font-weight="bold""#);
            }
            if first.style.contains(Modifier::ITALIC) {
                style.push_str(r#" font-style="italic""#);
            }
            if first.style.contains(Modifier::UNDERLINED) {
                style.push_str(r#" text-decoration="underline""#);
            }
            if first.style.contains(Modifier::DIM) {
                style.push_str(r#" opacity="0.6""#);
            }
            // A word: cells up to a blank one (a wide glyph's second cell,
            // empty, is part of it).
            let mut at = start;
            while at < x {
                if matches!(buffer[(at, y)].symbol(), " " | "") {
                    at += 1;
                    continue;
                }
                let begin = at;
                let mut word = String::new();
                while at < x && buffer[(at, y)].symbol() != " " {
                    word.push_str(buffer[(at, y)].symbol());
                    at += 1;
                }
                let _ = write!(
                    *out,
                    r#"<text x="{:.1}" y="{:.1}" fill="{}" textLength="{:.1}" lengthAdjust="spacing"{style}>{}</text>"#,
                    f64::from(begin).mul_add(CELL_W, left),
                    base + CELL_H - 5.0,
                    first.fg,
                    f64::from(at - begin) * CELL_W,
                    escape(&word),
                );
            }
        }
    }
}

/// Part `name`'s keys as a Markdown table, read from its keymaps: a
/// row a thing it does, its keys joined, under a heading per mode when
/// it has more than one.
fn keys_table(name: &str) -> Option<String> {
    let keymaps = parts::part(name)?.keymaps();
    let mut out = String::new();
    let many = keymaps.modes.len() > 1;
    for mode in &keymaps.modes {
        // A thing done once, every key that does it on its row.
        let mut rows: Vec<(String, Vec<String>)> = Vec::new();
        for bind in &mode.binds {
            let keys = bind
                .keys
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            match rows.iter_mut().find(|(help, _)| *help == bind.help) {
                Some((_, all)) => all.push(keys),
                None => rows.push((bind.help.clone(), vec![keys])),
            }
        }
        if rows.is_empty() {
            continue;
        }
        if many {
            let _ = writeln!(out, "In {}:\n", mode.word);
        }
        out.push_str("| keys | does |\n|---|---|\n");
        for (help, keys) in rows {
            let keys = keys
                .iter()
                .map(|key| format!("`{}`", key.replace('|', "\\|").replace('`', "\\`")))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "| {keys} | {} |", help.replace('|', "\\|"));
        }
        out.push('\n');
    }
    if out.is_empty() {
        out.push_str("It takes no keys of its own.\n");
    }
    Some(out)
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/img/ctm");
    if let Err(why) = std::fs::create_dir_all(&root) {
        eprintln!("{}: {why}", root.display());
        std::process::exit(1);
    }
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    // Each widget's keys, for the book to include.
    let keys = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/crates/keys");
    if let Err(why) = std::fs::create_dir_all(&keys) {
        eprintln!("{}: {why}", keys.display());
        std::process::exit(1);
    }
    for (name, _) in parts::TABS {
        let Some(table) = keys_table(name) else {
            continue;
        };
        let path = keys.join(format!("widget-{name}.md"));
        if let Err(why) = std::fs::write(&path, table) {
            eprintln!("{}: {why}", path.display());
        }
    }
    for shot in shots() {
        if !wanted.is_empty() && !wanted.contains(&shot.name) {
            continue;
        }
        let path = root.join(format!("{}.svg", shot.name));
        let drawn = svg(&draw(&shot), &shot.title, shot.alone);
        match std::fs::write(&path, drawn) {
            Ok(()) => println!("docs/img/ctm/{}.svg", shot.name),
            Err(why) => eprintln!("{}: {why}", path.display()),
        }
    }
}
