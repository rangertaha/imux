//! The terminal pane: a program in a pseudo-terminal, its output read
//! into a vt100 screen that the pane draws.
//!
//! A thread reads the program's output into the screen and wakes the loop;
//! the pane draws the screen, hands the program every key but `$mod`'s,
//! and closes when the program has ended. Its SCROLL mode (`pane scroll`,
//! or the wheel) reads back through what scrolled off the top.

use std::borrow::Cow;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ctm::{Act, Bind, Border, Chord, Component, Keymaps, ModeMap, Outcome, PaneCtx, PaneView};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use crate::keys::{self, Modes};
use crate::shell::{Shell, TermEvent, unescape};

/// The component's name, as `open` names it.
pub(crate) const NAME: &str = "terminal";

/// How many lines a pane keeps of what scrolled off its top.
pub(crate) const SCROLLBACK: usize = 2000;

/// The pane's modes: the first takes every key, the second scrolls.
const TERMINAL: &str = "terminal";
const SCROLL: &str = "scroll";

/// What a terminal pane runs, and where: kept with the layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Spawn {
    /// The program and its arguments; the person's shell when empty.
    pub(crate) command: Vec<String>,
    /// The directory it starts in; imux's own when none.
    pub(crate) cwd: Option<PathBuf>,
}

impl Spawn {
    /// A spawn read from what a pane saved: `{"command": [..], "cwd": ".."}`.
    pub(crate) fn from_saved(saved: Option<&serde_json::Value>) -> Self {
        let Some(saved) = saved else {
            return Self::default();
        };
        let command = saved
            .get("command")
            .and_then(serde_json::Value::as_array)
            .map(|words| {
                words
                    .iter()
                    .filter_map(|word| word.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let cwd = saved
            .get("cwd")
            .and_then(serde_json::Value::as_str)
            .map(PathBuf::from);
        Self { command, cwd }
    }

    /// What a pane saves of it.
    pub(crate) fn to_saved(&self) -> serde_json::Value {
        let mut saved = serde_json::Map::new();
        if !self.command.is_empty() {
            saved.insert("command".to_owned(), self.command.clone().into());
        }
        if let Some(cwd) = &self.cwd {
            saved.insert("cwd".to_owned(), cwd.display().to_string().into());
        }
        saved.into()
    }

    /// The name of what it runs: the program's file name.
    pub(crate) fn program(&self) -> String {
        let program = self
            .command
            .first()
            .cloned()
            .or_else(|| std::env::var("SHELL").ok())
            .unwrap_or_else(|| "sh".to_owned());
        program.rsplit('/').next().unwrap_or(&program).to_owned()
    }
}

/// What the screen asks of the pane as the program's output is read: its
/// title, the bell, and answers the program waits for.
#[derive(Default)]
struct Events {
    /// The title the program set (OSC 0 or 2).
    title: Option<String>,
    /// The bell rang since the pane was last seen.
    bell: bool,
    /// Bytes owed to the program: answers to its queries.
    replies: Vec<u8>,
}

impl vt100::Callbacks for Events {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).into_owned());
    }

    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|param| param.first()).copied();
        match (i1, c, first) {
            // DSR: the cursor's position, and that all is well.
            (None, 'n', Some(6)) => {
                let (row, col) = screen.cursor_position();
                let reply = format!("\x1b[{};{}R", row + 1, col + 1);
                self.replies.extend_from_slice(reply.as_bytes());
            }
            (None, 'n', Some(5)) => self.replies.extend_from_slice(b"\x1b[0n"),
            // DA: a VT220 with colours, as xterm says.
            (None, 'c', None | Some(0)) => self.replies.extend_from_slice(b"\x1b[?62;22c"),
            _ => {}
        }
    }
}

/// What the pane and its reader thread share.
struct Shared {
    /// The screen the program draws.
    parser: Mutex<vt100::Parser<Events>>,
    /// The screen changed since the pane last drew.
    dirty: AtomicBool,
    /// The program's output ended: it has exited.
    exited: AtomicBool,
}

impl Shared {
    fn parser(&self) -> MutexGuard<'_, vt100::Parser<Events>> {
        self.parser.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where the program reads its input: the pane's keys and the screen's
/// answers both write here.
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

fn write_all(writer: &Writer, bytes: &[u8]) {
    let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = writer.write_all(bytes);
    let _ = writer.flush();
}

/// A terminal pane.
pub(crate) struct Terminal {
    spawn: Spawn,
    shared: Arc<Shared>,
    writer: Writer,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    /// The screen's size, rows by columns, as last drawn.
    size: (u16, u16),
    /// Where the terminal's cursor is on the screen, as last drawn.
    cursor: Option<Position>,
    /// In SCROLL mode: reading back, keys not sent.
    scrolling: bool,
    /// How many lines back SCROLL mode reads.
    offset: usize,
}

impl Terminal {
    /// Starts `spawn` in a new pseudo-terminal, `shell`'s environment
    /// added; its output wakes `shell`'s loop as it arrives.
    pub(crate) fn spawn(spawn: Spawn, shell: &Arc<Shell>) -> Result<Self, String> {
        let size = (24, 80);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: size.0,
                cols: size.1,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| format!("no pseudo-terminal: {err}"))?;
        let mut command = match spawn.command.split_first() {
            Some((program, args)) => {
                let mut command = CommandBuilder::new(program);
                command.args(args);
                command
            }
            None => CommandBuilder::new_default_prog(),
        };
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        for (key, value) in &shell.env {
            command.env(key, value);
        }
        let cwd = spawn.cwd.clone().or_else(|| std::env::current_dir().ok());
        if let Some(cwd) = &cwd {
            command.cwd(cwd);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|err| format!("{}: {err}", spawn.program()))?;
        // The program holds the other end now: its output ends when it
        // (and whatever it started on the terminal) has gone.
        drop(pair.slave);
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| format!("the terminal's output: {err}"))?;
        let writer: Writer = Arc::new(Mutex::new(
            pair.master
                .take_writer()
                .map_err(|err| format!("the terminal's input: {err}"))?,
        ));
        let rows = std::num::NonZeroU16::MIN.saturating_add(size.0 - 1);
        let cols = std::num::NonZeroU16::MIN.saturating_add(size.1 - 1);
        let shared = Arc::new(Shared {
            parser: Mutex::new(vt100::Parser::new_with_callbacks(
                rows,
                cols,
                shell.scrollback,
                Events::default(),
            )),
            dirty: AtomicBool::new(true),
            exited: AtomicBool::new(false),
        });
        let id = shell.next_id();
        read_output(
            Reader {
                id,
                program: spawn.program(),
                shared: Arc::clone(&shared),
                writer: Arc::clone(&writer),
                shell: Arc::clone(shell),
            },
            reader,
        );
        Ok(Self {
            spawn: Spawn { cwd, ..spawn },
            shared,
            writer,
            master: pair.master,
            child,
            size,
            cursor: None,
            scrolling: false,
            offset: 0,
        })
    }

    /// Sizes the screen and the program's terminal to `rows` by `cols`.
    fn resize(&mut self, rows: u16, cols: u16) {
        if rows == 0 || cols == 0 || (rows, cols) == self.size {
            return;
        }
        self.size = (rows, cols);
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        let rows = std::num::NonZeroU16::MIN.saturating_add(rows - 1);
        let cols = std::num::NonZeroU16::MIN.saturating_add(cols - 1);
        self.shared.parser().set_size(rows, cols);
    }

    /// Writes `bytes` to the program, back at the live screen.
    fn send(&mut self, bytes: &[u8]) {
        if self.offset > 0 {
            self.offset = 0;
            self.shared.parser().screen_mut().set_scrollback(0);
        }
        write_all(&self.writer, bytes);
    }

    /// Into SCROLL mode, or out of it, back at the live screen.
    fn set_scrolling(&mut self, on: bool, pane: &mut PaneCtx<'_>) {
        self.scrolling = on;
        pane.set_mode(if on { SCROLL } else { TERMINAL });
        if !on {
            self.scroll_to(0);
        }
    }

    /// Reads `offset` lines back, as far as there are.
    fn scroll_to(&mut self, offset: usize) {
        let mut parser = self.shared.parser();
        parser.screen_mut().set_scrollback(offset);
        self.offset = parser.screen().scrollback();
        self.shared.dirty.store(true, Ordering::Relaxed);
    }

    /// Half the screen's height, at least a line.
    fn half(&self) -> usize {
        usize::from(self.size.0 / 2).max(1)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // A closed pane ends its program, as closing a terminal would.
        if !self.shared.exited.load(Ordering::Relaxed) {
            let _ = self.child.kill();
        }
        let _ = self.child.try_wait();
    }
}

/// What a pane's reader thread holds.
struct Reader {
    id: u64,
    program: String,
    shared: Arc<Shared>,
    writer: Writer,
    shell: Arc<Shell>,
}

/// Reads the program's output into the screen on a thread of its own,
/// answering its queries, telling the scripts of watched lines, and
/// waking the loop, until it ends.
fn read_output(reading: Reader, mut reader: Box<dyn Read + Send>) {
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let replies = {
                let mut parser = reading.shared.parser();
                parser.process(&buf[..n]);
                std::mem::take(&mut parser.callbacks_mut().replies)
            };
            if !replies.is_empty() {
                write_all(&reading.writer, &replies);
            }
            reading.shell.scan(reading.id, &reading.program, &buf[..n]);
            // One wake a frame: a pane already due to draw needs no more.
            if !reading.shared.dirty.swap(true, Ordering::AcqRel) {
                reading.shell.waker.wake();
            }
        }
        reading.shared.exited.store(true, Ordering::Release);
        reading.shell.push(TermEvent::Exited {
            id: reading.id,
            program: reading.program,
        });
    });
}

/// A vt100 colour as ratatui draws it.
fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// A cell's look.
fn style(cell: &vt100::Cell) -> Style {
    let mut modifier = Modifier::empty();
    for (on, m) in [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ] {
        if on {
            modifier |= m;
        }
    }
    Style::default()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()))
        .add_modifier(modifier)
}

/// What `parser`'s screen shows, as text, with up to `scrollback` lines
/// from before it; the view is left `offset` lines back, as it was.
fn text_of<C: vt100::Callbacks>(
    parser: &mut vt100::Parser<C>,
    scrollback: usize,
    offset: usize,
) -> String {
    let (rows, cols) = parser.screen().size();
    let (height, cols) = (usize::from(rows.get()), cols.get());
    let mut lines: Vec<String> = Vec::new();
    if scrollback > 0 {
        // A window `back` lines up shows them first, oldest at the top.
        parser.screen_mut().set_scrollback(usize::MAX);
        let mut back = parser.screen().scrollback().min(scrollback);
        while back > 0 {
            parser.screen_mut().set_scrollback(back);
            let take = back.min(height);
            lines.extend(parser.screen().rows(0, cols).take(take));
            back -= take;
        }
    }
    parser.screen_mut().set_scrollback(0);
    lines.extend(parser.screen().rows(0, cols));
    parser.screen_mut().set_scrollback(offset);
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let mut text = String::new();
    for line in &lines {
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text
}

impl Component for Terminal {
    fn title(&self) -> Cow<'_, str> {
        let parser = self.shared.parser();
        match parser.callbacks().title.as_deref() {
            Some(title) if !title.trim().is_empty() => Cow::Owned(title.to_owned()),
            _ => Cow::Owned(self.spawn.program()),
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        self.resize(area.height, area.width);
        self.shared.dirty.store(false, Ordering::Release);
        let mut parser = self.shared.parser();
        if pane.focused {
            parser.callbacks_mut().bell = false;
        }
        let screen = parser.screen();
        for row in 0..area.height {
            for col in 0..area.width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let at = &mut buf[(area.x + col, area.y + row)];
                at.set_style(style(cell));
                let contents = cell.contents();
                at.set_symbol(if contents.is_empty() { " " } else { contents });
            }
        }
        self.cursor = None;
        if self.scrolling || self.offset > 0 {
            let mark = format!("[{}/{}]", self.offset, screen.scrollback_len());
            let width = u16::try_from(mark.len()).unwrap_or(area.width);
            if width < area.width {
                buf.set_string(
                    area.right() - width,
                    area.y,
                    mark,
                    Style::default().add_modifier(Modifier::REVERSED),
                );
            }
        } else if !screen.hide_cursor() {
            let (row, col) = screen.cursor_position();
            if row < area.height && col < area.width {
                self.cursor = Some(Position::new(area.x + col, area.y + row));
            }
        }
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: NAME.to_owned(),
            modes: vec![
                ModeMap::new(TERMINAL, "TERM"),
                ModeMap::new(SCROLL, "SCROLL")
                    .border(Border::Thick)
                    .counts()
                    .binds([
                        Bind::act("k", "up", "a line back"),
                        Bind::act("Up", "up", "a line back"),
                        Bind::act("j", "down", "a line on"),
                        Bind::act("Down", "down", "a line on"),
                        Bind::act("Ctrl+u", "half-up", "half a screen back"),
                        Bind::act("Ctrl+d", "half-down", "half a screen on"),
                        Bind::act("Ctrl+b", "page-up", "a screen back"),
                        Bind::act("PageUp", "page-up", "a screen back"),
                        Bind::act("Ctrl+f", "page-down", "a screen on"),
                        Bind::act("PageDown", "page-down", "a screen on"),
                        Bind::act("gg", "top", "the oldest line"),
                        Bind::act("G", "bottom", "the live screen"),
                        Bind::act("q", "exit", "back to the terminal"),
                        Bind::act("i", "exit", "back to the terminal"),
                        Bind::act("Escape", "exit", "back to the terminal"),
                    ]),
            ],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        let times = act.times();
        let screen = usize::from(self.size.0).max(1);
        match act.action.as_str() {
            "up" => self.scroll_to(self.offset.saturating_add(times)),
            "down" => self.scroll_to(self.offset.saturating_sub(times)),
            "half-up" => self.scroll_to(self.offset.saturating_add(self.half() * times)),
            "half-down" => self.scroll_to(self.offset.saturating_sub(self.half() * times)),
            "page-up" => self.scroll_to(self.offset.saturating_add(screen * times)),
            "page-down" => self.scroll_to(self.offset.saturating_sub(screen * times)),
            "top" => self.scroll_to(usize::MAX),
            "bottom" => self.scroll_to(0),
            "exit" => self.set_scrolling(false, pane),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn menu(&self) -> Vec<(String, Vec<ctm::MenuEntry>)> {
        crate::shell::session_menu()
    }

    fn raw_keys(&self) -> bool {
        !self.scrolling
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        let modes = Modes {
            application_cursor: self.shared.parser().screen().application_cursor(),
        };
        match keys::encode(&chord, modes) {
            Some(bytes) => {
                self.send(&bytes);
                Outcome::Handled
            }
            None => Outcome::Ignored,
        }
    }

    fn paste(&mut self, text: &str) {
        let bracketed = self.shared.parser().screen().bracketed_paste();
        let mut bytes = Vec::with_capacity(text.len() + 12);
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        // A terminal sends a pasted line's end as Return.
        bytes.extend(text.bytes().map(|b| if b == b'\n' { b'\r' } else { b }));
        if bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        self.send(&bytes);
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        if self.scrolling {
            return false;
        }
        let bytes = {
            let parser = self.shared.parser();
            let screen = parser.screen();
            keys::mouse(
                mouse,
                screen.mouse_protocol_mode(),
                screen.mouse_protocol_encoding(),
            )
        };
        match bytes {
            Some(bytes) => {
                self.send(&bytes);
                true
            }
            None => false,
        }
    }

    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        let alternate = self.shared.parser().screen().alternate_screen();
        if alternate && !self.scrolling {
            // A full-screen program (a pager, an editor) has no lines
            // above: the wheel is its arrows.
            let modes = Modes {
                application_cursor: self.shared.parser().screen().application_cursor(),
            };
            let arrow = Chord::plain(if down { ctm::Key::Down } else { ctm::Key::Up });
            if let Some(bytes) = keys::encode(&arrow, modes) {
                self.send(&bytes.repeat(lines));
            }
            return Outcome::Handled;
        }
        if down {
            self.scroll_to(self.offset.saturating_sub(lines));
            if self.offset == 0 && self.scrolling {
                self.set_scrolling(false, pane);
            }
        } else {
            if !self.scrolling {
                self.set_scrolling(true, pane);
            }
            self.scroll_to(self.offset.saturating_add(lines));
        }
        Outcome::Handled
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "scroll".to_owned(),
                "read back through the scrollback".to_owned(),
            ),
            (
                "send <text>".to_owned(),
                "type text into the program (\\n is Return)".to_owned(),
            ),
            (
                "key <keys>".to_owned(),
                "press keys in the program (Return, Ctrl+c, Up)".to_owned(),
            ),
            ("clear".to_owned(), "forget the scrollback".to_owned()),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        match word {
            "scroll" => self.set_scrolling(true, pane),
            "send" => self.send(&unescape(rest)),
            "key" => {
                let modes = Modes {
                    application_cursor: self.shared.parser().screen().application_cursor(),
                };
                let mut bytes = Vec::new();
                for word in rest.split_whitespace() {
                    let Some(sent) = word
                        .parse::<Chord>()
                        .ok()
                        .and_then(|chord| keys::encode(&chord, modes))
                    else {
                        pane.say(format!("no key {word}"));
                        return Outcome::Handled;
                    };
                    bytes.extend(sent);
                }
                self.send(&bytes);
            }
            "clear" => {
                self.scroll_to(0);
                self.shared.parser().screen_mut().clear_scrollback();
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn text(&self, scrollback: usize) -> Option<String> {
        Some(text_of(&mut self.shared.parser(), scrollback, self.offset))
    }

    fn focus_lost(&mut self) {
        // ctm has put the pane back in its first mode.
        self.scrolling = false;
        self.scroll_to(0);
    }

    fn cursor(&self) -> Option<Position> {
        self.cursor
    }

    fn badge(&self) -> Option<(String, bool)> {
        self.shared
            .parser()
            .callbacks()
            .bell
            .then(|| ("🔔".to_owned(), true))
    }

    fn stale(&self) -> bool {
        self.shared.dirty.load(Ordering::Acquire)
    }

    fn ended(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
    }

    fn min_size(&self) -> (u16, u16) {
        (2, 1)
    }

    /// What it runs, in the directory its program is in now (a shell
    /// that changed directory comes back there).
    fn save(&self) -> serde_json::Value {
        let mut spawn = self.spawn.clone();
        if let Some(cwd) = self
            .child
            .process_id()
            .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
        {
            spawn.cwd = Some(cwd);
        }
        spawn.to_saved()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser(rows: u16, cols: u16, scrollback: usize) -> vt100::Parser {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        vt100::Parser::new(size(rows), size(cols), scrollback)
    }

    #[test]
    fn the_scrollback_keeps_the_last_lines_in_order() {
        // Far more lines than the scrollback holds: its rows are recycled.
        let mut screen = parser(10, 20, 100);
        for n in 1..=5000 {
            screen.process(format!("{n}\r\n").as_bytes());
        }
        let text = text_of(&mut screen, usize::MAX, 0);
        let lines: Vec<&str> = text.lines().collect();
        let expected: Vec<String> = (4892..=5000).map(|n| n.to_string()).collect();
        assert_eq!(lines, expected);
        assert_eq!(screen.screen().scrollback(), 0, "the view is put back");
    }

    #[test]
    fn recycled_rows_come_back_blank_and_full_width() {
        let mut screen = parser(3, 10, 2);
        screen.process(b"\x1b[41mAAAAAAAAAA\x1b[0m\r\nb\r\nc\r\nd\r\ne\r\nf");
        let text = text_of(&mut screen, 10, 0);
        // Three rows on the screen, two kept above: "A…" fell off the end.
        assert_eq!(text, "b\nc\nd\ne\nf\n");
        let cell = screen.screen().cell(2, 9);
        assert!(
            cell.is_some_and(|cell| !cell.has_contents()),
            "a blank cell"
        );
        assert!(
            cell.is_some_and(|cell| cell.bgcolor() == vt100::Color::Default),
            "no colour kept from a recycled row"
        );
    }
}
