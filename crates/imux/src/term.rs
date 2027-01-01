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

use i3tui_tiles::{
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

/// A terminal's commands that take nothing after them.
const WITHOUT_WORDS: [&str; 5] = ["edit", "clear", "buffers", "blocks", "scroll"];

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

/// Marks a pane as saved: still there as it is made, no session came back
/// with it ([`Spawn::alone`]).
pub(crate) const ALONE: &str = "alone";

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
    /// A gated pane brought back from the session's saved layout waits at
    /// its gate still: what opened it (dag, agents) keeps a record and
    /// opens or closes it. Without it, a gated pane brought back runs its
    /// program at once, nothing being there to open its gate.
    pub(crate) restore_gated: bool,
    /// The extension that opens or closes it then (`dag`, `agents`).
    pub(crate) keeper: Option<String>,
    /// It came back from the session's saved layout, at its gate.
    pub(crate) brought_back: bool,
    /// It asks before its command runs: a pane brought back with its
    /// session ([`crate::wrap::ask`]).
    pub(crate) ask: bool,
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
    /// It is shown as an iterm ([`crate::iterm`]): typed into from an
    /// input box at its foot, its output above in blocks. Saved as
    /// `"kind": "iterm"`.
    pub(crate) iterm: bool,
    /// The note its editor writes, by name: made again, the pane has that
    /// note's file anew, as its copy went with the editor before.
    pub(crate) note: Option<String>,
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
        let cwd = saved.get("cwd").and_then(crate::proto::folder::read);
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
            restore_gated: flag("restore_gated"),
            keeper: saved
                .get("keeper")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            brought_back: flag("brought_back"),
            ask: flag("ask"),
            no_echo: flag("no_echo"),
            size: saved.get("size").and_then(size_of),
            owns: saved.get("owns").and_then(serde_json::Value::as_u64),
            note: saved
                .get("note")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            iterm: saved.get("kind").and_then(serde_json::Value::as_str)
                == Some(crate::iterm::KIND),
        }
    }

    /// What a pane saves of it.
    pub(crate) fn to_saved(&self) -> serde_json::Value {
        let mut saved = serde_json::Map::new();
        if !self.command.is_empty() {
            saved.insert("command".to_owned(), self.command.clone().into());
        }
        if let Some(cwd) = &self.cwd {
            saved.insert("cwd".to_owned(), crate::proto::folder::value(cwd));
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
            if self.restore_gated {
                saved.insert("restore_gated".to_owned(), true.into());
                if let Some(keeper) = &self.keeper {
                    saved.insert("keeper".to_owned(), keeper.clone().into());
                }
                if self.brought_back {
                    saved.insert("brought_back".to_owned(), true.into());
                }
            }
        }
        if self.ask {
            saved.insert("ask".to_owned(), true.into());
        }
        if self.no_echo {
            saved.insert("no_echo".to_owned(), true.into());
        }
        if let Some(size) = self.size {
            let (rows, cols): (u16, u16) = size.into();
            saved.insert("size".to_owned(), serde_json::json!([rows, cols]));
        }
        if let Some(note) = &self.note {
            saved.insert("note".to_owned(), note.clone().into());
        }
        if self.iterm {
            saved.insert("kind".to_owned(), crate::iterm::KIND.into());
        }
        saved.into()
    }

    /// Whether `imux task-wrap` runs it.
    const fn wrapped(&self) -> bool {
        self.split || self.gate || self.no_echo || self.ask
    }

    /// What a pane brought back from the session's saved layout runs: a
    /// gated pane opened `restore_gated` waits at its gate still (its
    /// `gate` kept): its program runs when what opened it says (a dag
    /// run, its pipes connected), never because the session came back
    /// without it; what keeps its record (dag, agents) opens or closes
    /// it. Any other gated pane comes back running its program: nothing
    /// would ever open its gate.
    pub(crate) fn to_restore(&self) -> Self {
        let mut spawn = self.clone();
        if !spawn.restore_gated {
            spawn.gate = false;
        }
        spawn.brought_back = spawn.gate;
        spawn
    }

    /// What a pane made again alone (`undo`) runs: its command once asked
    /// about, as a session brought back asks ([`Spawn::done_twice`]). What
    /// would open its gate does so only as a session comes back, so it
    /// asks instead. A note's editor opens the note again.
    pub(crate) fn alone(mut self, saved: Option<&serde_json::Value>) -> Self {
        if saved.is_some_and(|saved| saved[ALONE] == true) {
            self.ask |= self.gate || (self.note.is_none() && self.done_twice());
            self.gate = false;
            self.restore_gated = false;
            self.keeper = None;
            self.brought_back = false;
        }
        self
    }

    /// Whether running it again may do something twice (a deploy, a mail
    /// sent): a command, not a shell alone, nor imux's own way into the
    /// mesh (`:forward`, `:proxy`), which only listens here and what uses
    /// its port expects back.
    pub(crate) fn done_twice(&self) -> bool {
        let forwards = matches!(
            self.command.as_slice(),
            [program, mesh, what, ..]
                if std::path::Path::new(program).file_stem().is_some_and(|name| name == "imux")
                    && mesh == "mesh"
                    && matches!(what.as_str(), "forward" | "proxy")
        );
        !self.command.is_empty() && !is_shell(&self.command) && !forwards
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
    /// How many erases came before ([`erases`]).
    erases: u64,
    alternate: bool,
    /// What its row said up to there ([`row_said`]).
    said: u64,
}

impl Events {
    /// The program's title is now `title`.
    fn retitle(&mut self, title: &str) {
        let title = &title[..title.floor_char_boundary(crate::osc::MOST_SHOWN)];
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
                erases: erases(screen),
                alternate: screen.alternate_screen(),
                said: row_said(screen, row_of(screen), screen.main_cursor_position().1),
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

/// How many ended commands a pane keeps the records of ([`Ended`]).
const KEPT_ENDED: usize = 8;

/// A command its shell said ended (OSC 133;D), or that ended unsaid (a
/// prompt drawn, or the hooked shell replaced, while it ran), kept among
/// the last [`KEPT_ENDED`] by its number (the `ended` count it made).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ended {
    /// Its number: the first ended is 1.
    number: u64,
    /// Its exit code, when said.
    code: Option<u32>,
    /// How long it ran, in milliseconds, when its start was seen.
    took: Option<u64>,
    /// Where its output was.
    output: OutputRows,
    /// Its prompt's and command line's rows, from up to (not with).
    line: Option<LineRows>,
    /// The numbering its rows are counted in ([`MarkedAt`]).
    numbering: (u64, u64),
    /// Its shell never said it ended: it was found ended (a prompt
    /// drawn, the shell replaced by `exec`), its exit code unknown.
    unsaid: bool,
    /// It ended on the alternate screen (an editor, a pager, a
    /// `printf '\e[?1049h'` left open): what it wrote there is no row of
    /// the main screen's, `output` holds only what it wrote before.
    alternate: bool,
}

impl Ended {
    /// As `pane.list`'s status gives it (`shell.recent`): its rows only
    /// while they are still counted as they were (`numbering`).
    fn json(&self, numbering: (u64, u64), erased: &[(u64, u64)]) -> serde_json::Value {
        let same = self.numbering == numbering;
        serde_json::json!({
            "ended": self.number,
            "exit_code": self.code,
            "ms": self.took,
            "output_rows": if same { rows_json(self.output) } else { serde_json::Value::Null },
            "line_rows": self.line.and_then(|line| line_there(&line, numbering, erased)),
            "unsaid": self.unsaid,
            "alternate": self.alternate,
        })
    }
}

/// `ended` kept in `recent`, the oldest let go past [`KEPT_ENDED`].
fn keep_ended(recent: &mut std::collections::VecDeque<Ended>, ended: Ended) {
    recent.push_back(ended);
    while recent.len() > KEPT_ENDED {
        recent.pop_front();
    }
}

/// Output rows as `pane.read`'s `rows` takes them: `[from, to]`, or
/// `[from, to, columns]` when its last row is the command's only up to a
/// column; `to` null while it runs.
fn rows_json((from, to): OutputRows) -> serde_json::Value {
    match to {
        Some((to, Some(col))) => serde_json::json!([from, to, col]),
        Some((to, None)) => serde_json::json!([from, to]),
        None => serde_json::json!([from, null]),
    }
}

/// A command's prompt's and line's rows (from, up to), and the
/// numbering they are counted in ([`MarkedAt`])
/// (and how many erases of the screen came before: gone once a later one
/// began above their end).
type LineRows = ((u64, u64), (u64, u64), u64);

/// `line`'s rows, while they are counted in `numbering` and not erased
/// since ([`vt100::Screen::erased`]): what is there after is another's.
fn line_there(line: &LineRows, numbering: (u64, u64), erased: &[(u64, u64)]) -> Option<[u64; 2]> {
    let ((from, to), at, before) = *line;
    let gone = erased
        .iter()
        .any(|&(which, row)| which > before && row < to);
    (at == numbering && !gone).then_some([from, to])
}

/// How many times `screen` was erased to its end.
fn erases(screen: &vt100::Screen) -> u64 {
    screen.erased().last().map_or(0, |(which, _)| *which)
}

/// How many commands' prompt and line rows a pane keeps ([`LineRows`]):
/// far more than the records of [`KEPT_ENDED`], rows only, so a wait for
/// text leaves out lines typed long ago that are still on the screen or
/// in its scrollback.
const KEPT_LINES: usize = 256;

mod iterm_pane;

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
    /// Its program was waited for (reaped), set while `child` is locked:
    /// its pid, and its process group's id with it, free to be another's.
    reaped: AtomicBool,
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
    /// hooked to say so) exiting non-zero ([`i3tui_tiles::Component::failures`]).
    failures: std::sync::atomic::AtomicU64,
    /// The pattern its output is watched for (`:/ ERROR`), read by its
    /// reader as lines end.
    watch: Mutex<Option<crate::copy::Pattern>>,
    /// How many lines it showed matching the watch
    /// ([`i3tui_tiles::Component::matches`]).
    matches: std::sync::atomic::AtomicU64,
    /// When the command its shell said started began (OSC 133;C), until
    /// it ends.
    running_since: Mutex<Option<std::time::Instant>>,
    /// How many marks its shell wrote (OSC 133: a prompt, a command
    /// started or ended): a shell hooked to say how its commands end has
    /// written one once it ran one.
    marks: std::sync::atomic::AtomicU64,
    /// Whether its shell said a command started or ended (133;C, 133;D):
    /// a shell not given the hooks says how its commands end once it
    /// has, never for a prompt mark alone (a program's `printf` of one).
    commands_said: AtomicBool,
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
    /// The program image that said something signed first: a digest of
    /// the environment it was started with (`/proc/PID/environ`), which
    /// only an `exec` changes ([`replaced`]). None until then, or where
    /// the system does not tell. Taken again at each folder it says
    /// (once a prompt) and whenever it speaks after the hooks were lost:
    /// a shell `exec`ed that took the secret with it is the image then.
    image: Mutex<Option<u64>>,
    /// The last look at whether the shell was replaced ([`replaced`]),
    /// for the command said running since the first instant, taken at
    /// the second: looked at again only [`REPLACED_EVERY`] after, however
    /// many marks come meanwhile ([`replaced_lately`]).
    replaced_seen: Mutex<Option<(std::time::Instant, std::time::Instant, Option<bool>)>>,
    /// Whether a thread watches the command said running
    /// ([`watch_running`]).
    watching: AtomicBool,
    /// Whether its marks, not signed, said a command they said started
    /// (133;C) ended with an exit code (133;D with one): an integration
    /// of its own, a remote's, that says its ends, so a start it says is
    /// not taken to be stale however quiet the command is
    /// ([`STALE_START_MS`]). A lone end says nothing of the kind; a
    /// prompt drawn while a start ran, its end unsaid, takes it back.
    ends_said: AtomicBool,
    /// How many commands its shell said started (133;C), as believed: a
    /// call that typed one knows its own started.
    started: std::sync::atomic::AtomicU64,
    /// Where a prompt came that was drawn unsigned while a command the
    /// hooked shell said started ran, where the system does not tell
    /// whether the shell was replaced: the hooks taken to be lost only
    /// once the pane went quiet with its shell idle in front and nothing
    /// signed followed ([`suspect_prompt`]); a signed mark clears it.
    suspect: Mutex<Option<MarkedAt>>,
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
    /// [`KEPT_ENDED`] of them, each by its number: what an agent waiting
    /// for a command reads, its own however many end right after it.
    ended: std::sync::atomic::AtomicU64,
    recent: Mutex<std::collections::VecDeque<Ended>>,
    /// The rows of the command started last's prompt and line (from
    /// where its prompt began up to its output), and the numbering they
    /// are counted in: text an agent typed, not output.
    line_rows: Mutex<Option<LineRows>>,
    /// The last [`KEPT_LINES`] commands' prompt and line rows, oldest
    /// first: what was typed, never what a wait looks for.
    typed_lines: Mutex<std::collections::VecDeque<LineRows>>,
    /// The last [`KEPT_LINES`] commands its shell said started, oldest
    /// first, as an iterm shows them: each a block of its output under
    /// its command, how it ended, how long it took and where it ran.
    said: Mutex<std::collections::VecDeque<iterm_pane::Said>>,
    /// The line an iterm's box last sent the shell, until a command
    /// starts: what that command is, when the shell does not say.
    box_sent: Mutex<Option<String>>,
    /// Where the prompt shown began (a command's end, its shell's folder
    /// said or its prompt mark, whichever came last), and its numbering.
    prompt_row: Mutex<Option<(u64, (u64, u64))>>,
    /// Its progress, as it says (OSC 9;4).
    progress: Mutex<Option<i3tui_tiles::Progress>>,
    /// The folder it says it is in (OSC 7): trusted over its process's,
    /// which a remote shell's is not.
    osc_cwd: Mutex<Option<PathBuf>>,
    /// What caused what it does ([`Causes`]).
    caused: Mutex<Caused>,
    /// Something but Enter reached its input since its shell last said
    /// a command ended ([`ended_said`]): an integration saying only ends
    /// says one at every Enter, an empty one too, its last code again.
    line_typed: AtomicBool,
    /// What a person or a caller last typed left a line unfinished: keys
    /// after its last Enter (or Ctrl+C). A startup script waiting for the
    /// shell's editor is not typed then: a line editor reads keys one at a
    /// time, so `git sta` half typed leaves nothing waiting on the
    /// terminal, and the script would run glued on after it.
    line_open: AtomicBool,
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
            reaped: AtomicBool::new(false),
            code: Mutex::new(None),
            closed: AtomicBool::new(false),
            title: Mutex::new(None),
            bell: AtomicBool::new(false),
            failures: std::sync::atomic::AtomicU64::new(0),
            watch: Mutex::new(None),
            matches: std::sync::atomic::AtomicU64::new(0),
            running_since: Mutex::new(None),
            marks: std::sync::atomic::AtomicU64::new(0),
            commands_said: AtomicBool::new(false),
            given_hooks,
            hook_token,
            hook_file: Mutex::new(hook_file),
            signed_seen: AtomicBool::new(false),
            hooks_lost: AtomicBool::new(false),
            image: Mutex::new(None),
            replaced_seen: Mutex::new(None),
            watching: AtomicBool::new(false),
            ends_said: AtomicBool::new(false),
            started: std::sync::atomic::AtomicU64::new(0),
            suspect: Mutex::new(None),
            output_rows: Mutex::new((None, None)),
            output_began: Mutex::new(((0, 0), false)),
            waiting: std::sync::atomic::AtomicU64::new(0),
            ended: std::sync::atomic::AtomicU64::new(0),
            recent: Mutex::new(std::collections::VecDeque::new()),
            line_rows: Mutex::new(None),
            typed_lines: Mutex::new(std::collections::VecDeque::new()),
            said: Mutex::new(std::collections::VecDeque::new()),
            box_sent: Mutex::new(None),
            prompt_row: Mutex::new(None),
            progress: Mutex::new(None),
            osc_cwd: Mutex::new(None),
            caused: Mutex::new(Caused::default()),
            line_typed: AtomicBool::new(false),
            line_open: AtomicBool::new(false),
        }
    }

    /// A command its shell said ended at `at` (or found ended there,
    /// `unsaid`), with `code` after `took` ms: its output's rows found,
    /// its record kept. Kept before it is counted (`ended`): a reader
    /// seeing the count go up finds this one's record by its number.
    fn keep_ended(&self, code: Option<u32>, took: Option<u64>, at: MarkedAt, unsaid: bool) {
        // What its end makes is heard in its cause ([`Shared::cause`]).
        lock(&self.caused).ended = Some((
            std::time::Instant::now(),
            self.started.load(Ordering::Acquire),
        ));
        let began = *lock(&self.output_began);
        let mut rows = lock(&self.output_rows);
        *rows = output_ended(*rows, began, at);
        let output = *rows;
        drop(rows);
        // Its line's rows, when they are counted as its end's.
        let line = lock(&self.line_rows).filter(|(_, numbering, _)| *numbering == at.numbering);
        *lock(&self.prompt_row) = Some((at.row, at.numbering));
        let shown = code.filter(|code| !is_stop(*code));
        iterm_pane::said_ended(&mut lock(&self.said), shown, took, output, at);
        keep_ended(
            &mut lock(&self.recent),
            Ended {
                number: self.ended.load(Ordering::Acquire) + 1,
                code,
                took,
                output,
                line,
                numbering: at.numbering,
                unsaid,
                alternate: at.alternate,
            },
        );
    }

    /// A command's prompt and line kept among the last [`KEPT_LINES`].
    fn keep_line(&self, line: LineRows) {
        let mut lines = lock(&self.typed_lines);
        lines.push_back(line);
        while lines.len() > KEPT_LINES {
            lines.pop_front();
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
    /// one saying things; or not given them, it said of its own that a
    /// command started or ended (a prompt mark alone says nothing of how
    /// commands end).
    fn hooked(&self) -> bool {
        if self.given_hooks {
            self.signed_seen.load(Ordering::Acquire) && !self.hooks_lost.load(Ordering::Acquire)
        } else {
            self.commands_said.load(Ordering::Acquire)
        }
    }
}

impl Shared {
    /// Something reached its input ([`Terminal::send`]) in `cause`. A
    /// command its shell said started since what came before it began
    /// with that: kept as the command's cause, so what is typed while it
    /// runs (an answer to its question) leaves it the command's.
    fn reached(&self, cause: Option<Chain>) {
        let started = self.started.load(Ordering::Acquire);
        let mut caused = lock(&self.caused);
        if let Some((before, _, then)) = caused.last
            && then < started
        {
            caused.command = Some((started, before));
        }
        caused.last = Some((cause, std::time::Instant::now(), started));
        // Answers to the command now running: counted while a script
        // types them, the count started over by each command and by a
        // person's typing.
        let (command, answers) = caused.answers;
        caused.answers = match cause {
            Some(_) if command == started => (started, answers.saturating_add(1)),
            Some(_) => (started, 1),
            None => (started, 0),
        };
    }

    /// `bytes` reached its input: a line typed, unless they are Enter
    /// alone ([`Shared::line_typed`]).
    fn typed_in(&self, bytes: &[u8]) {
        if bytes.iter().any(|byte| !matches!(byte, b'\r' | b'\n')) {
            self.line_typed.store(true, Ordering::Release);
        }
    }

    /// The chain what it does now is caused in, if a script caused it.
    /// While its shell says a command runs: what started the command
    /// (an answer typed to it is no new cause: a watcher answering each
    /// question of one program is not a chain going deeper), for its
    /// first [`ANSWERS_KEPT`] answers a script typed (since it began or a
    /// person last typed to it): past those, each answer is its own
    /// cause, a chain one deeper, so a watcher typing what it watches for
    /// into a shell or REPL the command runs (`bash`, `ssh`, `python3`)
    /// stops at the depth limit as anywhere else. So it stays for
    /// [`crate::script::TOLD_FOR`] after the command ended, nothing typed
    /// since: what its end makes (`pane.failed`, its history entry) is
    /// heard in its chain, however long it ran; where its shell says only
    /// ends, the command's is what reached its input before it. Else what
    /// last reached its input within [`crate::script::TOLD_FOR`], as a
    /// shell not hooked says nothing of its commands. Failing those, the
    /// chain it was opened in.
    fn cause(&self) -> Option<Chain> {
        let started = self.started.load(Ordering::Acquire);
        let hooked = self.hooked();
        let running = hooked && lock(&self.running_since).is_some();
        let caused = lock(&self.caused);
        let typed = caused.last.and_then(|(cause, at, then)| {
            // Its command ended a moment ago, nothing typed since.
            let ending = hooked
                && caused.ended.is_some_and(|(end, number)| {
                    number == started && at <= end && end.elapsed() < crate::script::TOLD_FOR
                });
            if ending && started == 0 {
                // No start ever said (an integration saying only ends):
                // the command was what reached its input before its end.
                cause
            } else if !running && !ending {
                (at.elapsed() < crate::script::TOLD_FOR)
                    .then_some(cause)
                    .flatten()
            } else if then < started
                || caused.answers.0 == started && caused.answers.1 > ANSWERS_KEPT
            {
                cause
            } else {
                caused
                    .command
                    .filter(|(number, _)| *number == started)
                    .and_then(|(_, cause)| cause)
            }
        });
        typed.or(caused.opened)
    }
}

/// A chain of what the scripts do ([`crate::script::Chain`]).
type Chain = crate::script::Chain;

/// What caused what a terminal does: what last reached its input and
/// what started the command its shell runs, each with the cause in
/// effect then ([`crate::script::cause_now`]: a script's chain; none, a
/// person's or the session's own), and the chain it was opened in.
#[derive(Debug, Default)]
struct Caused {
    /// The chain a script opened it in, if one did.
    opened: Option<Chain>,
    /// What last reached its input: its cause, when, and how many
    /// commands its shell had said started by then.
    last: Option<(Option<Chain>, std::time::Instant, u64)>,
    /// The command its shell runs (its number: `started` once it began)
    /// and the cause of what reached its input last before it began.
    command: Option<(u64, Option<Chain>)>,
    /// The command number its shell had said started when a script last
    /// typed into it, and how many times a script typed since that
    /// command began or a person last typed ([`ANSWERS_KEPT`]).
    answers: (u64, u32),
    /// When the command its shell runs last ended (said or found), and
    /// its number ([`Shared::keep_ended`]).
    ended: Option<(std::time::Instant, u64)>,
}

/// How many answers a script types to one command (since it began or a
/// person last typed to it) are heard in the command's own chain, no
/// deeper ([`Shared::cause`]): enough for a program asking many
/// questions; past it, each answer goes one deeper, so a loop through
/// a shell or REPL the command runs stops at the depth limit.
const ANSWERS_KEPT: u32 = 64;

/// The session's terminals by number, for what they do to be heard in
/// what caused it ([`Causes::of`]): the one place a terminal's cause is
/// kept. Its input's side is kept by the one way into it
/// ([`Terminal::send`]), whatever typed (a person's key, `pane send`,
/// `pane.type`, `imux::send`, a startup script), so no way of typing
/// can forget it.
#[derive(Default)]
pub(crate) struct Causes(Mutex<std::collections::HashMap<u64, Arc<Shared>>>);

impl Causes {
    /// Terminal `id` opened: kept till its end is heard ([`Self::forget`]).
    /// Those whose pane and reader are gone with no end heard go now.
    fn keep(&self, id: u64, shared: &Arc<Shared>) {
        let mut kept = lock(&self.0);
        kept.retain(|_, shared| Arc::strong_count(shared) > 1);
        kept.insert(id, Arc::clone(shared));
    }

    /// The chain what terminal `id` does now is caused in, if a script
    /// caused it ([`Shared::cause`]).
    pub(crate) fn of(&self, id: u64) -> Option<Chain> {
        let shared = lock(&self.0).get(&id).map(Arc::clone)?;
        shared.cause()
    }

    /// Terminal `id` was opened by a script, in `chain`.
    pub(crate) fn opened(&self, id: u64, chain: Chain) {
        if let Some(shared) = lock(&self.0).get(&id) {
            lock(&shared.caused).opened = Some(chain);
        }
    }

    /// Terminal `id`'s end was heard: nothing it does is left to hear.
    pub(crate) fn forget(&self, id: u64) {
        lock(&self.0).remove(&id);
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
    /// The question a pane brought back asks was answered
    /// ([`Self::asking`]).
    answered: AtomicBool,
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
    /// ([`Events::resets`]), its epoch (scrollback cleared, `ESC c`) and
    /// whether the alternate screen showed (each numbers its own lines).
    resets: (u64, u64, bool),
    /// Copy mode's cursor, selection and search.
    copy: Copy,
    /// Where the mouse last went down in it, a cell of its inside (the
    /// gutter's too): a drag selects from there.
    press: Option<(At, u64)>,
    /// The screen's numbering it went down in, as in `resets`.
    press_in: (u64, u64, bool),
    /// The line numbers' gutter's width, as last drawn: the mouse's
    /// cells are the pane's inside's, the screen's start right of it.
    gutter: u16,
    /// The program's directory as last asked, and when: asked at most
    /// every [`CWD_EVERY`] where asking runs a program.
    cwd: std::cell::RefCell<Option<(std::time::Instant, Option<PathBuf>)>>,
    /// The host its foreground program is on, as last asked, and when.
    host: std::cell::RefCell<Option<(std::time::Instant, Option<Remote>)>>,
    /// Its foreground program's name as last asked: when, and of which
    /// process group's leader ([`kept_program`]).
    program: std::cell::RefCell<KeptProgram>,
    /// The session's side: its paste buffers.
    shell: Arc<Shell>,
    /// Its input box and blocks, while it is shown as an iterm.
    iterm: Option<Box<iterm_pane::ItermPane>>,
    /// The session's colours, for what is not its program's.
    theme: i3tui_tiles::Theme,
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
    /// The selection dropped, all its lines gone from the scrollback: what
    /// copies it next says so, never another line taken for it.
    lost: bool,
    /// The selection takes whole lines.
    lines: bool,
    /// The last search.
    search: Option<LastSearch>,
    /// A search being typed: its text, and whether it goes up.
    typing: Option<(i3tui_tiles::LineEdit, bool)>,
    /// Up and Down through the searches typed before, as every line
    /// typed in steps through its own.
    recall: i3tui_tiles::Recall,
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
        rows_json(*lock(&self.shared.output_rows))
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
        shell.hold_new(pid);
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
        shell.causes.keep(id, &shared);
        let reading = read_output(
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
        if let Err(why) = reading {
            // No one would read it: it is not left running.
            shell.streams.remove_terminal(id);
            let mut child = lock(&shared.child);
            let _ = child.kill();
            let _ = child.wait();
            shared.reaped.store(true, Ordering::Release);
            return Err(format!("{}: {why}", spawn.program()));
        }
        let iterm = spawn
            .iterm
            .then(|| Box::new(iterm_pane::ItermPane::new(shell)));
        Ok(Self {
            id,
            iterm,
            theme: i3tui_tiles::Theme::default(),
            spawn: Spawn { cwd, ..spawn },
            answered: AtomicBool::new(false),
            shared,
            writer,
            master: pair.master,
            pid,
            size: size.into(),
            cursor: None,
            scrolling: false,
            offset: 0,
            scrolled: 0,
            resets: (0, 0, false),
            copy: Copy::default(),
            press: None,
            press_in: (0, 0, false),
            gutter: 0,
            cwd: std::cell::RefCell::new(None),
            host: std::cell::RefCell::new(None),
            program: std::cell::RefCell::new(None),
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
        let faint = self.theme.dim();
        let here = i3tui_tiles::Theme::coloured(self.theme.focused).add_modifier(Modifier::BOLD);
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
        // The count is the main screen's: rows it pulled back moved none
        // of the alternate screen's, which copy mode reads while shown.
        let after = if parser.screen().alternate_screen() {
            before
        } else {
            parser.screen().scrolled()
        };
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

    /// Writes `bytes` to the program, back at the live screen: the one
    /// way anything typed reaches it (a test holds it so), kept with the
    /// cause in effect ([`Shared::reached`]), so what it does next is
    /// heard in that cause, however it was typed.
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.offset > 0 {
            self.offset = 0;
            self.shared.parser().screen_mut().set_scrollback(0);
        }
        self.shared.reached(crate::script::cause_now());
        self.shared.typed_in(bytes);
        if let Some(&last) = bytes.last() {
            let open = !matches!(last, b'\r' | b'\n' | 0x03);
            self.shared.line_open.store(open, Ordering::Release);
        }
        // Straight in, at once, a startup script waiting or not: a
        // shell's files asking (a passphrase) get the answer, a Ctrl+C
        // stops them.
        write_all(&self.writer, bytes)
    }

    /// The person's own keys, sent: kept in the input history only once
    /// the program took them, so a key that never reached it (its input
    /// closed, full) is never recorded as typed.
    fn send_keys(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.send(bytes)?;
        self.shell.typed().key(self.id, bytes, now_ms());
        Ok(())
    }

    /// Typed into the pane by a command (`send`, `key`: a person's or a
    /// caller's): copy mode left first, as tmux does (typing moves the
    /// view to the live screen, which copy mode's lines would not
    /// follow), and a refusal said. Whether the program took them.
    fn typed(&mut self, bytes: &[u8], pane: &mut PaneCtx<'_>) -> bool {
        if self.scrolling {
            self.set_scrolling(false, pane);
        }
        if self.exited() && reap(&self.shared, &mut **lock(&self.shared.child)) {
            pane.fail("not typed: its program has ended");
            return false;
        }
        match self.send(bytes) {
            Ok(()) => true,
            Err(err) => {
                pane.fail(format!("not typed: {err}"));
                false
            }
        }
    }

    /// `text` pasted: into an iterm's box, to run when Enter says, else
    /// typed into the program as every byte for it is (out of copy mode
    /// first). Whether the program took it now.
    fn paste_in(&mut self, text: &str, pane: &mut PaneCtx<'_>) -> bool {
        if self.iterm_paste(text) {
            return false;
        }
        let bracketed = self.shared.parser().screen().bracketed_paste();
        self.typed(&pasted(text, bracketed), pane)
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
        if !self.scrolling {
            if how != Pick::Drag {
                return;
            }
            self.set_scrolling(true, pane);
        }
        self.select_cells(cell, how);
    }

    /// The button went down on `cell`: kept, for a drag from it.
    fn pressed_at(&mut self, cell: ratatui::layout::Position) {
        let (scrolled, numbering) = {
            let parser = self.shared.parser();
            (parser.screen().scrolled(), numbering(&parser))
        };
        self.press = Some((self.at_cell(cell), scrolled));
        self.press_in = numbering;
    }

    /// The line and column a drag went down on, wherever output moved
    /// that line since.
    fn pressed(&self) -> Option<At> {
        let (at, was) = self.press?;
        let (now, first) = {
            let mut parser = self.shared.parser();
            let now = parser.screen().scrolled();
            (now, Lines::new(&mut parser).first())
        };
        let up = isize::try_from(now.wrapping_sub(was).cast_signed()).unwrap_or(0);
        let line = at.line.saturating_sub(up);
        // Gone from the scrollback: the start of what is left.
        Some(if line < first {
            At {
                line: first,
                col: 0,
            }
        } else {
            At { line, ..at }
        })
    }

    /// In SCROLL mode, the selection from a drag's press, else from the
    /// selection's start or the cursor, to `cell`.
    fn select_cells(&mut self, cell: ratatui::layout::Position, how: Pick) {
        self.sync();
        // What a Shift+click would move the end of is gone: said as it is
        // copied, never begun anew from wherever the cursor was put.
        if self.copy.lost && how == Pick::Extend {
            return;
        }
        // Nor is the line a drag went down on there any more, once the
        // screen was made anew or the other shown.
        if how == Pick::Drag && self.press.is_some() && self.press_in != self.resets {
            self.copy.lost = true;
            return;
        }
        if self.copy.anchor.is_none() {
            self.copy.lines = false;
            self.copy.anchor = Some(match how {
                // Down on a wide character's right half: from its start,
                // as every place copy mode keeps is, or it is left out.
                Pick::Drag => {
                    let at = self.pressed().unwrap_or_else(|| self.at_cell(cell));
                    let col = self.line(at.line).char_start(at.col);
                    At { col, ..at }
                }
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
            let resets = numbering(&parser);
            let screen = parser.screen();
            let (now, scrolled) = (screen.scrollback(), screen.scrolled());
            let lines = Lines::new(&mut parser);
            (now, scrolled, (lines.first(), lines.last()), resets)
        };
        // The screen made anew (a parser fault, the scrollback cleared,
        // `ESC c`) or the other screen shown: its numbering started
        // again, so places kept in the old one mean nothing in it. The
        // selection is dropped and the cursor put on the screen, never
        // moved by a count compared across the two numberings.
        let alternate = resets.2;
        if resets != self.resets {
            self.resets = resets;
            self.scrolled = scrolled;
            self.offset = now;
            if self.copy.anchor.take().is_some() {
                self.copy.lost = true;
            }
            return (first, last);
        }
        // Up by the rows pushed, down by the rows a taller screen pulled
        // back out of the scrollback. The count is the main screen's:
        // the alternate screen's lines, read while it shows, moved none.
        #[allow(clippy::cast_possible_wrap, reason = "a count's change, either way")]
        let moved = if alternate {
            0
        } else {
            scrolled.wrapping_sub(self.scrolled) as i64
        };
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
        let gone = |line: isize| line.saturating_sub(lines) < first;
        if self.copy.anchor.is_some_and(|anchor| gone(anchor.line)) && gone(at.line) {
            self.copy.anchor = None;
            self.copy.lost = true;
        }
        // An end whose line is gone is at the start of what is left.
        let cut = self.copy.anchor.is_some() && gone(at.line);
        self.put_cursor(At {
            line: back(at.line),
            col: if cut { 0 } else { at.col },
        });
        if let Some(anchor) = &mut self.copy.anchor {
            if gone(anchor.line) {
                anchor.col = 0;
            }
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
        self.copy.lost = false;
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

    /// What `read` makes of the lines, copy mode's places on the very
    /// lines they were put on: output that came between the two is
    /// followed first.
    fn in_step<T>(&mut self, read: impl Fn(&mut Lines<'_, Events>, &Copy) -> T) -> T {
        let mut tries = 0;
        loop {
            self.sync();
            let mut parser = self.shared.parser();
            let reset = parser.callbacks().resets;
            let screen = parser.screen();
            let still = screen.scrolled() == self.scrolled
                && (reset, screen.epoch(), screen.alternate_screen()) == self.resets;
            tries += 1;
            if still || tries == 100 {
                return read(&mut Lines::new(&mut parser), &self.copy);
            }
        }
    }

    /// Whether the selection went from the scrollback before it was copied,
    /// said once.
    fn lost(&mut self, pane: &mut PaneCtx<'_>) -> bool {
        let lost = std::mem::take(&mut self.copy.lost);
        if lost {
            pane.say("not copied: the selection went from the scrollback");
        }
        lost
    }

    /// Copies the selection (the cursor's line when there is none) and
    /// leaves copy mode: to the clipboard and a new paste buffer.
    fn copy(&mut self, whole_line: bool, pane: &mut PaneCtx<'_>) -> Outcome {
        let text = self.in_step(|shown, copy| {
            let (anchor, lines) = match copy.anchor {
                Some(anchor) if !whole_line => (anchor, copy.lines),
                _ => (copy.cursor, true),
            };
            shown.between(anchor, copy.cursor, lines)
        });
        if !whole_line && self.lost(pane) {
            return Outcome::Handled;
        }
        let back = self.leave_copy(pane);
        if text.is_empty() {
            return back;
        }
        pane.say(format!("copied {} characters", text.chars().count()));
        self.shell.keep(text.clone());
        self.shell.tile_after_copy(back);
        Outcome::Copy(text)
    }

    /// Copy mode left: a pane floated to show a line (`reveal`) is to go
    /// back in the tiling, by what this gives.
    fn leave_copy(&mut self, pane: &mut PaneCtx<'_>) -> Outcome {
        let back = std::mem::take(&mut self.copy.float_back);
        self.set_scrolling(false, pane);
        if back {
            Outcome::Host(crate::server::tile_back(self.id))
        } else {
            Outcome::Handled
        }
    }

    /// The selection (the line, with none) copied, and kept in the input
    /// history as a snippet, its lines and all, for `:input` to paste.
    fn keep_snippet(&mut self, pane: &mut PaneCtx<'_>) -> Outcome {
        let text = self.in_step(|shown, copy| {
            let (anchor, lines) = copy
                .anchor
                .map_or((copy.cursor, true), |anchor| (anchor, copy.lines));
            shown.between(anchor, copy.cursor, lines)
        });
        if self.lost(pane) {
            return Outcome::Handled;
        }
        let back = self.leave_copy(pane);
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
                self.shell.tile_after_copy(back);
                Outcome::Copy(text)
            }
            None if text.trim().is_empty() => back,
            None => {
                pane.say("not kept: the input history is off (input-history on)");
                back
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
        let found = self.in_step(|shown, copy| shown.search(&pattern, copy.cursor, backward));
        match found {
            Some(at) => self.move_to(at),
            None => pane.say(format!("not found: {}", pattern.text())),
        }
        found.is_some()
    }

    /// Goes to the newest line that is `text` (a line the finder read,
    /// wrapped over rows or not), its first row the search for it.
    fn go_to_last(&mut self, text: &str) {
        let cols = self.size.1;
        let found = self.in_step(|lines, _| {
            newest_line(lines, text).or_else(|| {
                // Rows written wider than the pane is now were cut to its
                // width: the line's first row is all there is to find.
                let head = first_row(text, cols);
                let whole = head.len() == text.len();
                let from = At {
                    line: lines.last(),
                    col: u16::MAX,
                };
                let at = lines.search(&Pattern::row(head, whole)?, from, true)?;
                Some((at, head.to_owned(), whole))
            })
        });
        if let Some((at, head, whole)) = found {
            if let Some(pattern) = Pattern::row(&head, whole) {
                self.copy.search = Some(LastSearch::new(pattern, true));
            }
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
            i3tui_tiles::Key::Up | i3tui_tiles::Key::Down if !chord.alt && !chord.modifier => {
                let history = self.shell.searches();
                self.copy
                    .recall
                    .step(text, chord.key == i3tui_tiles::Key::Up, &history);
                return;
            }
            i3tui_tiles::Key::Enter => {
                let (text, backward) = (text.text().to_owned(), *backward);
                self.shell.searched(&text);
                self.copy.recall.reset();
                self.copy.typing = None;
                if let Some(search) = self.searched_for(&text, backward) {
                    self.copy.search = Some(search);
                }
                self.search_next(false, pane);
            }
            i3tui_tiles::Key::Esc => self.copy.typing = None,
            // Ctrl+c leaves as Esc, as in every line typed in.
            i3tui_tiles::Key::Char('c') if chord.ctrl => self.copy.typing = None,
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
        let matches = lines.matched(pattern, top, area.height);
        for &(row, ..) in &matches {
            buf.set_style(Rect::new(area.x, area.y + row, area.width, 1), tinted);
        }
        for (row, col, width) in matches {
            for c in col..col.saturating_add(width).min(area.width) {
                buf[(area.x + c, area.y + row)].set_style(found);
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
            let (typed, at) =
                i3tui_tiles::text::shown(text, usize::from(area.width).saturating_sub(1));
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
    #[cfg_attr(not(unix), expect(clippy::unused_self, reason = "asked only on unix"))]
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

    /// Whether it still asks before its command runs, nobody having
    /// answered: saved as it is, so what brings it back asks too.
    fn asking(&self) -> bool {
        if !self.spawn.ask || self.answered.load(Ordering::Relaxed) {
            return false;
        }
        let asking = !self.shared.exited.load(Ordering::Acquire) && still_asks(self.pid);
        if !asking {
            self.answered.store(true, Ordering::Relaxed);
        }
        asking
    }

    /// The whole scrollback and screen, in the editor (the config's
    /// `editor`, `$VISUAL`, `$EDITOR`) in a pane of its own.
    fn edit(&self, pane: &mut PaneCtx<'_>) -> Outcome {
        let text = text_of(&mut self.shared.parser(), usize::MAX);
        let path = std::env::temp_dir().join(format!(
            "imux-{}-{}.txt",
            std::process::id(),
            self.shell.next_id()
        ));
        // The scrollback may hold anything typed or shown: its owner's
        // alone, in the shared temp folder, and owned (removed when
        // dropped) from the moment it is made, so no way out leaves it.
        let made = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::New);
        let mut file = match made {
            Ok(file) => file,
            Err(err) => {
                pane.fail(format!("edit: {}: {err}", path.display()));
                return Outcome::Handled;
            }
        };
        let scratch = crate::shell::Scratch::made(path.clone());
        if let Err(err) = std::io::Write::write_all(&mut file, text.as_bytes()) {
            pane.fail(format!("edit: {}: {err}", path.display()));
            return Outcome::Handled;
        }
        // The file is the editor's pane's: removed when that pane goes,
        // however it goes (its editor quit, the pane closed, the session
        // ended), never left to a line its program may not reach.
        let shown = path.display().to_string();
        let owns = self.shell.hold_scratch(scratch);
        // Named as the note's editor is; typed into, as it is.
        let name = format!("scrollback · {}", self.title());
        // Opened by the session, which has the editor as the config says
        // it once what came before on this line is done.
        self.shell
            .hold_edit(crate::shell::Edit { shown, owns, name });
        Outcome::Host(format!("{} {owns}", crate::server::EDIT))
    }

    /// Reads `offset` lines back, as far as there are. In copy mode the
    /// rows pushed since the lines were last followed stay unseen, for
    /// [`Self::follow_lines`] to move the cursor and selection by.
    fn scroll_to(&mut self, offset: usize) {
        let mut parser = self.shared.parser();
        if !self.scrolling {
            self.scrolled = parser.screen().scrolled();
        }
        self.offset = scroll_back(parser.screen_mut(), offset, self.scrolled);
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

impl Terminal {
    /// The process group a closed pane hangs up: its program's, while
    /// that is not yet reaped. Once it is, its id may be reused by an
    /// unrelated process, its group then another's (a held pane closed
    /// long after its program ended). Asked with `child` locked, so it is
    /// not reaped meanwhile.
    fn group_to_hang_up(&self) -> Option<u32> {
        self.pid
            .filter(|_| !self.shared.reaped.load(Ordering::Acquire))
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.shell.hears_focus(self.id, None);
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
            if let Some(leader) = self.group_to_hang_up() {
                imux_kernel::process::hang_up_group(leader);
            }
            if !reap(&self.shared, &mut **child) {
                drop(child);
                // `task-wrap` ends its own program, and then itself.
                let grace = if self.spawn.wrapped() {
                    crate::wrap::HANG_UP_GRACE + HANG_UP_GRACE * 3
                } else {
                    HANG_UP_GRACE
                };
                end_hung_up(&self.shared, &self.shell, grace);
            }
        }
        self.shell.streams.remove_terminal(self.id);
        self.shell.typed().forget(self.id);
    }
}

/// How long a closed pane's program, hung up, has to end before it is
/// killed, and how often it is looked at meanwhile.
const HANG_UP_GRACE: std::time::Duration = std::time::Duration::from_millis(200);
const HANG_UP_LOOK: std::time::Duration = std::time::Duration::from_millis(50);

/// Whether the program `child` (`shared`'s, locked) has ended, waited for
/// if so and said reaped.
fn reap(shared: &Shared, child: &mut (dyn Child + Send + Sync)) -> bool {
    let ended = matches!(child.try_wait(), Ok(Some(_)));
    if ended {
        shared.reaped.store(true, Ordering::Release);
    }
    ended
}

/// A closed pane's program, hung up and still running: given
/// `grace` to end, then killed and waited for, on a thread of
/// its own, so closing panes never waits on their programs (portable-pty's
/// own kill sleeps up to 200 ms). No thread to be had: killed now.
fn end_hung_up(shared: &Arc<Shared>, shell: &Shell, grace: std::time::Duration) {
    let kill = |shared: &Shared| {
        let mut child = lock(&shared.child);
        if !reap(shared, &mut **child) {
            // Not reaped, under the lock: its pid is still its own. A
            // std child is killed at once, not hung up again and slept on.
            let any: &mut dyn Child = &mut **child;
            if let Some(child) = any.downcast_mut::<std::process::Child>() {
                let _ = child.kill();
            } else {
                let _ = any.kill();
            }
            reap(shared, &mut **child);
        }
    };
    let ending = Arc::clone(shared);
    let made = std::thread::Builder::new()
        .name("imux-hang-up".to_owned())
        .spawn(move || {
            let since = std::time::Instant::now();
            while since.elapsed() < grace {
                std::thread::sleep(HANG_UP_LOOK);
                if reap(&ending, &mut **lock(&ending.child)) {
                    return;
                }
            }
            kill(&ending);
        });
    match made {
        Ok(thread) => shell.hangs_up(thread),
        Err(_) => kill(shared),
    }
}

/// What a pane's reader thread holds.
#[derive(Clone)]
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
fn read_output(reading: Reader, mut reader: Box<dyn Read + Send>) -> Result<(), String> {
    imux_kernel::process::thread(move || {
        // Its terminal read to the end: a signal's interruption read
        // again, never the end of a pane's output.
        // Its error is how a terminal ends (EIO once its program goes):
        // not worth telling. A panic here is caught, so that how the
        // pane ended is told below whatever happened while it ran.
        let mut read = |reading: &Reader| {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                read_chunks(reading, &mut reader);
            }));
        };
        read(&reading);
        pane_ended(reading, read);
    })
    .map(drop)
}

/// Scrolls `screen` to `offset` lines back, counted when `seen` rows had
/// been pushed: those pushed since are allowed for. The offset it got to,
/// counted as `offset` is.
fn scroll_back(screen: &mut vt100::Screen, offset: usize, seen: u64) -> usize {
    #[allow(clippy::cast_possible_wrap, reason = "a count's change, either way")]
    let came = if screen.alternate_screen() {
        0
    } else {
        isize::try_from(screen.scrolled().wrapping_sub(seen) as i64).unwrap_or(0)
    };
    // The live screen is that, whatever came.
    let to = if offset == 0 {
        0
    } else {
        offset.saturating_add_signed(came)
    };
    screen.set_scrollback(to);
    screen
        .scrollback()
        .saturating_add_signed(came.saturating_neg())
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
    let mut hears_focus = false;
    let _ = imux_kernel::read::each_chunk(reader, 64 * 1024, |chunk| {
        let n = chunk.len();
        let (replies, title, rang, oscs, focus) = {
            // Parsed a slice at a time, the lock let go between them: the
            // screen is drawn, and keys reach the pane, while a heavy
            // chunk is parsed.
            let mut slices = chunk.chunks(PARSE_SLICE).peekable();
            let mut parser = reading.shared.parser();
            let bells = parser.callbacks().bells;
            let parsing = std::time::Instant::now();
            let span = i3tui_tiles::trace::span_with("imux.term.parse", || {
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
            let focus = parser.screen().focus_reports();
            let events = parser.callbacks_mut();
            let changed = std::mem::take(&mut events.titled)
                .then(|| events.title.clone())
                .flatten();
            (
                std::mem::take(&mut events.replies),
                changed,
                events.bells != bells,
                std::mem::take(&mut events.oscs),
                focus,
            )
        };
        if focus != std::mem::replace(&mut hears_focus, focus) {
            let writer = focus.then_some(&reading.writer);
            reading.shell.hears_focus(reading.id, writer);
        }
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
    reading.shell.hears_focus(reading.id, None);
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
/// not taken, the hooks lost meanwhile: what ran then ended unsaid), else
/// whether it was signed. `at`: where the mark came.
fn signed(
    reading: &Reader,
    osc: &crate::osc::Osc,
    token: Option<&str>,
    at: MarkedAt,
) -> Option<bool> {
    use crate::osc::Osc;
    let shared = &reading.shared;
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
        // said running then ended, unsaid: bash's `exec bash`, its start
        // said by PS0 with no command line), or be output: a program's,
        // or the hooked shell's own (`printf` of one), its command going
        // on to end signed.
        if matches!(osc, Osc::Prompt) {
            if !shared.hooks_lost.load(Ordering::Acquire) {
                suspect_prompt(reading, at);
            }
        } else if unsigned_loses_hooks(osc, shared.signed_seen.load(Ordering::Acquire)) {
            shared.hooks_lost.store(true, Ordering::Release);
            ended_unsaid(reading, at);
        }
        return None;
    }
    if signed {
        // The hooked shell said it: a prompt drawn unsigned before was
        // output, not another shell's.
        lock(&shared.suspect).take();
        shared.signed_seen.store(true, Ordering::Release);
        let was_lost = shared.hooks_lost.swap(false, Ordering::AcqRel);
        // It read its secret: its file goes.
        lock(&shared.hook_file).take();
        // The image the hooked shell runs as, to tell an `exec` by: the
        // one speaking now, taken again once a prompt (its folder said)
        // and after the hooks were lost (a shell `exec`ed with the
        // secret is the one speaking since).
        let mut image = lock(&shared.image);
        if image.is_none() || was_lost || matches!(osc, Osc::Cwd(_)) {
            *image = lock(&shared.child).process_id().and_then(image_of);
            drop(image);
            lock(&shared.replaced_seen).take();
        }
    }
    Some(signed)
}

/// Whether a command's start or end (133;C, 133;D) not signed, where
/// the shell was given a secret, says the hooks are lost: only while
/// nothing signed was seen yet. Once the hooked shell has said something
/// signed, they are a program's output, as a folder (OSC 7) always is.
/// A prompt (133;A) not signed says nothing at once ([`suspect_prompt`]).
fn unsigned_loses_hooks(osc: &crate::osc::Osc, signed_seen: bool) -> bool {
    use crate::osc::Osc;
    match osc {
        Osc::Started(_) | Osc::Ended(..) => !signed_seen,
        _ => false,
    }
}

/// How long a pane stays quiet, its shell idle in front, after a prompt
/// drawn unsigned with nothing signed since, before its hooks are taken
/// to be lost: a hooked shell whose command printed it (a builtin's
/// `printf`) says its end, signed, as soon as the command ends.
const SUSPECT_QUIET_MS: u64 = 700;
/// How often a prompt drawn unsigned is looked at again.
const SUSPECT_LOOK: std::time::Duration = std::time::Duration::from_millis(150);

/// A prompt drawn unsigned at `at` while the hooked shell was the one
/// saying things. With no command running it is the hooked shell's own
/// prompt (the person's integration, p10k's or a `PROMPT_COMMAND`'s,
/// marking it after imux's hook): passed over. With one running, the
/// hooks are lost only where the shell was replaced (`exec bash`, whose
/// start bash's PS0 says with no command line): the image it runs as is
/// no longer the one that said things signed ([`replaced`]); still that
/// one, the mark is output (the shell's `printf`, a remote's prompt) and
/// the command goes on, however long it waits (`read`). Where the system
/// does not tell, it is looked at again on a thread of its own until a
/// signed mark clears it, or the pane has been quiet for
/// [`SUSPECT_QUIET_MS`] with the shell in front and idle (no CPU time
/// used: not a loop of its own), when the hooks are lost and what ran
/// then ended unsaid.
fn suspect_prompt(reading: &Reader, at: MarkedAt) {
    let shared = &reading.shared;
    if lock(&shared.running_since).is_none() {
        return;
    }
    let replaced = replaced_lately(shared);
    if replaced == Some(false) {
        return;
    }
    let mut suspect = lock(&shared.suspect);
    if suspect.is_some() {
        return;
    }
    *suspect = Some(at);
    drop(suspect);
    if replaced == Some(true) {
        lose_hooks(reading);
        return;
    }
    let looking = reading.clone();
    let looked = std::thread::Builder::new()
        .name("imux-prompt".to_owned())
        .spawn(move || settle_suspect(&looking));
    if looked.is_err() {
        // No thread to look with: the shell in front now decides.
        let pid = lock(&reading.shared.child).process_id();
        if shell_in_front(pid) {
            lose_hooks(reading);
        } else {
            lock(&reading.shared.suspect).take();
        }
    }
}

/// Looks at the prompt drawn unsigned ([`suspect_prompt`]) until a
/// signed mark clears it, the pane ends, or the hooks are taken to be
/// lost.
fn settle_suspect(reading: &Reader) {
    let shared = &reading.shared;
    let pid = lock(&shared.child).process_id();
    let mut since = now_ms();
    let mut used = pid.and_then(cpu_of);
    loop {
        std::thread::sleep(SUSPECT_LOOK);
        if lock(&shared.suspect).is_none() {
            return;
        }
        if shared.exited.load(Ordering::Acquire) {
            lock(&shared.suspect).take();
            return;
        }
        let now = now_ms();
        // The shell busy (a loop of its own, no output): not idle.
        let using = pid.and_then(cpu_of);
        if using != used {
            used = using;
            since = now;
        }
        let quiet = now.saturating_sub(since.max(shared.wrote.load(Ordering::Relaxed)));
        if quiet >= SUSPECT_QUIET_MS && shell_in_front(pid) {
            lose_hooks(reading);
            return;
        }
    }
}

/// The hooks lost, a prompt drawn unsigned ([`suspect_prompt`]) and
/// nothing signed since: what was said running ended there, unsaid.
/// Held while it is done, so a signed mark read meanwhile comes after.
fn lose_hooks(reading: &Reader) {
    let shared = &reading.shared;
    let mut suspect = lock(&shared.suspect);
    let Some(at) = suspect.take() else {
        return;
    };
    shared.hooks_lost.store(true, Ordering::Release);
    ended_unsaid(reading, at);
    drop(suspect);
}

/// Whether the pane's program is no longer the image that said
/// something signed first: it ran `exec` (the environment it was started
/// with differs: a shell's `SHLVL` always does, the hooks' secret's file
/// is gone from it). None where the system does not tell.
fn replaced(shared: &Shared) -> Option<bool> {
    let was = (*lock(&shared.image))?;
    let now = lock(&shared.child).process_id().and_then(image_of)?;
    Some(now != was)
}

/// A digest of the environment process `pid` was started with, where
/// the system tells (`/proc`; macOS's `ps -E`, which reads it as the
/// kernel keeps it): it changes only with an `exec`.
fn image_of(pid: u32) -> Option<u64> {
    use std::hash::{Hash as _, Hasher as _};
    #[cfg(test)]
    tests::IMAGE_READS.with(|reads| reads.set(reads.get() + 1));
    let environ = match std::fs::read(format!("/proc/{pid}/environ")) {
        Ok(environ) => environ,
        Err(_) if cfg!(target_os = "macos") => {
            ps_of(pid, &["-E", "-ww", "-o", "command="])?.into_bytes()
        }
        Err(_) => return None,
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    environ.hash(&mut hasher);
    Some(hasher.finish())
}

/// How often, at most, whether the shell was replaced is looked at for
/// one command said running: its environment read and hashed, which a
/// flood of marks (a prompt printed in a loop) must not do each time.
const REPLACED_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// [`replaced`], looked at no more than once each [`REPLACED_EVERY`] for
/// the command said running: the last look's answer meanwhile.
fn replaced_lately(shared: &Shared) -> Option<bool> {
    let running = *lock(&shared.running_since);
    let mut seen = lock(&shared.replaced_seen);
    if let Some((of, at, said)) = *seen
        && Some(of) == running
        && at.elapsed() < REPLACED_EVERY
    {
        return said;
    }
    let said = replaced(shared);
    *seen = running.map(|of| (of, std::time::Instant::now(), said));
    said
}

/// How often a command said running is looked at ([`watch_running`]).
const RUNNING_LOOK: std::time::Duration = std::time::Duration::from_millis(250);

/// How long a pane whose marks are not signed (a shell imux did not
/// hook: its own integration, or none and a file shown holding a mark)
/// stays quiet, its program idle in front, after a command it said
/// started, before that start is taken to be stale: what was said
/// running ends there, unsaid. Only while its marks have never said an
/// end with a code ([`Shared::ends_said`]): once they have, its starts
/// are its integration's, ended when it says so or at its next prompt.
const STALE_START_MS: u64 = 2000;

/// Watches the command said running on a thread of its own, one a pane,
/// until none is: in a pane whose shell imux hooked, whether the shell
/// was replaced ([`replaced_lately`]: `exec zsh`, `eval exec bash`, a
/// function running `exec`), which nothing signed ever follows, so what
/// ran ends there, unsaid, and the hooks are lost; in a pane whose marks
/// are not signed, whether its start is stale ([`STALE_START_MS`]: a
/// `cat` of a file holding one, a shell that never says an end).
fn watch_running(reading: &Reader) {
    let shared = &reading.shared;
    if shared.hook_token.is_some() && lock(&shared.image).is_none() {
        // The system does not tell what image runs: nothing to look at.
        return;
    }
    if shared.watching.swap(true, Ordering::AcqRel) {
        return;
    }
    let looking = reading.clone();
    let made = std::thread::Builder::new()
        .name("imux-running".to_owned())
        .spawn(move || running_watched(&looking));
    if made.is_err() {
        shared.watching.store(false, Ordering::Release);
    }
}

/// The watch [`watch_running`] keeps, until no command is said running
/// (or the pane ends).
fn running_watched(reading: &Reader) {
    let shared = &reading.shared;
    let pid = lock(&shared.child).process_id();
    let mut watched = None;
    let mut since = now_ms();
    let mut used = None;
    loop {
        std::thread::sleep(RUNNING_LOOK);
        let running = *lock(&shared.running_since);
        let Some(running) = running.filter(|_| !shared.exited.load(Ordering::Acquire)) else {
            shared.watching.store(false, Ordering::Release);
            // One said started after the look and before the watch
            // ended, its watch not started: watched on here.
            let again = lock(&shared.running_since).is_some()
                && !shared.exited.load(Ordering::Acquire)
                && !shared.watching.swap(true, Ordering::AcqRel);
            if again {
                continue;
            }
            return;
        };
        if watched != Some(running) {
            watched = Some(running);
            since = now_ms();
            used = pid.and_then(cpu_of);
        }
        if shared.hook_token.is_some() {
            if replaced_lately(shared) == Some(true) {
                replaced_while_running(reading);
            }
            continue;
        }
        // Not signed: stale once quiet with its program idle in front,
        // unless its marks have said an end with a code: they say this
        // one's too, however long it is quiet (`ssh`, always idle in
        // front, its remote command `sleep`ing).
        if shared.ends_said.load(Ordering::Acquire) {
            continue;
        }
        let now = now_ms();
        let using = pid.and_then(cpu_of);
        if using != used {
            used = using;
            since = now;
        }
        let quiet = now.saturating_sub(since.max(shared.wrote.load(Ordering::Relaxed)));
        if quiet >= STALE_START_MS && shell_in_front(pid) {
            ended_unsaid(reading, marked_now(shared));
        }
    }
}

/// The hooked shell replaced while a command it said started ran: the
/// hooks lost, what ran ended where the cursor is (or where a prompt
/// drawn unsigned was, [`suspect_prompt`]), unsaid. A signed mark read
/// meanwhile clears it first: the shell still speaks.
fn replaced_while_running(reading: &Reader) {
    let at = marked_now(&reading.shared);
    lock(&reading.shared.suspect).get_or_insert(at);
    lose_hooks(reading);
}

/// Where the cursor is now, as a mark coming now would be
/// ([`MarkedAt`]).
fn marked_now(shared: &Shared) -> MarkedAt {
    let parser = shared.parser();
    let screen = parser.screen();
    MarkedAt {
        row: row_of(screen),
        col: screen.main_cursor_position().1,
        top: screen.scrolled(),
        numbering: (parser.callbacks().resets, screen.epoch()),
        erases: erases(screen),
        alternate: screen.alternate_screen(),
        said: row_said(screen, row_of(screen), screen.main_cursor_position().1),
    }
}

/// Whether command line `line` runs `exec` of a program, putting it in
/// the shell's place: a word after `exec` and its options that is not a
/// redirection, before the line's first `;`, `&`, `|` or end of line
/// (`exec 3>/dev/null; echo` replaces nothing). Only a guess, made where
/// the system does not tell the image the shell runs as ([`replaced`]).
fn execs_program(line: &str) -> bool {
    let mut words = first_command(line).split_whitespace();
    if words.next() != Some("exec") {
        return false;
    }
    while let Some(word) = words.next() {
        if word == "--" {
            return words.next().is_some_and(|word| !redirection(word).0);
        }
        if word == "-a" {
            // The name the program is given: a word of its own.
            words.next();
            continue;
        }
        if word.starts_with('-') && word.len() > 1 {
            continue;
        }
        match redirection(word) {
            // `3> /dev/null`: its target the next word.
            (true, true) => {
                words.next();
            }
            (true, false) => {}
            (false, _) => return true,
        }
    }
    false
}

/// The first command of command line `line`: up to its first `;`, `|`,
/// `(`, line's end, or `&` that is not part of a redirection (`2>&1`,
/// `&>file`).
fn first_command(line: &str) -> &str {
    let bytes = line.as_bytes();
    let end = bytes
        .iter()
        .enumerate()
        .find(|&(at, &byte)| match byte {
            b';' | b'|' | b'(' | b'\n' => true,
            b'&' => {
                let before = at.checked_sub(1).map(|at| bytes[at]);
                let after = bytes.get(at + 1).copied();
                !matches!(before, Some(b'<' | b'>')) && after != Some(b'>')
            }
            _ => false,
        })
        .map_or(line.len(), |(at, _)| at);
    &line[..end]
}

/// Whether `word` is a redirection (`3>/dev/null`, `>`, `2>&1`,
/// `{fd}<file`), and whether its target is the next word (the operator
/// alone).
fn redirection(word: &str) -> (bool, bool) {
    let rest = word.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = match rest.strip_prefix('{') {
        Some(named) => named.split_once('}').map_or(rest, |(_, after)| after),
        None => rest,
    };
    if !rest.starts_with(['<', '>']) && !rest.starts_with("&>") {
        return (false, false);
    }
    (
        true,
        rest.trim_start_matches(['<', '>', '&', '|']).is_empty(),
    )
}

/// Whether process `pid` (a pane's program, the leader of its own
/// process group) is its terminal's foreground: no program it started
/// is. Taken to be when the system does not tell.
fn shell_in_front(pid: Option<u32>) -> bool {
    let Some(pid) = pid else {
        return true;
    };
    foreground_group(pid).is_none_or(|group| group == pid)
}

/// The foreground process group of process `pid`'s terminal, where the
/// system tells.
fn foreground_group(pid: u32) -> Option<u32> {
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        return tpgid_of(&stat);
    }
    if cfg!(any(windows, target_os = "linux")) {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "tpgid=", "-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// The terminal's foreground process group in a line of
/// `/proc/PID/stat`: its eighth field, the fifth after the program's
/// name (in parentheses, which may hold spaces and parentheses itself).
fn tpgid_of(stat: &str) -> Option<u32> {
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(5)?.parse().ok()
}

/// The CPU time process `pid` has used, in clock ticks (a hundredth of
/// a second), where the system tells (`/proc`; `ps` on macOS).
fn cpu_of(pid: u32) -> Option<u64> {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => cpu_in(&stat),
        Err(_) if cfg!(target_os = "macos") => ps_time(&ps_of(pid, &["-o", "time="])?),
        Err(_) => None,
    }
}

/// `ps`'s CPU time (`[[DD-]HH:]MM:SS.cc`) in hundredths of a second.
fn ps_time(time: &str) -> Option<u64> {
    let (days, clock) = time.trim().split_once('-').unwrap_or(("0", time.trim()));
    let mut seconds = 0.0_f64;
    for part in clock.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    let days: f64 = days.parse().ok()?;
    let ticks = ((days * 86_400.0 + seconds) * 100.0).round();
    // A count of ticks, never negative and far within u64.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "rounded, non-negative ticks"
    )]
    Some(ticks as u64)
}

/// What `ps` says of process `pid` with `args` (`-o FIELD=`), where it
/// runs; none for no such process.
fn ps_of(pid: u32, args: &[&str]) -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(args)
        .args(["-p", &pid.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !said.is_empty()).then_some(said)
}

/// The CPU time in a line of `/proc/PID/stat`: its 14th and 15th fields
/// (user and system), the 12th and 13th after the program's name.
fn cpu_in(stat: &str) -> Option<u64> {
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some(user + system)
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

/// The rows of a command's prompt and line, its 133;C come at `at`:
/// from where its prompt began (`prompt`, when in the same numbering and
/// not below the mark), else the row above its output's first, up to its
/// output's first ([`output_started`]).
fn line_started(prompt: Option<(u64, (u64, u64))>, at: MarkedAt) -> (u64, u64) {
    let output = at.row + u64::from(at.col > 0);
    let from = prompt
        .filter(|(row, numbering)| *numbering == at.numbering && *row < output)
        .map_or(output.saturating_sub(1), |(row, _)| row);
    (from, output)
}

/// Where a command's output is, its 133;D come at `at` (`began`: the
/// numbering and screen at its 133;C). It ends before the mark's row,
/// or with it up to the mark's column when it came mid-row. It begins
/// where it began while that is still a row of the screen as it is now;
/// else at the screen's top: where the screen was numbered anew since
/// (`clear`, `ESC c`), or the end is above the start (the cursor sent
/// up, `tput cup`), what it wrote is on the screen as it is. The rows
/// are the main screen's whichever screen showed at either mark (the
/// main screen's cursor is kept while another shows, and output goes on
/// from it once it is back): another screen shown never makes them the
/// whole screen's, rows from before the command's start. What it wrote
/// on the alternate screen is in no row: its record says it ended there.
fn output_ended((from, _): OutputRows, began: ((u64, u64), bool), at: MarkedAt) -> OutputRows {
    let to = if at.col > 0 {
        (at.row + 1, Some(at.col))
    } else {
        (at.row, None)
    };
    let moved = began.0 != at.numbering;
    let from = from.map(|from| if moved || to.0 < from { at.top } else { from });
    (from, Some(to))
}

/// The command its shell said started, still running, ended at `at`
/// with its end unsaid: a prompt drawn, or the hooked shell no longer the
/// one saying things (`exec bash`, whose start bash's PS0 says with no
/// command line). Kept as ended, its exit code unknown (`unsaid`), so
/// the pane is not taken for running it for good and a wait on it ends.
/// Whether one was running to end.
fn ended_unsaid(reading: &Reader, at: MarkedAt) -> bool {
    let shared = &reading.shared;
    // The command's cause, read while it still runs.
    let cause = shared.cause();
    let Some(began) = lock(&shared.running_since).take() else {
        return false;
    };
    let took = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
    reading
        .shell
        .typed()
        .finished(reading.id, None, None, Some(took), now_ms(), cause);
    shared.keep_ended(None, Some(took), at, true);
    shared.ended.fetch_add(1, Ordering::AcqRel);
    true
}

/// What one of the program's escapes said, signed with `token`, acted
/// on. A shell imux hooked is believed only when the mark is signed with
/// its secret; one it did not (its own integration, a remote's) is
/// believed as ever, but its words for a command never go in the
/// history, where any program's output could write them.
fn told(reading: &Reader, osc: crate::osc::Osc, token: Option<&str>, at: MarkedAt) {
    use crate::osc::Osc;
    let shared = &reading.shared;
    let Some(signed) = signed(reading, &osc, token, at) else {
        return;
    };
    let osc = match osc {
        Osc::Started(_) if !signed => Osc::Started(None),
        Osc::Ended(code, _) if !signed => Osc::Ended(code, None),
        osc => osc,
    };
    match osc {
        Osc::Prompt => {
            // A prompt drawn: what was said running is over, its end
            // unsaid (a shell of its own integration, a command cut
            // short). Its marks no longer vouch that they say each end
            // ([`Shared::ends_said`]): a shell that does not now speaks.
            if ended_unsaid(reading, at) {
                shared.ends_said.store(false, Ordering::Release);
            }
            // A program's progress ends with it, whether it said so or not.
            *lock(&shared.progress) = None;
            *lock(&shared.prompt_row) = Some((at.row, at.numbering));
            shared.marks.fetch_add(1, Ordering::AcqRel);
        }
        // Several lines given bash at once: PS0 says a start for each, the
        // prompt one end for them all. One command, as its line is one.
        Osc::Started(None) if signed && lock(&shared.running_since).is_some() => {}
        Osc::Started(cmdline) => {
            let (rows, began) = output_started(at);
            *lock(&shared.output_rows) = rows;
            *lock(&shared.output_began) = began;
            let prompt = lock(&shared.prompt_row).take();
            let line = line_started(prompt, at);
            let kept = (line, at.numbering, at.erases);
            *lock(&shared.line_rows) = Some(kept);
            shared.keep_line(kept);
            // Named as the shell says it, else as the box sent it.
            let sent = lock(&shared.box_sent).take();
            iterm_pane::said_started(
                &mut lock(&shared.said),
                line,
                at.numbering,
                cmdline.as_deref().or(sent.as_deref()),
                lock(&shared.osc_cwd).clone(),
            );
            *lock(&shared.running_since) = Some(std::time::Instant::now());
            shared.marks.fetch_add(1, Ordering::AcqRel);
            shared.started.fetch_add(1, Ordering::AcqRel);
            shared.commands_said.store(true, Ordering::Release);
            let cause = shared.cause();
            reading
                .shell
                .typed()
                .started(reading.id, cmdline.as_deref(), now_ms(), cause);
            // `exec` puts another program in the shell's place: nothing
            // signed follows unless it fails. Where the system tells the
            // image the shell runs as, the watch sees it replaced, however
            // the `exec` was written (`eval exec bash`, a function's);
            // where it does not, a line that `exec`s a program is ended
            // at once, unsaid.
            let execs = signed
                && lock(&shared.image).is_none()
                && cmdline.as_deref().is_some_and(execs_program);
            if execs {
                shared.hooks_lost.store(true, Ordering::Release);
                ended_unsaid(reading, at);
            } else {
                watch_running(reading);
            }
        }
        Osc::Ended(code, cmdline) => ended_said(reading, code, cmdline.as_deref(), at),
        Osc::Cwd(path) => {
            *lock(&shared.osc_cwd) = Some(path);
            // Said as a prompt is drawn: where it begins (after the end
            // said, and the mark of a line left unended).
            if lock(&shared.running_since).is_none() {
                *lock(&shared.prompt_row) = Some((at.row, at.numbering));
            }
        }
        Osc::Progress(progress) => *lock(&shared.progress) = progress,
        Osc::Notify { title, text } => reading.shell.push(TermEvent::Notice {
            id: reading.id,
            level: i3tui_tiles::Level::Info,
            title,
            text,
            from: "osc".to_owned(),
        }),
    }
}

/// Whether `code` is what a shell says of a command stopped, not ended:
/// 128 and SIGTSTP's, SIGTTIN's or SIGTTOU's number.
fn is_stop(code: u32) -> bool {
    let tstp = if cfg!(target_os = "linux") { 20 } else { 18 };
    cfg!(unix) && [tstp, 21, 22].contains(&code.wrapping_sub(128))
}

/// A command's end said (133;D), with `code` and `cmdline`, the mark at
/// `at`: the command said running ended, recorded (once), its failure
/// and a long one's notice told. An end with a code of a start said
/// (133;C then 133;D) says the marks are an integration's that says its
/// ends ([`Shared::ends_said`]); a lone end (a file shown holding one)
/// says nothing of the kind. Where no start was ever said (an
/// integration that says only ends and prompts), an end after a line
/// typed (more than Enter) is a command's, recorded with no time.
fn ended_said(reading: &Reader, code: Option<u32>, cmdline: Option<&str>, at: MarkedAt) {
    let shared = &reading.shared;
    // A shell that says its command line as it ends (bash): its block
    // named, when nothing named it as it started.
    iterm_pane::said_named(&mut lock(&shared.said), cmdline, at.numbering);
    // Stopped (Ctrl+Z), it has not ended: it did not fail.
    let stopped = code.is_some_and(is_stop);
    // The command's cause, read while it still runs: its entry is told
    // in it, not in what the terminal's is once it ended.
    let mut cause = shared.cause();
    let began = lock(&shared.running_since).take();
    let line_typed = shared.line_typed.swap(false, Ordering::AcqRel);
    *lock(&shared.progress) = None;
    shared.marks.fetch_add(1, Ordering::AcqRel);
    shared.commands_said.store(true, Ordering::Release);
    let took = match began {
        Some(began) => {
            if code.is_some() {
                shared.ends_said.store(true, Ordering::Release);
            }
            Some(began.elapsed())
        }
        // Starts said: nothing runs, so no command ended here (one
        // ended unsaid already, an integration's end said at every
        // prompt), so no second record of one, nor a failure.
        None if shared.started.load(Ordering::Acquire) > 0 => return,
        // No start ever said: an end is a command's only where a line
        // was typed since the last (an empty Enter says its last code
        // again), and heard in the chain of what typed it, however
        // long it ran.
        None if !line_typed => return,
        None => {
            cause = lock(&shared.caused).last.and_then(|(cause, _, _)| cause);
            None
        }
    };
    let took_ms = took.map(|took| u64::try_from(took.as_millis()).unwrap_or(u64::MAX));
    let ended_well =
        reading
            .shell
            .typed()
            .finished(reading.id, cmdline, code, took_ms, now_ms(), cause);
    // A build ended well: the session may warm its tests.
    if let Some(line) = ended_well.filter(|line| crate::warmup::Warmup::of(line).is_some()) {
        reading.shell.push(TermEvent::Built {
            id: reading.id,
            line,
        });
    }
    shared.keep_ended(code, took_ms, at, false);
    shared.ended.fetch_add(1, Ordering::AcqRel);
    if let Some(code) = code.filter(|code| *code != 0 && !stopped) {
        failed(reading, code, "shell");
    }
    if let Some(took) = took.filter(|took| *took >= LONG_COMMAND && !stopped) {
        let level = if code.is_some_and(|code| code != 0) {
            i3tui_tiles::Level::Error
        } else {
            i3tui_tiles::Level::Info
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
/// and the end of its output sent, the session woken. Its terminal is
/// `read` again while it runs on.
fn pane_ended(reading: Reader, mut read: impl FnMut(&Reader)) {
    // How it ended: its output may end a moment before it does.
    let (mut code, mut signal) = (None, None);
    // One that let go of its terminal runs on (`exec >log 2>&1`): not
    // ended until it is, however long that takes, looked at less often.
    let since = std::time::Instant::now();
    loop {
        let waited = {
            let mut child = lock(&reading.shared.child);
            let waited = child.try_wait();
            // Said under the lock: a pane closing never takes the pid of
            // a program reaped a moment ago for its own.
            if matches!(waited, Ok(Some(_))) {
                reading.shared.reaped.store(true, Ordering::Release);
            }
            waited
        };
        match waited {
            Ok(Some(status)) => {
                signal = status.signal().map(str::to_owned);
                // Ended by a signal: 128 and its number, as a shell says
                // it (and as `imux task-wrap` would), where it is known.
                code = Some(
                    signal
                        .as_deref()
                        .and_then(signal_number)
                        .map_or(status.exit_code(), |n| 128 + n),
                );
                // What it wrote last, its terminal opened again.
                read(&reading);
                break;
            }
            Ok(None) => {
                let quick = since.elapsed() < std::time::Duration::from_secs(5);
                let look = if quick { 10 } else { 250 };
                std::thread::sleep(std::time::Duration::from_millis(look));
                // It may open its terminal again (`/dev/tty`, to ask for
                // a password): read on, until it lets go once more.
                read(&reading);
            }
            Err(_) => break,
        }
    }
    *reading
        .shared
        .code
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = code;
    reading.shell.streams.program_ended(reading.id);
    // The exit is the events' last: a reader joining later hears it.
    reading.shell.streams.last_event(
        reading.id,
        &serde_json::json!({ "event": "exit", "code": code, "signal": signal }),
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
        signal,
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
    // An extension's name and token are its own process's, never a
    // pane's (one started from its environment, the server's).
    for key in crate::ext::OWN_ENV {
        command.env_remove(key);
    }
    command.env("IMUX_TERMINAL", id.to_string());
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // A test's shell keeps no history: bash writes the person's own file
    // anew as it ends, cut to its last 500 lines.
    #[cfg(test)]
    command.env("HISTFILE", "/dev/null");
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

/// Whether the system can start `spawn`'s program, asked first: refused
/// by it, the program's end in the pane says nothing of why. A script's
/// interpreter gone (a virtualenv moved), or a word too long for Linux.
/// Asked of what is opened now, never of a pane restored: that one keeps
/// its place and its command.
pub(crate) fn runnable(spawn: &Spawn) -> Result<(), String> {
    use std::io::Read as _;
    const WORD_MOST: usize = 128 * 1024;
    let program = spawn.program();
    let env = spawn
        .env
        .iter()
        .map(|(name, value)| name.len() + value.len() + 1);
    let longest = spawn.command.iter().map(String::len).chain(env).max();
    if cfg!(target_os = "linux") && longest.is_some_and(|long| long >= WORD_MOST) {
        return Err(format!(
            "{program}: an argument or a variable of {} bytes: Linux takes under {WORD_MOST}",
            longest.unwrap_or_default()
        ));
    }
    let Some(path) = spawn.command.first().filter(|path| path.contains('/')) else {
        return Ok(());
    };
    let path = spawn
        .cwd
        .as_ref()
        .map_or_else(|| PathBuf::from(path), |cwd| cwd.join(path));
    let mut head = Vec::new();
    let read = std::fs::metadata(&path).is_ok_and(|file| file.is_file())
        && std::fs::File::open(&path)
            .and_then(|file| file.take(256).read_to_end(&mut head))
            .is_ok();
    let line = head.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let Some(line) = line.strip_prefix(b"#!").filter(|_| read && cfg!(unix)) else {
        return Ok(());
    };
    let line = String::from_utf8_lossy(line);
    match line.split_ascii_whitespace().next() {
        Some(by) if by.starts_with('/') && !Path::new(by).exists() => {
            Err(format!("{program}: its interpreter {by} is not there"))
        }
        _ => Ok(()),
    }
}

/// The command a pane of `spawn` runs: its program, or the shell, or
/// imux's own wrapper around them when the pane splits its streams or
/// waits at a gate.
fn command_for(spawn: &Spawn) -> Result<CommandBuilder, String> {
    let command = match (spawn.wrapped(), spawn.command.split_first()) {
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
            if spawn.ask {
                command.arg("--ask");
            }
            command.arg("--");
            if spawn.command.is_empty() {
                command.arg(own_shell().unwrap_or_else(|| "sh".to_owned()));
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
        (false, None) => {
            let mut command = CommandBuilder::new_default_prog();
            if own_shell().is_none() {
                command.env_remove("SHELL");
            }
            command
        }
    };
    Ok(command)
}

/// The person's shell, as `$SHELL` names it: none when that is a folder.
fn own_shell() -> Option<String> {
    let shell = std::env::var("SHELL").ok()?;
    (!std::path::Path::new(&shell).is_dir()).then_some(shell)
}

/// Now, in milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Whether process `pid` is the wrapper asking still
/// ([`crate::wrap::ask`]): it becomes the program once told yes. Taken
/// to be where the system does not tell.
fn still_asks(pid: Option<u32>) -> bool {
    #[cfg(unix)]
    let args = pid.and_then(args_of);
    #[cfg(not(unix))]
    let args: Option<Vec<String>> = pid.and(None);
    args.is_none_or(|args| {
        args.iter()
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--ask")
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

/// mosh's and et's long options that take a value.
const LONG_VALUED: [&str; 16] = [
    "-ssh",
    "-client",
    "-server",
    "-predict",
    "-port",
    "-username",
    "-command",
    "-tunnel",
    "-reversetunnel",
    "-jumphost",
    "-jport",
    "-keepalive",
    "-logdir",
    "-terminal-path",
    "-family",
    "-bind-server",
];

/// Reads the flags of one word (`-Ap`, its value in it or the next word
/// of `rest`), those in `valued` taking one.
fn flags_of<'a>(
    group: &str,
    valued: &str,
    rest: &mut impl Iterator<Item = &'a String>,
    flags: &mut Vec<(char, Option<String>)>,
) {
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
            return;
        }
        flags.push((flag, None));
    }
}

/// `args`, a command line, as a remote shell (`ssh`, `autossh`, `mosh`,
/// `et`), when it is one.
#[cfg_attr(
    all(not(unix), not(test)),
    expect(dead_code, reason = "asked only on unix")
)]
fn remote_of(args: &[String]) -> Option<Remote> {
    let program = args.first()?;
    let program = program.rsplit('/').next().unwrap_or(program);
    let (valued, ssh) = match program {
        "ssh" => (SSH_VALUED.to_owned(), true),
        "autossh" => (format!("{SSH_VALUED}M"), true),
        // mosh's and et's options are mostly long, their own.
        "mosh" => ("p".to_owned(), false),
        "et" => ("pcutrkl".to_owned(), false),
        _ => return None,
    };
    let mut flags: Vec<(char, Option<String>)> = Vec::new();
    let mut rest = args[1..].iter();
    let mut more = program != "mosh";
    let dest = loop {
        let arg = rest.next()?;
        if arg == "--" {
            more = false;
            break rest.next()?;
        }
        let Some(group) = arg.strip_prefix('-') else {
            break arg;
        };
        if group.starts_with('-') {
            // `--ssh=…` holds its value, `--port 2022` is before it.
            if LONG_VALUED.contains(&group) {
                rest.next();
            }
            continue;
        }
        flags_of(group, &valued, &mut rest, &mut flags);
    };
    // ssh and et read options after the host too (`ssh web1 -p 2222`), up to
    // the command it runs there.
    while more
        && let Some(group) = rest.next().and_then(|arg| arg.strip_prefix('-'))
        && !group.starts_with('-')
    {
        flags_of(group, &valued, &mut rest, &mut flags);
    }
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
        // `et -u me web1`.
        let named = flags.iter().find(|(flag, _)| *flag == 'u');
        let user = match named {
            Some((_, Some(named))) if user.is_empty() => named.as_str(),
            _ => user,
        };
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
#[cfg_attr(
    all(not(unix), not(test)),
    expect(dead_code, reason = "asked only on unix")
)]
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

/// A foreground program's name as last asked: when, the leader of the
/// process group asked of, and the name.
type KeptProgram = Option<(std::time::Instant, u32, Option<String>)>;

/// The name of the program leading process group `leader`, as kept in
/// `kept` while it is the same leader and younger than [`HOST_EVERY`],
/// else asked again (`ask`) and kept.
#[cfg_attr(
    all(not(unix), not(test)),
    expect(dead_code, reason = "asked only on unix")
)]
fn kept_program(
    kept: &std::cell::RefCell<KeptProgram>,
    leader: u32,
    ask: impl FnOnce(u32) -> Option<String>,
) -> Option<String> {
    if let Some((at, was, name)) = &*kept.borrow()
        && *was == leader
        && at.elapsed() < HOST_EVERY
    {
        return name.clone();
    }
    let name = ask(leader);
    *kept.borrow_mut() = Some((std::time::Instant::now(), leader, name.clone()));
    name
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

/// The newest line of `lines` that is `text`, its blanks aside: a line
/// the terminal wrapped is its rows one after another, as the finder
/// read them, whatever width the pane has now. Rows are never wrapped
/// again to a new width, and a resize forgets which rows ran on, so a
/// line is rows from one that starts a line whose text makes it up
/// (where a row still says it runs on, the line goes on past it). Where
/// it starts (its first column with text), its first row's text, and
/// whether that row is all of it.
fn newest_line<C: vt100::Callbacks>(
    lines: &mut Lines<'_, C>,
    text: &str,
) -> Option<(At, String, bool)> {
    let unblank = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<Vec<_>>()
    };
    let wanted = unblank(text);
    if wanted.is_empty() {
        return None;
    }
    let (first, last) = (lines.first(), lines.last());
    let mut n = last;
    let mut row = lines.line(n);
    while n >= first {
        let above = (n > first).then(|| lines.line(n - 1));
        // A row the one above runs on into starts no line.
        if above.as_ref().is_none_or(|above| !above.wrapped) {
            let mut got = unblank(row.text().0);
            let (mut end, mut wrapped) = (n, row.wrapped);
            // Rows taken while their text is the line's so far (a blank
            // row starts none).
            while !got.is_empty()
                && wanted.starts_with(&got)
                && got.len() < wanted.len()
                && end < last
            {
                end += 1;
                let next = lines.line(end);
                got.extend(unblank(next.text().0));
                wrapped = next.wrapped;
            }
            if got == wanted && !wrapped {
                let at = At {
                    line: n,
                    col: row.first_col(),
                };
                return Some((at, row.text().0.trim().to_owned(), end == n));
            }
        }
        row = above.unwrap_or_default();
        n -= 1;
    }
    None
}

/// Draws `screen` into `area` of `buf`.
pub(crate) fn draw_screen(screen: &vt100::Screen, area: Rect, buf: &mut Buffer) {
    // Row by row, each found once (finding each cell by its place
    // walked the rows again for every cell: five times the cost).
    for (row, cells) in (0..area.height).zip(screen.visible_cells()) {
        draw_cells(cells, area.x, area.y + row, area.width, buf);
    }
}

/// Draws a row's `cells` at `x`, `y` of `buf`, `width` cells of them.
fn draw_cells(cells: &[vt100::Cell], x: u16, y: u16, width: u16, buf: &mut Buffer) {
    for (col, cell) in (0..width).zip(cells) {
        if cell.is_wide_continuation() {
            continue;
        }
        let at = &mut buf[(x + col, y)];
        at.set_style(style(cell));
        let contents = cell.contents();
        // A wide character in the last column would spill over the
        // pane's edge onto its neighbour: a space there instead.
        let spills = cell.is_wide() && col + 1 == width;
        at.set_symbol(match contents {
            "" => " ",
            _ if spills => " ",
            // Shown by some terminals, by others not: a column wide here.
            "\u{ad}" => "-",
            contents => contents,
        });
        // Half-width katakana's voiced marks, a column each here and in
        // terminals: ratatui counts two, and would skip the next column.
        if contents.ends_with(['\u{ff9e}', '\u{ff9f}']) {
            let one = std::num::NonZeroU16::MIN;
            at.set_diff_option(ratatui::buffer::CellDiffOption::ForcedWidth(one));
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
        (cell.strike(), Modifier::CROSSED_OUT),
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

/// What the first `cols` columns of row `row` (counted as [`row_of`]
/// counts) say, as a number to tell by whether they say it still.
fn row_said(screen: &vt100::Screen, row: u64, cols: u16) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let first = screen
        .scrolled()
        .saturating_sub(screen.main_scrollback_len() as u64);
    let text = row
        .checked_sub(first)
        .and_then(|nth| screen.main_row(usize::try_from(nth).ok()?, cols));
    let mut hasher = DefaultHasher::new();
    text.map(|(text, _)| text).hash(&mut hasher);
    hasher.finish()
}

/// The text of rows `from` up to (not with) `to`, counted as [`row_of`]
/// counts, and how many of them are no longer kept (scrolled out of the
/// scrollback, or the screen made anew). With `last_cols`, only as many
/// columns of the last row. Whole lines, what a narrower pane hides of
/// them too. The main screen's rows, whichever screen is
/// shown (an editor opened since leaves them be) and wherever the view
/// is scrolled to.
fn rows_of(screen: &vt100::Screen, from: u64, to: u64, last_cols: Option<u16>) -> (String, u64) {
    let (rows, _) = screen.size();
    let top = screen.scrolled();
    // The first row still kept.
    let first = top.saturating_sub(screen.main_scrollback_len() as u64);
    let lost = first.saturating_sub(from).min(to.saturating_sub(from));
    let (start, end) = (from.max(first), to.min(top + u64::from(rows.get())));
    let mut lines: Vec<(String, bool)> = Vec::new();
    if start < end {
        let skip = usize::try_from(start - first).unwrap_or(usize::MAX);
        let take = usize::try_from(end - start).unwrap_or(usize::MAX);
        lines.extend(screen.main_rows(u16::MAX).skip(skip).take(take));
        if let (Some(width), true) = (last_cols, end == to)
            && let Some(last) = lines.last_mut()
        {
            let cut = screen
                .main_rows(width)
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

/// The screen's text as it shows, or with the last `scrollback` rows above
/// it, whole lines then, what a narrower pane hides of them too.
fn text_of<C: vt100::Callbacks>(parser: &mut vt100::Parser<C>, scrollback: usize) -> String {
    // Each row, and whether it goes on into the next.
    let mut lines: Vec<(String, bool)> = Vec::new();
    if scrollback > 0 && !parser.screen().alternate_screen() {
        let screen = parser.screen();
        let skip = screen.main_scrollback_len().saturating_sub(scrollback);
        lines.extend(screen.main_rows(u16::MAX).skip(skip));
    } else {
        // The person's place as it is now (output moves it on), put back
        // as it was found.
        let was = parser.screen().scrollback();
        parser.screen_mut().set_scrollback(0);
        let screen = parser.screen();
        for (row, text) in (0..).zip(screen.rows(0, screen.size().1.get())) {
            lines.push((text, screen.row_wrapped(row)));
        }
        parser.screen_mut().set_scrollback(was);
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
        // An iterm numbers no lines: its rows are blocks.
        if self.is_iterm() && !self.scrolling && !self.iterm_full() {
            return 0;
        }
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
        // An iterm: its box below, its blocks above, unless a program has
        // the whole pane.
        if self.render_iterm(area, buf, pane) {
            return;
        }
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
        // Not over a search being typed, on the same line.
        let typing = self.scrolling && self.copy.typing.is_some();
        if self.spawn.hold
            && !typing
            && self.shared.exited.load(Ordering::Acquire)
            && area.height > 0
        {
            let code = *self
                .shared
                .code
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let (said, colour) = match code {
                Some(0) => ("done".to_owned(), self.theme.ok),
                Some(code) => (format!("failed: exit {code}"), self.theme.danger),
                None => ("ended".to_owned(), self.theme.info),
            };
            let who = self
                .spawn
                .name
                .clone()
                .unwrap_or_else(|| self.spawn.program());
            let banner = format!(" {who} {said} · q closes ");
            let style = i3tui_tiles::Theme::chip(colour);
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
                self.copy.typing = Some((
                    i3tui_tiles::LineEdit::default(),
                    act.action == "search-back",
                ));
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
                self.copy.lost = false;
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
                let back = self.leave_copy(pane);
                self.paste_buffer(0, pane);
                return back;
            }
            "edit" => {
                self.set_scrolling(false, pane);
                return self.edit(pane);
            }
            "escape" if self.copy.anchor.is_some() => {
                self.copy.anchor = None;
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "exit" | "escape" => return self.leave_copy(pane),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn menu(&self) -> Vec<(String, Vec<i3tui_tiles::MenuEntry>)> {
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
            // `/proc` is read at once; elsewhere `ps` is run, not on
            // every frame.
            if cfg!(target_os = "linux") {
                return program_of(leader);
            }
            kept_program(&self.program, leader, program_of)
        }
        #[cfg(not(unix))]
        None
    }

    fn takes_paste(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, pane: &mut PaneCtx<'_>) -> Outcome {
        // A held pane whose program ended: a key closes it, but one of a
        // search typed in what it left.
        let typing = self.scrolling && self.copy.typing.is_some();
        if !typing && self.shared.exited.load(Ordering::Acquire) {
            if matches!(
                chord.key,
                i3tui_tiles::Key::Char('q') | i3tui_tiles::Key::Enter | i3tui_tiles::Key::Esc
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
        // An iterm's box takes it, unless a program has the whole pane.
        if let Some(outcome) = self.iterm_key(chord, pane) {
            return outcome;
        }
        let modes = Modes {
            application_cursor: self.shared.parser().screen().application_cursor(),
        };
        match keys::encode(&chord, modes) {
            Some(bytes) => {
                // A key a program does not read: the person sees it untaken.
                let _ = self.send_keys(&bytes);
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
        self.paste_in(text, pane);
    }

    /// The person's own paste: typed in, then kept in the input history
    /// if the program took it. One the iterm's box takes is kept when the
    /// box sends it ([`Self::run_line`]), or never if it is not sent.
    fn person_pasted(&mut self, text: &str, pane: &mut PaneCtx<'_>) {
        if self.paste_in(text, pane) {
            self.shell.typed().paste(self.id, text, now_ms());
        }
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        // One that ended (a pane held open) reads no mouse, whatever it
        // left asked for: its lines are scrolled and chosen.
        if self.scrolling || self.exited() {
            return false;
        }
        // The line numbers are i3tui's (Component::margin): the mouse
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
        // A block's header, clicked: folded or unfolded.
        if self.iterm_click(at) {
            return Outcome::Handled;
        }
        self.pressed_at(at);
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
        // An iterm's output, chosen as it shows it.
        if let Some(outcome) = self.iterm_select(at, how) {
            return outcome;
        }
        if how == Pick::Toggle {
            return Outcome::Ignored;
        }
        self.mouse_select(at, how, pane);
        Outcome::Handled
    }

    fn released(&mut self, _pane: &mut PaneCtx<'_>) -> Outcome {
        // Where it went down is of this drag only: the next one starts
        // from its own press.
        self.press = None;
        self.iterm_released().unwrap_or(Outcome::Ignored)
    }

    fn scroll(&mut self, down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        // An iterm's output, the box keeping the typing.
        if self.iterm_scroll(down, lines) {
            return Outcome::Handled;
        }
        let alternate = self.shared.parser().screen().alternate_screen();
        if alternate && !self.scrolling && !self.exited() {
            // A full-screen program (a pager, an editor) has no lines
            // above: the wheel is its arrows.
            let modes = Modes {
                application_cursor: self.shared.parser().screen().application_cursor(),
            };
            let arrow = Chord::plain(if down {
                i3tui_tiles::Key::Down
            } else {
                i3tui_tiles::Key::Up
            });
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
            return self.leave_copy(pane);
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
            (
                "size <rows> <cols>".to_owned(),
                "its size until it is drawn again (a remote run's)".to_owned(),
            ),
            (
                "iterm [on|off|editor [imux|shell]]".to_owned(),
                "input box below, output above in blocks; whose line editor the box is".to_owned(),
            ),
            (
                "blocks".to_owned(),
                "walk an iterm's command blocks".to_owned(),
            ),
        ]
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        // Every way in (a key, an act, a command, a frame) catches copy
        // mode's places up with the output first.
        if self.scrolling {
            self.sync();
        }
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        // What takes nothing after it: more words are not left out unsaid
        // (a `; kill` meant for the line, the rest of which is the pane's).
        if WITHOUT_WORDS.contains(&word) && !rest.trim().is_empty() {
            pane.fail(format!("{word} takes nothing after it: {}", rest.trim()));
            return Outcome::Handled;
        }
        match word {
            "iterm" => self.iterm_command(rest, pane),
            "blocks" => return self.blocks_command(pane),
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
                    self.copy.typing = Some((i3tui_tiles::LineEdit::default(), true));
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
            "edit" => return self.edit(pane),
            "reveal" => {
                let (float, text) = reveal_said(rest);
                self.set_scrolling(true, pane);
                // Floated for a line before this one, it still goes back.
                self.copy.float_back |= float;
                // Searched once the pane is drawn at its new size; its
                // indent kept, as the row it starts on holds it.
                self.copy.reveal = Some(text.trim_end().to_owned());
                self.shared.dirty.store(true, Ordering::Relaxed);
            }
            "send" => {
                self.typed(&unescape(rest), pane);
            }
            "size" => {
                let mut words = rest.split_whitespace().map(str::parse::<u16>);
                let size = match (words.next(), words.next(), words.next()) {
                    (Some(Ok(rows)), Some(Ok(cols)), None) => PaneSize::try_from((rows, cols)),
                    _ => Err(format!("a size is {SIZE}")),
                };
                match size {
                    Ok(size) => {
                        self.resize(size.rows().get(), size.cols().get());
                        self.shared.dirty.store(true, Ordering::Relaxed);
                    }
                    Err(why) => pane.fail(why),
                }
            }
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
        // i3tui has put the pane back in its first mode.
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

    fn due(&self) -> Option<std::time::Duration> {
        self.iterm_due()
    }

    fn set_theme(&mut self, theme: &i3tui_tiles::Theme) {
        self.theme = *theme;
    }

    fn stale(&self) -> bool {
        self.shared.dirty.load(Ordering::Acquire) || self.iterm_stale()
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
            // Bumped as its scrollback is cleared (`pane clear`, `ESC c`),
            // which writes no bytes: what reads it again on a change of
            // bytes reads it on this too.
            ("epoch".to_owned(), self.shared.parser().screen().epoch()),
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
        // The screen as it is now: its rows counted as the marks' were
        // while its numbering is the same.
        let (lines, top_row, cursor_row, alternate, numbering, erased) = {
            let parser = self.shared.parser();
            let screen = parser.screen();
            (
                screen.scrollback_len(),
                screen.scrolled(),
                row_of(screen),
                screen.alternate_screen(),
                (parser.callbacks().resets, screen.epoch()),
                screen.erased().to_vec(),
            )
        };
        let running = lock(&self.shared.running_since).is_some();
        // Counted first: a record is kept before its count goes up.
        let ended = self.shared.ended.load(Ordering::Acquire);
        let recent = lock(&self.shared.recent).clone();
        let last = recent.iter().rev().find(|last| last.number <= ended);
        let line_rows =
            lock(&self.shared.line_rows).and_then(|line| line_there(&line, numbering, &erased));
        let prompt_row = lock(&self.shared.prompt_row)
            .filter(|(_, at)| !running && *at == numbering)
            .map(|(row, _)| row);
        // Lines typed still on the screen or in its scrollback.
        let kept_from = top_row.saturating_sub(u64::try_from(lines).unwrap_or(u64::MAX));
        let typed_rows: Vec<[u64; 2]> = lock(&self.shared.typed_lines)
            .iter()
            .filter_map(|line| line_there(line, numbering, &erased))
            .filter(|[_, to]| *to > kept_from)
            .collect();
        Some(serde_json::json!({
            "terminal": self.id,
            "note": self.spawn.note,
            "iterm": self.is_iterm(),
            "program": self.spawn.program(),
            "pid": pid,
            "running": foreground,
            "idle_ms": now_ms().saturating_sub(wrote),
            "bell": bell,
            "exited": self.shared.exited.load(Ordering::Relaxed),
            "exit_code": *self.shared.code.lock().unwrap_or_else(PoisonError::into_inner),
            "hold": self.spawn.hold,
            // Brought back at its gate: the extension that opens or
            // closes it.
            "gate_keeper": self.spawn.keeper.as_ref().filter(|_| self.spawn.brought_back),
            "copy_mode": self.scrolling,
            // Whether its program asked for bracketed paste: text put
            // back is put whole only then (a line's end in it unbracketed
            // is Enter).
            "bracketed_paste": self.shared.parser().screen().bracketed_paste(),
            "cwd": self.program_cwd().map(|cwd| cwd.display().to_string()),
            "scrollback": lines,
            // What its shell said of its commands (OSC 133): hooked, one
            // running, how many ended, how the last did.
            "shell": {
                "hooked": self.shared.hooked(),
                // Whether its marks are taken only signed by imux's
                // hooks: not, any program's output may write one.
                "signed": self.shared.hook_token.is_some(),
                "marks": self.shared.marks.load(Ordering::Acquire),
                // How many commands it said started.
                "started": self.shared.started.load(Ordering::Acquire),
                "running": running,
                "ended": ended,
                "last_exit": last.and_then(|last| last.code),
                "last_ms": last.and_then(|last| last.took),
                // Where the last command's output began and ended, and
                // where the screen's top and the cursor are now, each a
                // row counted from the first ever written: `pane.read`'s
                // `rows`.
                "output_rows": self.output_rows(),
                "top_row": top_row,
                "cursor_row": cursor_row,
                "alternate": alternate,
                // Another once the rows are counted anew (the scrollback
                // cleared, the terminal reset).
                "numbering": numbering,
                // The times it was erased from a row to its end: which it
                // was, and that row. What is there now was written since.
                "erased": erased,
                // The last commands ended, each by its number (`ended` as
                // it ended): its code, time, output's and line's rows.
                "recent": recent.iter().map(|ended| ended.json(numbering, &erased)).collect::<Vec<_>>(),
                // The command started last's prompt and line, and where
                // the prompt shown began (none while one runs).
                "line_rows": line_rows,
                "prompt_row": prompt_row,
                // The prompts and lines of the last commands started (as
                // many as are still kept): what was typed, not output.
                "typed_rows": typed_rows,
            },
        }))
    }

    fn failures(&self) -> u64 {
        self.shared.failures.load(Ordering::Acquire)
    }

    fn matches(&self) -> u64 {
        self.shared.matches.load(Ordering::Acquire)
    }

    fn progress(&self) -> Option<i3tui_tiles::Progress> {
        // Its program ended, it is at nothing more: only an error stays.
        lock(&self.shared.progress)
            .filter(|at| !self.exited() || matches!(at, i3tui_tiles::Progress::Error(_)))
    }

    fn running(&self) -> Option<std::time::Duration> {
        lock(&self.shared.running_since)
            .filter(|_| !self.exited())
            .map(|since| since.elapsed())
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
    /// path run by bash, else its lines, each with Enter, its tabs kept
    /// where the program's line editor takes them quoted ([`startup_keys`]).
    fn start(&mut self, script: &str) -> bool {
        let base = self.spawn.cwd.clone().or_else(|| self.cwd());
        let quote_tabs = quotes_tabs(&self.spawn.program());
        let keys = startup_keys(script, base.as_deref(), quote_tabs);
        // Its command not run yet, a line typed now would be the answer:
        // typed once the person gave theirs.
        if self.asking() {
            let cause = crate::script::cause_now();
            let writer = Arc::clone(&self.writer);
            let shared = Arc::clone(&self.shared);
            let pid = self.pid;
            return std::thread::Builder::new()
                .name("imux-startup".to_owned())
                .spawn(move || {
                    while !shared.exited.load(Ordering::Acquire) {
                        if !still_asks(pid) {
                            shared.reached(cause);
                            shared.typed_in(keys.as_bytes());
                            let _ = write_all(&writer, keys.as_bytes());
                            return;
                        }
                        std::thread::sleep(EDITOR_HELD_LOOK);
                    }
                })
                .is_ok();
        }
        // A tab quoted (Ctrl+V) before the shell's line editor reads is
        // the terminal's to quote: the editor would get it bare and
        // complete. Such a script waits for the editor, on a thread of
        // its own, however long the shell's files take. What a person
        // types meanwhile is never held: it goes in at once (an answer
        // to a question its files ask, a Ctrl+C stopping them) and, a
        // line typed before the script, runs first. A shell with no
        // editor (dash, `bash --noediting`) reads lines as the terminal
        // cooks them, its Ctrl+V the terminal's: typed at once.
        if quote_tabs
            && keys.contains('\t')
            && has_line_editor(&self.spawn.command)
            && let Some(tty) = tty_of(self.master.as_ref())
        {
            let cause = crate::script::cause_now();
            let writer = Arc::clone(&self.writer);
            let shared = Arc::clone(&self.shared);
            let typed = keys.clone();
            let made = std::thread::Builder::new()
                .name("imux-startup".to_owned())
                .spawn(move || {
                    await_editor(&shared, &tty);
                    // Whatever ended that wait, never onto a line the
                    // person half typed: their Enter (or Ctrl+C) first,
                    // however long, then the editor reading again.
                    let mut held = false;
                    while shared.line_open.load(Ordering::Acquire)
                        && !shared.exited.load(Ordering::Acquire)
                    {
                        held = true;
                        std::thread::sleep(EDITOR_HELD_LOOK);
                    }
                    if held {
                        await_editor(&shared, &tty);
                    }
                    // An editor that asked for bracketed paste (bash 5.1+,
                    // zsh) takes each tab as a paste of its own: no Ctrl+V
                    // for the terminal to take first (the BSDs' and
                    // macOS's driver acts on it, IEXTEN set, cooked or
                    // not), the tab put in as it is.
                    let typed = if shared.parser().screen().bracketed_paste() {
                        typed.replace(QUOTED_TAB, PASTED_TAB)
                    } else {
                        typed
                    };
                    // Its cause is the script's, typed now.
                    shared.reached(cause);
                    shared.typed_in(typed.as_bytes());
                    let _ = write_all(&writer, typed.as_bytes());
                });
            if made.is_ok() {
                return true;
            }
        }
        self.send(keys.as_bytes()).is_ok()
    }

    fn save(&self) -> serde_json::Value {
        let mut spawn = self.spawn.to_restore();
        spawn.ask = self.asking();
        // A shell comes back where it was; a command where it was started,
        // as its own `cd web` would be done again from there.
        if is_shell(&spawn.command)
            && let Some(cwd) = self.program_cwd()
        {
            spawn.cwd = Some(cwd);
        }
        let mut saved = spawn.to_saved();
        if (spawn.gate || spawn.done_twice())
            && let Some(saved) = saved.as_object_mut()
        {
            saved.insert(ALONE.to_owned(), true.into());
        }
        saved
    }
}

/// The paste buffers, to choose one to paste.
struct Buffers {
    buffers: Vec<String>,
    /// The live list, numbered anew as copies come: a pick is looked up
    /// in it by its text, so a copy made meanwhile pastes no other.
    shell: Arc<Shell>,
}

impl i3tui_tiles::ChooserSource for Buffers {
    fn title(&self) -> String {
        "Paste buffers".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<i3tui_tiles::Choice> {
        let rows: Vec<i3tui_tiles::Choice> = self
            .buffers
            .iter()
            .enumerate()
            .map(|(n, buffer)| i3tui_tiles::Choice {
                id: n.to_string(),
                label: buffer.split_whitespace().collect::<Vec<_>>().join(" "),
                note: format!("{n}: {} chars", buffer.chars().count()),
                ticked: false,
                tone: i3tui_tiles::Tone::Plain,
                chip: String::new(),
            })
            .collect();
        // Found as every list finds, by what each row shows.
        i3tui_tiles::fuzzy::filter(text.trim(), rows, |row| &row.label)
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
            .parse::<i3tui_tiles::Command>()
            .map_or(Outcome::Handled, Outcome::Run)
    }
}

/// How `parser`'s screen numbers its lines now: its resets
/// ([`Events::resets`]), its epoch and whether the alternate screen shows.
/// A place kept in another numbering means nothing in this one.
fn numbering(parser: &vt100::Parser<Events>) -> (u64, u64, bool) {
    let screen = parser.screen();
    let resets = parser.callbacks().resets;
    (resets, screen.epoch(), screen.alternate_screen())
}

/// The pane command that shows output `line` in copy mode ([`reveal_said`]
/// reads it back): `-f` when the pane was floated for it and floats back
/// after, else `--`. Always one of the two, so a line that itself begins
/// with `-f ` is never taken for the flag.
pub(crate) fn reveal_command(float: bool, line: &str) -> String {
    let flag = if float { "-f" } else { "--" };
    format!("reveal {flag} {line}")
}

/// Whether a `reveal` floats back, and its line: [`reveal_command`]'s
/// flag read off. A line given bare (typed by hand) is the line whole.
fn reveal_said(rest: &str) -> (bool, &str) {
    if let Some(line) = rest.strip_prefix("-f ") {
        (true, line)
    } else if let Some(line) = rest.strip_prefix("-- ") {
        (false, line)
    } else {
        (false, rest)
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

/// A startup script's wait for the line editor of the shell on terminal
/// `tty` to read ([`editor_reading`]), nothing typed ahead and no line
/// half typed ([`Shared::line_open`]), at most [`EDITOR_WAIT`]; or for a
/// prompt drawn with no editor after it, as a shell with editing off.
fn await_editor(shared: &Shared, tty: &Path) {
    let since = std::time::Instant::now();
    let pid = lock(&shared.child).process_id();
    let mut prompted: Option<std::time::Instant> = None;
    let mut idle = Idle::new();
    // The editor reading with nothing waiting for it, for a while: a
    // line typed ahead (the person's, as the files ran) is read, then
    // run with the terminal cooked again, where a Ctrl+V would be the
    // terminal's and the tab after it bare.
    let mut steady: Option<std::time::Instant> = None;
    let ready = |steady: &mut Option<std::time::Instant>| {
        if !shared.line_open.load(Ordering::Acquire) && editor_reading(tty) {
            let since = *steady.get_or_insert_with(std::time::Instant::now);
            since.elapsed() >= EDITOR_STEADY
        } else {
            *steady = None;
            false
        }
    };
    while since.elapsed() < EDITOR_WAIT
        && !shared.exited.load(Ordering::Acquire)
        && !ready(&mut steady)
    {
        // A shell at a prompt waits, asleep: one working (its files, its
        // prompt's command, a machine too loaded to run it) is not there
        // yet, however quiet its screen.
        let waits = idle.look(pid.and_then(work_done)) >= EDITOR_AFTER_PROMPT;
        // A prompt drawn with no editor reading after it (editing turned
        // off): its shell reads lines.
        if waits
            && prompted.is_some_and(|at| at.elapsed() >= EDITOR_AFTER_PROMPT)
            && !pid.is_some_and(runs_a_program)
        {
            break;
        }
        let prompt = shared.marks.load(Ordering::Acquire) > 0 || lock(&shared.osc_cwd).is_some();
        if prompt && prompted.is_none() {
            prompted = Some(std::time::Instant::now());
        }
        // A shell not given the hooks draws no mark: its screen gone
        // quiet after it wrote is its prompt.
        if waits && !shared.given_hooks && quiet_after_output(shared, tty) {
            break;
        }
        std::thread::sleep(EDITOR_LOOK);
    }
}

/// The most a startup script with tabs to quote waits for its shell's
/// line editor to read ([`editor_reading`]): its files may take long
/// (conda, nvm). Typed then anyway, its tabs quoted for the terminal.
const EDITOR_WAIT: std::time::Duration = std::time::Duration::from_secs(60);
/// How long, once its shell drew a prompt (a mark or its folder said),
/// it waits for the editor still: a shell with editing turned off reads
/// lines as the terminal cooks them, and gets the script then.
const EDITOR_AFTER_PROMPT: std::time::Duration = std::time::Duration::from_secs(1);
/// How often it looks.
const EDITOR_LOOK: std::time::Duration = std::time::Duration::from_millis(25);
/// How often a script held for a person's half-typed line looks for its
/// end: they may take minutes, and their Enter needs no faster answer.
const EDITOR_HELD_LOOK: std::time::Duration = std::time::Duration::from_millis(100);
/// How long the editor reads, nothing waiting for it, before a script is
/// typed: what was typed ahead is read and run first.
const EDITOR_STEADY: std::time::Duration = std::time::Duration::from_millis(150);

/// The path of the terminal `master` is the master of, where the system
/// tells.
fn tty_of(master: &(dyn MasterPty + Send)) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        master.tty_name()
    }
    #[cfg(not(unix))]
    {
        let _ = master;
        None
    }
}

/// Whether a line editor reads terminal `tty` (bash's readline, zsh's
/// zle), nothing typed ahead waiting for it: it is not canonical, so a
/// key reaches the editor as it is sent, a Ctrl+V the editor's to quote
/// the next with. Opened only to look, never made anyone's controlling
/// terminal.
fn editor_reading(tty: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        rustix::fs::open(tty, flags, Mode::empty()).is_ok_and(|fd| {
            rustix::termios::tcgetattr(&fd).is_ok_and(|modes| {
                !modes
                    .local_modes
                    .contains(rustix::termios::LocalModes::ICANON)
            }) && rustix::io::ioctl_fionread(&fd).is_ok_and(|waiting| waiting == 0)
        })
    }
    #[cfg(not(unix))]
    {
        let _ = tty;
        true
    }
}

/// Whether `command` is a shell a person types into: alone, or told only
/// to be one (`-l`, `--norc`), never given a command or a file to run.
pub(crate) fn is_shell(command: &[String]) -> bool {
    let Some((program, args)) = command.split_first() else {
        return true;
    };
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.trim_start_matches('-').trim_end_matches(".exe");
    matches!(
        name,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ash"
            | "ksh"
            | "mksh"
            | "fish"
            | "nu"
            | "tcsh"
            | "csh"
            | "elvish"
            | "xonsh"
            | "pwsh"
            | "powershell"
            | "cmd"
    ) && args.iter().all(|arg| {
        arg.starts_with('-')
            && (if arg.starts_with("--") {
                !arg.starts_with("--command")
            } else {
                !arg.contains('c')
            })
    })
}

/// Whether `program` (a file name) is a shell whose line editor takes
/// Ctrl+V then Tab as a tab put in, not a completion: bash's readline,
/// zsh's zle, and sh or dash reading lines as the terminal cooks them
/// (its Ctrl+V quotes the next key). Not ssh, a container's shell, fish
/// (whose Ctrl+V pastes), ksh (whose Ctrl+V tells its version) or
/// another program: they are sent the tab as it is.
fn quotes_tabs(program: &str) -> bool {
    matches!(
        program.trim_start_matches('-'),
        "sh" | "bash" | "zsh" | "dash"
    )
}

/// Whether `command` (a pane's, empty for the person's shell) runs a
/// shell that starts a line editor of its own once its files are read
/// (bash's readline, zsh's zle): a startup script with tabs waits for it
/// ([`Terminal::start`]). `sh` is one where it is bash or zsh by another
/// name; dash is not. Nor is one told to edit nothing (`bash
/// --noediting`, `zsh +Z`, `--nozle`) or given a command (`-c`): it
/// never starts one, so a script waiting for it would wait its whole
/// minute.
fn has_line_editor(command: &[String]) -> bool {
    let spawn = Spawn {
        command: command.to_vec(),
        ..Spawn::default()
    };
    let program = spawn.program();
    let args = command.get(1..).unwrap_or_default();
    let said = |flag: &str| args.iter().any(|arg| arg == flag);
    if said("-c") {
        return false;
    }
    let bash = || !said("--noediting");
    let zsh = || {
        let off = said("--nozle")
            || said("--no-zle")
            || args
                .iter()
                .any(|arg| arg.starts_with('+') && arg.contains('Z'))
            || args.windows(2).any(|pair| {
                matches!(
                    (pair[0].as_str(), pair[1].as_str()),
                    ("-o", "nozle" | "no_zle") | ("+o", "zle")
                )
            });
        !off
    };
    match program.trim_start_matches('-') {
        "bash" => bash(),
        "zsh" => zsh(),
        "sh" => {
            let real = std::fs::canonicalize("/bin/sh").ok();
            match real
                .as_deref()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
            {
                Some(name) if name.starts_with("zsh") => zsh(),
                Some(name) if !name.starts_with("bash") => false,
                _ => bash(),
            }
        }
        _ => false,
    }
}

/// Whether the screen of `shared`'s program, a shell on terminal `tty`,
/// has stood quiet a while ([`EDITOR_AFTER_PROMPT`]) after it wrote, the
/// shell itself in front and idle (no program its files run, `sleep`,
/// `ssh`) and echoing what is typed (no secret asked for, `read -s`): a
/// shell not given the hooks drew its prompt, as far as can be told.
fn quiet_after_output(shared: &Shared, tty: &Path) -> bool {
    let pid = lock(&shared.child).process_id();
    shared.bytes.load(Ordering::Relaxed) > 0
        && now_ms().saturating_sub(shared.wrote.load(Ordering::Relaxed))
            >= u64::try_from(EDITOR_AFTER_PROMPT.as_millis()).unwrap_or(u64::MAX)
        && shell_in_front(pid)
        && !pid.is_some_and(runs_a_program)
        && echoing(tty)
}

/// How long a shell has done nothing, look by look.
struct Idle {
    since: std::time::Instant,
    /// What it had done by the last look ([`work_done`]).
    done: Option<Work>,
}

impl Idle {
    fn new() -> Self {
        Self {
            since: std::time::Instant::now(),
            done: None,
        }
    }

    /// How long it has slept with nothing done, `work` as it is now.
    fn look(&mut self, work: Option<Work>) -> std::time::Duration {
        let slept = !matches!(work, Some(Work::Awake));
        if !slept || work != self.done {
            self.since = std::time::Instant::now();
            self.done = work;
        }
        self.since.elapsed()
    }
}

/// What a process had done when looked at.
#[derive(Debug, PartialEq, Eq)]
enum Work {
    /// Running, or waiting for a processor or the disk.
    Awake,
    /// Asleep: its page faults and processor time so far, its ended
    /// children's too, as the system writes them.
    Asleep(String),
}

/// What process `pid` has done, where the system tells (Linux): `None`
/// elsewhere, and a shell is taken to wait there as its screen says.
fn work_done(pid: u32) -> Option<Work> {
    work_said(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// [`work_done`] from its `stat` file: the state after the name (which
/// may hold spaces and parentheses), then the counts, `minflt` to
/// `cstime`.
fn work_said(stat: &str) -> Option<Work> {
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    if fields.next()? != "S" {
        return Some(Work::Awake);
    }
    let counts: Vec<&str> = fields.skip(6).take(8).collect();
    Some(Work::Asleep(counts.join(" ")))
}

/// Whether process `pid` runs a program of its own (a child waited for:
/// `sleep` in a shell's files, which is in the shell's own process group
/// while job control is off), where the system tells.
fn runs_a_program(pid: u32) -> bool {
    children_said(
        std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")),
        pid,
    )
}

/// [`runs_a_program`] from its `children` file as read. Where it cannot
/// be read (macOS and the BSDs have none, a Linux kernel may not keep
/// it), `pgrep -P` says a child by its exit status: 1 none, 0 one. Not
/// run, or another status (a loaded machine): taken to run one, on every
/// system alike, so a script waits on (for the editor, at most
/// [`EDITOR_WAIT`]) rather than going to a shell still reading its files,
/// whose terminal would take its quoted tabs bare.
fn children_said(children: std::io::Result<String>, pid: u32) -> bool {
    match children {
        Ok(children) => !children.trim().is_empty(),
        Err(_) => std::process::Command::new("pgrep")
            .args(["-P", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_or(true, |status| status.code() != Some(1)),
    }
}

/// Whether terminal `tty` echoes what is typed: not while a secret is
/// read (`read -s`, a passphrase). Taken to when it cannot be told.
fn echoing(tty: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        rustix::fs::open(tty, flags, Mode::empty())
            .and_then(|fd| rustix::termios::tcgetattr(&fd))
            .map_or(true, |modes| {
                modes
                    .local_modes
                    .contains(rustix::termios::LocalModes::ECHO)
            })
    }
    #[cfg(not(unix))]
    {
        let _ = tty;
        true
    }
}

/// What a terminal is sent to run startup script `script`: `bash 'PATH'`
/// when it names a file (`~` its owner's home, a relative path in `base`,
/// the pane's folder, sent whole). Else its lines, as a person would type
/// them, each with Enter (a carriage return, as the key sends), in order:
/// each reaches whatever program is in front by then (`ssh prod` and the
/// lines after it the remote shell's). Spaces are kept as they are
/// (blank lines first and last left out); a tab is sent after Ctrl+V
/// where the program takes that as a tab put in (`quote_tabs`,
/// [`quotes_tabs`]), so a here-doc's tabs are kept, not completed. Typed
/// as text put in is ([`pasted`]): no other control character reaches
/// the program (an Esc, a Ctrl+C or Ctrl+D in a layout file stays out).
fn startup_keys(script: &str, base: Option<&Path>, quote_tabs: bool) -> String {
    let path = imux_kernel::dirs::path_in(script.trim(), base).filter(|path| path.is_file());
    let text = if let Some(path) = path {
        format!(
            "bash '{}'\n",
            path.display().to_string().replace('\'', "'\\''")
        )
    } else {
        let lines: Vec<&str> = script.lines().collect();
        let blank = |line: &&str| line.trim().is_empty();
        let first = lines.iter().position(|line| !blank(line)).unwrap_or(0);
        let last = lines
            .iter()
            .rposition(|line| !blank(line))
            .map_or(0, |at| at + 1);
        let mut text = String::new();
        for line in lines.get(first..last).unwrap_or_default() {
            text.push_str(line);
            text.push('\n');
        }
        text
    };
    let keys = String::from_utf8_lossy(&pasted(&text, false)).into_owned();
    if quote_tabs {
        keys.replace('\t', QUOTED_TAB)
    } else {
        keys
    }
}

/// A tab after Ctrl+V: put in by a line editor (or a cooked terminal),
/// not completed.
const QUOTED_TAB: &str = "\x16\t";

/// A tab as a bracketed paste of its own: put in as it is by an editor
/// that asked for bracketed paste, with nothing the terminal acts on.
const PASTED_TAB: &str = "\x1b[200~\t\x1b[201~";

/// The number of the signal the system names `name` (as `strsignal`
/// does): "Signal 9" and "Unknown signal 32" anywhere, "Killed: 9" on the
/// BSDs and macOS, and on Linux the glibc and musl names of signals 1 to
/// 31 and glibc's "Real-time signal N" (`SIGRTMIN`, 34, and `N`). A
/// number is taken only from those forms, never from the last word of
/// any name. `None` when unknown.
fn signal_number(name: &str) -> Option<u32> {
    let number = |n: &str| n.parse::<u32>().ok().filter(|n| (1..128).contains(n));
    if let Some(n) = name
        .strip_prefix("Signal ")
        .or_else(|| name.strip_prefix("Unknown signal "))
    {
        return number(n);
    }
    // glibc's: SIGRTMIN is 34 there (it keeps two for itself); musl's
    // is 35, and others' are not known here.
    if let Some(n) = name.strip_prefix("Real-time signal ") {
        return if cfg!(all(target_os = "linux", target_env = "gnu")) {
            n.parse::<u32>()
                .ok()
                .and_then(|n| n.checked_add(34))
                .filter(|n| *n < 128)
        } else {
            None
        };
    }
    if let Some((_, n)) = name.rsplit_once(": ") {
        return number(n);
    }
    // Linux's numbers, but for the architectures whose numbers differ.
    if !cfg!(target_os = "linux")
        || cfg!(any(
            target_arch = "mips",
            target_arch = "mips64",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    {
        return None;
    }
    Some(match name {
        "Hangup" => 1,
        "Interrupt" => 2,
        "Quit" => 3,
        "Illegal instruction" => 4,
        "Trace/breakpoint trap" => 5,
        "Aborted" => 6,
        "Bus error" => 7,
        "Floating point exception" | "Arithmetic exception" => 8,
        "Killed" => 9,
        "User defined signal 1" => 10,
        "Segmentation fault" => 11,
        "User defined signal 2" => 12,
        "Broken pipe" => 13,
        "Alarm clock" => 14,
        "Terminated" => 15,
        "Stack fault" => 16,
        "Child exited" | "Child process status" => 17,
        "Continued" => 18,
        "Stopped (signal)" => 19,
        "Stopped" => 20,
        "Stopped (tty input)" => 21,
        "Stopped (tty output)" => 22,
        "Urgent I/O condition" => 23,
        "CPU time limit exceeded" => 24,
        "File size limit exceeded" => 25,
        "Virtual timer expired" => 26,
        "Profiling timer expired" => 27,
        "Window changed" => 28,
        "I/O possible" => 29,
        "Power failure" => 30,
        "Bad system call" => 31,
        _ => return None,
    })
}

/// An underline of any style is one, its own colour's numbers are no
/// attributes, and colours read in each form they are sent in.
#[test]
fn an_underline_s_style_and_colour_are_read() {
    let look = |sent: &str| {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut parser = vt100::Parser::new(size(2), size(10), 0);
        parser.process(format!("\x1b[{sent}mx").as_bytes());
        parser.screen().cell(0, 0).map(style)
    };
    assert_eq!(look("4;58;2;255;0;0"), look("4"));
    assert_eq!(look("4;58;5;7;1"), look("4;1"));
    assert_eq!(look("4:3;58:2::255:0:0"), look("4"));
    assert_eq!(look("4;4:0"), look(""));
    assert_eq!(look("38:2::1:2:3"), look("38;2;1;2;3"));
    assert_eq!(look("48:2:1:2:3"), look("48;2;1;2;3"));
    let struck = look("9").map(|style| style.add_modifier);
    assert_eq!(struck, Some(Modifier::CROSSED_OUT));
    assert_eq!(look("9;29"), look(""));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_signal_s_name_gives_its_number() {
        assert_eq!(signal_number("Signal 9"), Some(9));
        assert_eq!(signal_number("Killed: 9"), Some(9));
        assert_eq!(signal_number("Unknown signal 32"), Some(32));
        assert_eq!(signal_number("Signal 300"), None);
        assert_eq!(signal_number("Something new"), None);
        // A number at the end of another name is not the signal's.
        assert_eq!(signal_number("Something new 9"), None);
        assert_eq!(signal_number("User defined signal 3"), None);
        if cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert_eq!(signal_number("Real-time signal 0"), Some(34));
            assert_eq!(signal_number("Real-time signal 9"), Some(43));
            assert_eq!(signal_number("Real-time signal 30"), Some(64));
        } else {
            assert_eq!(signal_number("Real-time signal 9"), None);
        }
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            // As glibc's strsignal names them.
            let names = [
                "Hangup",
                "Interrupt",
                "Quit",
                "Illegal instruction",
                "Trace/breakpoint trap",
                "Aborted",
                "Bus error",
                "Floating point exception",
                "Killed",
                "User defined signal 1",
                "Segmentation fault",
                "User defined signal 2",
                "Broken pipe",
                "Alarm clock",
                "Terminated",
                "Stack fault",
                "Child exited",
                "Continued",
                "Stopped (signal)",
                "Stopped",
                "Stopped (tty input)",
                "Stopped (tty output)",
                "Urgent I/O condition",
                "CPU time limit exceeded",
                "File size limit exceeded",
                "Virtual timer expired",
                "Profiling timer expired",
                "Window changed",
                "I/O possible",
                "Power failure",
                "Bad system call",
            ];
            for (n, name) in (1..).zip(names) {
                assert_eq!(signal_number(name), Some(n), "{name}");
            }
            assert_eq!(signal_number("Arithmetic exception"), Some(8));
            assert_eq!(signal_number("Child process status"), Some(17));
        }
    }

    use super::*;

    #[test]
    fn a_gated_pane_made_again_alone_asks_rather_than_wait_for_ever() {
        let gated = Spawn {
            command: vec!["make".to_owned()],
            gate: true,
            restore_gated: true,
            ..Spawn::default()
        };
        let mut saved = gated.to_saved();
        // Just opened, or its session brought back: at its gate.
        assert_eq!(gated.clone().alone(Some(&saved)), gated);
        saved[ALONE] = true.into();
        let again = Spawn::from_saved(Some(&saved)).alone(Some(&saved));
        assert!(
            again.ask && !again.gate && !again.restore_gated,
            "{again:?}"
        );
        // A command asks too; a shell, a port forwarded or a note's editor
        // comes back as it was.
        let mut saved = serde_json::json!({ "alone": true });
        let asks = |command: &[&str], saved: &mut serde_json::Value| {
            saved["command"] = serde_json::json!(command);
            Spawn::from_saved(Some(saved)).alone(Some(saved)).ask
        };
        assert!(asks(&["make", "deploy"], &mut saved));
        assert!(!asks(&["zsh"], &mut saved));
        assert!(!asks(&["imux", "mesh", "forward", "bee:80"], &mut saved));
        saved["note"] = "n1".into();
        assert!(!asks(&["nvim", "/tmp/n1"], &mut saved));
    }

    #[test]
    fn a_gated_pane_comes_back_gated_only_when_opened_restore_gated() {
        let gated = Spawn {
            command: vec!["make".to_owned()],
            gate: true,
            ..Spawn::default()
        };
        // Opened as it asked (pane.open): gated.
        assert_eq!(Spawn::from_saved(Some(&gated.to_saved())), gated);
        // Brought back: nothing would open its gate, so it runs.
        let back = Spawn::from_saved(Some(&gated.to_restore().to_saved()));
        assert!(!back.gate && back.command == ["make"], "{back:?}");
        // dag's and agents': waits still, for what keeps its record.
        let kept = Spawn {
            restore_gated: true,
            keeper: Some("dag".to_owned()),
            ..gated
        };
        let back = Spawn::from_saved(Some(&kept.to_restore().to_saved()));
        assert!(back.gate && back.restore_gated, "{back:?}");
        // Who keeps it is known only once it is back.
        assert!(!kept.brought_back && back.brought_back, "{back:?}");
        assert_eq!(back.keeper.as_deref(), Some("dag"));
        // Undone alone, it is the person's: no extension's to close.
        let alone = back.alone(Some(&serde_json::json!({ ALONE: true })));
        assert!(!alone.brought_back && alone.keeper.is_none(), "{alone:?}");
    }

    #[test]
    fn a_startup_script_s_path_runs_by_bash_and_lines_are_typed() {
        let dir = std::env::temp_dir().join(format!("imux-startup-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("it's.sh");
        let _ = std::fs::write(&file, "echo hi\n");
        let path = file.display().to_string();
        assert_eq!(
            startup_keys(&path, None, false),
            format!("bash '{}'\r", path.replace('\'', "'\\''"))
        );
        assert_eq!(
            startup_keys("cd ~/src\nmake dev  ", None, false),
            "cd ~/src\rmake dev  \r"
        );
        assert_eq!(
            startup_keys("/no/such/script.sh", None, false),
            "/no/such/script.sh\r"
        );
        // A relative path is the pane's folder's, sent whole.
        assert_eq!(
            startup_keys("it's.sh", Some(&dir), false),
            format!("bash '{}'\r", path.replace('\'', "'\\''"))
        );
        assert_eq!(startup_keys("it's.sh", None, false), "it's.sh\r");
        // No control character but Enter reaches the program.
        assert_eq!(
            startup_keys("make\x1b[201~ dev\x03", None, false),
            "make[201~ dev\r"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A startup script of lines is typed line by line, in order, never
    /// sourced: what follows an interactive program (`ssh prod`) reaches
    /// it as typeahead. Spaces are kept; a tab goes after Ctrl+V where
    /// the program's line editor takes that as a tab put in.
    #[test]
    fn a_script_of_lines_is_typed_in_order_its_tabs_and_spaces_kept() {
        assert_eq!(
            startup_keys("ssh prod\nsudo systemctl restart app\n", None, true),
            "ssh prod\rsudo systemctl restart app\r"
        );
        assert_eq!(
            startup_keys("\n  \ncat <<EOF\n\tkept  \nEOF\n\n", None, true),
            "cat <<EOF\r\x16\tkept  \rEOF\r"
        );
        assert_eq!(startup_keys("make\tdev", None, false), "make\tdev\r");
        assert_eq!(startup_keys("a\r\nb", None, false), "a\rb\r");
        assert!(quotes_tabs("bash") && quotes_tabs("-zsh") && quotes_tabs("dash"));
        assert!(!quotes_tabs("ssh") && !quotes_tabs("fish") && !quotes_tabs("ksh"));
    }

    /// Typed into a real bash: a here-doc's tabs and spaces are kept (no
    /// completion, the line editor reading before the script is typed),
    /// and its lines run in order.
    #[test]
    fn a_startup_script_typed_into_bash_keeps_tabs_and_order() {
        let Ok(bash) = which_bash() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("imux-startup-typed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec![bash, "--norc".to_owned(), "--noprofile".to_owned()],
            cwd: Some(dir.clone()),
            ..Spawn::default()
        };
        let Ok(mut pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        let script = "cat > here <<'EOF'\n\tkept  \na\tb\nEOF\necho first > order\necho second >> order\ntouch done";
        assert!(pane.start(script));
        let done = within(std::time::Duration::from_secs(10), || {
            dir.join("done").exists()
        });
        let here = std::fs::read_to_string(dir.join("here")).unwrap_or_default();
        let order = std::fs::read_to_string(dir.join("order")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let screen = pane.shared.parser().screen().contents();
        assert!(done, "the script ran to its end: {screen:?}");
        assert_eq!(here, "\tkept  \na\tb\n");
        assert_eq!(order, "first\nsecond\n");
    }

    /// A startup script typed into `command` (its files a while long, it
    /// may be) in a folder of its own named `name`, with a line typed
    /// once `typed_when` holds of the folder and the pane: the here-doc
    /// it wrote, the order its lines and the typed one ran in, how long
    /// it took.
    fn typed_startup(
        name: &str,
        command: impl FnOnce(&Path) -> Vec<String>,
        typed_when: impl Fn(&Path, &Terminal) -> bool,
    ) -> Option<(String, String, std::time::Duration)> {
        typed_startup_with(name, command, typed_when, b"echo person >> order\r", 2)
    }

    /// Shell files that say they started, then wait for the test's `go`
    /// (written once the person typed): files as slow as a test needs,
    /// however loaded the machine, never ended by a clock. They wait in
    /// a subshell, a program of the shell's own all the while, as a slow
    /// file's `sleep` is.
    const FILES_UNTIL_GO: &str = "touch started\n(while [ ! -e go ]; do sleep 0.05; done)\n";

    /// Whether the shell in `pane` runs a program of its own now (its
    /// files' `sleep`).
    fn runs_one(pane: &Terminal) -> bool {
        lock(&pane.shared.child)
            .process_id()
            .is_some_and(runs_a_program)
    }

    /// [`typed_startup`], `typed` the person's keys, done once `order`
    /// holds `lines` lines and the script's last line ran.
    fn typed_startup_with(
        name: &str,
        command: impl FnOnce(&Path) -> Vec<String>,
        typed_when: impl Fn(&Path, &Terminal) -> bool,
        typed: &[u8],
        lines: usize,
    ) -> Option<(String, String, std::time::Duration)> {
        let dir = std::env::temp_dir().join(format!("imux-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: command(&dir),
            cwd: Some(dir.clone()),
            ..Spawn::default()
        };
        let mut pane = Terminal::spawn(spawn, &shell).ok()?;
        let since = std::time::Instant::now();
        let script = "cat > here <<'EOF'\n\tkept\nEOF\necho script >> order\ntouch done";
        assert!(pane.start(script));
        // The person types once the test's moment came: a condition,
        // never a clock a loaded machine outruns.
        let came = within(std::time::Duration::from_secs(20), || {
            typed_when(&dir, &pane)
        });
        assert!(
            came,
            "{name}: never came: {:?}",
            pane.shared.parser().screen().contents()
        );
        assert!(pane.send(typed).is_ok());
        // Files waiting for it ([`FILES_UNTIL_GO`]) end now: what was
        // typed is in before them.
        let _ = std::fs::write(dir.join("go"), "");
        let done = within(std::time::Duration::from_secs(20), || {
            dir.join("done").exists()
                && std::fs::read_to_string(dir.join("order"))
                    .is_ok_and(|order| order.lines().count() == lines)
        });
        let took = since.elapsed();
        let here = std::fs::read_to_string(dir.join("here")).unwrap_or_default();
        let order = std::fs::read_to_string(dir.join("order")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            done,
            "{name}: ran: {:?}",
            pane.shared.parser().screen().contents()
        );
        Some((here, order, took))
    }

    /// Dash has no line editor: a script with tabs is typed at once, its
    /// tabs quoted for the terminal, and kept.
    #[test]
    fn a_startup_script_typed_into_dash_goes_at_once_its_tabs_kept() {
        let Some(dash) = ["/bin/dash", "/usr/bin/dash"]
            .into_iter()
            .find(|path| Path::new(path).is_file())
        else {
            return;
        };
        let Some((here, order, took)) = typed_startup(
            "startup-dash",
            |_| vec![dash.to_owned()],
            |dir, _| dir.join("done").exists(),
        ) else {
            return;
        };
        assert_eq!(here, "\tkept\n");
        assert_eq!(order, "script\nperson\n");
        assert!(took < std::time::Duration::from_secs(3), "{took:?}");
    }

    /// Bash whose files take longer than a moment (conda, nvm): the
    /// script waits for its line editor, its tabs kept; what is typed
    /// meanwhile is never held: it went in first, so it runs first.
    #[test]
    fn a_startup_script_waits_for_a_slow_bash_and_what_is_typed_meanwhile_goes_first() {
        let Ok(bash) = which_bash() else {
            return;
        };
        let Some((here, order, _)) = typed_startup(
            "startup-slow",
            |dir| {
                let rc = dir.join("slow.rc");
                let _ = std::fs::write(&rc, FILES_UNTIL_GO);
                vec![bash, "--rcfile".to_owned(), rc.display().to_string()]
            },
            // While its files still run.
            |dir, _| dir.join("started").exists(),
        ) else {
            return;
        };
        assert_eq!(here, "\tkept\n");
        assert_eq!(order, "person\nscript\n");
    }

    /// Bash whose files work a while in bash itself, no program of theirs
    /// running and nothing written (a big completion file): not taken for
    /// a prompt with no editor, whether or not they said a folder first
    /// (as a prompt does). The script waits, its tabs kept.
    #[test]
    fn a_startup_script_waits_for_a_bash_busy_in_its_own_files() {
        let Ok(bash) = which_bash() else {
            return;
        };
        for (name, says) in [
            ("startup-busy", ""),
            ("startup-busy-said", "printf '\\e]7;file:///tmp\\a'\n"),
        ] {
            let Some((here, order, _)) = typed_startup(
                name,
                |dir| {
                    let rc = dir.join("busy.rc");
                    let busy = "touch started\nSECONDS=0\nwhile ((SECONDS < 4)); do :; done\n";
                    let _ = std::fs::write(&rc, format!("{says}{busy}"));
                    vec![
                        bash.clone(),
                        "--rcfile".to_owned(),
                        rc.display().to_string(),
                    ]
                },
                |dir, _| dir.join("started").exists(),
            ) else {
                return;
            };
            assert_eq!(here, "\tkept\n", "{name}");
            assert_eq!(order, "person\nscript\n", "{name}");
        }
    }

    /// A shell's files asking (a passphrase, `read -s`) while a startup
    /// script waits: the person's answer reaches them, and the script
    /// runs after, its tabs kept.
    #[test]
    fn a_question_a_slow_bash_s_files_ask_gets_the_person_s_answer_then_the_script_runs() {
        let Ok(bash) = which_bash() else {
            return;
        };
        let Some((here, order, _)) = typed_startup_with(
            "startup-read",
            |dir| {
                let rc = dir.join("read.rc");
                let _ = std::fs::write(
                    &rc,
                    "sleep 1\nread -s -p 'passphrase: ' pw\necho \"rc $pw\" >> order\n",
                );
                vec![bash, "--rcfile".to_owned(), rc.display().to_string()]
            },
            // Once it is asked: its question shown, the terminal no
            // longer echoing.
            |_, pane| {
                pane.shared
                    .parser()
                    .screen()
                    .contents()
                    .contains("passphrase:")
                    && tty_of(pane.master.as_ref()).is_some_and(|tty| !echoing(&tty))
            },
            b"secret\r",
            2,
        ) else {
            return;
        };
        assert_eq!(order, "rc secret\nscript\n");
        assert_eq!(here, "\tkept\n");
    }

    /// A person's Ctrl+C while a startup script waits for slow files
    /// (`sleep 8`) stops them at once: the script runs well before.
    #[test]
    fn a_ctrl_c_typed_while_a_startup_script_waits_stops_slow_files() {
        let Ok(bash) = which_bash() else {
            return;
        };
        let Some((here, order, took)) = typed_startup_with(
            "startup-intr",
            |dir| {
                let rc = dir.join("intr.rc");
                let _ = std::fs::write(&rc, "sleep 8\n");
                vec![bash, "--rcfile".to_owned(), rc.display().to_string()]
            },
            // While its files' `sleep` runs.
            |_, pane| runs_one(pane),
            b"\x03",
            1,
        ) else {
            return;
        };
        assert_eq!(here, "\tkept\n");
        assert_eq!(order, "script\n");
        assert!(took < std::time::Duration::from_secs(6), "{took:?}");
    }

    /// A line half typed while a startup script waits for a slow bash
    /// (its editor reads keys one at a time: nothing waits on the
    /// terminal): the script is not glued onto it, but typed after the
    /// person's Enter, their line run first.
    #[test]
    fn a_startup_script_waits_for_a_half_typed_line_to_be_entered() {
        let Ok(bash) = which_bash() else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("imux-startup-half-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let rc = dir.join("slow.rc");
        let _ = std::fs::write(&rc, FILES_UNTIL_GO);
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec![bash, "--rcfile".to_owned(), rc.display().to_string()],
            cwd: Some(dir.clone()),
            ..Spawn::default()
        };
        let Ok(mut pane) = Terminal::spawn(spawn, &shell) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let script = "cat > here <<'EOF'\n\tkept\nEOF\necho script >> order\ntouch done";
        assert!(pane.start(script));
        // Half typed while the files still run, which end once it is.
        let started = within(std::time::Duration::from_secs(20), || {
            dir.join("started").exists()
        });
        assert!(started, "{:?}", pane.shared.parser().screen().contents());
        assert!(pane.send(b"echo person >> order").is_ok());
        let _ = std::fs::write(dir.join("go"), "");
        // The editor reading, the half line taken in (nothing waiting
        // for it), then a while longer than a script waits for it to
        // stay so.
        let tty = tty_of(pane.master.as_ref());
        let reading = within(std::time::Duration::from_secs(20), || {
            tty.as_deref().is_none_or(editor_reading)
                && pane
                    .shared
                    .parser()
                    .screen()
                    .contents()
                    .contains("echo person >> order")
        });
        assert!(reading, "{:?}", pane.shared.parser().screen().contents());
        std::thread::sleep(EDITOR_STEADY * 4);
        let early = dir.join("done").exists();
        assert!(pane.send(b"\r").is_ok());
        let done = within(std::time::Duration::from_secs(20), || {
            dir.join("done").exists()
                && std::fs::read_to_string(dir.join("order"))
                    .is_ok_and(|order| order.lines().count() == 2)
        });
        let here = std::fs::read_to_string(dir.join("here")).unwrap_or_default();
        let order = std::fs::read_to_string(dir.join("order")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        let screen = pane.shared.parser().screen().contents();
        assert!(!early, "typed onto the half line: {screen:?}");
        assert!(done, "ran: {screen:?}");
        assert_eq!(order, "person\nscript\n");
        assert_eq!(here, "\tkept\n");
    }

    /// A shell is idle while it sleeps and its counts stand still: not
    /// one waiting for a processor, nor one that ran something between
    /// two looks. Where the system says nothing, its screen decides.
    #[test]
    fn a_shell_is_idle_only_asleep_with_nothing_done() {
        let stat = |state: &str, faults: u32| {
            work_said(&format!(
                "7 (a (b) c) {state} 1 7 7 34816 7 4194304 {faults} 20 0 0 3 1 2 0 20 0 1 0 99"
            ))
        };
        assert_eq!(stat("R", 5), Some(Work::Awake));
        assert_eq!(stat("D", 5), Some(Work::Awake));
        assert_eq!(
            stat("S", 5),
            Some(Work::Asleep("5 20 0 0 3 1 2 0".to_owned()))
        );
        let moment = std::time::Duration::from_millis(20);
        for (then, idle) in [
            (stat("S", 5), true),
            (stat("S", 6), false),
            (stat("R", 5), false),
        ] {
            let mut slept = Idle::new();
            slept.look(stat("S", 5));
            std::thread::sleep(moment);
            assert_eq!(slept.look(then) >= moment, idle);
        }
        let mut unsaid = Idle::new();
        std::thread::sleep(moment);
        assert!(unsaid.look(None) >= moment);
    }

    /// A children file that cannot be read (a kernel keeping none, a
    /// system with no `/proc`) is asked of `pgrep`: a process with a
    /// child runs a program, as on macOS.
    #[test]
    fn a_child_is_found_where_the_children_file_cannot_be_read() {
        let Ok(mut child) = std::process::Command::new("sleep").arg("5").spawn() else {
            return;
        };
        let unread = || Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        let found = children_said(unread(), std::process::id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(found, "this test's own sleep");
        assert!(children_said(Ok("1234 ".to_owned()), 1));
        assert!(!children_said(Ok(String::new()), 1));
    }

    /// A bash that never starts its line editor (`--noediting`, or
    /// editing turned off in its files, no hooks to say its prompt) gets
    /// its script in moments, not after the minute's wait.
    #[test]
    fn a_startup_script_into_a_bash_editing_nothing_goes_in_moments() {
        let Ok(bash) = which_bash() else {
            return;
        };
        for (name, off) in [("startup-noedit", true), ("startup-setoff", false)] {
            let Some((here, order, took)) = typed_startup(
                name,
                |dir| {
                    let rc = dir.join("plain.rc");
                    let text = if off { "" } else { "set +o emacs +o vi\n" };
                    let _ = std::fs::write(&rc, text);
                    let mut command = vec![bash.clone()];
                    if off {
                        command.push("--noediting".to_owned());
                    }
                    command.extend(["--rcfile".to_owned(), rc.display().to_string()]);
                    command
                },
                |dir, _| dir.join("done").exists(),
            ) else {
                return;
            };
            assert_eq!(here, "\tkept\n", "{name}");
            assert_eq!(order, "script\nperson\n", "{name}");
            assert!(took < EDITOR_WAIT / 2, "{name}: {took:?}");
        }
    }

    #[test]
    fn a_shell_told_to_edit_nothing_has_no_line_editor() {
        let words =
            |line: &str| -> Vec<String> { line.split_whitespace().map(str::to_owned).collect() };
        assert!(has_line_editor(&words("/bin/bash")));
        assert!(has_line_editor(&words("-zsh")));
        assert!(has_line_editor(&words("bash --norc -O extglob")));
        assert!(!has_line_editor(&words("bash --noediting")));
        assert!(!has_line_editor(&words("bash -c make")));
        assert!(!has_line_editor(&words("zsh +Z")));
        assert!(!has_line_editor(&words("zsh --nozle")));
        assert!(!has_line_editor(&words("zsh -o nozle")));
        assert!(!has_line_editor(&words("dash")));
        assert!(!has_line_editor(&words("python3")));
    }

    fn which_bash() -> Result<String, ()> {
        ["/bin/bash", "/usr/bin/bash", "/usr/local/bin/bash"]
            .into_iter()
            .find(|path| Path::new(path).is_file())
            .map(str::to_owned)
            .ok_or(())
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
    fn a_scroll_allows_for_the_rows_that_came_since_the_last_look() {
        let mut parser = parser(2, 10, 100);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        let seen = parser.screen().scrolled();
        // Three back: 2 and 3 are shown, whatever came meanwhile.
        parser.process(b"\r\n7\r\n8");
        assert_eq!(scroll_back(parser.screen_mut(), 3, seen), 3);
        assert_eq!(parser.screen().contents(), "2\n3");
        // Back at the live screen, it is the newest that shows.
        assert_eq!(scroll_back(parser.screen_mut(), 0, seen), 0);
        assert_eq!(parser.screen().contents(), "7\n8");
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

    /// A line longer than its pane is one line however wide the pane has
    /// been since, and none of it goes missing.
    #[test]
    fn a_line_is_one_line_at_any_width() {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let long = "0123456789abcdefghijklmno";
        let mut screen = parser(3, 10, 100);
        screen.process(format!("{long}\r\none\r\ntwo\r\n").as_bytes());
        for cols in [10, 30, 9, 10, 12, 5, 10] {
            screen.screen_mut().set_size(size(3), size(cols));
            assert_eq!(
                text_of(&mut screen, 100),
                format!("{long}\none\ntwo\n"),
                "at {cols}"
            );
        }
        // Copied from a wider pane too, with no blanks where it went on.
        screen.screen_mut().set_size(size(3), size(30));
        let mut lines = crate::copy::Lines::new(&mut screen);
        let first = crate::copy::At {
            line: lines.first(),
            col: 0,
        };
        assert_eq!(lines.between(first, first, true), format!("{long}\n"));
        // Where a pane hides its end, a copy never joins what is either
        // side of it.
        let mut wide = parser(3, 10, 100);
        wide.process(format!("{long}\r\n\r\n\r\n").as_bytes());
        wide.screen_mut().set_size(size(3), size(5));
        let mut lines = crate::copy::Lines::new(&mut wide);
        let first = crate::copy::At {
            line: lines.first(),
            col: 0,
        };
        assert_eq!(lines.between(first, first, true), "01234\n");
    }

    /// A line that just fills its pane, the pane's height changed: what
    /// comes next goes on after it, not over its last character.
    #[test]
    fn a_full_line_keeps_its_last_character_past_a_resize() {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut screen = parser(3, 10, 100);
        screen.process(b"0123456789");
        screen.screen_mut().set_size(size(5), size(10));
        screen.screen_mut().set_size(size(5), size(6));
        screen.screen_mut().set_size(size(5), size(10));
        screen.process(b"NEXT");
        assert_eq!(text_of(&mut screen, 0), "0123456789NEXT\n");
        // One that just fills the narrower pane, there or wide again.
        for back in [6, 10] {
            let mut screen = parser(3, 10, 100);
            screen.process(b"012345");
            screen.screen_mut().set_size(size(3), size(6));
            screen.screen_mut().set_size(size(3), size(back));
            screen.process(b"NEXT");
            assert_eq!(text_of(&mut screen, 0), "012345NEXT\n", "at {back}");
        }
        // Not filled, its cursor put just past the edge: the last column.
        let mut screen = parser(3, 10, 100);
        screen.process(b"ab\x1b[7G");
        screen.screen_mut().set_size(size(3), size(6));
        screen.process(b"X");
        assert_eq!(text_of(&mut screen, 0), "ab   X\n");
        // A saved cursor hidden past the edge splits no line gone on.
        let mut screen = parser(3, 10, 100);
        screen.process(b"012345\x1b[9G\x1b7\x1b[7G");
        screen.screen_mut().set_size(size(3), size(6));
        screen.process(b"NEXT");
        screen.screen_mut().set_size(size(3), size(10));
        assert_eq!(text_of(&mut screen, 10), "012345NEXT\n");
    }

    /// A cursor past the end of its line is where it was once its pane is
    /// as wide again, nothing of the line hidden meanwhile.
    #[test]
    fn a_cursor_a_narrower_pane_moves_goes_back() {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut screen = parser(3, 10, 100);
        screen.process(b"ab\x1b[8G");
        screen.screen_mut().set_size(size(3), size(4));
        assert_eq!(screen.screen().cursor_position(), (0, 3));
        screen.screen_mut().set_size(size(3), size(10));
        assert_eq!(screen.screen().cursor_position(), (0, 7));
        screen.process(b"X");
        assert_eq!(text_of(&mut screen, 0), "ab     X\n");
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
        // ssh's options after the host are its own, up to a command.
        assert_eq!(
            connect("ssh web1 -p 2222 -l root").as_deref(),
            Some("ssh -p 2222 -l root web1")
        );
        assert_eq!(
            connect("ssh web1 ls -A").as_deref(),
            Some("ssh web1"),
            "the command's options are not ssh's"
        );
        assert_eq!(
            connect("et -p 2022 me@web1").as_deref(),
            Some("ssh me@web1")
        );
        assert_eq!(
            connect("et --port 2022 web1 -u me").as_deref(),
            Some("ssh me@web1")
        );
        assert_eq!(
            connect("mosh --ssh ssh --predict=always web1 top").as_deref(),
            Some("ssh web1")
        );
        assert_eq!(connect("et -u me web1").as_deref(), Some("ssh me@web1"));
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
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..Spawn::default()
        };
        Terminal::spawn(spawn, &shell).ok()
    }

    /// A pane whose program was reaped hangs up no process group when
    /// closed: its pid, the group's id, may be another program's by then.
    /// One still running has its group hung up.
    #[test]
    fn a_pane_whose_program_was_reaped_hangs_up_no_group() {
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec!["true".to_owned()],
            hold: true,
            ..Spawn::default()
        };
        let Ok(pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        let reaped = within(std::time::Duration::from_secs(10), || {
            pane.shared.reaped.load(Ordering::Acquire)
        });
        assert!(reaped, "its program ended and was waited for");
        assert_eq!(pane.group_to_hang_up(), None);
        let Some(running) = sleeping() else {
            return;
        };
        assert!(running.pid.is_some());
        assert_eq!(running.group_to_hang_up(), running.pid);
    }

    /// A closed pane whose program shrugs off the hang-up closes at
    /// once: the program is killed after, on a thread of its own, never
    /// slept on by the session thread.
    #[cfg(unix)]
    #[test]
    fn a_pane_closed_never_waits_for_its_program_to_end() {
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = Spawn {
            command: vec![
                "sh".to_owned(),
                "-c".to_owned(),
                "trap '' HUP; echo ready; exec sleep 30".to_owned(),
            ],
            ..Spawn::default()
        };
        let Ok(pane) = Terminal::spawn(spawn, &shell) else {
            return;
        };
        let ready = within(std::time::Duration::from_secs(10), || {
            pane.shared.parser().screen().contents().contains("ready")
        });
        assert!(ready, "its program started");
        let shared = Arc::clone(&pane.shared);
        let since = std::time::Instant::now();
        drop(pane);
        let took = since.elapsed();
        assert!(took < HANG_UP_GRACE / 2, "closing took {took:?}");
        let ended = within(std::time::Duration::from_secs(5), || {
            shared.reaped.load(Ordering::Acquire)
        });
        assert!(ended, "its program killed and waited for");
    }

    /// Where asking a foreground program's name runs `ps`, it is asked
    /// again only after a while or of another process group's leader.
    #[test]
    fn a_foreground_program_is_asked_again_only_after_a_while() {
        let kept = std::cell::RefCell::new(None);
        let asked = std::cell::Cell::new(0);
        let ask = |name: &str| {
            asked.set(asked.get() + 1);
            Some(name.to_owned())
        };
        assert_eq!(
            kept_program(&kept, 7, |_| ask("vim")).as_deref(),
            Some("vim")
        );
        assert_eq!(
            kept_program(&kept, 7, |_| ask("less")).as_deref(),
            Some("vim")
        );
        assert_eq!(asked.get(), 1, "kept");
        assert_eq!(
            kept_program(&kept, 8, |_| ask("less")).as_deref(),
            Some("less")
        );
        assert_eq!(asked.get(), 2, "another leader asked of");
        if let Some((at, _, _)) = kept.borrow_mut().as_mut()
            && let Some(old) = at.checked_sub(HOST_EVERY)
        {
            *at = old;
        }
        assert_eq!(
            kept_program(&kept, 8, |_| ask("top")).as_deref(),
            Some("top")
        );
        assert_eq!(asked.get(), 3, "asked again after a while");
    }

    /// A found line that begins with `-f ` is the line, not the flag
    /// that floats the pane back.
    #[test]
    fn a_revealed_line_starting_with_a_flag_is_kept_whole() {
        let read = |float, line| {
            let command = reveal_command(float, line);
            let rest = command
                .strip_prefix("reveal ")
                .unwrap_or_default()
                .to_owned();
            let (float, line) = reveal_said(&rest);
            (float, line.to_owned())
        };
        assert_eq!(read(false, "-f missing"), (false, "-f missing".to_owned()));
        assert_eq!(read(true, "-f missing"), (true, "-f missing".to_owned()));
        assert_eq!(read(false, "-- x"), (false, "-- x".to_owned()));
        assert_eq!(read(true, "error: x"), (true, "error: x".to_owned()));
        assert_eq!(reveal_said("typed by hand"), (false, "typed by hand"));
    }

    /// An input that takes nothing: its program gone.
    struct Refusing;

    impl std::io::Write for Refusing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl crate::streams::Input for Refusing {}

    /// A person's keys the program never took are not kept in the input
    /// history as typed; those it took are.
    #[test]
    fn keys_the_program_never_took_are_not_kept_as_typed() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        *lock(&pane.writer) = Box::new(Refusing);
        assert!(pane.send_keys(b"echo lost\r").is_err());
        *lock(&pane.writer) = Box::new(Vec::new());
        assert!(pane.send_keys(b"echo kept\r").is_ok());
        let typed = pane.shell.typed();
        let kept: Vec<&str> = typed
            .search("echo", None, 10)
            .into_iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(kept, ["echo kept"]);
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
            i3tui_data::waker::Waker::default(),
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

    /// A drag of `pane` from `from` to `to`.
    fn dragged(
        pane: &mut Terminal,
        from: ratatui::layout::Position,
        to: ratatui::layout::Position,
    ) {
        pane.pressed_at(from);
        pane.select_cells(to, Pick::Drag);
    }

    #[test]
    fn a_drag_starts_on_the_line_pressed_though_output_moved_it() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(3, 20);
        pane.shared
            .parser()
            .process(b"\x1b[2J\x1b[Hone\r\ntwo\r\nthree");
        pane.sync();
        let cell = |x, y| ratatui::layout::Position::new(x, y);
        pane.pressed_at(cell(0, 1));
        pane.shared.parser().process(b"\r\nfour\r\nfive");
        pane.sync();
        pane.scrolling = true;
        pane.select_cells(cell(1, 2), Pick::Drag);
        let anchor = pane.copy.anchor.map_or(isize::MIN, |at| at.line);
        assert_eq!(pane.line(anchor).text().0.trim_end(), "two");
    }

    #[test]
    fn a_drag_over_a_screen_cleared_since_its_press_selects_nothing() {
        for clear in [&b"\x1b[H\x1b[2J\x1b[3J"[..], b"\x1bc", b"\x1b[?1049h"] {
            let Some(mut pane) = sleeping() else {
                return;
            };
            pane.resize(3, 20);
            pane.shared.parser().process(b"one\r\ntwo\r\nthree\r\nfour");
            pane.sync();
            pane.scrolling = true;
            let cell = |x, y| ratatui::layout::Position::new(x, y);
            pane.pressed_at(cell(0, 1));
            pane.shared.parser().process(clear);
            pane.shared.parser().process(b"new\r\nlines\r\n");
            pane.select_cells(cell(2, 0), Pick::Drag);
            pane.select_cells(cell(3, 0), Pick::Drag);
            assert!(pane.copy.anchor.is_none() && pane.copy.lost, "{clear:?}");
            // The next drag is its own.
            dragged(&mut pane, cell(0, 0), cell(2, 0));
            assert!(pane.copy.anchor.is_some() && !pane.copy.lost, "{clear:?}");
        }
    }

    #[test]
    fn a_drag_selects_from_its_press_and_a_shift_click_extends_it() {
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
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
        dragged(&mut pane, cell(4, 0), cell(4, 1));
        assert_eq!(pane.copy.anchor, Some(pane.at_cell(cell(4, 0))));
        assert_eq!(pane.copy.cursor, pane.at_cell(cell(4, 1)));
        // Shift+click: the same start, a new end.
        pane.select_cells(cell(3, 2), Pick::Extend);
        assert_eq!(pane.copy.anchor, Some(pane.at_cell(cell(4, 0))));
        assert_eq!(pane.copy.cursor, pane.at_cell(cell(3, 2)));
        // The gutter's columns are no text: a cell's column is the
        // screen's, right of it.
        pane.gutter = 3;
        assert_eq!(pane.at_cell(cell(5, 0)).col, 2);
        assert_eq!(pane.at_cell(cell(1, 0)).col, 0);
    }

    #[test]
    fn a_drag_from_a_wide_character_s_right_half_takes_it() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(3, 20);
        pane.shared
            .parser()
            .process("\x1b[2J\x1b[Hab日本cd".as_bytes());
        pane.sync();
        pane.scrolling = true;
        let cell = |x, y| ratatui::layout::Position::new(x, y);
        // Down on 日's right half (column 3), dragged right to `c`.
        dragged(&mut pane, cell(3, 0), cell(6, 0));
        let (from, to) = (pane.copy.anchor.unwrap_or_default(), pane.copy.cursor);
        assert_eq!(from.col, 2, "the anchor at 日's start");
        let text = Lines::new(&mut pane.shared.parser()).between(from, to, false);
        assert_eq!(text, "日本c");
    }

    #[test]
    fn copy_mode_s_places_never_outlive_a_cleared_scrollback_or_a_reset() {
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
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

    /// The selection's text, whole lines, as `y` with `V` copies it.
    fn selected(pane: &mut Terminal) -> String {
        let to = pane.copy.cursor;
        let from = pane.copy.anchor.unwrap_or(to);
        Lines::new(&mut pane.shared.parser()).between(from, to, true)
    }

    #[test]
    fn a_selection_on_the_alternate_screen_stays_on_its_text_through_a_resize() {
        // Grown, the main screen pulled rows back out of its scrollback
        // and the alternate screen's selection moved by their count.
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(10, 20);
        let mut parser = pane.shared.parser();
        for n in 0..50 {
            parser.process(format!("{n}\r\n").as_bytes());
        }
        parser.process(b"\x1b[?1049h\x1b[2J\x1b[Ha\r\nb\r\nc");
        drop(parser);
        pane.sync();
        pane.scrolling = true;
        pane.copy.anchor = Some(At { line: 1, col: 0 });
        pane.copy.cursor = At { line: 2, col: 0 };
        assert_eq!(selected(&mut pane), "b\nc\n");
        pane.resize(20, 20);
        assert_eq!(selected(&mut pane), "b\nc\n", "grown");
        pane.resize(5, 20);
        assert_eq!(selected(&mut pane), "b\nc\n", "shrunk");
    }

    #[test]
    fn a_selection_gone_from_the_scrollback_is_dropped() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(5, 20);
        pane.sync();
        pane.scrolling = true;
        let feed = |pane: &Terminal, lines: usize| {
            let mut parser = pane.shared.parser();
            for n in 0..lines {
                parser.process(format!("{n}\r\n").as_bytes());
            }
        };
        feed(&pane, 20);
        pane.sync();
        pane.copy.anchor = Some(At { line: -3, col: 0 });
        pane.copy.cursor = At { line: -2, col: 0 };
        feed(&pane, 10);
        pane.sync();
        assert!(pane.copy.anchor.is_some() && !pane.copy.lost, "still there");
        feed(&pane, 200_000);
        pane.sync();
        assert!(pane.copy.anchor.is_none() && pane.copy.lost);
        pane.move_to(At { line: 0, col: 0 });
        assert!(!pane.copy.lost, "a move starts anew");
        // One end gone: at the start of the first line left.
        let first = {
            let mut parser = pane.shared.parser();
            Lines::new(&mut parser).first()
        };
        pane.copy.anchor = Some(At {
            line: first,
            col: 4,
        });
        pane.copy.cursor = At { line: 1, col: 2 };
        feed(&pane, 2);
        pane.sync();
        assert_eq!(
            pane.copy.anchor,
            Some(At {
                line: first,
                col: 0
            })
        );
        assert_eq!(pane.copy.cursor.col, 2);
    }

    #[test]
    fn showing_the_other_screen_drops_the_selection() {
        let Some(mut pane) = sleeping() else {
            return;
        };
        pane.resize(3, 10);
        pane.shared.parser().process(b"one\r\ntwo\r\nthree");
        pane.sync();
        pane.scrolling = true;
        for switch in [&b"\x1b[?1049h"[..], b"\x1b[?1049l"] {
            pane.copy.anchor = Some(At { line: 0, col: 0 });
            pane.copy.cursor = At { line: 1, col: 0 };
            pane.shared.parser().process(switch);
            pane.sync();
            assert_eq!(pane.copy.anchor, None, "{switch:?}");
            assert!(pane.copy.lost, "{switch:?}: said, as it is copied");
        }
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

    /// Two commands ended in one read (one typed ahead while the first
    /// ran): each kept by its number, the first's code and rows still
    /// there once the second has ended; and only the last eight kept.
    #[test]
    fn each_command_ended_is_kept_by_its_number() {
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let mut screen =
            vt100::Parser::new_with_callbacks(size(10), size(30), 100, Events::default());
        screen.process(
            "\x1b]7;file:///x\x07$ sleep 1; echo MINE\r\n\x1b]133;C\x07MINE\r\n\x1b]133;D;5\x07\x1b]7;file:///x\x07$ echo typed\r\n\x1b]133;C\x07typed\r\n\x1b]133;D;0\x07\x1b]7;file:///x\x07$ "
                .as_bytes(),
        );
        let mut recent = std::collections::VecDeque::new();
        let (mut rows, mut began, mut prompt, mut line) =
            ((None, None), ((0, 0), false), None, None);
        for (osc, _, at) in std::mem::take(&mut screen.callbacks_mut().oscs) {
            match osc {
                crate::osc::Osc::Cwd(_) => prompt = Some((at.row, at.numbering)),
                crate::osc::Osc::Started(_) => {
                    (rows, began) = output_started(at);
                    line = Some((line_started(prompt.take(), at), at.numbering, at.erases));
                }
                crate::osc::Osc::Ended(code, _) => {
                    rows = output_ended(rows, began, at);
                    let number = recent.len() as u64 + 1;
                    keep_ended(
                        &mut recent,
                        Ended {
                            number,
                            code,
                            took: None,
                            output: rows,
                            line,
                            numbering: at.numbering,
                            unsaid: false,
                            alternate: at.alternate,
                        },
                    );
                }
                _ => {}
            }
        }
        let first = recent.iter().find(|ended| ended.number == 1).copied();
        let Some(Ended {
            code,
            output: (Some(from), Some((to, cols))),
            line: Some(((lf, lt), ..)),
            ..
        }) = first
        else {
            panic!("the first command is kept: {recent:?}");
        };
        assert_eq!(code, Some(5));
        assert_eq!(rows_of(screen.screen(), from, to, cols).0, "MINE\n");
        // Its line: the prompt and what was typed, not its output.
        assert_eq!(
            rows_of(screen.screen(), lf, lt, None).0,
            "$ sleep 1; echo MINE\n"
        );
        assert_eq!(
            recent.back().map(|last| (last.number, last.code)),
            Some((2, Some(0)))
        );
        let kept = recent[0];
        for number in 3..=12 {
            keep_ended(&mut recent, Ended { number, ..kept });
        }
        assert_eq!(recent.len(), KEPT_ENDED);
        assert_eq!(recent.front().map(|first| first.number), Some(5));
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
        // Left open: none of the main screen's rows (it wrote on the
        // alternate one; never the rows from before its start).
        let (text, (from, _), top) = output_of(filled, "\x1b[?1049hfull");
        assert_eq!(text, "");
        assert_ne!(from, Some(top));
        // Begun on the alternate screen, ended on the main one: what it
        // wrote there once back, from where the main screen's cursor was.
        let alternate = format!("{filled}\x1b[?1049h");
        assert_eq!(output_of(&alternate, "\x1b[?1049lx\r\n").0, "x\n");
        // Begun and ended on the alternate screen: no main rows either.
        assert_eq!(output_of(&alternate, "INALT\r\n").0, "");
    }

    /// The record of a command ended on the alternate screen says so.
    #[test]
    fn a_command_ended_on_the_alternate_screen_is_said_to_have() {
        let ended = Ended {
            number: 1,
            code: Some(2),
            took: None,
            output: (Some(3), Some((3, None))),
            line: None,
            numbering: (0, 0),
            unsaid: false,
            alternate: true,
        };
        assert_eq!(ended.json((0, 0), &[])["alternate"], true);
        let main = Ended {
            alternate: false,
            ..ended
        };
        assert_eq!(main.json((0, 0), &[])["alternate"], false);
    }

    /// Once its shell said something signed, a command's start or end
    /// not signed is a program's output (`cat` of a file holding one),
    /// not a sign the hooks are lost; a prompt not signed is no sign at
    /// once ([`suspect_prompt`]).
    #[test]
    fn unsigned_marks_after_a_signed_one_are_output() {
        use crate::osc::Osc;
        assert!(!unsigned_loses_hooks(&Osc::Prompt, true));
        assert!(!unsigned_loses_hooks(&Osc::Prompt, false));
        for mark in [Osc::Started(None), Osc::Ended(Some(0), None)] {
            assert!(!unsigned_loses_hooks(&mark, true), "{mark:?}");
            assert!(unsigned_loses_hooks(&mark, false), "{mark:?}");
        }
        assert!(!unsigned_loses_hooks(&Osc::Cwd("/tmp".into()), true));
        assert!(!unsigned_loses_hooks(&Osc::Cwd("/tmp".into()), false));
    }

    /// A program of no process (none the system can be asked about).
    #[derive(Debug)]
    struct NoChild;

    impl portable_pty::ChildKiller for NoChild {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(NoChild)
        }
    }

    impl portable_pty::Child for NoChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(None)
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            Ok(portable_pty::ExitStatus::with_exit_code(0))
        }

        fn process_id(&self) -> Option<u32> {
            None
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    /// A reader of a pane whose shell imux hooked, its marks signed
    /// with `tok`, its program one the system tells nothing of.
    fn hooked_reader() -> Reader {
        reader_of(Box::new(NoChild), Some("tok"))
    }

    #[test]
    fn what_a_terminal_does_is_heard_in_what_typed_into_it_an_answer_no_deeper() {
        let shared = Shared::new(PaneSize::default(), 100, Box::new(NoChild), None);
        let typed = |cause: Option<Chain>| match cause {
            Some(chain) => {
                crate::script::causing(chain, || shared.reached(crate::script::cause_now()));
            }
            None => shared.reached(crate::script::cause_now()),
        };
        let (opened, a, b) = (Chain::deep(1), Chain::deep(2), Chain::deep(3));
        // Nothing typed, nothing opened it: no one's.
        assert_eq!(shared.cause(), None);
        lock(&shared.caused).opened = Some(opened);
        assert_eq!(shared.cause(), Some(opened), "as it was opened");
        // A shell that says nothing of its commands: what typed last,
        // for a while.
        typed(Some(a));
        assert_eq!(shared.cause(), Some(a));
        // A hooked one: the command what was typed started runs in it.
        shared.commands_said.store(true, Ordering::Release);
        shared.started.store(1, Ordering::Release);
        *lock(&shared.running_since) = Some(std::time::Instant::now());
        assert_eq!(shared.cause(), Some(a));
        // An answer to it (a watcher's `y`) leaves it the command's, and
        // so would a person's.
        typed(Some(b));
        assert_eq!(shared.cause(), Some(a), "an answer is no deeper");
        typed(None);
        assert_eq!(shared.cause(), Some(a));
        // So are its first answers a script types, however many it
        // asks, up to the allowance; past it each answer is its own
        // cause (a loop through a shell the command runs stops).
        for _ in 0..ANSWERS_KEPT {
            typed(Some(b));
        }
        assert_eq!(shared.cause(), Some(a), "answers within the allowance");
        typed(Some(b));
        assert_eq!(shared.cause(), Some(b), "an answer past the allowance");
        // A person's typing starts the count over.
        typed(None);
        typed(Some(b));
        assert_eq!(shared.cause(), Some(a), "counted anew after a person's");
        // Its end, nothing typed since: what the end makes is the
        // command's, however long ago the last answer came.
        *lock(&shared.running_since) = None;
        lock(&shared.caused).ended = Some((std::time::Instant::now(), 1));
        assert_eq!(shared.cause(), Some(a), "its end is the command's");
        // Typed after its end: what typed last, for a while.
        typed(Some(b));
        assert_eq!(shared.cause(), Some(b));
        // The next command began with that: in its chain, deeper.
        shared.started.store(2, Ordering::Release);
        *lock(&shared.running_since) = Some(std::time::Instant::now());
        assert_eq!(shared.cause(), Some(b), "a new command goes deeper");
        // A person's command: none of a script's, as it was opened.
        *lock(&shared.running_since) = None;
        typed(None);
        shared.started.store(3, Ordering::Release);
        *lock(&shared.running_since) = Some(std::time::Instant::now());
        assert_eq!(shared.cause(), Some(opened));
    }

    /// Every write into a terminal's program, found in this file's own
    /// code: the function it is in. Each must keep the cause of what it
    /// types ([`Shared::reached`]) or be none's typing.
    #[test]
    fn everything_typed_into_a_terminal_goes_one_way_and_keeps_its_cause() {
        let source = include_str!("term.rs");
        let code = source
            .split("\n#[cfg(test)]\nmod tests {")
            .next()
            .unwrap_or_default();
        let mut writers = std::collections::BTreeSet::new();
        let mut within = "";
        for line in code.lines() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed
                .strip_prefix("fn ")
                .or_else(|| trimmed.strip_prefix("pub(crate) fn "))
            {
                within = rest.split(['(', '<']).next().unwrap_or_default();
            }
            let calls = line.match_indices("write_all(").any(|(at, _)| {
                !line[..at].ends_with('.')
                    && !line[..at].ends_with("::")
                    && !trimmed.starts_with("fn ")
            });
            if calls {
                writers.insert(within);
            }
        }
        // `send`: everything typed (keys, pastes, `pane send` and `pane
        // key` however called, a feed's keys aside), its cause kept.
        // `read_chunks`: the terminal's answers to its program's queries,
        // no one's typing. `start`: a startup script typed as its pane
        // opens, in the cause it was opened in.
        assert_eq!(
            writers,
            ["read_chunks", "send", "start"].into_iter().collect(),
            "a new way into a terminal: keep its cause as `send` does"
        );
        let send = code
            .split("fn send(&mut self, bytes: &[u8])")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .unwrap_or_default();
        assert!(
            send.contains("self.shared.reached(crate::script::cause_now())"),
            "{send}"
        );
    }

    /// A reader of a pane whose program is `child`, its shell given the
    /// hooks signed with `token` (none: not given them).
    fn reader_of(child: Box<dyn portable_pty::Child + Send + Sync>, token: Option<&str>) -> Reader {
        let mut shared = Shared::new(PaneSize::default(), 100, child, None);
        shared.given_hooks = token.is_some();
        shared.hook_token = token.map(str::to_owned);
        let shell = Arc::new(Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let writer: Writer = Arc::new(Mutex::new(Box::new(std::io::sink())));
        Reader {
            id: 1,
            program: "bash".to_owned(),
            counts_exit: false,
            shared: Arc::new(shared),
            writer,
            shell,
        }
    }

    const AT: MarkedAt = MarkedAt {
        row: 0,
        col: 0,
        top: 0,
        numbering: (0, 0),
        erases: 0,
        alternate: false,
        said: 0,
    };

    /// A line's rows erased since are another's: what is written there
    /// after is no line typed.
    #[test]
    fn a_line_erased_since_is_there_no_more() {
        let line = ((3, 4), (0, 0), 2);
        assert_eq!(line_there(&line, (0, 0), &[(2, 0)]), Some([3, 4]), "before");
        assert_eq!(line_there(&line, (0, 0), &[(3, 4)]), Some([3, 4]), "below");
        assert_eq!(line_there(&line, (0, 0), &[(3, 0), (4, 4)]), None);
        assert_eq!(line_there(&line, (1, 0), &[]), None);
    }

    /// A prompt the hooked shell printed itself (`printf` of one, a
    /// builtin, its command going on): its command's end, signed, is
    /// still its own, its exit code with it; the hooks kept.
    #[test]
    fn a_prompt_printed_mid_command_leaves_its_signed_end_its_own() {
        use crate::osc::Osc;
        let reading = hooked_reader();
        let shared = &reading.shared;
        told(&reading, Osc::Prompt, Some("tok"), AT);
        told(&reading, Osc::Started(None), Some("tok"), AT);
        told(&reading, Osc::Prompt, None, AT);
        assert!(shared.hooked(), "not lost at once");
        assert_eq!(shared.ended.load(Ordering::Acquire), 0, "still running");
        told(&reading, Osc::Ended(Some(7), None), Some("tok"), AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 1);
        let last = lock(&shared.recent).back().copied();
        assert_eq!(last.as_ref().and_then(|last| last.code), Some(7));
        assert_eq!(last.map(|last| last.unsaid), Some(false));
        assert!(lock(&shared.suspect).is_none(), "the suspicion cleared");
        // Looked at after the quiet: nothing to lose.
        std::thread::sleep(std::time::Duration::from_millis(SUSPECT_QUIET_MS + 400));
        assert!(shared.hooked(), "the hooks kept");
    }

    /// A prompt drawn unsigned with nothing signed after it, the pane
    /// quiet (a shell of its own, `exec`ed): the hooks are lost, and
    /// what ran ended there, unsaid.
    #[test]
    fn a_prompt_unsigned_with_nothing_signed_after_loses_the_hooks() {
        use crate::osc::Osc;
        let reading = hooked_reader();
        let shared = &reading.shared;
        told(&reading, Osc::Started(None), Some("tok"), AT);
        told(&reading, Osc::Prompt, None, AT);
        let since = std::time::Instant::now();
        while shared.ended.load(Ordering::Acquire) == 0
            && since.elapsed() < std::time::Duration::from_secs(5)
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(shared.ended.load(Ordering::Acquire), 1);
        let last = lock(&shared.recent).back().copied();
        assert_eq!(last.map(|last| last.unsaid), Some(true));
        assert!(!shared.hooked(), "the hooks lost");
    }

    thread_local! {
        /// How many times this thread read a program's image
        /// ([`image_of`]).
        pub(super) static IMAGE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// A program that is process `pid` as it is now: changed, the pane's
    /// program was replaced (an `exec`, as the system tells it).
    #[cfg(target_os = "linux")]
    #[derive(Debug, Clone)]
    struct PidChild(Arc<std::sync::atomic::AtomicU32>);

    #[cfg(target_os = "linux")]
    impl portable_pty::ChildKiller for PidChild {
        fn kill(&mut self) -> std::io::Result<()> {
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(self.clone())
        }
    }

    #[cfg(target_os = "linux")]
    impl portable_pty::Child for PidChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(None)
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            Ok(portable_pty::ExitStatus::with_exit_code(0))
        }

        fn process_id(&self) -> Option<u32> {
            Some(self.0.load(Ordering::Acquire))
        }

        #[cfg(windows)]
        fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
            None
        }
    }

    /// Two programs sleeping, each with an environment of its own: two
    /// images a pane's program can be.
    #[cfg(target_os = "linux")]
    fn two_images() -> Option<(std::process::Child, std::process::Child)> {
        let sleeping = |n: &str| {
            std::process::Command::new("sleep")
                .arg("30")
                .env("IMUX_TEST_IMAGE", n)
                .spawn()
                .ok()
        };
        Some((sleeping("1")?, sleeping("2")?))
    }

    /// Waits up to `most` for `done`.
    fn within(most: std::time::Duration, done: impl Fn() -> bool) -> bool {
        let since = std::time::Instant::now();
        while !done() {
            if since.elapsed() >= most {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        true
    }

    /// The hooked shell replaced however the `exec` was written (`eval
    /// exec zsh`, a function's): its command ends, unsaid, and the hooks
    /// are lost; the shell that took its place speaking signed (the
    /// secret taken with it), its image is the one watched since, so its
    /// commands run on.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_shell_replaced_by_any_exec_ends_its_command_and_the_next_shell_is_watched() {
        use crate::osc::Osc;
        let Some((mut first, mut second)) = two_images() else {
            return;
        };
        let pid = Arc::new(std::sync::atomic::AtomicU32::new(first.id()));
        let reading = reader_of(Box::new(PidChild(Arc::clone(&pid))), Some("tok"));
        let shared = Arc::clone(&reading.shared);
        told(&reading, Osc::Cwd("/".into()), Some("tok"), AT);
        told(
            &reading,
            Osc::Started(Some("eval exec zsh".to_owned())),
            Some("tok"),
            AT,
        );
        std::thread::sleep(RUNNING_LOOK * 2);
        assert_eq!(
            shared.ended.load(Ordering::Acquire),
            0,
            "not ended unreplaced"
        );
        pid.store(second.id(), Ordering::Release);
        let ended = within(std::time::Duration::from_secs(5), || {
            shared.ended.load(Ordering::Acquire) == 1
        });
        assert!(ended, "the command ended once its shell was replaced");
        let last = lock(&shared.recent).back().copied();
        assert_eq!(last.map(|last| last.unsaid), Some(true));
        assert!(!shared.hooked(), "the hooks lost");
        // The new shell speaks signed: watched as itself from then on.
        told(&reading, Osc::Cwd("/".into()), Some("tok"), AT);
        assert!(shared.hooked());
        told(
            &reading,
            Osc::Started(Some("sleep 5".to_owned())),
            Some("tok"),
            AT,
        );
        std::thread::sleep(REPLACED_EVERY + RUNNING_LOOK * 3);
        assert_eq!(shared.ended.load(Ordering::Acquire), 1, "still running");
        told(&reading, Osc::Ended(Some(0), None), Some("tok"), AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 2);
        for child in [&mut first, &mut second] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// `exec` that only redirects (`exec 3>/dev/null; …`) replaces
    /// nothing: its command runs on to its signed end, where the system
    /// tells and where it does not (the line guessed at).
    #[test]
    fn exec_of_a_redirection_alone_is_no_replaced_shell() {
        use crate::osc::Osc;
        let reading = hooked_reader();
        let shared = &reading.shared;
        told(&reading, Osc::Cwd("/".into()), Some("tok"), AT);
        let line = "exec 3>/dev/null; echo still here; false";
        told(
            &reading,
            Osc::Started(Some(line.to_owned())),
            Some("tok"),
            AT,
        );
        assert_eq!(shared.ended.load(Ordering::Acquire), 0, "not ended at once");
        told(&reading, Osc::Ended(Some(1), None), Some("tok"), AT);
        let last = lock(&shared.recent).back().copied();
        assert_eq!(last.and_then(|last| last.code), Some(1));
        assert!(shared.hooked());
        // Where the system does not tell, `exec bash` is still guessed.
        told(
            &reading,
            Osc::Started(Some("exec bash".to_owned())),
            Some("tok"),
            AT,
        );
        assert_eq!(shared.ended.load(Ordering::Acquire), 2, "ended at once");
        assert!(!shared.hooked());
        for (line, execs) in [
            ("exec bash", true),
            ("  exec -l zsh", true),
            ("exec -a name bash -i", true),
            ("exec env -i bash", true),
            ("exec 2>&1 bash", true),
            ("exec >log bash", true),
            ("exec -- bash", true),
            ("exec 3>/dev/null; echo still here", false),
            ("exec 3> /dev/null", false),
            ("exec 2>&1", false),
            ("exec &>log", false),
            ("exec {fd}<file && cat <&$fd", false),
            ("exec", false),
            ("execute bash", false),
            ("echo exec bash", false),
        ] {
            assert_eq!(execs_program(line), execs, "{line}");
        }
    }

    /// A flood of prompts drawn unsigned while a command runs (a loop
    /// printing one) reads the program's image once a while, not once a
    /// mark: a large environment never stalls the pane.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_flood_of_unsigned_prompts_reads_the_image_once_a_while() {
        use crate::osc::Osc;
        let Some((mut first, mut second)) = two_images() else {
            return;
        };
        let pid = Arc::new(std::sync::atomic::AtomicU32::new(first.id()));
        let reading = reader_of(Box::new(PidChild(Arc::clone(&pid))), Some("tok"));
        told(&reading, Osc::Cwd("/".into()), Some("tok"), AT);
        told(&reading, Osc::Started(None), Some("tok"), AT);
        let before = IMAGE_READS.with(std::cell::Cell::get);
        for _ in 0..2000 {
            told(&reading, Osc::Prompt, None, AT);
        }
        let reads = IMAGE_READS.with(std::cell::Cell::get) - before;
        assert!(reads <= 2, "{reads} reads");
        assert_eq!(reading.shared.ended.load(Ordering::Acquire), 0);
        for child in [&mut first, &mut second] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// In a pane imux did not hook, a command's start a program printed
    /// (`cat` of a file holding one) is not taken as running for good:
    /// quiet with the program idle in front, it is stale and ends there,
    /// unsaid.
    #[test]
    fn a_stray_start_in_a_pane_not_hooked_goes_stale() {
        use crate::osc::Osc;
        let reading = reader_of(Box::new(NoChild), None);
        let shared = Arc::clone(&reading.shared);
        told(&reading, Osc::Started(None), None, AT);
        assert!(lock(&shared.running_since).is_some());
        assert_eq!(shared.started.load(Ordering::Acquire), 1);
        let stale = within(
            std::time::Duration::from_millis(STALE_START_MS + 2000),
            || lock(&shared.running_since).is_none(),
        );
        assert!(stale, "the stray start went stale");
        let last = lock(&shared.recent).back().copied();
        assert_eq!(last.map(|last| last.unsaid), Some(true));
        // Its stray marks never said an end: a later stray start goes
        // stale as well, and an end said then is no second record.
        told(&reading, Osc::Ended(None, None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 1);
        told(&reading, Osc::Started(None), None, AT);
        let stale = within(
            std::time::Duration::from_millis(STALE_START_MS + 2000),
            || lock(&shared.running_since).is_none(),
        );
        assert!(stale, "the second stray start went stale");
        assert_eq!(shared.ended.load(Ordering::Acquire), 2);
    }

    /// In a pane imux did not hook whose marks have said an end with a
    /// code (`ssh` to a host with an integration, always idle in front),
    /// a quiet command is not taken to be stale: it runs until its end is
    /// said, recorded once. An end said with nothing running (one ended
    /// unsaid already) adds no second record.
    #[test]
    fn a_start_in_a_pane_that_said_ends_does_not_go_stale() {
        use crate::osc::Osc;
        let reading = reader_of(Box::new(NoChild), None);
        let shared = Arc::clone(&reading.shared);
        told(&reading, Osc::Started(None), None, AT);
        told(&reading, Osc::Ended(Some(0), None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 1);
        told(&reading, Osc::Started(None), None, AT);
        std::thread::sleep(std::time::Duration::from_millis(STALE_START_MS + 1000));
        assert!(lock(&shared.running_since).is_some(), "still running");
        assert_eq!(
            shared.ended.load(Ordering::Acquire),
            1,
            "a quiet remote command still runs"
        );
        told(&reading, Osc::Ended(Some(0), None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 2, "ended once");
        told(&reading, Osc::Ended(Some(1), None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 2, "no second record");
        assert_eq!(shared.failures.load(Ordering::Acquire), 0);
        let last = lock(&shared.recent).back().copied();
        assert_eq!(
            last.map(|last| (last.code, last.unsaid)),
            Some((Some(0), false))
        );
    }

    /// A lone end with a code (a file shown holding one, no start said
    /// before it) is no integration that says its ends: a start after it
    /// still goes stale. Where no start was ever said (an integration
    /// saying only ends and prompts), that end, a line typed before it,
    /// is recorded, failure and all, with no time.
    #[test]
    fn a_lone_end_is_recorded_and_vouches_for_no_start() {
        use crate::osc::Osc;
        let reading = reader_of(Box::new(NoChild), None);
        let shared = Arc::clone(&reading.shared);
        shared.typed_in(b"exit 3\r");
        told(&reading, Osc::Ended(Some(3), None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 1, "recorded");
        assert_eq!(shared.failures.load(Ordering::Acquire), 1, "its failure");
        let last = lock(&shared.recent).back().copied();
        assert_eq!(
            last.map(|last| (last.code, last.took, last.unsaid)),
            Some((Some(3), None, false))
        );
        assert!(!shared.ends_said.load(Ordering::Acquire));
        told(&reading, Osc::Started(None), None, AT);
        let stale = within(
            std::time::Duration::from_millis(STALE_START_MS + 2000),
            || lock(&shared.running_since).is_none(),
        );
        assert!(stale, "the start after a lone end went stale");
    }

    /// An integration saying only ends says one at every Enter, its last
    /// code again: `false` and three empty Enters are one failure.
    #[test]
    fn empty_enters_after_a_failure_in_a_shell_saying_only_ends_fail_once() {
        use crate::osc::Osc;
        let reading = reader_of(Box::new(NoChild), None);
        let shared = Arc::clone(&reading.shared);
        // Its first prompt's end, nothing typed: no command's.
        told(&reading, Osc::Ended(Some(0), None), None, AT);
        assert_eq!(shared.ended.load(Ordering::Acquire), 0);
        for key in [&b"f"[..], b"alse", b"\r"] {
            shared.typed_in(key);
        }
        told(&reading, Osc::Ended(Some(1), None), None, AT);
        for _ in 0..3 {
            shared.typed_in(b"\r");
            told(&reading, Osc::Ended(Some(1), None), None, AT);
        }
        assert_eq!(shared.ended.load(Ordering::Acquire), 1, "one record");
        assert_eq!(shared.failures.load(Ordering::Acquire), 1, "one failure");
    }

    #[test]
    fn a_lone_end_after_a_script_typed_is_heard_in_its_chain() {
        let reading = reader_of(Box::new(NoChild), None);
        let s = Arc::clone(&reading.shared);
        let b = Chain::deep(3);
        told(&reading, crate::osc::Osc::Ended(Some(0), None), None, AT);
        crate::script::causing(b, || s.reached(crate::script::cause_now()));
        told(&reading, crate::osc::Osc::Ended(Some(1), None), None, AT);
        assert_eq!(s.cause(), Some(b));
    }

    /// A line a script typed into a shell saying only ends, the command
    /// running past [`crate::script::TOLD_FOR`]: its end, and what its
    /// end makes, are heard in the script's chain still.
    #[test]
    fn a_lone_end_long_after_a_script_typed_is_heard_in_its_chain() {
        let reading = reader_of(Box::new(NoChild), None);
        let s = Arc::clone(&reading.shared);
        let b = Chain::deep(3);
        told(&reading, crate::osc::Osc::Ended(Some(0), None), None, AT);
        crate::script::causing(b, || {
            s.reached(crate::script::cause_now());
            s.typed_in(b"sleep 3; false\r");
        });
        std::thread::sleep(crate::script::TOLD_FOR + std::time::Duration::from_millis(200));
        told(&reading, crate::osc::Osc::Ended(Some(1), None), None, AT);
        assert_eq!(s.ended.load(Ordering::Acquire), 1);
        assert_eq!(s.cause(), Some(b));
    }

    /// Marks that said a start's end, then a prompt drawn while a start
    /// ran with its end unsaid (a shell that does not say ends took
    /// over): its starts are taken to be stale again.
    #[test]
    fn a_prompt_ending_a_start_unsaid_takes_back_that_ends_are_said() {
        use crate::osc::Osc;
        let reading = reader_of(Box::new(NoChild), None);
        let shared = Arc::clone(&reading.shared);
        told(&reading, Osc::Started(None), None, AT);
        told(&reading, Osc::Ended(Some(0), None), None, AT);
        assert!(shared.ends_said.load(Ordering::Acquire));
        // A prompt with nothing running takes nothing back.
        told(&reading, Osc::Prompt, None, AT);
        assert!(shared.ends_said.load(Ordering::Acquire));
        told(&reading, Osc::Started(None), None, AT);
        told(&reading, Osc::Prompt, None, AT);
        assert!(!shared.ends_said.load(Ordering::Acquire));
        told(&reading, Osc::Started(None), None, AT);
        let stale = within(
            std::time::Duration::from_millis(STALE_START_MS + 2000),
            || lock(&shared.running_since).is_none(),
        );
        assert!(stale, "a start goes stale again");
    }

    #[test]
    fn cpu_time_is_read_past_the_program_s_name() {
        let stat = "4242 (a b) c) S 1 4242 4242 34816 5150 4194560 0 0 0 0 17 5 0 0";
        assert_eq!(cpu_in(stat), Some(22));
        assert_eq!(cpu_in("4242 (sh) S 1"), None);
    }

    /// `ps`'s CPU time, as macOS writes it, in hundredths of a second.
    #[test]
    fn ps_cpu_time_is_read_in_ticks() {
        assert_eq!(ps_time("0:00.12"), Some(12));
        assert_eq!(ps_time(" 1:02.50\n"), Some(6250));
        assert_eq!(ps_time("1:00:00.00"), Some(360_000));
        assert_eq!(ps_time("2-00:00:01.00"), Some(17_280_100));
        assert_eq!(ps_time("soon"), None);
    }

    /// `ps` asked of this process: what it says, on a system that has it.
    #[cfg(unix)]
    #[test]
    fn ps_says_of_a_process() {
        assert!(
            ps_of(std::process::id(), &["-o", "pid="])
                .is_some_and(|pid| pid == std::process::id().to_string())
        );
        assert_eq!(ps_of(u32::MAX - 1, &["-o", "pid="]), None);
    }

    /// The terminal's foreground group read from `/proc/PID/stat`, a
    /// program's name with spaces and parentheses and all; this test's
    /// own process, run with no terminal or in one, tells some answer.
    #[test]
    fn the_foreground_group_is_read_past_the_program_s_name() {
        let stat = "4242 (a b) c) S 1 4242 4242 34816 5150 4194560 0 0";
        assert_eq!(tpgid_of(stat), Some(5150));
        assert_eq!(tpgid_of("4242 (sh) S 1"), None);
        assert!(shell_in_front(None));
        // A process its terminal's foreground is not: a child sleeping
        // in a group of its own, never in front.
        #[cfg(target_os = "linux")]
        if let Ok(mut child) = std::process::Command::new("sleep").arg("5").spawn() {
            let ours = foreground_group(std::process::id());
            let pid = child.id();
            if let Some(group) = ours {
                assert_eq!(shell_in_front(Some(pid)), group == pid);
            }
            let _ = child.kill();
            let _ = child.wait();
        }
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
        assert_eq!(whole, Some(Some(At { line: 1, col: 0 })));
        let found = newest_line(&mut lines, long);
        let head = "0123456789abcdefghij".to_owned();
        assert_eq!(found, Some((At { line: 1, col: 0 }, head, false)));
        assert_eq!(
            newest_line(&mut lines, "short"),
            Some((At { line: 0, col: 0 }, "short".to_owned(), true))
        );
        // A row of a line is not the line.
        assert_eq!(newest_line(&mut lines, "0123456789abcdefghij"), None);
        // Rows cut by a narrower pane: their first row is found.
        assert_eq!(first_row(long, 20), "0123456789abcdefghij");
        assert_eq!(first_row("日本語", 5), "日本");
        assert_eq!(first_row("ab", 5), "ab");
    }

    #[test]
    fn a_wrapped_line_is_found_whatever_width_the_pane_has_now() {
        // Written 20 wide, shown floating 30 wide: the rows keep their
        // wrap (vt100 wraps nothing again), and are one line still.
        let mut parser = tests::parser(6, 20, 0);
        let long = "  0123456789abcdefghijKLMNOPQRSTUVWXYZ!?";
        parser.process(format!("{long}\r\nnext\r\n{long}\r\n").as_bytes());
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        parser.screen_mut().set_size(size(6), size(30));
        let mut lines = Lines::new(&mut parser);
        let Some((at, head, whole)) = newest_line(&mut lines, long.trim()) else {
            panic!("the wrapped line is found");
        };
        assert_eq!(at, At { line: 3, col: 2 }, "the newest of the two");
        assert_eq!((head.as_str(), whole), ("0123456789abcdefgh", false));
        // Its first 30 columns, as the pane is wide now, run over two rows.
        let cut = first_row(long.trim(), 30);
        let from = At {
            line: lines.last(),
            col: u16::MAX,
        };
        let by_cut = Pattern::row(cut, false).map(|p| lines.search(&p, from, true));
        assert_eq!(by_cut, Some(Some(At { line: 3, col: 0 })));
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
        // vte keeps no more than `OSC_BYTES` of an OSC string (`std` off),
        // so one never ended cannot grow the server without end; a title
        // is held to less.
        let size = |n: u16| std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN);
        let events = super::Events::default();
        let mut parser = vt100::Parser::new_with_callbacks(size(2), size(4), 0, events);
        parser.process(b"\x1b]2;");
        parser.process("A".repeat(1 << 20).as_bytes());
        parser.process(b"\x07");
        let longest = parser.callbacks().title.as_ref().map_or(0, String::len);
        assert_eq!(longest, crate::osc::MOST_SHOWN);
    }
}
