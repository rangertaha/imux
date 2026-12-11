//! The terminal pane: a program in a pseudo-terminal, its output read
//! into a vt100 screen that the pane draws.
//!
//! A thread reads the program's output into the screen and wakes the loop;
//! the pane draws the screen, hands the program every key but `$mod`'s in INPUT,
//! and closes when the program has ended. Its SCROLL mode, below VISUAL (`pane scroll`,
//! or the wheel) is copy mode: a cursor that reads back through what
//! scrolled off the top, searches it, and copies a selection to the
//! clipboard and the session's paste buffers.

use std::borrow::Cow;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ctm::{
    Act, Bind, Border, Chord, Component, Keymaps, ModeMap, Outcome, PaneCtx, PaneView, Pick,
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use crate::copy::{At, Lines, Pattern};
use crate::keys::{self, Modes};
use crate::shell::{Shell, TermEvent, unescape};

/// The component's name, as `open` names it.
pub(crate) const NAME: &str = "terminal";

/// How many lines a pane keeps of what scrolled off its top.
pub(crate) const SCROLLBACK: usize = 2000;

/// How often a pane asks where its program is, where that runs `lsof`.
const CWD_EVERY: std::time::Duration = std::time::Duration::from_secs(30);
/// How often the host a terminal's foreground program is on is asked
/// again: `:!` runs there, and the host asks for it often.
const HOST_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// The pane's modes: the first takes every key, the second is copy mode.
const TERMINAL: &str = "terminal";
const SCROLL: &str = "scroll";

/// What is said when there is no paste buffer, wherever one was asked for.
const NO_BUFFER: &str = "no paste buffer: copy something in VISUAL › SCROLL (y)";

/// A size as `[rows, columns]`, rows 1 to 1000, columns 2 to 1000.
pub(crate) const SIZE: &str = "[rows, columns], rows 1 to 1000, columns 2 to 1000";

/// A terminal's size, rows by columns, rows 1 to 1000 by
/// columns 2 to 1000: built only by
/// checking, from the wire (any request), a call's parameters or a saved
/// layout alike, so no pane is spawned at a size of nought (which
/// underflowed) or past what a screen can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "(u16, u16)", into = "(u16, u16)")]
pub(crate) struct PaneSize {
    rows: std::num::NonZeroU16,
    cols: std::num::NonZeroU16,
}

impl PaneSize {
    /// Its rows.
    pub(crate) const fn rows(self) -> std::num::NonZeroU16 {
        self.rows
    }

    /// Its columns.
    pub(crate) const fn cols(self) -> std::num::NonZeroU16 {
        self.cols
    }
}

/// The fewest columns a terminal has: a wide character needs two (the
/// parser fails on one in a single column), whatever the place it is
/// drawn in.
const LEAST_COLS: u16 = 2;

impl Default for PaneSize {
    /// 24 rows by 80 columns: a terminal's size before anything says.
    fn default() -> Self {
        Self {
            rows: std::num::NonZeroU16::new(24).unwrap_or(std::num::NonZeroU16::MIN),
            cols: std::num::NonZeroU16::new(80).unwrap_or(std::num::NonZeroU16::MIN),
        }
    }
}

impl TryFrom<(u16, u16)> for PaneSize {
    type Error = String;

    fn try_from((rows, cols): (u16, u16)) -> Result<Self, String> {
        let part = |n: u16, least: u16| {
            std::num::NonZeroU16::new(n)
                .filter(|n| (least..=1000).contains(&n.get()))
                .ok_or_else(|| format!("a size is {SIZE}, not [{rows}, {cols}]"))
        };
        Ok(Self {
            rows: part(rows, 1)?,
            cols: part(cols, LEAST_COLS)?,
        })
    }
}

impl From<PaneSize> for (u16, u16) {
    fn from(size: PaneSize) -> Self {
        (size.rows.get(), size.cols.get())
    }
}

/// The size `value` holds, as [`SIZE`] says, if it is one.
pub(crate) fn size_of(value: &serde_json::Value) -> Option<PaneSize> {
    serde_json::from_value(value.clone()).ok()
}

/// What a terminal pane runs, and where: kept with the layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches a pane opens with, as pane.open takes them"
)]
pub(crate) struct Spawn {
    /// The program and its arguments; the person's shell when empty.
    pub(crate) command: Vec<String>,
    /// The directory it starts in; imux's own when none.
    pub(crate) cwd: Option<PathBuf>,
    /// Added to its environment.
    pub(crate) env: Vec<(String, String)>,
    /// The pane stays when the program ends, showing how it ended,
    /// until a key closes it (tmux's remain-on-exit).
    pub(crate) hold: bool,
    /// The pane's name: its title, before any the program sets.
    pub(crate) name: Option<String>,
    /// Its stdout and stderr each a stream of their own (`stdout`,
    /// `stderr`), shown in the pane as well, stderr in red.
    pub(crate) split: bool,
    /// It waits to start until something is written to its `gate`
    /// stream: what reads its streams connects first.
    pub(crate) gate: bool,
    /// Its terminal does not echo what is written to it: input fed by a
    /// program, not typed by a person.
    pub(crate) no_echo: bool,
    /// Its terminal's size until it is first drawn (rows, columns): what
    /// it keeps in a session no client shows (a remote one's `run --tty`).
    pub(crate) size: Option<PaneSize>,
    /// The token of a file the session made for this pane
    /// ([`crate::shell::Shell::hold_scratch`]): the pane takes it and
    /// removes it when it goes. Never saved.
    pub(crate) owns: Option<u64>,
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
        let env = saved
            .get("env")
            .and_then(serde_json::Value::as_object)
            .map(|env| {
                env.iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let hold = saved
            .get("hold")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let name = saved
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let flag = |key: &str| {
            saved
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        Self {
            command,
            cwd,
            env,
            hold,
            name,
            split: flag("split"),
            gate: flag("gate"),
            no_echo: flag("no_echo"),
            size: saved.get("size").and_then(size_of),
            owns: saved.get("owns").and_then(serde_json::Value::as_u64),
        }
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
        if !self.env.is_empty() {
            let env: serde_json::Map<String, serde_json::Value> = self
                .env
                .iter()
                .map(|(key, value)| (key.clone(), value.clone().into()))
                .collect();
            saved.insert("env".to_owned(), env.into());
        }
        if self.hold {
            saved.insert("hold".to_owned(), true.into());
        }
        if let Some(name) = &self.name {
            saved.insert("name".to_owned(), name.clone().into());
        }
        if self.split {
            saved.insert("split".to_owned(), true.into());
        }
        if self.gate {
            saved.insert("gate".to_owned(), true.into());
        }
        if self.no_echo {
            saved.insert("no_echo".to_owned(), true.into());
        }
        if let Some(size) = self.size {
            let (rows, cols): (u16, u16) = size.into();
            saved.insert("size".to_owned(), serde_json::json!([rows, cols]));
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
    /// The title changed since the reader last looked: told as it
    /// happens, not found by keeping a copy to compare each read.
    titled: bool,
    /// How many times it rang.
    bells: u64,
    /// Bytes owed to the program: answers to its queries.
    replies: Vec<u8>,
    /// How many times the screen was made anew (a chunk it could not
    /// take): its lines' numbering starts again each time.
    resets: u64,
    /// What the program's escapes said since the reader last looked
    /// ([`crate::osc`]): a command started or ended, its folder, a
    /// notice, its progress; each with the token it was signed with
    /// and where the cursor was as it came ([`MarkedAt`]).
    oscs: Vec<(crate::osc::Osc, Option<String>, MarkedAt)>,
}

/// Where a shell's mark came: the main screen's cursor, its row counted
/// from the first line ever written ([`row_of`]), and its column; the
/// screen's top row then, counted so; its numbering (the parser's
/// resets, the screen's epoch); and whether the alternate screen was
/// shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MarkedAt {
    row: u64,
    col: u16,
    top: u64,
    numbering: (u64, u64),
    alternate: bool,
}

impl Events {
    /// The program's title is now `title`.
    fn retitle(&mut self, title: &str) {
        if self.title.as_deref() != Some(title) {
            self.title = Some(title.to_owned());
            self.titled = true;
        }
    }
}

impl vt100::Callbacks for Events {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.bells += 1;
    }

    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.retitle(&String::from_utf8_lossy(title));
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        // A title holding `;` (`make; make install`, a folder `a;b`) is
        // split as any escape is, so vt100 leaves it: put back whole, as
        // xterm takes it.
        if let [b"0" | b"2", title @ ..] = params
            && title.len() > 1
        {
            let title: Vec<_> = title
                .iter()
                .map(|part| String::from_utf8_lossy(part))
                .collect();
            self.retitle(&title.join(";"));
            return;
        }
        if let Some((osc, token)) = crate::osc::parse_signed(params) {
            let at = MarkedAt {
                row: row_of(screen),
                col: screen.main_cursor_position().1,
                top: screen.scrolled(),
                numbering: (self.resets, screen.epoch()),
                alternate: screen.alternate_screen(),
            };
            self.oscs.push((osc, token, at));
        }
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
                let (row, col) = screen.cursor_reported();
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

/// Where the last command's output is (`output_rows`): the row it began
/// on, then the row it ended before and, when it ended mid-row, that
/// row's column.
type OutputRows = (Option<u64>, Option<(u64, Option<u16>)>);

/// What the pane and its reader thread share.
struct Shared {
    /// The screen the program draws.
    parser: Mutex<vt100::Parser<Events>>,
    /// The lines of scrollback it keeps, as the config said when it
    /// opened.
    scrollback: usize,
    /// The screen changed since the pane last drew.
    dirty: AtomicBool,
    /// The program's output ended: it has exited.
    exited: AtomicBool,
    /// When it last wrote, in milliseconds since the Unix epoch.
    wrote: std::sync::atomic::AtomicU64,
    /// The bytes it wrote, for the metrics.
    bytes: std::sync::atomic::AtomicU64,
    /// The time its output took to parse, in nanoseconds.
    parse_ns: std::sync::atomic::AtomicU64,
    /// The program: waited for once its output ends.
    child: Mutex<Box<dyn Child + Send + Sync>>,
    /// How it ended: its exit code, once known.
    code: Mutex<Option<u32>>,
    /// A held pane was closed by a key after its program ended.
    closed: AtomicBool,
    /// The title the program last set, kept apart from the screen so
    /// that reading it never waits on the parser.
    title: Mutex<Option<String>>,
    /// The bell rang since the pane was last seen focused: kept apart
    /// from the screen too, read by every frame's badge.
    bell: AtomicBool,
    /// How many times what it runs failed: a command its shell said
    /// ended non-zero, or the program it was opened on (not a shell
    /// hooked to say so) exiting non-zero ([`ctm::Component::failures`]).
    failures: std::sync::atomic::AtomicU64,
    /// The pattern its output is watched for (`:/ ERROR`), read by its
    /// reader as lines end.
    watch: Mutex<Option<crate::copy::Pattern>>,
    /// How many lines it showed matching the watch
    /// ([`ctm::Component::matches`]).
    matches: std::sync::atomic::AtomicU64,
    /// When the command its shell said started began (OSC 133;C), until
    /// it ends.
    running_since: Mutex<Option<std::time::Instant>>,
    /// How many marks its shell wrote (OSC 133: a prompt, a command
    /// started or ended): a shell hooked to say how its commands end has
    /// written one once it ran one.
    marks: std::sync::atomic::AtomicU64,
    /// Whether imux gave its shell the hooks that say so (zsh, bash, fish
    /// with shell integration on): hooked before it ran anything.
    given_hooks: bool,
    /// The secret imux's hooks sign their marks with (133, 7), when it
    /// gave them: a mark not signed with it is a program's output
    /// (`cat` of a file, a remote's), never the shell's word.
    hook_token: Option<String>,
    /// The file the shell reads that secret from, removed once the shell
    /// has said something signed (it read it), or the pane ends.
    hook_file: Mutex<Option<crate::hooks::Secret>>,
    /// Whether its shell has said anything signed: hooked, as it was
    /// given (the person's files may have taken the hook out).
    signed_seen: AtomicBool,
    /// Whether the shell given the hooks is no longer the one saying
    /// things: it ran `exec`, or a mark came unsigned (a shell of its
    /// own, not imux's) while no signed one followed.
    hooks_lost: AtomicBool,
    /// Where the last command's output began (the row after its 133;C's,
    /// or its own when the mark came mid-line) and ended (the row of its
    /// 133;D, not with it; with it up to the mark's column when the
    /// output ended mid-line, a prompt drawn after it on the same row),
    /// counted as [`row_of`] counts.
    output_rows: Mutex<OutputRows>,
    /// Where its 133;C came: the numbering and screen its rows are in
    /// ([`MarkedAt`]), for its 133;D to see whether they still are.
    output_began: Mutex<((u64, u64), bool)>,
    /// How many are waiting for the screen's lock (a draw, a read)
    /// while the reader parses: it lets them have it between slices.
    waiting: std::sync::atomic::AtomicU64,
    /// How many commands its shell said ended (OSC 133;D), and the last
    /// one's exit code and time in milliseconds: what an agent waiting
    /// for a command reads.
    ended: std::sync::atomic::AtomicU64,
    last: Mutex<Option<(Option<u32>, Option<u64>)>>,
    /// Its progress, as it says (OSC 9;4).
    progress: Mutex<Option<ctm::Progress>>,
    /// The folder it says it is in (OSC 7): trusted over its process's,
    /// which a remote shell's is not.
    osc_cwd: Mutex<Option<PathBuf>>,
}

impl Shared {
    /// A pane's shared state, its screen `size` with `scrollback` lines
    /// kept, its program `child`, and its shell's hooks' secret and file
    /// when it was given them.
    fn new(
        size: PaneSize,
        scrollback: usize,
        child: Box<dyn portable_pty::Child + Send + Sync>,
        hooks: Option<(String, crate::hooks::Secret)>,
    ) -> Self {
        let (rows, cols) = (size.rows(), size.cols());
        let given_hooks = hooks.is_some();
        let (hook_token, hook_file) = hooks.unzip();
        Self {
            parser: Mutex::new(vt100::Parser::new_with_callbacks(
                rows,
                cols,
                scrollback,
                Events::default(),
            )),
            scrollback,
            dirty: AtomicBool::new(true),
            exited: AtomicBool::new(false),
            wrote: std::sync::atomic::AtomicU64::new(now_ms()),
            bytes: std::sync::atomic::AtomicU64::new(0),
            parse_ns: std::sync::atomic::AtomicU64::new(0),
            child: Mutex::new(child),
            code: Mutex::new(None),
            closed: AtomicBool::new(false),
            title: Mutex::new(None),
            bell: AtomicBool::new(false),
            failures: std::sync::atomic::AtomicU64::new(0),
            watch: Mutex::new(None),
            matches: std::sync::atomic::AtomicU64::new(0),
            running_since: Mutex::new(None),
            marks: std::sync::atomic::AtomicU64::new(0),
            given_hooks,
            hook_token,
            hook_file: Mutex::new(hook_file),
            signed_seen: AtomicBool::new(false),
            hooks_lost: AtomicBool::new(false),
            output_rows: Mutex::new((None, None)),
            output_began: Mutex::new(((0, 0), false)),
            waiting: std::sync::atomic::AtomicU64::new(0),
            ended: std::sync::atomic::AtomicU64::new(0),
            last: Mutex::new(None),
            progress: Mutex::new(None),
            osc_cwd: Mutex::new(None),
        }
    }

    fn parser(&self) -> MutexGuard<'_, vt100::Parser<Events>> {
        if let Ok(parser) = self.parser.try_lock() {
            return parser;
        }
        // Counted while waiting: the reader, between two slices of a
        // flood, lets the waiting have it first (a mutex let go and taken
        // again at once is most often taken again by the same thread).
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let parser = self.parser.lock().unwrap_or_else(PoisonError::into_inner);
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        parser
    }

    /// The reader's turn again, once those waiting for the screen have
    /// had it (or a few milliseconds passed).
    fn parser_after_others(&self) -> MutexGuard<'_, vt100::Parser<Events>> {
        let since = std::time::Instant::now();
        while self.waiting.load(Ordering::Acquire) > 0
            && since.elapsed() < std::time::Duration::from_millis(5)
        {
            std::thread::yield_now();
        }
        self.parser()
    }

    /// Whether its shell says how its commands end, as far as is known
    /// now: given the hooks, it said something signed and is still the
    /// one saying things; or not given them, it says so of its own.
    fn hooked(&self) -> bool {
        if self.given_hooks {
            self.signed_seen.load(Ordering::Acquire) && !self.hooks_lost.load(Ordering::Acquire)
        } else {
            self.marks.load(Ordering::Acquire) > 0
        }
    }
}

/// Where the program reads its input: the pane's keys, the screen's
/// answers and its `input` stream all write here.
type Writer = crate::streams::Writer;

/// Writes `bytes` to the program's input: whether it took them, for
/// each caller to decide what a refusal means (a program not reading,
/// one gone), never dropped unseen.
fn write_all(writer: &Writer, bytes: &[u8]) -> std::io::Result<()> {
    let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
    writer.write_all(bytes)?;
    writer.flush()
}

/// A terminal pane.
pub(crate) struct Terminal {
    /// Its number among the session's terminals: its streams'.
    id: u64,
    spawn: Spawn,
    shared: Arc<Shared>,
    writer: Writer,
    master: Box<dyn MasterPty + Send>,
    /// A file it owns (copy mode's scrollback, in `$EDITOR` here):
    /// removed when the pane goes, dropped after its program is killed.
    _scratch: Option<crate::shell::Scratch>,
    /// The program's process number.
    pid: Option<u32>,
    /// The screen's size, rows by columns, as last drawn.
    size: (u16, u16),
    /// Where the terminal's cursor is on the screen, as last drawn.
    cursor: Option<Position>,
    /// In SCROLL mode: reading back, keys not sent.
    scrolling: bool,
    /// How many lines back SCROLL mode reads.
    offset: usize,
    /// The screen's count of rows scrolled up, when last looked at:
    /// how far output has moved the lines since.
    scrolled: u64,
    /// The screen's numberings, when last looked at: its resets
    /// ([`Events::resets`]) and its epoch (scrollback cleared, `ESC c`).
    resets: (u64, u64),
    /// Copy mode's cursor, selection and search.
    copy: Copy,
    /// Where the mouse last went down in it, a cell of its inside (the
    /// gutter's too): a drag selects from there.
    press: Option<ratatui::layout::Position>,
    /// The line numbers' gutter's width, as last drawn: the mouse's
    /// cells are the pane's inside's, the screen's start right of it.
    gutter: u16,
    /// The program's directory as last asked, and when: asked at most
    /// every [`CWD_EVERY`] where asking runs a program.
    cwd: std::cell::RefCell<Option<(std::time::Instant, Option<PathBuf>)>>,
    /// The host its foreground program is on, as last asked, and when.
    host: std::cell::RefCell<Option<(std::time::Instant, Option<Remote>)>>,
    /// The session's side: its paste buffers.
    shell: Arc<Shell>,
}

/// The last search: what it looks for, which way, and whether its
/// matches are marked, in copy mode and out (nvim's `hlsearch`): from the
/// search until `nohl`.
#[derive(Debug, Clone)]
struct LastSearch {
    pattern: Pattern,
    backward: bool,
    marked: bool,
}

impl LastSearch {
    /// A search for `pattern`, going up when `backward`, its matches
    /// marked.
    const fn new(pattern: Pattern, backward: bool) -> Self {
        Self {
            pattern,
            backward,
            marked: true,
        }
    }

    /// What to mark: its pattern, while its matches are marked.
    fn marks(&self) -> Option<Pattern> {
        self.marked.then(|| self.pattern.clone())
    }
}

/// Copy mode's state.
#[derive(Debug, Default)]
struct Copy {
    /// The cursor.
    cursor: At,
    /// Where the selection began, while there is one.
    anchor: Option<At>,
    /// The selection takes whole lines.
    lines: bool,
    /// The last search.
    search: Option<LastSearch>,
    /// A search being typed: its text, and whether it goes up.
    typing: Option<(ctm::LineEdit, bool)>,
    /// Up and Down through the searches typed before, as every line
    /// typed in steps through its own.
    recall: ctm::Recall,
    /// The finder floated the pane to show a line: leaving copy mode
    /// puts it back in the tiling.
    float_back: bool,
    /// A line to go to, from the end up, at the next draw.
    reveal: Option<String>,
}

impl Terminal {
    /// Where its shell's last command's output was: `[from, to]`, or
    /// `[from, to, columns]` when its last row is the command's only up
    /// to a column; `to` null while it runs (`pane.read`'s `rows`).
    fn output_rows(&self) -> serde_json::Value {
        let (from, to) = *lock(&self.shared.output_rows);
        match to {
            Some((to, Some(col))) => serde_json::json!([from, to, col]),
            Some((to, None)) => serde_json::json!([from, to]),
            None => serde_json::json!([from, null]),
        }
    }

    /// Starts `spawn` in a new pseudo-terminal, `shell`'s environment
    /// added; its output wakes `shell`'s loop as it arrives.
    pub(crate) fn spawn(spawn: Spawn, shell: &Arc<Shell>) -> Result<Self, String> {
        // Its file is its own from here: removed if it fails to start.
        let scratch = spawn.owns.and_then(|token| shell.take_scratch(token));
        let size = spawn.size.unwrap_or_default();
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: size.rows().get(),
                cols: size.cols().get(),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| format!("no pseudo-terminal: {err}"))?;
        let id = shell.next_id();
        let mut command = command_for(&spawn)?;
        let (hook_token, hook_file) = environment(&mut command, &spawn, shell, id).unzip();
        let hooked = hook_token.is_some();
        let cwd = spawn.cwd.clone().or_else(|| std::env::current_dir().ok());
        if let Some(cwd) = &cwd {
            command.cwd(cwd);
        }
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| format!("the terminal's output: {err}"))?;
        let writer: Writer = Arc::new(Mutex::new(Box::new(crate::streams::Queued::new(
            pair.master
                .take_writer()
                .map_err(|err| format!("the terminal's input: {err}"))?,
            format!("imux input {id}"),
        ))));
        // Its streams exist before its program does: a program that
        // connects to them at once (a gated task) finds them.
        shell.streams.add_terminal(id, Arc::clone(&writer));
        let child = pair.slave.spawn_command(command).map_err(|err| {
            shell.streams.remove_terminal(id);
            format!("{}: {err}", spawn.program())
        })?;
        let pid = child.process_id();
        // The program holds the other end now: its output ends when it
        // (and whatever it started on the terminal) has gone.
        drop(pair.slave);
        let scrollback = shell.scrollback.load(Ordering::Relaxed);
        let shared = Arc::new(Shared::new(
            size,
            scrollback,
            child,
            hook_token.zip(hook_file),
        ));
        read_output(
            Reader {
                id,
                program: spawn.program(),
                counts_exit: !hooked && !spawn.command.is_empty(),
                shared: Arc::clone(&shared),
                writer: Arc::clone(&writer),
                shell: Arc::clone(shell),
            },
            reader,
        );
        Ok(Self {
            id,
            spawn: Spawn { cwd, ..spawn },
            shared,
            writer,
            master: pair.master,
            pid,
            size: size.into(),
            cursor: None,
            scrolling: false,
            offset: 0,
            scrolled: 0,
            resets: (0, 0),
            copy: Copy::default(),
            press: None,
            gutter: 0,
            cwd: std::cell::RefCell::new(None),
            host: std::cell::RefCell::new(None),
            shell: Arc::clone(shell),
            _scratch: scratch,
        })
    }

    /// How wide the line numbers' gutter is: room for the most lines a
    /// screen of `rows` and its scrollback hold, and a space, so it never
    /// widens (resizing the program) as the scrollback fills.
    fn gutter_width(&self, rows: u16) -> u16 {
        let most = self.shared.scrollback.saturating_add(usize::from(rows));
        u16::try_from(most.to_string().len().max(3) + 1).unwrap_or(u16::MAX)
    }

    /// Numbers the lines the view shows in `gutter`, as nvim's `number`
    /// with `relativenumber`: the cursor's line `on` by its number from
    /// the scrollback's `first` line, every other by how far it is from
    /// it, for a count (`12k` in copy mode).
    fn draw_numbers(&self, gutter: Rect, first: isize, on: isize, buf: &mut Buffer) {
        let top = -self.offset_signed();
        let wide = usize::from(gutter.width.saturating_sub(1));
        let faint = Style::default().fg(Color::DarkGray);
        let here = Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD);
        for row in 0..gutter.height {
            let line = top + isize::from(row.cast_signed());
            let (text, style) = match number(line, on, first, wide) {
                (text, true) => (text, here),
                (text, false) => (text, faint),
            };
            buf.set_stringn(
                gutter.x,
                gutter.y + row,
                text,
                usize::from(gutter.width),
                style,
            );
        }
    }

    /// Sizes the screen and the program's terminal to `rows` by `cols`.
    fn resize(&mut self, rows: u16, cols: u16) {
        if rows == 0 || cols == 0 || (rows, cols) == self.size {
            return;
        }
        self.size = (rows, cols);
        // The screen first, and held while the program is told: what it
        // draws for the new size is never read at the old one.
        let mut parser = self.shared.parser();
        let before = parser.screen().scrolled();
        parser.set_size(
            std::num::NonZeroU16::MIN.saturating_add(rows - 1),
            std::num::NonZeroU16::MIN.saturating_add(cols.max(LEAST_COLS) - 1),
        );
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        let after = parser.screen().scrolled();
        drop(parser);
        // Reading back: the screen went to its live end as any terminal's
        // does when resized; the view back on the lines it showed, the
        // cursor and selection on theirs (renumbered by `sync`), in view.
        if self.scrolling {
            #[allow(clippy::cast_possible_wrap, reason = "a count's change, either way")]
            let moved = after.wrapping_sub(before) as i64;
            let offset = i64::try_from(self.offset)
                .unwrap_or(i64::MAX)
                .saturating_add(moved)
                .max(0);
            // Renumbered first: `scroll_to` takes the count as read, and
            // after it `sync` would see nothing moved.
            self.sync();
            self.scroll_to(usize::try_from(offset).unwrap_or(usize::MAX));
            self.move_to(self.copy.cursor);
        }
    }

    /// Writes `bytes` to the program, back at the live screen.
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.offset > 0 {
            self.offset = 0;
            self.shared.parser().screen_mut().set_scrollback(0);
        }
        write_all(&self.writer, bytes)
    }

    /// Typed into the pane by a command (`send`, `key`: a person's or a
    /// caller's): copy mode left first, as tmux does (typing moves the
    /// view to the live screen, which copy mode's lines would not
    /// follow), and a refusal said.
    fn typed(&mut self, bytes: &[u8], pane: &mut PaneCtx<'_>) {
        if self.scrolling {
            self.set_scrolling(false, pane);
        }
        if let Err(err) = self.send(bytes) {
            pane.fail(format!("not typed: {err}"));
        }
    }

    /// Into SCROLL mode, the cursor where the terminal's is, or out of
    /// it, back at the live screen.
    fn set_scrolling(&mut self, on: bool, pane: &mut PaneCtx<'_>) {
        if on && !self.scrolling {
            let ((row, col), scrolled) = {
                let parser = self.shared.parser();
                (shown_cursor(parser.screen()), parser.screen().scrolled())
            };
            // Lines move from here on: what scrolled before is no move.
            self.scrolled = scrolled;
            self.copy = Copy {
                cursor: At {
                    line: isize::from(row.cast_signed()) - self.offset_signed(),
                    col,
                },
                search: self.copy.search.take(),
                ..Copy::default()
            };
        }
        self.scrolling = on;
        pane.set_mode(if on { SCROLL } else { TERMINAL });
        if !on {
            self.copy.anchor = None;
            self.copy.typing = None;
            self.scroll_to(0);
        }
    }

    /// The view's offset, as a line number's.
    fn offset_signed(&self) -> isize {
        isize::try_from(self.offset).unwrap_or(isize::MAX)
    }

    /// The line and column under `cell`, a cell of the pane's inside, in
    /// the view as it is.
    fn at_cell(&self, cell: ratatui::layout::Position) -> At {
        At {
            line: self.view().0 + isize::from(cell.y.cast_signed()),
            col: cell.x.saturating_sub(self.gutter),
        }
    }

    /// The mouse picks: a drag selects from where it went down to here,
    /// into SCROLL mode (VISUAL › SCROLL) if not there, where `y` copies
    /// and `p` pastes as from the keys; a Shift+click takes the selection
    /// from its start (the cursor, without one) to here.
    fn mouse_select(&mut self, cell: ratatui::layout::Position, how: Pick, pane: &mut PaneCtx<'_>) {
        let from = match how {
            Pick::Drag => self.press.unwrap_or(cell),
            Pick::Extend | Pick::Toggle => cell,
        };
        if !self.scrolling {
            if how != Pick::Drag {
                return;
            }
            self.set_scrolling(true, pane);
        }
        self.select_cells(from, cell, how);
    }

    /// In SCROLL mode, the selection from `from` (a drag's press), else
    /// from the selection's start or the cursor, to `cell`.
    fn select_cells(
        &mut self,
        from: ratatui::layout::Position,
        cell: ratatui::layout::Position,
        how: Pick,
    ) {
        self.sync();
        if self.copy.anchor.is_none() {
            self.copy.lines = false;
            self.copy.anchor = Some(match how {
                Pick::Drag => self.at_cell(from),
                Pick::Extend | Pick::Toggle => self.copy.cursor,
            });
        }
        self.move_to(self.at_cell(cell));
        self.shared.dirty.store(true, Ordering::Relaxed);
    }

    /// Catches up with output that arrived while reading back: the view
    /// stayed on the same lines, which are numbered further back now.
    /// How far is the screen's count of rows scrolled up, not its offset:
    /// a full scrollback lets its oldest line go and keeps the offset,
    /// though the lines under the view moved.
    fn sync(&mut self) {
        let (first, last) = self.follow_lines();
        // Whatever moved them, places stay on lines there are.
        let keep = |line: isize| line.clamp(first, last.max(first));
        let at = self.copy.cursor;
        self.put_cursor(At {
            line: keep(at.line),
            ..at
        });
        if let Some(anchor) = &mut self.copy.anchor {
            anchor.line = keep(anchor.line);
        }
    }

    /// [`Self::sync`]'s following of the lines: the first and last line
    /// there are now.
    fn follow_lines(&mut self) -> (isize, isize) {
        let (now, scrolled, (first, last), resets) = {
            let mut parser = self.shared.parser();
            let reset = parser.callbacks().resets;
            let screen = parser.screen();
            let (now, scrolled) = (screen.scrollback(), screen.scrolled());
            let resets = (reset, screen.epoch());
            let lines = Lines::new(&mut parser);
            (now, scrolled, (lines.first(), lines.last()), resets)
        };
        // The screen made anew (a parser fault, the scrollback cleared,
        // `ESC c`): its numbering started again, so places
        // kept in the old one mean nothing in it. The selection is
        // dropped and the cursor put on the screen, never moved by a
        // count compared across the two numberings.
        if resets != self.resets {
            self.resets = resets;
            self.scrolled = scrolled;
            self.offset = now;
            self.copy.anchor = None;
            return (first, last);
        }
        // Up by the rows pushed, down by the rows a taller screen pulled
        // back out of the scrollback.
        #[allow(clippy::cast_possible_wrap, reason = "a count's change, either way")]
        let moved = scrolled.wrapping_sub(self.scrolled) as i64;
        self.scrolled = scrolled;
        self.offset = now;
        if !self.scrolling || moved == 0 {
            return (first, last);
        }
        // Copy mode's places follow their lines, wherever the view is:
        // the lines moved up, so their numbers did (or down).
        let lines = isize::try_from(moved).unwrap_or(isize::MAX);
        let back = |line: isize| line.saturating_sub(lines).max(first);
        let at = self.copy.cursor;
        self.put_cursor(At {
            line: back(at.line),
            ..at
        });
        if let Some(anchor) = &mut self.copy.anchor {
            anchor.line = back(anchor.line);
        }
        // And so does the view: reading at the live screen, it stays on
        // the lines it showed, as it does scrolled back (where the
        // screen moves its offset itself).
        if now == 0 && moved > 0 {
            self.scroll_to(usize::try_from(moved).unwrap_or(usize::MAX));
        }
        (first, last)
    }

    /// `o`: the selection's ends swapped, the cursor at the other; with
    /// no selection, nothing (as tmux), never one started.
    fn swap_ends(&mut self) {
        if let Some(anchor) = self.copy.anchor {
            self.copy.anchor = Some(self.copy.cursor);
            self.move_to(anchor);
            self.shared.dirty.store(true, Ordering::Relaxed);
        }
    }

    /// The lines the view shows: its first and last.
    fn view(&self) -> (isize, isize) {
        let top = -self.offset_signed();
        (top, top + isize::from(self.size.0.cast_signed()) - 1)
    }

    /// Moves the cursor to `at`, kept to the lines there are, the view
    /// following it.
    fn move_to(&mut self, at: At) {
        let (first, last) = {
            let mut parser = self.shared.parser();
            let lines = Lines::new(&mut parser);
            (lines.first(), lines.last())
        };
        let line = at.line.clamp(first, last);
        self.put_cursor(At {
            line,
            col: at.col.min(self.size.1.saturating_sub(1)),
        });
        let (top, bottom) = self.view();
        if line < top {
            self.scroll_to(usize::try_from(-line).unwrap_or(0));
        } else if line > bottom {
            let back = isize::from(self.size.0.cast_signed()) - 1 - line;
            self.scroll_to(usize::try_from(back).unwrap_or(0));
        }
        self.shared.dirty.store(true, Ordering::Relaxed);
    }

    /// Puts copy mode's cursor at `at`, never on a wide character's
    /// right half: the one way the cursor is set, whatever moved it (a
    /// motion, the view scrolled, the lines following the screen).
    fn put_cursor(&mut self, at: At) {
        let col = self.line(at.line).char_start(at.col);
        self.copy.cursor = At { line: at.line, col };
    }

    /// Scrolls the view to `offset`, the cursor kept on its row.
    fn scroll_view(&mut self, offset: usize) {
        let was = self.offset_signed();
        self.scroll_to(offset);
        let at = self.copy.cursor;
        self.put_cursor(At {
            line: at.line - (self.offset_signed() - was),
            ..at
        });
    }

    /// Line `line`, read from the screen.
    fn line(&self, line: isize) -> crate::copy::Line {
        Lines::new(&mut self.shared.parser()).line(line)
    }

    /// Copies the selection (the cursor's line when there is none) and
    /// leaves copy mode: to the clipboard and a new paste buffer.
    fn copy(&mut self, whole_line: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let cursor = self.copy.cursor;
        let (anchor, lines) = match self.copy.anchor {
            Some(anchor) if !whole_line => (anchor, self.copy.lines),
            _ => (cursor, true),
        };
        let text = Lines::new(&mut self.shared.parser()).between(anchor, cursor, lines);
        self.set_scrolling(false, pane);
        if text.is_empty() {
            return Outcome::Handled;
        }
        pane.say(format!("copied {} characters", text.chars().count()));
        self.shell.keep(text.clone());
        Outcome::Copy(text)
    }

    /// The selection (the line, with none) copied, and kept in the input
    /// history as a snippet, its lines and all, for `:input` to paste.
    fn keep_snippet(&mut self, pane: &mut PaneCtx<'_>) -> Outcome {
        let cursor = self.copy.cursor;
        let (anchor, lines) = self
            .copy
            .anchor
            .map_or((cursor, true), |anchor| (anchor, self.copy.lines));
        let text = Lines::new(&mut self.shared.parser()).between(anchor, cursor, lines);
        self.set_scrolling(false, pane);
        let kept = self.shell.typed().snippet(Some(self.id), &text, now_ms());
        match kept {
            Some(_) => {
                let lines = text.lines().count();
                pane.say(if lines > 1 {
                    format!("kept a snippet of {lines} lines: :input finds it")
                } else {
                    "kept a snippet: :input finds it".to_owned()
                });
                self.shell.keep(text.clone());
                Outcome::Copy(text)
            }
            None if text.trim().is_empty() => Outcome::Handled,
            None => {
                pane.say("not kept: the input history is off (input-history on)");
                Outcome::Handled
            }
        }
    }

    /// Goes to the next match of the last search (the other way when
    /// `reverse`): whether there was one.
    fn search_next(&mut self, reverse: bool, pane: &mut PaneCtx<'_>) -> bool {
        let Some(last) = &mut self.copy.search else {
            pane.say("no search yet: / or ?");
            return false;
        };
        last.marked = true;
        let (pattern, backward) = (last.pattern.clone(), last.backward != reverse);
        let found =
            Lines::new(&mut self.shared.parser()).search(&pattern, self.copy.cursor, backward);
        match found {
            Some(at) => self.move_to(at),
            None => pane.say(format!("not found: {}", pattern.text())),
        }
        found.is_some()
    }

    /// Goes to the newest line holding `text`, as the search for it.
    fn go_to_last(&mut self, text: &str) {
        let last = Lines::new(&mut self.shared.parser()).last();
        let from = At {
            line: last,
            col: u16::MAX,
        };
        let head = first_row(text, self.size.1);
        let Some(pattern) = Pattern::row(head, head.len() == text.len()) else {
            return;
        };
        self.copy.search = Some(LastSearch::new(pattern.clone(), true));
        let found = Lines::new(&mut self.shared.parser()).search(&pattern, from, true);
        if let Some(at) = found {
            self.move_to(at);
            // The line in the middle of the view, where there is room.
            let half = isize::from(self.size.0.cast_signed()) / 2;
            self.scroll_to(usize::try_from(half - at.line).unwrap_or(0));
        }
    }

    /// The search `text` typed at a `/` (or `?`: `backward`) asks for;
    /// nothing typed, the last pattern again, in this prompt's way (`?`
    /// Enter after `/foo` goes up), as vim's.
    fn searched_for(&self, text: &str, backward: bool) -> Option<LastSearch> {
        let pattern = Pattern::typed(text)
            .or_else(|| self.copy.search.as_ref().map(|last| last.pattern.clone()))?;
        Some(LastSearch::new(pattern, backward))
    }

    /// Takes a key typed into a search: Return searches, Escape gives up.
    fn type_search(&mut self, chord: &Chord, pane: &mut PaneCtx<'_>) {
        let Some((text, backward)) = &mut self.copy.typing else {
            return;
        };
        self.shared.dirty.store(true, Ordering::Relaxed);
        match chord.key {
            ctm::Key::Up | ctm::Key::Down if !chord.alt && !chord.modifier => {
                let history = self.shell.searches();
                self.copy
                    .recall
                    .step(text, chord.key == ctm::Key::Up, &history);
                return;
            }
            ctm::Key::Enter => {
                let (text, backward) = (text.text().to_owned(), *backward);
                self.shell.searched(&text);
                self.copy.recall.reset();
                self.copy.typing = None;
                if let Some(search) = self.searched_for(&text, backward) {
                    self.copy.search = Some(search);
                }
                self.search_next(false, pane);
            }
            ctm::Key::Esc => self.copy.typing = None,
            // Ctrl+c leaves as Esc, as in every line typed in.
            ctm::Key::Char('c') if chord.ctrl => self.copy.typing = None,
            // Backspace with nothing typed gives up, as vim's does.
            _ if chord.erases() && text.is_empty() => self.copy.typing = None,
            _ => {
                // Typed on: a step back starts from what is typed now.
                if text.key(*chord) {
                    self.copy.recall.reset();
                }
            }
        }
        if self.copy.typing.is_none() {
            self.copy.recall.reset();
        }
    }

    /// Paste buffer `n` (0 the newest), typed into the program.
    fn paste_buffer(&mut self, n: usize, pane: &mut PaneCtx<'_>) {
        match self.shell.buffer(n) {
            Some(text) => Component::paste(self, &text, pane),
            None => pane.fail(if n == 0 {
                NO_BUFFER.to_owned()
            } else {
                format!("no paste buffer {n}")
            }),
        }
    }

    /// Marks the lines the view shows from line `top` that hold a match of
    /// `pattern`: the whole line tinted, each match in yellow, as nvim's
    /// `hlsearch` marks them.
    fn paint_matches(&self, pattern: &Pattern, top: isize, area: Rect, buf: &mut Buffer) {
        let tinted = Style::default().bg(Color::Rgb(58, 52, 18));
        let found = Style::default().fg(Color::Black).bg(Color::Yellow);
        let mut parser = self.shared.parser();
        let mut lines = Lines::new(&mut parser);
        for row in 0..area.height {
            let n = top + isize::from(row.cast_signed());
            let matches = lines.line(n).matches(pattern);
            if matches.is_empty() {
                continue;
            }
            buf.set_style(Rect::new(area.x, area.y + row, area.width, 1), tinted);
            for (col, width) in matches {
                for c in col..col.saturating_add(width).min(area.width) {
                    buf[(area.x + c, area.y + row)].set_style(found);
                }
            }
        }
    }

    /// Draws copy mode over the screen: the search's matches, the
    /// selection, the search being typed, and the cursor.
    fn render_copy(&mut self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let (top, _) = self.view();
        // The search being typed marks its matches as it is typed; else
        // the last one's, while they are on.
        let pattern = match &self.copy.typing {
            Some((text, _)) => Pattern::typed(text.text()),
            None => self.copy.search.as_ref().and_then(LastSearch::marks),
        };
        if let Some(pattern) = &pattern {
            self.paint_matches(pattern, top, area, buf);
        }
        let cursor = self.copy.cursor;
        let selection = self.copy.anchor.map(|anchor| {
            if anchor <= cursor {
                (anchor, cursor)
            } else {
                (cursor, anchor)
            }
        });
        let picked = Style::default().fg(Color::Black).bg(Color::LightBlue);
        let last = area.width - 1;
        for row in 0..area.height {
            let n = top + isize::from(row.cast_signed());
            if let Some((start, end)) = selection
                && (start.line..=end.line).contains(&n)
            {
                let (first, to) = if self.copy.lines {
                    (0, last)
                } else {
                    (
                        if n == start.line { start.col } else { 0 },
                        if n == end.line { end.col } else { last },
                    )
                };
                for c in first..=to.min(last) {
                    buf[(area.x + c, area.y + row)].set_style(picked);
                }
            }
        }
        if let Some((text, backward)) = &self.copy.typing {
            let (typed, at) = ctm::text::shown(text, usize::from(area.width).saturating_sub(1));
            let prompt = format!("{}{typed}", if *backward { '?' } else { '/' });
            let y = area.bottom() - 1;
            let style = Style::default().add_modifier(Modifier::REVERSED);
            for c in 0..area.width {
                buf[(area.x + c, y)].set_symbol(" ").set_style(style);
            }
            buf.set_stringn(area.x, y, &prompt, usize::from(area.width), style);
            let at = u16::try_from(at + 1).unwrap_or(last);
            self.cursor = Some(Position::new(area.x + at.min(last), y));
        } else if let Ok(row) = u16::try_from(cursor.line - top)
            && row < area.height
        {
            self.cursor = Some(Position::new(area.x + cursor.col.min(last), area.y + row));
        }
    }

    /// Copy mode's motions: whether `act` is one.
    fn motion(&mut self, act: &Act) -> bool {
        let times = act.times();
        let n = isize::try_from(times).unwrap_or(isize::MAX);
        let screen = usize::from(self.size.0).max(1);
        let at = self.copy.cursor;
        let (top, bottom) = self.view();
        let col = |col: u16| At { col, ..at };
        match act.action.as_str() {
            "up" => self.move_to(At {
                line: at.line.saturating_sub(n),
                ..at
            }),
            "down" => self.move_to(At {
                line: at.line.saturating_add(n),
                ..at
            }),
            // A character a step, a wide one's two halves one.
            "left" | "right" => {
                let line = self.line(at.line);
                let mut here = at.col;
                for _ in 0..times.min(usize::from(self.size.1)) {
                    here = if act.action == "left" {
                        line.char_before(here)
                    } else {
                        line.char_after(here)
                    };
                }
                self.move_to(col(here));
            }
            "word" | "word-back" | "word-end" => {
                let mut here = at;
                {
                    let mut parser = self.shared.parser();
                    let mut lines = Lines::new(&mut parser);
                    for _ in 0..times.min(10_000) {
                        here =
                            lines.word(here, act.action == "word-back", act.action == "word-end");
                    }
                }
                self.move_to(here);
            }
            "line-start" => self.move_to(col(0)),
            "line-first" => self.move_to(col(self.line(at.line).first_col())),
            "line-end" => self.move_to(col(self.line(at.line).last_col())),
            "view-top" => self.move_to(At { line: top, col: 0 }),
            "view-middle" => self.move_to(At {
                line: isize::midpoint(top, bottom),
                col: 0,
            }),
            "view-bottom" => self.move_to(At {
                line: bottom,
                col: 0,
            }),
            "scroll-up" => self.scroll_view(self.offset.saturating_add(times)),
            "scroll-down" => self.scroll_view(self.offset.saturating_sub(times)),
            "half-up" => self.scroll_view(self.offset.saturating_add(self.half() * times)),
            "half-down" => self.scroll_view(self.offset.saturating_sub(self.half() * times)),
            "page-up" => self.scroll_view(self.offset.saturating_add(screen * times)),
            "page-down" => self.scroll_view(self.offset.saturating_sub(screen * times)),
            "top" => self.move_to(At {
                line: isize::MIN,
                col: 0,
            }),
            "bottom" => {
                // The last line with something on it.
                let mut parser = self.shared.parser();
                let mut lines = Lines::new(&mut parser);
                let mut line = lines.last();
                while line > 0 && lines.line(line).slice(0..=u16::MAX).is_empty() {
                    line -= 1;
                }
                drop(lines);
                drop(parser);
                self.move_to(At { line, col: 0 });
            }
            _ => return false,
        }
        true
    }

    /// The remote shell the foreground program is, read at most every
    /// `HOST_EVERY`.
    fn remote_now(&self) -> Option<Remote> {
        let mut kept = self.host.borrow_mut();
        if let Some((at, remote)) = &*kept
            && at.elapsed() < HOST_EVERY
        {
            return remote.clone();
        }
        let remote = self.foreground_remote();
        *kept = Some((std::time::Instant::now(), remote.clone()));
        remote
    }

    /// The remote shell the foreground program is (`ssh web1`, `mosh
    /// web1`), when it is one.
    fn foreground_remote(&self) -> Option<Remote> {
        #[cfg(unix)]
        {
            let leader = self
                .master
                .process_group_leader()
                .and_then(|leader| u32::try_from(leader).ok())
                .filter(|leader| Some(*leader) != self.pid)?;
            remote_of(&args_of(leader)?)
        }
        #[cfg(not(unix))]
        None
    }

    /// The directory the program is in now, as the system tells.
    fn program_cwd(&self) -> Option<PathBuf> {
        let pid = self.pid?;
        if cfg!(target_os = "linux") {
            return crate::shell::cwd_of(pid);
        }
        let mut kept = self.cwd.borrow_mut();
        match &*kept {
            Some((at, cwd)) if at.elapsed() < CWD_EVERY => cwd.clone(),
            _ => {
                let cwd = crate::shell::cwd_of(pid);
                *kept = Some((std::time::Instant::now(), cwd.clone()));
                cwd
            }
        }
    }

    /// The whole scrollback and screen, in the editor (the config's
    /// `editor`, `$VISUAL`, `$EDITOR`) in a pane of its own.
    fn edit(&self) -> Outcome {
        let text = text_of(&mut self.shared.parser(), usize::MAX);
        let path = std::env::temp_dir().join(format!(
            "imux-{}-{}.txt",
            std::process::id(),
            self.shell.next_id()
        ));
        // The scrollback may hold anything typed or shown: its owner's
        // alone, in the shared temp folder, and owned (removed when
        // dropped) from the moment it is made, so no way out leaves it.
        let Ok(mut file) = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::New)
        else {
            return Outcome::Handled;
        };
        let scratch = crate::shell::Scratch::made(path.clone());
        if std::io::Write::write_all(&mut file, text.as_bytes()).is_err() {
            return Outcome::Handled;
        }
        let editor = self.shell.editor();
        // The file is the editor's pane's: removed when that pane goes,
        // however it goes (its editor quit, the pane closed, the session
        // ended), never left to a line its program may not reach.
        let shown = path.display().to_string();
        let owns = self.shell.hold_scratch(scratch);
        let command = if cfg!(windows) {
            crate::shell::script(&format!("{editor} \"{shown}\""))
        } else {
            let mut command = crate::shell::script(&format!("{editor} \"$1\""));
            command.extend(["sh".to_owned(), shown]);
            command
        };
        // Named as the note's editor is; typed into, as it is.
        let name = format!("scrollback · {}", self.title());
        Outcome::Open {
            component: NAME.to_owned(),
            saved: serde_json::json!({ "command": command, "owns": owns, "name": name }),
            typed: true,
        }
    }

    /// Reads `offset` lines back, as far as there are.
    fn scroll_to(&mut self, offset: usize) {
        let mut parser = self.shared.parser();
        parser.screen_mut().set_scrollback(offset);
        self.offset = parser.screen().scrollback();
        self.scrolled = parser.screen().scrolled();
        self.shared.dirty.store(true, Ordering::Relaxed);
    }

    /// Whether its program's output has ended.
    pub(crate) fn exited(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
    }

    /// When its program last wrote, if it has written at all.
    pub(crate) fn last_output_ms(&self) -> Option<u64> {
        (self.shared.bytes.load(Ordering::Relaxed) > 0)
            .then(|| self.shared.wrote.load(Ordering::Relaxed))
    }

    /// Half the screen's height, at least a line.
    fn half(&self) -> usize {
        usize::from(self.size.0 / 2).max(1)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // A closed pane ends its program, as closing a terminal would.
        {
            let mut child = self
                .shared
                .child
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            // Its own status says whether it is gone: its output ending
            // (`exited`) is not its end (a program may close its output
            // and run on).
            // Its group hung up, as a terminal closing does: what it
            // started in the background ends too, not only its own pid.
            if let Some(leader) = self.pid {
                imux_kernel::process::hang_up_group(leader);
            }
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.try_wait();
            }
        }
        self.shell.streams.remove_terminal(self.id);
    }
}

/// What a pane's reader thread holds.
struct Reader {
    id: u64,
    program: String,
    /// Whether its program's own exit is a failure to count: not a
    /// shell hooked to say each command's (its exit is the last's).
    counts_exit: bool,
    shared: Arc<Shared>,
    writer: Writer,
    shell: Arc<Shell>,
}

/// Reads the program's output into the screen on a thread of its own,
/// answering its queries, telling the scripts of watched lines, and
/// waking the loop, until it ends.
fn read_output(reading: Reader, mut reader: Box<dyn Read + Send>) {
    std::thread::spawn(move || {
        // Its terminal read to the end: a signal's interruption read
        // again, never the end of a pane's output.
        // Its error is how a terminal ends (EIO once its program goes):
        // not worth telling. A panic here is caught, so that how the
        // pane ended is told below whatever happened while it ran.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            read_chunks(&reading, &mut reader);
        }));
        pane_ended(reading);
    });
}

/// A fault in the terminal parser (any program's output might find
/// one) costs the pane its screen, never its life: the pane goes on
/// reading, on a blank screen of the same size.
fn process_guarded(parser: &mut vt100::Parser<Events>, chunk: &[u8], scrollback: usize) {
    let processed =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| parser.process(chunk)));
    if processed.is_err() {
        let (rows, cols) = parser.screen().size();
        let mut events = std::mem::take(parser.callbacks_mut());
        events.resets += 1;
        *parser = vt100::Parser::new_with_callbacks(rows, cols, scrollback, events);
    }
}

/// Where `screen`'s cursor is shown: in the last column while a write
/// there waits to wrap (the parser keeps it one past), as xterm shows it.
fn shown_cursor(screen: &vt100::Screen) -> (u16, u16) {
    let (row, col) = screen.cursor_position();
    let (_, cols) = screen.size();
    (row, col.min(cols.get() - 1))
}

/// How much of a chunk is parsed under one hold of the pane's lock.
const PARSE_SLICE: usize = 4 * 1024;

/// The program's output, read into the screen chunk by chunk until it
/// ends.
fn read_chunks(reading: &Reader, reader: &mut Box<dyn Read + Send>) {
    // The line unended at the last read, for the watched patterns.
    let mut partial = imux_kernel::plain::Plain::default();
    // And for the watch (`:/ ERROR`).
    let mut watched = imux_kernel::plain::Plain::default();
    let _ = imux_kernel::read::each_chunk(reader, 64 * 1024, |chunk| {
        let n = chunk.len();
        let (replies, title, rang, oscs) = {
            // Parsed a slice at a time, the lock let go between them: the
            // screen is drawn, and keys reach the pane, while a heavy
            // chunk is parsed.
            let mut slices = chunk.chunks(PARSE_SLICE).peekable();
            let mut parser = reading.shared.parser();
            let bells = parser.callbacks().bells;
            let parsing = std::time::Instant::now();
            let span = ctm::trace::span_with("imux.term.parse", || {
                format!("{} ({n} bytes)", reading.program)
            });
            while let Some(slice) = slices.next() {
                process_guarded(&mut parser, slice, reading.shared.scrollback);
                if slices.peek().is_some() {
                    drop(parser);
                    parser = reading.shared.parser_after_others();
                }
            }
            drop(span);
            let took = u64::try_from(parsing.elapsed().as_nanos()).unwrap_or(u64::MAX);
            reading.shared.parse_ns.fetch_add(took, Ordering::Relaxed);
            reading.shared.bytes.fetch_add(n as u64, Ordering::Relaxed);
            let events = parser.callbacks_mut();
            let changed = std::mem::take(&mut events.titled)
                .then(|| events.title.clone())
                .flatten();
            (
                std::mem::take(&mut events.replies),
                changed,
                events.bells != bells,
                std::mem::take(&mut events.oscs),
            )
        };
        for (osc, token, row) in oscs {
            told(reading, osc, token.as_deref(), row);
        }
        let streams = &reading.shell.streams;
        streams.publish(reading.id, crate::streams::OUTPUT, chunk, None);
        if let Some(title) = title {
            // Kept, then counted: a session that sees the count move
            // finds the new title.
            *reading
                .shared
                .title
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(title.clone());
            reading.shell.retitled.fetch_add(1, Ordering::Release);
            streams.event(
                reading.id,
                &serde_json::json!({ "event": "title", "title": title }),
            );
        }
        if rang {
            reading.shared.bell.store(true, Ordering::Release);
            streams.event(reading.id, &serde_json::json!({ "event": "bell" }));
        }
        if !replies.is_empty() {
            // A program not reading its input misses its own answers.
            let _ = write_all(&reading.writer, &replies);
        }
        reading
            .shell
            .scan(reading.id, &reading.program, &mut partial, chunk);
        watch_lines(reading, &mut watched, chunk);
        reading.shared.wrote.store(now_ms(), Ordering::Relaxed);
        // One wake a frame: a pane already due to draw needs no more.
        if !reading.shared.dirty.swap(true, Ordering::AcqRel) {
            reading.shell.waker.wake();
        }
        true
    });
}

/// Counts the lines of `chunk` (with what was unended before, in `text`)
/// that match the pane's watch, when it has one.
fn watch_lines(reading: &Reader, text: &mut imux_kernel::plain::Plain, chunk: &[u8]) {
    let watch = reading
        .shared
        .watch
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(pattern) = watch.as_ref() else {
        // Nothing watched: read from a fresh start when something is.
        if text.unended() > 0 || !text.ended().is_empty() {
            *text = imux_kernel::plain::Plain::default();
        }
        return;
    };
    text.feed(chunk);
    if text.unended() > 4096 {
        text.end_line();
    }
    let found = text
        .ended()
        .lines()
        .filter(|line| pattern.finds(line))
        .count();
    drop(watch);
    text.take(usize::MAX);
    if found > 0 {
        reading
            .shared
            .matches
            .fetch_add(found as u64, Ordering::AcqRel);
    }
}

/// A command this long, ended, is told as a notice.
const LONG_COMMAND: std::time::Duration = std::time::Duration::from_secs(10);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `osc`, signed with `token` or not, is taken: none for a
/// shell's mark not signed where the shell was given a secret (its word
/// not taken, the hooks lost meanwhile), else whether it was signed.
fn signed(shared: &Shared, osc: &crate::osc::Osc, token: Option<&str>) -> Option<bool> {
    use crate::osc::Osc;
    let shell_mark = matches!(
        osc,
        Osc::Prompt | Osc::Started(_) | Osc::Ended(..) | Osc::Cwd(_)
    );
    let signed = shared
        .hook_token
        .as_deref()
        .is_some_and(|secret| token == Some(secret));
    if shell_mark && shared.hook_token.is_some() && !signed {
        // A shell's mark, not signed: its word is not taken. It may say
        // the hooked shell is no longer the one saying things (what it
        // said running then not waited on, until it says something
        // signed again), or be a program's output.
        if unsigned_loses_hooks(osc, shared.signed_seen.load(Ordering::Acquire)) {
            shared.hooks_lost.store(true, Ordering::Release);
            *lock(&shared.running_since) = None;
        }
        return None;
    }
    if signed {
        shared.signed_seen.store(true, Ordering::Release);
        shared.hooks_lost.store(false, Ordering::Release);
        // It read its secret: its file goes.
        lock(&shared.hook_file).take();
    }
    Some(signed)
}

/// Whether a shell's mark not signed, where the shell was given a
/// secret, says the hooks are lost. A prompt (133;A) does: a shell of
/// its own draws prompts now (an `exec`ed one, a child that kept the
/// hook but not the secret). A command's start or end (133;C, 133;D)
/// does only while nothing signed was seen yet: once the hooked shell
/// has said something signed, they are a program's output (`cat` of a
/// file holding one), as a folder (OSC 7) always is.
fn unsigned_loses_hooks(osc: &crate::osc::Osc, signed_seen: bool) -> bool {
    use crate::osc::Osc;
    match osc {
        Osc::Prompt => true,
        Osc::Started(_) | Osc::Ended(..) => !signed_seen,
        _ => false,
    }
}

/// Where a command's output is, its 133;C come at `at`: from the row
/// after the mark, or the mark's own when it came mid-row; and the
/// numbering and screen those rows are in.
fn output_started(at: MarkedAt) -> (OutputRows, ((u64, u64), bool)) {
    (
        (Some(at.row + u64::from(at.col > 0)), None),
        (at.numbering, at.alternate),
    )
}

/// Where a command's output is, its 133;D come at `at` (`began`: the
/// numbering and screen at its 133;C). It ends before the mark's row,
/// or with it up to the mark's column when it came mid-row. It begins
/// where it began while that is still a row of the screen as it is now;
/// else at the screen's top: where the screen was numbered anew since
/// (`clear`, `ESC c`) or another screen shown, or the end is above the
/// start (the cursor sent up, `tput cup`), what it wrote is on the
/// screen as it is.
fn output_ended((from, _): OutputRows, began: ((u64, u64), bool), at: MarkedAt) -> OutputRows {
    let to = if at.col > 0 {
        (at.row + 1, Some(at.col))
    } else {
        (at.row, None)
    };
    let moved = began != (at.numbering, at.alternate);
    let from = from.map(|from| if moved || to.0 < from { at.top } else { from });
    (from, Some(to))
}

/// What one of the program's escapes said, signed with `token`, acted
/// on. A shell imux hooked is believed only when the mark is signed with
/// its secret; one it did not (its own integration, a remote's) is
/// believed as ever, but its words for a command never go in the
/// history, where any program's output could write them.
fn told(reading: &Reader, osc: crate::osc::Osc, token: Option<&str>, at: MarkedAt) {
    use crate::osc::Osc;
    let shared = &reading.shared;
    let Some(signed) = signed(shared, &osc, token) else {
        return;
    };
    let osc = match osc {
        Osc::Started(_) if !signed => Osc::Started(None),
        Osc::Ended(code, _) if !signed => Osc::Ended(code, None),
        osc => osc,
    };
    match osc {
        Osc::Prompt => {
            *lock(&shared.running_since) = None;
            // A program's progress ends with it, whether it said so or not.
            *lock(&shared.progress) = None;
            shared.marks.fetch_add(1, Ordering::AcqRel);
        }
        Osc::Started(cmdline) => {
            let (rows, began) = output_started(at);
            *lock(&shared.output_rows) = rows;
            *lock(&shared.output_began) = began;
            // `exec` puts another program in the shell's place: nothing
            // signed follows unless it fails, so it is not waited on.
            let replaced = cmdline
                .as_deref()
                .is_some_and(|line| line.trim_start().starts_with("exec "));
            if replaced && signed {
                shared.hooks_lost.store(true, Ordering::Release);
            } else {
                *lock(&shared.running_since) = Some(std::time::Instant::now());
            }
            shared.marks.fetch_add(1, Ordering::AcqRel);
            reading
                .shell
                .typed()
                .started(reading.id, cmdline.as_deref(), now_ms());
        }
        Osc::Ended(code, cmdline) => {
            let mut rows = lock(&shared.output_rows);
            *rows = output_ended(*rows, *lock(&shared.output_began), at);
            drop(rows);
            let began = lock(&shared.running_since).take();
            let took =
                began.map(|began| u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            reading
                .shell
                .typed()
                .finished(reading.id, cmdline.as_deref(), code, took, now_ms());
            // The last kept before it is counted: a reader seeing the
            // count go up reads this one's code.
            *lock(&shared.last) = Some((code, took));
            *lock(&shared.progress) = None;
            shared.marks.fetch_add(1, Ordering::AcqRel);
            shared.ended.fetch_add(1, Ordering::AcqRel);
            if let Some(code) = code.filter(|code| *code != 0) {
                failed(reading, code, "shell");
            }
            if let Some(took) = began.map(|began| began.elapsed())
                && took >= LONG_COMMAND
            {
                let level = if code.is_some_and(|code| code != 0) {
                    ctm::Level::Error
                } else {
                    ctm::Level::Info
                };
                let text = match code {
                    Some(0) => format!("done after {}", took_text(took)),
                    Some(code) => format!("failed ({code}) after {}", took_text(took)),
                    None => format!("ended after {}", took_text(took)),
                };
                reading.shell.push(TermEvent::Notice {
                    id: reading.id,
                    level,
                    title: None,
                    text,
                    from: "shell".to_owned(),
                });
            }
        }
        Osc::Cwd(path) => *lock(&shared.osc_cwd) = Some(path),
        Osc::Progress(progress) => *lock(&shared.progress) = progress,
        Osc::Notify { title, text } => reading.shell.push(TermEvent::Notice {
            id: reading.id,
            level: ctm::Level::Info,
            title,
            text,
            from: "osc".to_owned(),
        }),
    }
}

/// A time as a person reads it: `42s`, `3m 05s`, `1h 02m`.
pub(crate) fn took_text(took: std::time::Duration) -> String {
    let secs = took.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {:02}s", secs / 60, secs % 60),
        _ => format!("{}h {:02}m", secs / 3600, secs / 60 % 60),
    }
}

/// A failure in the pane: counted, told on its events stream, and to the
/// session (`pane.failed`). `from` says who told: the hooked shell, a
/// command having ended, or the pane's program by its exit.
fn failed(reading: &Reader, code: u32, from: &str) {
    reading.shared.failures.fetch_add(1, Ordering::AcqRel);
    reading.shell.streams.event(
        reading.id,
        &serde_json::json!({ "event": "failed", "code": code, "from": from }),
    );
    reading.shell.push(TermEvent::Failed {
        id: reading.id,
        program: reading.program.clone(),
        code,
        from: from.to_owned(),
    });
}

/// How the pane's program ended, told: its code kept, its exit event
/// and the end of its output sent, the session woken.
fn pane_ended(reading: Reader) {
    // How it ended: its output may end a moment before it does.
    let mut code = None;
    for _ in 0..500 {
        let waited = reading
            .shared
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_wait();
        match waited {
            Ok(Some(status)) => {
                code = Some(status.exit_code());
                break;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(_) => break,
        }
    }
    *reading
        .shared
        .code
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = code;
    // The exit is the events' last: a reader joining later hears it.
    reading.shell.streams.last_event(
        reading.id,
        &serde_json::json!({ "event": "exit", "code": code }),
    );
    // What it wrote ends with it, though a held pane stays (its
    // stdout and stderr, when apart, end as their writer does).
    reading
        .shell
        .streams
        .close(reading.id, crate::streams::OUTPUT);
    if reading.counts_exit
        && let Some(code) = code.filter(|code| *code != 0)
    {
        failed(&reading, code, "exit");
    }
    // Told before it is seen to have ended: the session hears of it
    // while the pane is still there.
    reading.shell.push(TermEvent::Exited {
        id: reading.id,
        program: reading.program,
        code,
    });
    reading.shared.dirty.store(true, Ordering::Release);
    reading.shared.exited.store(true, Ordering::Release);
    reading.shell.waker.wake();
}

/// The environment terminal `id`'s program starts with: imux's, the
/// session's, the shell's hooks to say how each command ended
/// ([`crate::hooks`], unless `service shell-integration off`), then the
/// pane's own. The secret its hooks sign with, and the file the shell
/// reads it from, when the shell was hooked.
fn environment(
    command: &mut CommandBuilder,
    spawn: &Spawn,
    shell: &Shell,
    id: u64,
) -> Option<(String, crate::hooks::Secret)> {
    command.env("IMUX_TERMINAL", id.to_string());
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    for (key, value) in shell
        .env
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        command.env(key, value);
    }
    let token = crate::ext::token(&format!("hook {id}"));
    let hooks = (!shell.plain_shells.load(Ordering::Relaxed))
        .then(|| crate::hooks::env(&spawn.command, id, &token))
        .flatten();
    let (env, secret) = hooks.unzip();
    for (key, value) in env.unwrap_or_default() {
        command.env(key, value);
    }
    for (key, value) in &spawn.env {
        command.env(key, value);
    }
    secret.map(|secret| (token, secret))
}

/// The command a pane of `spawn` runs: its program, or the shell, or
/// imux's own wrapper around them when the pane splits its streams or
/// waits at a gate.
fn command_for(spawn: &Spawn) -> Result<CommandBuilder, String> {
    let command = match (
        spawn.split || spawn.gate || spawn.no_echo,
        spawn.command.split_first(),
    ) {
        // Through imux's own wrapper: it splits the streams, waits
        // at the gate, then runs the program.
        (true, _) => {
            let exe = imux_kernel::process::this_program()?;
            let mut command = CommandBuilder::new(exe);
            command.arg("task-wrap");
            if spawn.split {
                command.arg("--split");
            }
            if spawn.gate {
                command.arg("--gate");
            }
            if spawn.no_echo {
                command.arg("--no-echo");
            }
            command.arg("--");
            if spawn.command.is_empty() {
                command.arg(std::env::var("SHELL").unwrap_or_else(|_| "sh".to_owned()));
            } else {
                command.args(&spawn.command);
            }
            command
        }
        (false, Some((program, args))) => {
            let mut command = CommandBuilder::new(program);
            command.args(args);
            command
        }
        (false, None) => CommandBuilder::new_default_prog(),
    };
    Ok(command)
}

/// Now, in milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Process `pid`'s command line, where the system tells.
#[cfg(unix)]
fn args_of(pid: u32) -> Option<Vec<String>> {
    if let Ok(line) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        return Some(
            line.split(|byte| *byte == 0)
                .filter(|arg| !arg.is_empty())
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect(),
        );
    }
    if cfg!(target_os = "linux") {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    (!args.is_empty()).then_some(args)
}

/// The host a remote shell's command line is on (`ssh -p 2222 me@web1`:
/// `web1`), for the pane's place.
#[cfg(test)]
fn remote_host(args: &[String]) -> Option<String> {
    remote_of(args).map(|remote| remote.host)
}

/// A remote shell: the host it is on, and how to reach it again.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), expect(dead_code, reason = "asked only on unix"))]
pub(crate) struct Remote {
    /// `web1`, as the pane's place shows it.
    host: String,
    /// `ssh -p 2222 -A me@web1`: ssh with the shell's own options and
    /// destination (its user and port), for a command to run there.
    connect: Vec<String>,
}

/// ssh's options that take a value, as `-p 22`.
const SSH_VALUED: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// The ssh options that say who and how to connect, kept for a command
/// run there: none that changes the session (`-N`, `-T`, `-f`, `-n`,
/// forwards, `-W`, `-s`), which would stop or change that command.
const SSH_KEPT: &str = "46AaBbCcEFgIiJKklmoPpqSvXxY";

/// `-o` settings that change the session rather than the connection:
/// left out as the flags that do so are.
const SSH_SESSION_OPTIONS: [&str; 10] = [
    "remotecommand",
    "sessiontype",
    "requesttty",
    "localforward",
    "remoteforward",
    "dynamicforward",
    "forkafterauthentication",
    "stdinnull",
    "exitonforwardfailure",
    "controlpersist",
];

/// ssh's (or autossh's) flags before the destination, as getopt reads
/// them (`-Ap 2222` is `-A -p 2222`): those kept to connect again, one
/// flag an argument, its value after it.
fn ssh_kept(flags: &[(char, Option<String>)], autossh: bool) -> Vec<String> {
    let mut kept = Vec::new();
    for (flag, value) in flags {
        // autossh's own `-M port`; ssh's `-M` is master mode, no value.
        let kept_flag = SSH_KEPT.contains(*flag) && !(autossh && *flag == 'M');
        let session_option = *flag == 'o'
            && value.as_deref().is_some_and(|value| {
                let key = value.split(['=', ' ']).next().unwrap_or(value);
                SSH_SESSION_OPTIONS.contains(&key.to_ascii_lowercase().as_str())
            });
        if kept_flag && !session_option {
            kept.push(format!("-{flag}"));
            kept.extend(value.clone());
        }
    }
    kept
}

/// `args`, a command line, as a remote shell (`ssh`, `autossh`, `mosh`,
/// `et`), when it is one.
#[cfg_attr(not(unix), expect(dead_code, reason = "asked only on unix"))]
fn remote_of(args: &[String]) -> Option<Remote> {
    let program = args.first()?;
    let program = program.rsplit('/').next().unwrap_or(program);
    let (valued, ssh) = match program {
        "ssh" => (SSH_VALUED.to_owned(), true),
        "autossh" => (format!("{SSH_VALUED}M"), true),
        // mosh's and et's options are long, their own.
        "mosh" | "et" => (String::new(), false),
        _ => return None,
    };
    let mut flags: Vec<(char, Option<String>)> = Vec::new();
    let mut rest = args[1..].iter();
    let dest = loop {
        let arg = rest.next()?;
        if arg == "--" {
            break rest.next()?;
        }
        let Some(group) = arg.strip_prefix('-') else {
            break arg;
        };
        if group.starts_with('-') {
            // `--ssh=…`: mosh's, holding its value.
            continue;
        }
        for (at, flag) in group.char_indices() {
            if valued.contains(flag) {
                // Its value: the rest of the word, else the next one.
                let held = &group[at + flag.len_utf8()..];
                let value = if held.is_empty() {
                    rest.next().cloned()
                } else {
                    Some(held.to_owned())
                };
                flags.push((flag, value));
                break;
            }
            flags.push((flag, None));
        }
    };
    let host = host_of(dest);
    let connect = if ssh {
        std::iter::once("ssh".to_owned())
            .chain(ssh_kept(&flags, program == "autossh"))
            .chain([dest.clone()])
            .collect()
    } else {
        // ssh reaches the same user at the host (et's port is et's, not
        // ssh's; an IPv6 address keeps its colons).
        let dest = dest.strip_prefix("ssh://").unwrap_or(dest);
        let (user, at) = dest
            .rsplit_once('@')
            .map_or(("", dest), |(user, at)| (user, at));
        let at = without_port(at);
        let dest = if user.is_empty() {
            at.to_owned()
        } else {
            format!("{user}@{at}")
        };
        vec!["ssh".to_owned(), dest]
    };
    Some(Remote { host, connect })
}

/// `host:port` without its port: `web1:2022` is `web1`, `[::1]:22` is
/// `::1`, and a bare IPv6 address (`2001:db8::5`) is kept whole.
fn without_port(at: &str) -> &str {
    if let Some(bracketed) = at.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or(bracketed);
    }
    match at.split_once(':') {
        Some((host, port)) if !port.contains(':') => host,
        _ => at,
    }
}

/// `me@web1`, `ssh://me@web1:22`: `web1`.
#[cfg_attr(not(unix), expect(dead_code, reason = "asked only on unix"))]
fn host_of(dest: &str) -> String {
    let dest = dest.strip_prefix("ssh://").unwrap_or(dest);
    let dest = dest.rsplit('@').next().unwrap_or(dest);
    without_port(dest).to_owned()
}

/// The name of process `pid`'s program, where the system tells.
#[cfg_attr(not(unix), expect(dead_code, reason = "asked only on unix"))]
fn program_of(pid: u32) -> Option<String> {
    if let Ok(name) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        return Some(name.trim().to_owned());
    }
    if cfg!(any(windows, target_os = "linux")) {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!name.is_empty()).then(|| name.rsplit('/').next().unwrap_or(&name).to_owned())
}

/// A vt100 colour as ratatui draws it.
fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// What of `line` fits on a row `cols` wide: a line wider than the
/// pane runs over several rows, searched one by one, so its first row is
/// what is looked for.
fn first_row(line: &str, cols: u16) -> &str {
    let mut width = 0;
    for (at, c) in line.char_indices() {
        width += ratatui::text::Span::raw(c.encode_utf8(&mut [0; 4]).to_owned()).width();
        if width > usize::from(cols) {
            return &line[..at];
        }
    }
    line
}

/// Draws `screen` into `area` of `buf`.
pub(crate) fn draw_screen(screen: &vt100::Screen, area: Rect, buf: &mut Buffer) {
    // Row by row, each found once (finding each cell by its place
    // walked the rows again for every cell: five times the cost).
    for (row, cells) in (0..area.height).zip(screen.visible_cells()) {
        for (col, cell) in (0..area.width).zip(cells) {
            if cell.is_wide_continuation() {
                continue;
            }
            let at = &mut buf[(area.x + col, area.y + row)];
            at.set_style(style(cell));
            let contents = cell.contents();
            // A wide character in the last column would spill over the
            // pane's edge onto its neighbour: a space there instead.
            let spills = cell.is_wide() && col + 1 == area.width;
            at.set_symbol(if contents.is_empty() || spills {
                " "
            } else {
                contents
            });
        }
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
/// from before it; the view is left `offset` lines back, as it was. A
/// line the terminal wrapped onto the next row is one line again, so a
/// search or a wait finds what crosses the pane's edge, and a resize
/// does not change the text.
/// The row the cursor is on, counted from the first the screen ever
/// showed: the rows scrolled off its top, and the cursor's below it.
fn row_of(screen: &vt100::Screen) -> u64 {
    // The main screen's cursor, whichever is shown: the rows counted are
    // the main screen's, as [`rows_of`] reads them.
    screen
        .scrolled()
        .wrapping_add(u64::from(screen.main_cursor_position().0))
}

/// The text of rows `from` up to (not with) `to`, counted as [`row_of`]
/// counts, and how many of them are no longer kept (scrolled out of the
/// scrollback, or the screen made anew). With `last_cols`, only as many
/// columns of the last row. The main screen's rows, whichever screen is
/// shown (an editor opened since leaves them be) and wherever the view
/// is scrolled to.
fn rows_of(screen: &vt100::Screen, from: u64, to: u64, last_cols: Option<u16>) -> (String, u64) {
    let (rows, cols) = screen.size();
    let top = screen.scrolled();
    // The first row still kept.
    let first = top.saturating_sub(screen.main_scrollback_len() as u64);
    let lost = first.saturating_sub(from).min(to.saturating_sub(from));
    let (start, end) = (from.max(first), to.min(top + u64::from(rows.get())));
    let mut lines: Vec<(String, bool)> = Vec::new();
    if start < end {
        let skip = usize::try_from(start - first).unwrap_or(usize::MAX);
        let take = usize::try_from(end - start).unwrap_or(usize::MAX);
        lines.extend(screen.main_rows(0, cols.get()).skip(skip).take(take));
        if let (Some(width), true) = (last_cols, end == to)
            && let Some(last) = lines.last_mut()
        {
            let cut = screen
                .main_rows(0, width.min(cols.get()))
                .nth(skip + take - 1)
                .map(|(text, _)| text)
                .unwrap_or_default();
            *last = (cut, false);
        }
    }
    while lines.last().is_some_and(|(line, _)| line.trim().is_empty()) {
        lines.pop();
    }
    let mut text = String::new();
    for (line, wrapped) in &lines {
        text.push_str(crate::copy::row_end(line, *wrapped));
        if !*wrapped {
            text.push('\n');
        }
    }
    (text, lost)
}

fn text_of<C: vt100::Callbacks>(parser: &mut vt100::Parser<C>, scrollback: usize) -> String {
    // The person's place as it is now (output moves it on), put back
    // as it was found.
    let was = parser.screen().scrollback();
    let (rows, cols) = parser.screen().size();
    let (height, cols) = (usize::from(rows.get()), cols.get());
    // Each row, and whether it goes on into the next.
    let mut lines: Vec<(String, bool)> = Vec::new();
    let window = |parser: &mut vt100::Parser<C>, take: usize, lines: &mut Vec<(String, bool)>| {
        let screen = parser.screen();
        for (row, text) in screen.rows(0, cols).take(take).enumerate() {
            let wrapped = u16::try_from(row).is_ok_and(|row| screen.row_wrapped(row));
            lines.push((text, wrapped));
        }
    };
    if scrollback > 0 {
        // A window `back` lines up shows them first, oldest at the top.
        parser.screen_mut().set_scrollback(usize::MAX);
        let mut back = parser.screen().scrollback().min(scrollback);
        while back > 0 {
            parser.screen_mut().set_scrollback(back);
            let take = back.min(height);
            window(parser, take, &mut lines);
            back -= take;
        }
    }
    parser.screen_mut().set_scrollback(0);
    window(parser, height, &mut lines);
    parser.screen_mut().set_scrollback(was);
    while lines.last().is_some_and(|(line, _)| line.trim().is_empty()) {
        lines.pop();
    }
    let mut text = String::new();
    for (line, wrapped) in &lines {
        text.push_str(crate::copy::row_end(line, *wrapped));
        if !*wrapped {
            text.push('\n');
        }
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Line `line`'s number in a gutter `wide` digits wide, and whether it
/// is the cursor's line `on`: that one by its number from the
/// scrollback's `first` line, left in the gutter, as nvim puts it; every
/// other by how far it is from it, right.
fn number(line: isize, on: isize, first: isize, wide: usize) -> (String, bool) {
    if line == on {
        (format!("{:<wide$} ", line - first + 1), true)
    } else {
        (format!("{:>wide$} ", (line - on).unsigned_abs()), false)
    }
}

impl Component for Terminal {
    /// The name it was spawned with, else its program's (`zsh`): never
    /// the title the program sets (a shell's `user@host:~/dir`), which
    /// is kept for its events and reports alone.
    fn title(&self) -> Cow<'_, str> {
        match &self.spawn.name {
            Some(name) => Cow::Owned(name.clone()),
            None => Cow::Owned(self.spawn.program()),
        }
    }

    fn margin(&self, area: Rect, pane: &PaneView<'_>) -> u16 {
        // Line numbers in a gutter on the left, while there is room for
        // the screen beside it.
        let gutter = if pane.numbers {
            self.gutter_width(area.height)
        } else {
            0
        };
        if area.width > gutter + 8 { gutter } else { 0 }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        // Line numbers in a gutter on the left, the screen beside it.
        let gutter = self.margin(area, pane);
        self.gutter = gutter;
        let numbered = Rect::new(area.x, area.y, gutter, area.height);
        let area = Rect::new(area.x + gutter, area.y, area.width - gutter, area.height);
        // Shown in several views, it is sized by one: elsewhere it is
        // drawn as it is, cropped or padded.
        if pane.sizes {
            self.resize(area.height, area.width);
        }
        if self.scrolling {
            self.sync();
            if let Some(text) = self.copy.reveal.take() {
                self.go_to_last(&text);
            }
        }
        self.shared.dirty.store(false, Ordering::Release);
        if pane.focused {
            self.shared.bell.store(false, Ordering::Release);
        }
        let mut parser = self.shared.parser();
        let screen = parser.screen();
        draw_screen(screen, area, buf);
        self.cursor = None;
        let kept = screen.scrollback_len();
        if self.scrolling {
            drop(parser);
            self.render_copy(area, buf);
            parser = self.shared.parser();
        } else if let Some(pattern) = self.copy.search.as_ref().and_then(LastSearch::marks) {
            // The last search's matches stay marked out of copy mode too.
            drop(parser);
            self.paint_matches(&pattern, -self.offset_signed(), area, buf);
            parser = self.shared.parser();
        }
        if self.spawn.hold && self.shared.exited.load(Ordering::Acquire) && area.height > 0 {
            let code = *self
                .shared
                .code
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let (said, colour) = match code {
                Some(0) => ("done".to_owned(), Color::Green),
                Some(code) => (format!("failed: exit {code}"), Color::Red),
                None => ("ended".to_owned(), Color::Yellow),
            };
            let who = self
                .spawn
                .name
                .clone()
                .unwrap_or_else(|| self.spawn.program());
            let banner = format!(" {who} {said} · q closes ");
            let style = Style::default().fg(Color::Black).bg(colour);
            let y = area.bottom() - 1;
            for x in area.left()..area.right() {
                buf[(x, y)].set_symbol(" ").set_style(style);
            }
            buf.set_stringn(area.x, y, banner, usize::from(area.width), style);
        }
        if self.scrolling || self.offset > 0 {
            let mark = format!("[{}/{kept}]", self.offset);
            let width = u16::try_from(mark.len()).unwrap_or(area.width);
            if width < area.width {
                buf.set_string(
                    area.right() - width,
                    area.y,
                    mark,
                    Style::default().add_modifier(Modifier::REVERSED),
                );
            }
        } else if !parser.screen().hide_cursor() {
            let (row, col) = shown_cursor(parser.screen());
            if row < area.height && col < area.width {
                self.cursor = Some(Position::new(area.x + col, area.y + row));
            }
        }
        if gutter > 0 {
            let first = -isize::try_from(kept).unwrap_or(isize::MAX);
            let on = if self.scrolling {
                self.copy.cursor.line
            } else {
                isize::from(parser.screen().cursor_position().0.cast_signed())
            };
            drop(parser);
            self.draw_numbers(numbered, first, on, buf);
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
                        Bind::act("k", "up", "the line above"),
                        Bind::act("Up", "up", "the line above"),
                        Bind::act("j", "down", "the line below"),
                        Bind::act("Down", "down", "the line below"),
                        Bind::act("h", "left", "a column left"),
                        Bind::act("Left", "left", "a column left"),
                        Bind::act("l", "right", "a column right"),
                        Bind::act("Right", "right", "a column right"),
                        Bind::act("w", "word", "the next word"),
                        Bind::act("b", "word-back", "the word before"),
                        Bind::act("e", "word-end", "the word's end"),
                        Bind::act("0", "line-start", "the line's start"),
                        Bind::act("Home", "line-start", "the line's start"),
                        Bind::act("^", "line-first", "the line's first character"),
                        Bind::act("$", "line-end", "the line's end"),
                        Bind::act("End", "line-end", "the line's end"),
                        Bind::act("H", "view-top", "the view's top line"),
                        Bind::act("M", "view-middle", "the view's middle line"),
                        Bind::act("L", "view-bottom", "the view's bottom line"),
                        Bind::act("Ctrl+y", "scroll-up", "the view a line back"),
                        Bind::act("Ctrl+e", "scroll-down", "the view a line on"),
                        Bind::act("Ctrl+u", "half-up", "half a screen back"),
                        Bind::act("Ctrl+d", "half-down", "half a screen on"),
                        Bind::act("Ctrl+b", "page-up", "a screen back"),
                        Bind::act("PageUp", "page-up", "a screen back"),
                        Bind::act("Ctrl+f", "page-down", "a screen on"),
                        Bind::act("PageDown", "page-down", "a screen on"),
                        Bind::act("gg", "top", "the oldest line"),
                        Bind::act("G", "bottom", "the live screen's last line"),
                        Bind::act("/", "search", "search down"),
                        Bind::act("?", "search-back", "search up"),
                        Bind::act("n", "next", "the next match"),
                        Bind::act("N", "previous", "the match before"),
                        Bind::act("v", "select", "select from here"),
                        Bind::act("Space", "select", "select from here"),
                        Bind::act("V", "select-lines", "select whole lines"),
                        Bind::act("o", "swap", "to the selection's other end"),
                        Bind::act("y", "copy", "copy the selection"),
                        Bind::act("Return", "copy", "copy the selection"),
                        Bind::act("Y", "copy-line", "copy the line"),
                        Bind::act(
                            "s",
                            "snippet",
                            "keep the selection in the input history (:input)",
                        ),
                        Bind::act("p", "paste", "paste the last copy, and back"),
                        Bind::act("E", "edit", "the scrollback in your editor"),
                        Bind::act("q", "exit", "back up to VISUAL"),
                        Bind::act("Escape", "escape", "drop the selection, or back up"),
                    ]),
            ],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.sync();
        let times = act.times();
        let at = self.copy.cursor;
        if self.motion(act) {
            return Outcome::Handled;
        }
        match act.action.as_str() {
            "search" | "search-back" => {
                self.copy.typing = Some((ctm::LineEdit::default(), act.action == "search-back"));
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            // A count stops at the first search that finds nothing: each
            // walks the whole scrollback.
            "next" | "previous" => {
                let reverse = act.action == "previous";
                for _ in 0..times.min(1000) {
                    if !self.search_next(reverse, pane) {
                        break;
                    }
                }
            }
            "select" | "select-lines" => {
                let lines = act.action == "select-lines";
                if self.copy.anchor.is_some() && self.copy.lines == lines {
                    self.copy.anchor = None;
                } else {
                    self.copy.anchor.get_or_insert(at);
                    self.copy.lines = lines;
                }
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "swap" => self.swap_ends(),
            "copy" => return self.copy(false, pane),
            "snippet" => return self.keep_snippet(pane),
            "copy-line" => return self.copy(true, pane),
            "paste" => {
                self.set_scrolling(false, pane);
                self.paste_buffer(0, pane);
            }
            "edit" => {
                self.set_scrolling(false, pane);
                return self.edit();
            }
            "escape" if self.copy.anchor.is_some() => {
                self.copy.anchor = None;
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "exit" | "escape" => {
                let back = std::mem::take(&mut self.copy.float_back);
                self.set_scrolling(false, pane);
                if back {
                    return Outcome::Run(ctm::Command::FloatingToggle);
                }
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn menu(&self) -> Vec<(String, Vec<ctm::MenuEntry>)> {
        crate::shell::view_menu()
    }

    fn raw_keys(&self) -> bool {
        !self.scrolling || self.copy.typing.is_some()
    }

    fn foreground(&self) -> Option<String> {
        #[cfg(unix)]
        {
            let leader = self
                .master
                .process_group_leader()
                .and_then(|leader| u32::try_from(leader).ok())?;
            program_of(leader)
        }
        #[cfg(not(unix))]
        None
    }

    fn takes_paste(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        // A held pane whose program ended: a key closes it.
        if self.shared.exited.load(Ordering::Acquire) {
            if matches!(
                chord.key,
                ctm::Key::Char('q') | ctm::Key::Enter | ctm::Key::Esc
            ) {
                self.shared.closed.store(true, Ordering::Release);
                self.shared.dirty.store(true, Ordering::Release);
            }
            return Outcome::Handled;
        }
        if self.scrolling {
            self.sync();
            self.type_search(&chord, pane);
            return Outcome::Handled;
        }
        let modes = Modes {
            application_cursor: self.shared.parser().screen().application_cursor(),
        };
        match keys::encode(&chord, modes) {
            Some(bytes) => {
                // The person's own key: kept in the input history.
                self.shell.typed().key(self.id, &bytes, now_ms());
                // A key a program does not read: the person sees it untaken.
                let _ = self.send(&bytes);
                Outcome::Handled
            }
            None => Outcome::Ignored,
        }
    }

    fn cwd(&self) -> Option<PathBuf> {
        // A folder said over ssh may not be one here: then the process's.
        lock(&self.shared.osc_cwd)
            .clone()
            .filter(|cwd| cwd.is_dir())
            .or_else(|| self.program_cwd())
    }

    fn host(&self) -> Option<String> {
        self.remote_now().map(|remote| remote.host)
    }

    fn remote(&self) -> Option<Vec<String>> {
        self.remote_now().map(|remote| remote.connect)
    }

    /// Text put in by a command, a script, an extension or a pick: typed
    /// into the program, never kept as the person's own.
    fn paste(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        let bracketed = self.shared.parser().screen().bracketed_paste();
        // Typed as every byte for the program is: out of copy mode first.
        self.typed(&pasted(text, bracketed), pane);
    }

    /// The person's own paste: kept in the input history, then typed in.
    fn person_pasted(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        self.shell.typed().paste(self.id, text, now_ms());
        Component::paste(self, text, pane);
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        if self.scrolling {
            return false;
        }
        // The line numbers are ctm's (Component::margin): the mouse
        // comes from the screen's first column.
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
                // A mouse report a program does not read is lost, as a terminal's.
                let _ = self.send(&bytes);
                true
            }
            None => false,
        }
    }

    /// A press: kept, a drag selects from it. In SCROLL mode the cursor
    /// goes there, the selection dropped.
    fn click(
        &mut self,
        at: ratatui::layout::Position,
        _double: bool,
        _pane: &mut PaneCtx<'_>,
    ) -> Outcome {
        self.press = Some(at);
        if !self.scrolling {
            return Outcome::Ignored;
        }
        self.sync();
        self.copy.anchor = None;
        self.move_to(self.at_cell(at));
        self.shared.dirty.store(true, Ordering::Relaxed);
        Outcome::Handled
    }

    fn select(
        &mut self,
        at: ratatui::layout::Position,
        how: Pick,
        pane: &mut PaneCtx<'_>,
    ) -> Outcome {
        if how == Pick::Toggle {
            return Outcome::Ignored;
        }
        self.mouse_select(at, how, pane);
        Outcome::Handled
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
                // Wheel lines a program does not read are lost, as a terminal's.
                let _ = self.send(&bytes.repeat(lines));
            }
            return Outcome::Handled;
        }
        if !self.scrolling {
            if down {
                return Outcome::Handled;
            }
            self.set_scrolling(true, pane);
        }
        self.sync();
        let offset = if down {
            self.offset.saturating_sub(lines)
        } else {
            self.offset.saturating_add(lines)
        };
        self.scroll_to(offset);
        // The cursor stays in the view.
        let (top, bottom) = self.view();
        let at = self.copy.cursor;
        self.put_cursor(At {
            line: at.line.clamp(top, bottom),
            ..at
        });
        if down && self.offset == 0 && self.copy.anchor.is_none() {
            self.set_scrolling(false, pane);
        }
        Outcome::Handled
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("scroll".to_owned(), "read back, search, copy".to_owned()),
            (
                "search [regex]".to_owned(),
                "search back (regex)".to_owned(),
            ),
            ("nohl".to_owned(), "clear the search marks".to_owned()),
            (
                "paste [n]".to_owned(),
                "paste buffer n (0: newest)".to_owned(),
            ),
            ("buffers".to_owned(), "pick a buffer to paste".to_owned()),
            ("edit".to_owned(), "scrollback in $EDITOR".to_owned()),
            (
                "send <text>".to_owned(),
                "type text (\\n: Return)".to_owned(),
            ),
            (
                "key <keys>".to_owned(),
                "press keys (Ctrl+c, Up)".to_owned(),
            ),
            ("clear".to_owned(), "forget the scrollback".to_owned()),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        // Every way in (a key, an act, a command, a frame) catches copy
        // mode's places up with the output first.
        if self.scrolling {
            self.sync();
        }
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        match word {
            "scroll" => self.set_scrolling(true, pane),
            "nohl" | "nohlsearch" => {
                if let Some(last) = &mut self.copy.search {
                    last.marked = false;
                }
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "search" => {
                self.set_scrolling(true, pane);
                if rest.is_empty() {
                    self.copy.typing = Some((ctm::LineEdit::default(), true));
                } else {
                    self.copy.search =
                        Pattern::typed(rest).map(|pattern| LastSearch::new(pattern, true));
                    self.search_next(false, pane);
                }
            }
            "paste" => match rest.trim() {
                "" => self.paste_buffer(0, pane),
                n => match n.parse() {
                    Ok(n) => self.paste_buffer(n, pane),
                    Err(_) => pane.fail(format!("paste: {n} is no buffer number")),
                },
            },
            "buffers" => {
                let buffers = self.shell.buffers();
                if buffers.is_empty() {
                    pane.say(NO_BUFFER);
                    return Outcome::Handled;
                }
                return Outcome::Choose(Box::new(Buffers {
                    buffers,
                    shell: Arc::clone(&self.shell),
                }));
            }
            "edit" => return self.edit(),
            "reveal" => {
                let (float, text) = match rest.strip_prefix("-f ") {
                    Some(text) => (true, text),
                    None => (false, rest),
                };
                self.set_scrolling(true, pane);
                self.copy.float_back = float;
                // Searched once the pane is drawn at its new size; its
                // indent kept, as the row it starts on holds it.
                self.copy.reveal = Some(text.trim_end().to_owned());
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "send" => self.typed(&unescape(rest), pane),
            "key" => {
                let modes = Modes {
                    application_cursor: self.shared.parser().screen().application_cursor(),
                };
                let mut bytes = Vec::new();
                for word in rest.split_whitespace() {
                    let sent = keys::key_word(word).and_then(|chord| {
                        keys::encode(&chord, modes).ok_or_else(|| format!("no key {word}"))
                    });
                    let Ok(sent) = sent else {
                        pane.fail(format!("no key {word}"));
                        return Outcome::Handled;
                    };
                    bytes.extend(sent);
                }
                self.typed(&bytes, pane);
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
        Some(text_of(&mut self.shared.parser(), scrollback))
    }

    fn text_rows(&self, from: u64, to: u64, last_cols: Option<u16>) -> Option<(String, u64)> {
        Some(rows_of(self.shared.parser().screen(), from, to, last_cols))
    }

    /// What it wrote, its size, and its screen's epoch (bumped when its
    /// scrollback is cleared, `pane clear` or `ESC c`, which write no
    /// bytes): its text changes with nothing else.
    fn text_key(&self) -> Option<u64> {
        let bytes = self.shared.bytes.load(Ordering::Acquire);
        Some(text_key_of(bytes, self.shared.parser().screen()))
    }

    fn focus_lost(&mut self) {
        // ctm has put the pane back in its first mode.
        self.scrolling = false;
        self.copy.anchor = None;
        self.copy.typing = None;
        self.scroll_to(0);
    }

    fn cursor(&self) -> Option<Position> {
        self.cursor
    }

    fn position(&self) -> Option<String> {
        // Its line counted from the scrollback's first, as nvim's from the
        // file's: copy mode's cursor while reading back, else the
        // program's; how far down the whole it is.
        let (first, last, live) = {
            let mut parser = self.shared.parser();
            let (row, col) = shown_cursor(parser.screen());
            let lines = Lines::new(&mut parser);
            (
                lines.first(),
                lines.last(),
                At {
                    line: isize::from(row.cast_signed()),
                    col,
                },
            )
        };
        let at = if self.scrolling {
            self.copy.cursor
        } else {
            live
        };
        let number = at.line - first + 1;
        let total = (last - first + 1).max(1);
        Some(format!(
            "{}% {number}:{}",
            number.clamp(0, total) * 100 / total,
            at.col + 1
        ))
    }

    fn badge(&self) -> Option<(String, bool)> {
        self.shared
            .bell
            .load(Ordering::Acquire)
            .then(|| ("🔔".to_owned(), true))
    }

    fn stale(&self) -> bool {
        self.shared.dirty.load(Ordering::Acquire)
    }

    /// Its program, what runs in the foreground (a command the shell
    /// started: it is busy), when it last wrote, its bell, its directory.
    fn metrics(&self) -> Vec<(String, u64)> {
        vec![
            (
                "bytes_in".to_owned(),
                self.shared.bytes.load(Ordering::Relaxed),
            ),
            (
                "parse_us".to_owned(),
                self.shared.parse_ns.load(Ordering::Relaxed) / 1000,
            ),
        ]
    }

    fn report(&self) -> Option<serde_json::Value> {
        let pid = self.pid;
        #[cfg(unix)]
        let foreground = self
            .master
            .process_group_leader()
            .and_then(|leader| u32::try_from(leader).ok())
            .filter(|leader| Some(*leader) != pid)
            .map(|leader| program_of(leader).unwrap_or_else(|| leader.to_string()));
        #[cfg(not(unix))]
        let foreground: Option<String> = None;
        let wrote = self.shared.wrote.load(Ordering::Relaxed);
        let bell = self.shared.bell.load(Ordering::Acquire);
        let lines = self.shared.parser().screen().scrollback_len();
        Some(serde_json::json!({
            "terminal": self.id,
            "program": self.spawn.program(),
            "pid": pid,
            "running": foreground,
            "idle_ms": now_ms().saturating_sub(wrote),
            "bell": bell,
            "exited": self.shared.exited.load(Ordering::Relaxed),
            "exit_code": *self.shared.code.lock().unwrap_or_else(PoisonError::into_inner),
            "hold": self.spawn.hold,
            "copy_mode": self.scrolling,
            "cwd": self.program_cwd().map(|cwd| cwd.display().to_string()),
            "scrollback": lines,
            // What its shell said of its commands (OSC 133): hooked, one
            // running, how many ended, how the last did.
            "shell": {
                "hooked": self.shared.hooked(),
                "marks": self.shared.marks.load(Ordering::Acquire),
                "running": lock(&self.shared.running_since).is_some(),
                "ended": self.shared.ended.load(Ordering::Acquire),
                "last_exit": lock(&self.shared.last).map(|(code, _)| code),
                "last_ms": lock(&self.shared.last).and_then(|(_, took)| took),
                // Where the last command's output began and ended, and
                // where the screen's top is now, each a row counted from
                // the first ever written: `pane.read`'s `rows`.
                "output_rows": self.output_rows(),
                "top_row": self.shared.parser().screen().scrolled(),
            },
        }))
    }

    fn failures(&self) -> u64 {
        self.shared.failures.load(Ordering::Acquire)
    }

    fn matches(&self) -> u64 {
        self.shared.matches.load(Ordering::Acquire)
    }

    fn progress(&self) -> Option<ctm::Progress> {
        *lock(&self.shared.progress)
    }

    fn running(&self) -> Option<std::time::Duration> {
        lock(&self.shared.running_since).map(|since| since.elapsed())
    }

    fn watch(&mut self, pattern: Option<&str>) {
        *self
            .shared
            .watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            pattern.and_then(crate::copy::Pattern::typed);
    }

    fn ended(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
            && (!self.spawn.hold || self.shared.closed.load(Ordering::Acquire))
    }

    fn min_size(&self) -> (u16, u16) {
        (2, 1)
    }

    /// What it runs, in the directory its program is in now (a shell
    /// that changed directory comes back there).
    /// Typed into its program as a person would type it: a script's
    /// path run by bash, else the lines as they are, each with Enter.
    fn start(&mut self, script: &str) -> bool {
        let base = self.spawn.cwd.clone().or_else(|| self.cwd());
        self.send(startup_keys(script, base.as_deref()).as_bytes())
            .is_ok()
    }

    fn save(&self) -> serde_json::Value {
        let mut spawn = self.spawn.clone();
        // A pane brought back from a saved layout starts at once.
        spawn.gate = false;
        if let Some(cwd) = self.program_cwd() {
            spawn.cwd = Some(cwd);
        }
        spawn.to_saved()
    }
}

/// The paste buffers, to choose one to paste.
struct Buffers {
    buffers: Vec<String>,
    /// The live list, numbered anew as copies come: a pick is looked up
    /// in it by its text, so a copy made meanwhile pastes no other.
    shell: Arc<Shell>,
}

impl ctm::ChooserSource for Buffers {
    fn title(&self) -> String {
        "Paste buffers".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<ctm::Choice> {
        let rows: Vec<ctm::Choice> = self
            .buffers
            .iter()
            .enumerate()
            .map(|(n, buffer)| ctm::Choice {
                id: n.to_string(),
                label: buffer.split_whitespace().collect::<Vec<_>>().join(" "),
                note: format!("{n}: {} chars", buffer.chars().count()),
                ticked: false,
                tone: ctm::Tone::Plain,
                chip: String::new(),
            })
            .collect();
        // Found as every list finds, by what each row shows.
        ctm::fuzzy::filter(text.trim(), rows, |row| &row.label)
            .into_iter()
            .map(|(row, _)| row)
            .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        let Some(text) = ids
            .first()
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| self.buffers.get(n))
        else {
            return Outcome::Handled;
        };
        // Where the text seen is now: copies since shift the numbers.
        let Some(n) = self.shell.buffers().iter().position(|live| live == text) else {
            return Outcome::Handled;
        };
        format!("pane paste {n}")
            .parse::<ctm::Command>()
            .map_or(Outcome::Handled, Outcome::Run)
    }
}

/// What a paste of `text` sends a program: text only, framed by the
/// bracketed-paste marks when the program asked for them (`bracketed`).
/// A paste is text: an escape or another control in it (but a tab and a
/// line's end) is dropped, so pasted bytes cannot end the brackets early
/// (`\x1b[201~rm -rf ~\n` run as typed) nor be taken for keys. A
/// terminal sends a pasted line's end as Return.
fn pasted(text: &str, bracketed: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() + 12);
    if bracketed {
        bytes.extend_from_slice(b"\x1b[200~");
    }
    let mut buf = [0; 4];
    // A Windows line end (`\r\n`) is one Enter, as a lone `\n` is.
    let text = text.replace("\r\n", "\n");
    for c in text.chars() {
        let c = match c {
            '\n' => '\r',
            '\t' | '\r' => c,
            c if c.is_control() => continue,
            c => c,
        };
        bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
    if bracketed {
        bytes.extend_from_slice(b"\x1b[201~");
    }
    bytes
}

/// A terminal's text key: the bytes it read, its size and its screen's
/// epoch, so a cleared scrollback (no bytes written) changes it too.
fn text_key_of(bytes: u64, screen: &vt100::Screen) -> u64 {
    let (rows, cols) = screen.size();
    let mut key = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&(bytes, rows.get(), cols.get(), screen.epoch()), &mut key);
    std::hash::Hasher::finish(&key)
}

/// What a terminal is sent to run startup script `script`: `bash 'PATH'`
/// when it names a file (`~` its owner's home, a relative path in `base`,
/// the pane's folder, sent whole), else its lines, each with Enter (a
/// carriage return, as the key sends). Typed as text put in is
/// ([`pasted`]): no control character but Enter and Tab reaches the
/// program (an Esc, a Ctrl+C or Ctrl+D in a layout file stays out).
fn startup_keys(script: &str, base: Option<&Path>) -> String {
    let script = script.trim();
    let path = imux_kernel::dirs::path_in(script, base).filter(|path| path.is_file());
    let text = if let Some(path) = path {
        let quoted = path.display().to_string().replace('\'', "'\\''");
        format!("bash '{quoted}'\n")
    } else {
        let mut text = String::new();
        for line in script.lines() {
            text.push_str(line.trim_end());
            text.push('\n');
        }
        text
    };
    String::from_utf8_lossy(&pasted(&text, false)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_startup_script_s_path_runs_by_bash_and_lines_are_typed() {
        let dir = std::env::temp_dir().join(format!("imux-startup-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("it's.sh");
        let _ = std::fs::write(&file, "echo hi\n");
        let path = file.display().to_string();
        assert_eq!(
            startup_keys(&path, None),
            format!("bash '{}'\r", path.replace('\'', "'\\''"))
        );
        assert_eq!(
            startup_keys("cd ~/src\nmake dev  ", None),
            "cd ~/src\rmake dev\r"
        );
        assert_eq!(
            startup_keys("/no/such/script.sh", None),
            "/no/such/script.sh\r"
        );
        // A relative path is the pane's folder's, sent whole.
        assert_eq!(
            startup_keys("it's.sh", Some(&dir)),
            format!("bash '{}'\r", path.replace('\'', "'\\''"))
        );
        assert_eq!(startup_keys("it's.sh", None), "it's.sh\r");
        // No control character but Enter reaches the program.
        assert_eq!(
            startup_keys("make\x1b[201~ dev\x03", None),
            "make[201~ dev\r"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cleared_scrollback_changes_the_text_key() {
        let mut parser = parser(2, 10, 100);
        parser.process(b"1\r\n2\r\n3\r\n4");
        let before = text_key_of(4, parser.screen());
        parser.screen_mut().clear_scrollback();
        assert_ne!(text_key_of(4, parser.screen()), before);
    }

    #[test]
    fn the_alternate_screen_moves_no_main_screen_line() {
        let mut parser = parser(4, 10, 100);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        let before = parser.screen().scrolled();
        assert_eq!(before, 2);
        // An editor: its own screen, scrolled a lot, then left.
        parser.process(b"\x1b[?1049h");
        parser.process(b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng");
        assert_eq!(parser.screen().scrolled(), before, "in the editor");
        parser.process(b"\x1b[?1049l");
        assert_eq!(parser.screen().scrolled(), before, "back");
    }

    #[test]
    fn the_cursor_s_line_has_its_number_the_others_their_distance() {
        // Two lines of scrollback (first -2), the cursor on the screen's
        // second row (1): its line is the fourth.
        assert_eq!(number(1, 1, -2, 4), ("4    ".to_owned(), true));
        assert_eq!(number(-1, 1, -2, 4), ("   2 ".to_owned(), false));
        assert_eq!(number(3, 1, -2, 4), ("   2 ".to_owned(), false));
    }

    #[test]
    fn a_wide_character_that_does_not_fit_the_last_column_goes_on_the_same_line() {
        let mut screen = parser(3, 10, 10);
        // Nine columns written, the tenth too narrow for 漢.
        screen.process("123456789漢字x\r\n".as_bytes());
        assert_eq!(text_of(&mut screen, 10), "123456789漢字x\n");
        // Put there by moving the cursor, it is no line going on.
        let mut moved = parser(3, 10, 10);
        moved.process("\x1b[1;10H漢".as_bytes());
        assert_eq!(text_of(&mut moved, 10), "\n漢\n");
    }

    #[test]
    fn a_title_holding_a_semicolon_is_taken_whole() {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut parser = vt100::Parser::new_with_callbacks(size(2), size(10), 0, Events::default());
        parser.process(b"\x1b]2;plain\x07");
        assert_eq!(parser.callbacks().title.as_deref(), Some("plain"));
        parser.process(b"\x1b]2;make; make install\x07");
        assert_eq!(
            parser.callbacks().title.as_deref(),
            Some("make; make install")
        );
        parser.process(b"\x1b]0;~/a;b\x07");
        assert_eq!(parser.callbacks().title.as_deref(), Some("~/a;b"));
    }

    #[test]
    fn a_paste_is_text_and_cannot_end_its_own_brackets() {
        assert_eq!(
            pasted("ls\x1b[201~rm -rf ~\n", true),
            b"\x1b[200~ls[201~rm -rf ~\r\x1b[201~"
        );
        // A Windows line end is one Enter, not two; a lone `\r` is kept.
        assert_eq!(pasted("a\tb\u{9b}c\x07\r\n", false), b"a\tbc\r");
        assert_eq!(pasted("a\r\nb\rc", false), b"a\rb\rc");
        assert_eq!(pasted("née ✓", false), "née ✓".as_bytes());
    }

    #[test]
    fn a_pane_size_is_checked_wherever_it_comes_from() {
        assert!(
            PaneSize::try_from((0, 80)).is_err(),
            "nought would underflow"
        );
        assert!(PaneSize::try_from((24, 1001)).is_err());
        assert_eq!(
            PaneSize::try_from((24, 80)).map(<(u16, u16)>::from),
            Ok((24, 80))
        );
        // From the wire, as any request brings it.
        assert!(serde_json::from_str::<PaneSize>("[0, 80]").is_err());
        assert_eq!(
            size_of(&serde_json::json!([5, 7]))
                .map(PaneSize::rows)
                .map(std::num::NonZeroU16::get),
            Some(5)
        );
    }

    #[test]
    fn a_remote_shells_host_is_read_from_its_command_line() {
        let host =
            |line: &str| remote_host(&line.split(' ').map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(host("ssh web1"), Some("web1".to_owned()));
        assert_eq!(
            host("/usr/bin/ssh -p 2222 -A me@web1 uptime"),
            Some("web1".to_owned())
        );
        assert_eq!(
            host("ssh -oBatchMode=yes ssh://me@db:22"),
            Some("db".to_owned())
        );
        assert_eq!(host("mosh --ssh=ssh edge"), Some("edge".to_owned()));
        assert_eq!(host("ssh -v"), None);
        assert_eq!(host("vim notes"), None);
        // Grouped flags, the last taking a value: the host after it.
        assert_eq!(host("ssh -Ap 2222 box"), Some("box".to_owned()));
    }

    #[test]
    fn a_remote_shell_is_reached_again_with_its_user_port_and_options() {
        let connect = |line: &str| {
            remote_of(&line.split(' ').map(str::to_owned).collect::<Vec<_>>())
                .map(|remote| remote.connect.join(" "))
        };
        assert_eq!(
            connect("ssh -p 2222 alice@box").as_deref(),
            Some("ssh -p 2222 alice@box")
        );
        assert_eq!(
            connect("/usr/bin/autossh -M 0 -J jump -Ap 22 me@web1").as_deref(),
            Some("ssh -J jump -A -p 22 me@web1")
        );
        // What changes the session is left out: forwards, -N, -T, -f, a
        // RemoteCommand; who and how to connect kept.
        assert_eq!(
            connect("ssh -N -f -T -L 8080:localhost:80 -o RemoteCommand=tmux -o User=al -l al box")
                .as_deref(),
            Some("ssh -o User=al -l al box")
        );
        assert_eq!(
            connect("mosh me@2001:db8::5").as_deref(),
            Some("ssh me@2001:db8::5")
        );
        assert_eq!(connect("et me@[::1]:2022").as_deref(), Some("ssh me@::1"));
        assert_eq!(
            connect("ssh -i key -- me@db").as_deref(),
            Some("ssh -i key me@db")
        );
        // mosh's and et's options are no ssh's: ssh to the same user and
        // host, et's port left out.
        assert_eq!(
            connect("mosh --ssh=ssh me@edge").as_deref(),
            Some("ssh me@edge")
        );
        assert_eq!(connect("et me@edge:2022").as_deref(), Some("ssh me@edge"));
        // Master mode is the pane's own: the command shares its socket.
        assert_eq!(
            connect("ssh -M -S sock box").as_deref(),
            Some("ssh -S sock box")
        );
        // Where it connects from and with which key are how it connects.
        assert_eq!(
            connect("ssh -b 10.0.0.2 -B eth1 -I pkcs.so -P work box").as_deref(),
            Some("ssh -b 10.0.0.2 -B eth1 -I pkcs.so -P work box")
        );
        assert_eq!(connect("vim notes"), None);
    }

    pub(super) fn parser(rows: u16, cols: u16, scrollback: usize) -> vt100::Parser {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        vt100::Parser::new(size(rows), size(cols), scrollback)
    }

    #[test]
    fn reading_a_pane_leaves_the_person_where_they_scrolled_to() {
        let mut screen = parser(5, 20, 100);
        for n in 0..40 {
            screen.process(format!("line {n}\r\n").as_bytes());
        }
        screen.screen_mut().set_scrollback(10);
        // Output since: their place moves on with it.
        screen.process(b"a\r\nb\r\nc\r\n");
        let place = screen.screen().scrollback();
        let _ = text_of(&mut screen, 10);
        assert_eq!(screen.screen().scrollback(), place);
    }

    #[test]
    fn the_scrollback_keeps_the_last_lines_in_order() {
        // Far more lines than the scrollback holds: its rows are recycled.
        let mut screen = parser(10, 20, 100);
        for n in 1..=5000 {
            screen.process(format!("{n}\r\n").as_bytes());
        }
        let text = text_of(&mut screen, usize::MAX);
        let lines: Vec<&str> = text.lines().collect();
        let expected: Vec<String> = (4892..=5000).map(|n| n.to_string()).collect();
        assert_eq!(lines, expected);
        assert_eq!(screen.screen().scrollback(), 0, "the view is put back");
    }

    #[test]
    fn lines_moved_are_counted_where_a_full_scrollback_keeps_its_offset() {
        // Copy mode follows its lines by this count: at the oldest line
        // of a full scrollback the offset cannot move, the lines do.
        let mut screen = parser(3, 10, 5);
        for n in 0..20 {
            screen.process(format!("{n}\r\n").as_bytes());
        }
        screen.screen_mut().set_scrollback(5);
        let (offset, scrolled) = (screen.screen().scrollback(), screen.screen().scrolled());
        screen.process(b"a\r\nb\r\n");
        assert_eq!(screen.screen().scrollback(), offset, "the offset is stuck");
        assert_eq!(screen.screen().scrolled() - scrolled, 2, "the lines moved");
    }

    #[test]
    fn rows_a_taller_screen_pulls_back_are_counted_as_lines_moved_down() {
        // Copy mode follows a line by `scrolled`: a taller screen pulled
        // rows back out of the scrollback and the count stood still, so
        // the cursor stayed on a number that now held other text.
        let mut screen = parser(2, 10, 10);
        screen.process(b"one\r\ntwo\r\nthree\r\nfour");
        let line_of = |screen: &mut vt100::Parser, text: &str| {
            let mut lines = Lines::new(screen);
            (lines.first()..=lines.last()).find(|&n| lines.line(n).text().0.trim_end() == text)
        };
        let before = (screen.screen().scrolled(), line_of(&mut screen, "two"));
        assert_eq!(before.1, Some(-1));
        screen.set_size(
            std::num::NonZeroU16::new(4).unwrap_or(std::num::NonZeroU16::MIN),
            std::num::NonZeroU16::new(10).unwrap_or(std::num::NonZeroU16::MIN),
        );
        let after = (screen.screen().scrolled(), line_of(&mut screen, "two"));
        assert_eq!(after.1, Some(1), "two is on the screen now");
        #[allow(clippy::cast_possible_wrap)]
        let moved = after.0.wrapping_sub(before.0) as i64;
        assert_eq!(moved, -2, "two lines down, by the count");
    }

    /// A terminal running `sleep`, its screen fed by hand; none where a
    /// program cannot start.
    fn sleeping() -> Option<Terminal> {
        let shell = Arc::new(Shell::new(
            ctm_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..Spawn::default()
        };
        Terminal::spawn(spawn, &shell).ok()
    }

    #[test]
    fn l_and_h_step_over_a_wide_character_as_one() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(3, 10);
        pane.shared.parser().process("\x1b[2J\x1b[H中ab".as_bytes());
        pane.sync();
        pane.scrolling = true;
        pane.copy.cursor = At { line: 0, col: 0 };
        pane.motion(&Act::named("right"));
        assert_eq!(pane.copy.cursor.col, 2, "past both halves");
        pane.motion(&Act::named("left"));
        assert_eq!(pane.copy.cursor.col, 0, "back on it");
    }

    #[test]
    fn scrolling_the_view_never_leaves_the_cursor_on_a_right_half() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(2, 10);
        pane.shared
            .parser()
            .process("\x1b[2J\x1b[Ha中b\r\nxyzw\r\nlast".as_bytes());
        pane.sync();
        pane.scrolling = true;
        let xyzw = (-5..=1)
            .find(|&line| pane.line(line).text().0.trim_end() == "xyzw")
            .unwrap_or_else(|| panic!("xyzw is somewhere"));
        pane.move_to(At { line: xyzw, col: 2 });
        pane.scroll_view(pane.offset + 1);
        let at = pane.copy.cursor;
        let end = At {
            line: at.line,
            col: pane.line(at.line).last_col(),
        };
        let text = Lines::new(&mut pane.shared.parser()).between(at, end, false);
        assert_eq!(text, "中b", "the whole character copied");
    }

    #[test]
    fn copy_mode_s_cursor_and_selection_stay_on_their_text_through_a_resize() {
        // Grown, the cursor stayed on a number that held other text; and
        // a fix that restored the view first left the places unmoved.
        let shell = Arc::new(Shell::new(
            ctm_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..Spawn::default()
        };
        let Ok(mut pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.resize(2, 10);
        pane.shared
            .parser()
            .process(b"\x1b[2J\x1b[Hone\r\ntwo\r\nthree\r\nfour");
        pane.sync();
        let on = |pane: &Terminal, line: isize| pane.line(line).text().0.trim_end().to_owned();
        let two = (pane.copy.cursor.line..=1)
            .chain(-10..=1)
            .find(|&line| on(&pane, line) == "two")
            .unwrap_or_else(|| panic!("two is somewhere"));
        pane.scrolling = true;
        pane.copy.cursor = At { line: two, col: 0 };
        pane.copy.anchor = Some(At { line: two, col: 0 });
        for (rows, cols) in [(5, 10), (2, 10), (3, 10)] {
            pane.resize(rows, cols);
            assert_eq!(
                on(&pane, pane.copy.cursor.line),
                "two",
                "the cursor at {rows} rows"
            );
            let anchor = pane.copy.anchor.map_or(isize::MIN, |at| at.line);
            assert_eq!(on(&pane, anchor), "two", "the anchor at {rows} rows");
        }
    }

    #[test]
    fn a_drag_selects_from_its_press_and_a_shift_click_extends_it() {
        let shell = Arc::new(Shell::new(
            ctm_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..Spawn::default()
        };
        let Ok(mut pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.resize(3, 20);
        pane.shared
            .parser()
            .process(b"\x1b[2J\x1b[Hone two\r\nthree four\r\nfive");
        pane.sync();
        pane.scrolling = true;
        let cell = |x, y| ratatui::layout::Position::new(x, y);
        // Down on `two`, dragged to `three`'s end: the selection between.
        pane.select_cells(cell(4, 0), cell(4, 1), Pick::Drag);
        assert_eq!(pane.copy.anchor, Some(pane.at_cell(cell(4, 0))));
        assert_eq!(pane.copy.cursor, pane.at_cell(cell(4, 1)));
        // Shift+click: the same start, a new end.
        pane.select_cells(cell(0, 2), cell(3, 2), Pick::Extend);
        assert_eq!(pane.copy.anchor, Some(pane.at_cell(cell(4, 0))));
        assert_eq!(pane.copy.cursor, pane.at_cell(cell(3, 2)));
        // The gutter's columns are no text: a cell's column is the
        // screen's, right of it.
        pane.gutter = 3;
        assert_eq!(pane.at_cell(cell(5, 0)).col, 2);
        assert_eq!(pane.at_cell(cell(1, 0)).col, 0);
    }

    #[test]
    fn copy_mode_s_places_never_outlive_a_cleared_scrollback_or_a_reset() {
        let shell = Arc::new(Shell::new(
            ctm_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..Spawn::default()
        };
        let Ok(mut pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.resize(2, 10);
        for clear in [&b"\x1b[3J"[..], b"\x1bc"] {
            pane.shared.parser().process(b"a\r\nb\r\nc\r\nd\r\ne\r\nf");
            pane.sync();
            pane.scrolling = true;
            pane.copy.cursor = At { line: -3, col: 0 };
            pane.copy.anchor = Some(At { line: -3, col: 0 });
            pane.shared.parser().process(clear);
            pane.sync();
            let first = {
                let mut parser = pane.shared.parser();
                Lines::new(&mut parser).first()
            };
            assert!(
                pane.copy.cursor.line >= first,
                "{clear:?}: on a line there is"
            );
            assert_eq!(pane.copy.anchor, None, "{clear:?}: the selection dropped");
            pane.scrolling = false;
        }
        // `?` Enter with nothing typed: the last pattern, upward.
        pane.copy.search = pane.searched_for("foo", false);
        let again = pane.searched_for("", true);
        assert_eq!(again.as_ref().map(|search| search.backward), Some(true));
        assert!(again.is_some_and(|search| search.pattern.text() == "foo"));
        // `o` with no selection starts none; with one, swaps its ends.
        pane.scrolling = true;
        pane.swap_ends();
        assert_eq!(pane.copy.anchor, None);
        let (here, there) = (At { line: 1, col: 0 }, At { line: 0, col: 0 });
        pane.copy.cursor = here;
        pane.copy.anchor = Some(there);
        pane.swap_ends();
        assert_eq!((pane.copy.anchor, pane.copy.cursor), (Some(here), there));
    }

    #[test]
    fn a_line_wrapped_at_the_edge_reads_as_one_line() {
        let mut screen = parser(5, 10, 10);
        screen.process(b"error: mismatched types\r\nok\r\n");
        assert_eq!(text_of(&mut screen, 10), "error: mismatched types\nok\n");
    }

    #[test]
    fn recycled_rows_come_back_blank_and_full_width() {
        let mut screen = parser(3, 10, 2);
        screen.process(b"\x1b[41mAAAAAAAAAA\x1b[0m\r\nb\r\nc\r\nd\r\ne\r\nf");
        let text = text_of(&mut screen, 10);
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

    /// The rows a command wrote are the main screen's, read so while an
    /// editor shows the alternate screen.
    #[test]
    fn rows_are_read_from_the_main_screen_while_another_is_shown() {
        let mut screen = parser(4, 20, 100);
        screen.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n\x1b[?1049hEDITOR");
        assert_eq!(
            rows_of(screen.screen(), 0, 6, None),
            ("1\n2\n3\n4\n5\n6\n".to_owned(), 0)
        );
        screen.screen_mut().set_scrollback(2);
        assert_eq!(rows_of(screen.screen(), 4, 6, Some(0)).0, "5\n");
    }

    /// What a command wrote, between its shell's marks (`133;C`, `133;D`)
    /// as the reader keeps them: its output rows read back.
    fn output_of(before: &str, output: &str) -> (String, OutputRows, u64) {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut screen =
            vt100::Parser::new_with_callbacks(size(6), size(20), 100, Events::default());
        screen.process(before.as_bytes());
        screen.process(format!("$ cmd\r\n\x1b]133;C\x07{output}\x1b]133;D;0\x07$ ").as_bytes());
        let mut rows: OutputRows = (None, None);
        let mut began = ((0, 0), false);
        for (osc, _, at) in std::mem::take(&mut screen.callbacks_mut().oscs) {
            match osc {
                crate::osc::Osc::Started(_) => (rows, began) = output_started(at),
                crate::osc::Osc::Ended(..) => rows = output_ended(rows, began, at),
                _ => {}
            }
        }
        let (Some(from), Some((to, cols))) = rows else {
            panic!("no output rows: {rows:?}");
        };
        let text = rows_of(screen.screen(), from, to, cols).0;
        (text, rows, screen.screen().scrolled())
    }

    /// Output is found where the cursor ends above where it began: the
    /// screen cleared or reset, the cursor sent up, the alternate screen
    /// left open; and none where none was written.
    #[test]
    fn output_is_found_where_the_cursor_ends_above_its_start() {
        let filled = "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\n";
        assert_eq!(output_of(filled, "x\r\ny\r\n").0, "x\ny\n");
        assert_eq!(output_of(filled, "").0, "");
        assert_eq!(output_of("", "\x1b[H\x1b[2J\x1b[3Jafter\r\n").0, "after\n");
        assert_eq!(output_of(filled, "\x1b[H\x1b[2Jafter\r\n").0, "after\n");
        assert_eq!(output_of(filled, "\x1bcreset\r\n").0, "reset\n");
        let (text, _, _) = output_of("", "\x1b[3;1Hmoved\r\n");
        assert!(text.ends_with("moved\n"), "{text:?}");
        // An editor opened and closed wrote nothing on the main screen.
        assert_eq!(output_of(filled, "\x1b[?1049hEDIT\x1b[?1049l").0, "");
        // Left open: read from the screen's top.
        let (_, (from, _), top) = output_of(filled, "\x1b[?1049hfull");
        assert_eq!(from, Some(top));
    }

    /// Once its shell said something signed, a command's start or end
    /// not signed is a program's output (`cat` of a file holding one),
    /// not a sign the hooks are lost; a prompt not signed still is.
    #[test]
    fn unsigned_marks_after_a_signed_one_are_output_but_a_prompt() {
        use crate::osc::Osc;
        assert!(unsigned_loses_hooks(&Osc::Prompt, true));
        assert!(unsigned_loses_hooks(&Osc::Prompt, false));
        for mark in [Osc::Started(None), Osc::Ended(Some(0), None)] {
            assert!(!unsigned_loses_hooks(&mark, true), "{mark:?}");
            assert!(unsigned_loses_hooks(&mark, false), "{mark:?}");
        }
        assert!(!unsigned_loses_hooks(&Osc::Cwd("/tmp".into()), true));
        assert!(!unsigned_loses_hooks(&Osc::Cwd("/tmp".into()), false));
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    #[test]
    fn a_wide_character_in_the_last_column_stays_inside_the_pane() {
        let mut parser = tests::parser(2, 4, 0);
        // Three narrow, then a wide one the pane cut at its edge: drawn
        // into a pane three columns wide, the wide one is not drawn.
        parser.process("ab日".as_bytes());
        let area = Rect::new(0, 0, 3, 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 2));
        draw_screen(parser.screen(), area, &mut buf);
        assert_eq!(buf[(2, 0)].symbol(), " ");
        assert_eq!(buf[(1, 0)].symbol(), "b");
    }

    #[test]
    fn a_line_wider_than_the_pane_is_found_by_its_first_row() {
        let mut parser = tests::parser(4, 20, 0);
        let long = "0123456789abcdefghijKLMNOPQRSTUVWXYZ!?";
        parser.process(format!("short\r\n{long}\r\n").as_bytes());
        let mut lines = Lines::new(&mut parser);
        let from = At {
            line: lines.last(),
            col: u16::MAX,
        };
        let whole = Pattern::literal(long).map(|p| lines.search(&p, from, true));
        assert_eq!(whole, Some(None), "rows are searched one by one");
        assert_eq!(first_row(long, 20), "0123456789abcdefghij");
        assert_eq!(first_row("日本語", 5), "日本");
        assert_eq!(first_row("ab", 5), "ab");
        let head = Pattern::literal(first_row(long, 20)).map(|p| lines.search(&p, from, true));
        assert_eq!(head, Some(Some(At { line: 1, col: 0 })));
    }

    #[test]
    fn the_cursor_is_reported_as_xterm_reports_it() {
        let mut parser = tests::parser(5, 5, 0);
        // Written to the last column: the cursor is there, not past it.
        parser.process(b"abcde");
        assert_eq!(parser.screen().cursor_reported(), (0, 4));
        // In origin mode, counted from the scroll region's top.
        parser.process(b"\x1b[2;4r\x1b[?6h\x1b[H");
        assert_eq!(parser.screen().cursor_reported(), (0, 0));
        assert_eq!(parser.screen().cursor_position(), (1, 0));
    }

    #[test]
    fn a_title_however_long_is_held_to_a_bound() {
        // vte keeps at most 1024 bytes of an OSC string (`std` off): a
        // title never ended cannot grow the server without end.
        struct Longest(usize);
        impl vt100::Callbacks for Longest {
            fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
                self.0 = self.0.max(title.len());
            }
        }
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut parser = vt100::Parser::new_with_callbacks(size(2), size(4), 0, Longest(0));
        parser.process(b"\x1b]2;");
        parser.process("A".repeat(1 << 20).as_bytes());
        parser.process(b"\x07");
        let longest = parser.callbacks().0;
        assert!(longest > 0 && longest <= 1024, "{longest}");
    }
}
