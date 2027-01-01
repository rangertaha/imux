//! A terminal shown as an iterm ([`crate::iterm`]): its input box at the
//! pane's foot, what its shell wrote above it, a block a command.
//!
//! The output is the terminal's own screen and scrollback, read row by
//! row: the rows of each command's prompt and line (OSC 133's, as the
//! shell's hooks say them) are not drawn, a header in their place says
//! the command, how it ended, how long it took and where it ran; the
//! prompt being shown is not drawn either, the box is in its place. A
//! shell whose hooks say nothing has its output as it is, prompts and
//! all: blocks need the marks.
//!
//! A program on the alternate screen (an editor, a pager), or one that
//! reads keys one by one while it runs (ssh, fzf), has the whole pane as
//! any terminal's: the box comes back when it is done. One that reads
//! lines (`read`, a REPL, a password) is typed to from the box.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use i3tui_tiles::widget::blocks::{Completions, LabelledRule, PromptBox, Status};
use i3tui_tiles::{Chord, Component, Key, Outcome, PaneCtx, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;

use super::{
    Events, KEPT_LINES, OutputRows, QUOTED_TAB, Shared, Terminal, draw_cells, lock, now_ms, pasted,
    quotes_tabs, row_of, rows_of, tty_of,
};
use crate::blocks::{self, Clock, Head, Typed};
use crate::copy::row_end;
use crate::iterm::{self, Did, Iterm};

/// How long a look at the terminal's modes (reading keys one by one,
/// echoing) holds: a running command's are looked at no more often.
const MODES_EVERY: Duration = Duration::from_millis(150);

/// How long the shell is given to complete a line handed to it (Tab with
/// nothing of the box's own to offer), before what it made is read back.
const HANDOFF_WAIT: Duration = Duration::from_millis(150);

/// The most earlier commands Tab offers for what is typed.
const EARLIER_OFFERED: usize = 20;

/// How long the folder's git branch, as the border shows it, holds.
const BRANCH_EVERY: Duration = Duration::from_secs(2);

/// A command its shell said started (133;C), as an iterm shows it: a
/// block, its output under its command.
#[derive(Clone, Debug)]
pub(super) struct Said {
    /// Its prompt's and line's rows, from up to (not with): where its
    /// header goes.
    line: (u64, u64),
    /// The numbering its rows are counted in ([`super::MarkedAt`]).
    numbering: (u64, u64),
    /// The command line, as the shell said it (signed): none from a
    /// shell that does not say it.
    command: Option<String>,
    /// The folder it ran in, as the shell last said it (OSC 7).
    cwd: Option<PathBuf>,
    /// When it started, in milliseconds since 1970.
    started_ms: u64,
    /// How it ended, once it has: its exit code (none when unsaid) and
    /// how long it took; and where its output was.
    ended: Option<(Option<u32>, Option<u64>)>,
    output: OutputRows,
    /// What the output's last row said, when it ended with no newline
    /// ([`super::row_said`]).
    unended: u64,
}

/// The command started at `line` (in `numbering`), `command` as the shell
/// said it, in `cwd`: kept among the last [`KEPT_LINES`].
pub(super) fn said_started(
    said: &mut VecDeque<Said>,
    line: (u64, u64),
    numbering: (u64, u64),
    command: Option<&str>,
    cwd: Option<PathBuf>,
) {
    said.push_back(Said {
        line,
        numbering,
        command: command.map(str::to_owned),
        cwd,
        started_ms: now_ms(),
        ended: None,
        output: (None, None),
        unended: 0,
    });
    while said.len() > KEPT_LINES {
        said.pop_front();
    }
}

/// The command last started ended at `at` (in the same numbering):
/// `code` after `took` ms, its output at `output`.
pub(super) fn said_ended(
    said: &mut VecDeque<Said>,
    code: Option<u32>,
    took: Option<u64>,
    output: OutputRows,
    at: super::MarkedAt,
) {
    if let Some(last) = said.back_mut()
        && last.ended.is_none()
        && last.numbering == at.numbering
    {
        last.ended = Some((code, took));
        last.output = output;
        last.unended = at.said;
    }
}

/// The command last started (in `numbering`) named `command`, as its
/// shell said it ending, when nothing named it as it started.
pub(super) fn said_named(said: &mut VecDeque<Said>, command: Option<&str>, numbering: (u64, u64)) {
    if let Some(command) = command.filter(|command| !command.trim().is_empty())
        && let Some(last) = said.back_mut()
        && last.numbering == numbering
        && last.command.is_none()
    {
        last.command = Some(command.to_owned());
    }
}

/// A block's key: its numbering and the row its line began on, which no
/// other block of the pane shares.
type BlockKey = (u64, u64, u64);

impl Said {
    fn key(&self) -> BlockKey {
        (self.numbering.0, self.numbering.1, self.line.0)
    }

    /// The end of its output's rows, once it ended, and how much of the
    /// last is its own when it ended with no newline. A shell resized
    /// draws its prompt again from the row's start (bash): that row is no
    /// longer its output then.
    fn output_end(&self, screen: &vt100::Screen) -> Option<(u64, Option<u16>)> {
        let (to, cols) = self.output.1?;
        match cols {
            Some(cols) if super::row_said(screen, to.saturating_sub(1), cols) != self.unended => {
                Some((to.saturating_sub(1), None))
            }
            cols => Some((to, cols)),
        }
    }

    /// Its command on one line, as its header shows it.
    fn shown_command(&self) -> String {
        self.command.as_deref().map_or_else(
            || "(a command)".to_owned(),
            |line| line.trim().replace('\n', " ⏎ "),
        )
    }

    /// Its header, `picked` when walked to.
    fn head(&self, folded: bool, picked: bool) -> Head<'_> {
        let status = match self.ended {
            None => Status::Running(Duration::from_millis(
                now_ms().saturating_sub(self.started_ms),
            )),
            Some((Some(0), took)) => Status::Ok(blocks::took(took)),
            Some((Some(code), took)) => {
                Status::Failed(Some(code.cast_signed()), blocks::took(took))
            }
            Some((None, took)) => Status::Ended(blocks::took(took)),
        };
        Head {
            command: self.command.as_deref().unwrap_or("(a command)"),
            cwd: self.cwd.as_deref(),
            status,
            folded,
            picked,
        }
    }
}

/// What the terminal's modes are, as last looked at.
#[derive(Debug, Clone, Copy)]
struct TtyModes {
    /// A program reads keys one by one (not canonical).
    raw: bool,
    /// What is typed is echoed (not a password being read).
    echo: bool,
}

/// Terminal `tty`'s modes, read once: whether a program reads it key by
/// key (not canonical) and whether it echoes. Opened only to look, never
/// made anyone's controlling terminal. None where it cannot be told.
fn modes_of(tty: &std::path::Path) -> Option<TtyModes> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        use rustix::termios::LocalModes;
        let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let modes = rustix::fs::open(tty, flags, Mode::empty())
            .and_then(|fd| rustix::termios::tcgetattr(&fd))
            .ok()?;
        Some(TtyModes {
            raw: !modes.local_modes.contains(LocalModes::ICANON),
            echo: modes.local_modes.contains(LocalModes::ECHO),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = tty;
        None
    }
}

/// Whether what is typed in the box is shown.
#[derive(Debug, Default)]
enum Typing {
    #[default]
    Seen,
    /// For a program that does not echo it: what was in the box before,
    /// no part of it, put back after.
    Unseen { before: String },
}

/// The shell asked to complete the line: where its line began (none until
/// it has emptied it and is handed anything), what was handed to it, and
/// when.
#[derive(Debug)]
struct Handoff {
    since: Instant,
    at: Option<(u64, u16)>,
    typed: String,
}

/// What a row of the output area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// A row of the screen, counted as [`row_of`] counts.
    Row(u64),
    /// The header of block `n` (of the blocks read with the rows).
    Header(usize),
    /// A row's first columns ([`Piece::Part`]).
    Part(u64, u16),
}

/// The output's rows in pieces: runs of rows, and blocks' headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Rows(u64, u64),
    Header(usize),
    /// A row's first columns: an output's end with no newline, the next
    /// prompt after it on the row.
    Part(u64, u16),
}

/// The folder the shell was in and its git branch, as last looked at,
/// and when.
type Branch = (Instant, Option<PathBuf>, Option<String>);

/// A line sent from the box to a shell without marks.
struct Sent {
    /// The row it was sent at, and the numbering that was counted in.
    row: u64,
    numbering: (u64, u64),
    line: String,
    /// The columns before the prompt there: the output before it, when it
    /// ended with no newline.
    unended: u16,
}

/// An iterm's state beside its terminal's: the box, and how its output
/// is shown.
#[derive(Default)]
pub(super) struct ItermPane {
    clock: Clock,
    /// The input box.
    pub(super) edit: Iterm,
    /// The blocks folded, their output hidden.
    folded: HashSet<BlockKey>,
    /// Where the output was cleared (Ctrl+L): rows before it not shown.
    cleared: Option<((u64, u64), u64)>,
    /// The headers drawn, by their row in the pane: what a click folds.
    headers: Vec<(u16, BlockKey)>,
    /// How many rows the output area had, as last drawn: a page.
    out_rows: u16,
    /// The pane's area, as last drawn.
    area: Rect,
    /// How far back the output was read, as last drawn.
    drawn_back: usize,
    /// The terminal's modes, as last looked at, and when.
    modes: RefCell<Option<(Instant, TtyModes)>>,
    /// The folder and its git branch, as last looked at, and when.
    branch: RefCell<Option<Branch>>,
    /// The shell completing the line, while it does.
    handoff: Option<Handoff>,
    /// Something to say on the border until the next key.
    note: Option<String>,
    /// What each row of the output area shows, as last drawn: where the
    /// mouse is in what it shows.
    rows: Vec<LineKey>,
    /// Where the button went down in the output, while it may drag.
    press: Option<Spot>,
    /// The screen's numbering it went down in ([`super::numbering`]): in
    /// another, what was chosen is there no more.
    press_in: (u64, u64, bool),
    /// What the mouse dragged over, from where it went down to where it
    /// is: highlighted, copied as the button is let go.
    chosen: Option<(Spot, Spot)>,
    /// The cells of each line drawn while the button is down or something
    /// is chosen: the text copied, rows scrolled past in the drag kept.
    seen: BTreeMap<LineKey, Seen>,
    /// The block whose header the button went down on: folded or
    /// unfolded as it is let go, unless it dragged.
    folding: Option<BlockKey>,
    /// The box is the shell's own line editor: every key goes to it, and
    /// the box shows its line ([`draw_shell_line`]).
    shell_editor: bool,
    /// A shell without command marks: the rows the box's lines were sent
    /// at, each drawn as `❯ ` and the line, not the shell's prompt and
    /// its echo.
    sent: Vec<Sent>,
    /// The shell's own line may hold what was typed to it (by the shell's
    /// editor, before this pane was an iterm, or a Tab handed to it): it
    /// is emptied before the box sends it anything.
    shell_line_typed: bool,
    /// When the shell was last told to empty its line, and where that line
    /// begins when it is known: until it has, the cursor does not say.
    emptied: Option<(Instant, Option<(u64, u16)>)>,
    /// Whether what is typed is shown.
    typing: Typing,
    /// That shell's prompt as it stood when a line was last sent: the
    /// cursor's row while it says only that is the shell waiting, not
    /// output, and is not shown.
    bare_prompt: Option<String>,
    /// The row's text up to the cursor as that line was sent.
    bare_row: String,
    /// Last drawn as a terminal, the pane too small for the box: what
    /// comes in (keys, pastes, the mouse) is the terminal's, as what it
    /// shows is, never the box's drawn nowhere.
    too_small: bool,
}

/// The rows sent at kept for a shell without marks, the oldest dropped.
const SENT_KEPT: usize = 2000;

/// A line of the output, in the order shown: a screen row (counted as
/// [`row_of`] counts) after the header of a block whose line began
/// there or before, and after the last row of the block before, when
/// that is the start of the same one.
type LineKey = (u64, u8);

/// What a [`LineKey`] is of, in the order one row's are shown.
const PART: u8 = 0;
const HEADER: u8 = 1;
const ROW: u8 = 2;

/// A place in the output: its line and column.
type Spot = (LineKey, u16);

/// A line as it was drawn while the button was down.
#[derive(Debug, Default)]
struct Seen {
    /// Its cells, left to right.
    cells: Vec<String>,
    /// Whether it wraps on to the next row, the two one line.
    wrapped: bool,
}

/// How a row drawn ends.
#[derive(Debug, Default, Clone, Copy)]
struct RowEnd {
    /// It wraps on to the next row.
    wrapped: bool,
    /// How many cells at its end are no text, it going on to the next row:
    /// the room a wide character left, or a pane since wider.
    room: u16,
}

/// Row `row` of `buf` drawn as line `key`: its cells kept while the
/// button is down or something is chosen (it ends as `end` says), what is
/// chosen of it highlighted.
fn keep_chosen(pane: &mut ItermPane, key: LineKey, end: RowEnd, row: Rect, buf: &mut Buffer) {
    if pane.chosen.is_none() && pane.press.is_none() {
        return;
    }
    let cells = (row.x..row.right().saturating_sub(end.room))
        .map(|x| buf[(x, row.y)].symbol().to_owned())
        .collect();
    let wrapped = end.wrapped;
    pane.seen.insert(key, Seen { cells, wrapped });
    for (col, x) in (0u16..).zip(row.x..row.right()) {
        if covers(pane.chosen, (key, col)) {
            let cell = &mut buf[(x, row.y)];
            cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
        }
    }
}

/// The output being drawn: what its lines are of.
struct Output<'a> {
    blocks: &'a [Said],
    hooked: bool,
    /// The block picked.
    selected: Option<usize>,
    /// The screen's first row, scrolled.
    top: u64,
    theme: &'a i3tui_tiles::Theme,
}

impl Output<'_> {
    /// `line` drawn into the row `at`: how it ends.
    fn draw(
        &self,
        pane: &ItermPane,
        parser: &mut vt100::Parser<Events>,
        line: Line,
        at: Rect,
        buf: &mut Buffer,
    ) -> RowEnd {
        match line {
            Line::Row(row) => {
                let Some(line) = sent_at(pane, parser, self.hooked, row) else {
                    return draw_row(parser, self.top, row, at, buf);
                };
                // How it went is not known.
                PromptBox::new([line]).draw(at, buf, self.theme);
            }
            Line::Part(row, cols) => {
                let width = at.width.min(cols);
                let _ = draw_row(parser, self.top, row, Rect { width, ..at }, buf);
            }
            Line::Header(n) => {
                let said = &self.blocks[n];
                let folded = pane.folded.contains(&said.key());
                let picked = self.selected == Some(n);
                said.head(folded, picked).draw(at, buf, self.theme);
            }
        }
        RowEnd::default()
    }
}

/// Whether line `key` is between `chosen`'s ends, in either order.
fn in_chosen(chosen: Option<(Spot, Spot)>, key: LineKey) -> bool {
    chosen.is_some_and(|(a, b)| (a.0.min(b.0)..=a.0.max(b.0)).contains(&key))
}

/// Said when what the mouse chose went with the screen it was on.
const GONE: &str = "not copied: the screen was cleared";

/// What was chosen dropped once the screen, `numbering` now, was made anew
/// since the button went down: its rows are others. Whether the button
/// is down still, so that the rest of its drag chooses nothing either.
fn drop_cleared(pane: &mut ItermPane, numbering: (u64, u64, bool)) -> bool {
    if numbering == pane.press_in {
        return false;
    }
    let held = pane.press.is_some();
    if pane.chosen.take().is_some() {
        pane.seen.clear();
        if held {
            pane.note = Some(GONE.to_owned());
        }
    }
    held
}

/// What was seen, once the button is up, kept only for what is chosen
/// and the rows shown now (where a Shift+click may move its end): not
/// every row that goes by while it stays chosen.
fn forget_unchosen(pane: &mut ItermPane) {
    if pane.press.is_some() {
        return;
    }
    let Some((a, b)) = pane.chosen else {
        return;
    };
    let (from, to) = if a <= b { (a.0, b.0) } else { (b.0, a.0) };
    let shown: HashSet<LineKey> = pane.rows.iter().copied().collect();
    pane.seen
        .retain(|key, _| (from..=to).contains(key) || shown.contains(key));
}

/// Whether `spot` is inside `chosen`, its ends in either order.
fn covers(chosen: Option<(Spot, Spot)>, spot: Spot) -> bool {
    chosen.is_some_and(|(a, b)| {
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        from <= spot && spot <= to
    })
}

/// The text of the cells of `seen` from `a` to `b` (in either order),
/// its lines' trailing blanks dropped and the rows a line wrapped over
/// joined: what a drag copies.
fn chosen_text(seen: &BTreeMap<LineKey, Seen>, a: Spot, b: Spot) -> String {
    let (from, to) = if a <= b { (a, b) } else { (b, a) };
    let mut text = String::new();
    let mut chosen_rows = seen.range(from.0..=to.0).peekable();
    while let Some((key, Seen { cells, wrapped })) = chosen_rows.next() {
        let first = if *key == from.0 { from.1 } else { 0 };
        let last = if *key == to.0 { to.1 } else { u16::MAX };
        let mut line = String::new();
        let mut skip = false;
        for (col, cell) in (0u16..).zip(cells) {
            // A wide character's second cell: part of the first.
            if std::mem::take(&mut skip) {
                continue;
            }
            skip = usize::from(i3tui_text::cells::width(cell).get()) > 1;
            // Chosen by either half: a drag from its right half keeps it,
            // as one ending there does.
            let chosen = (first..=last).contains(&col)
                || (skip && (first..=last).contains(&col.saturating_add(1)));
            if chosen {
                line.push_str(if cell.is_empty() { " " } else { cell });
            }
        }
        let next = chosen_rows.peek().map(|(next, _)| **next);
        let runs_on = *wrapped && next.is_some_and(|(row, of)| row == key.0 + 1 && of != HEADER);
        text.push_str(row_end(&line, runs_on));
        if next.is_some() && !runs_on {
            text.push('\n');
        }
    }
    text
}

impl ItermPane {
    /// A new iterm's state: its box the line editor the config's
    /// `iterm_editor` names, as `shell` keeps it.
    pub(super) fn new(shell: &crate::shell::Shell) -> Self {
        Self {
            shell_editor: shell.iterm_shell_editor.load(Ordering::Relaxed),
            // A terminal made an iterm: what it had typed at its prompt.
            shell_line_typed: true,
            ..Self::default()
        }
    }
}

impl Terminal {
    /// This pane shown as an iterm (`on`) or as a terminal: its shell,
    /// screen and scrollback kept either way.
    pub(crate) fn set_iterm(&mut self, on: bool) {
        if on == self.iterm.is_some() {
            return;
        }
        self.iterm = on.then(|| Box::new(ItermPane::new(&self.shell)));
        self.spawn.iterm = on;
        self.shared.dirty.store(true, Ordering::Release);
    }

    /// Whether it is shown as an iterm.
    pub(super) const fn is_iterm(&self) -> bool {
        self.iterm.is_some()
    }

    /// Whether a command its shell said started runs now.
    fn command_runs(&self) -> bool {
        self.shared.hooked() && lock(&self.shared.running_since).is_some()
    }

    /// Whether a program reads a line that its terminal does not echo: a
    /// password.
    fn reads_unseen(&self, pane: &ItermPane) -> bool {
        if self.shared.hooked() {
            // Asked first: at its prompt the modes are its line editor's.
            return self.command_runs() && !self.tty_modes(pane).echo;
        }
        // Its prompt echoes, or is a line editor's, read key by key.
        let modes = self.tty_modes(pane);
        !modes.echo && !modes.raw
    }

    /// [`Self::reads_unseen`], what was in the box as it began set aside,
    /// and put back once it is over in place of what is left of what was
    /// typed unseen: a password never shown, nor run.
    fn unseen_now(&self, pane: &mut ItermPane) -> bool {
        let unseen = self.reads_unseen(pane);
        match (&mut pane.typing, unseen) {
            (Typing::Seen, true) => {
                let before = pane.edit.line.text().to_owned();
                pane.edit.line.clear();
                pane.typing = Typing::Unseen { before };
            }
            (Typing::Unseen { before }, false) => {
                pane.edit.line.set(before);
                pane.typing = Typing::Seen;
            }
            _ => {}
        }
        unseen
    }

    /// Whether a program that is not the shell reads keys one by one.
    fn reads_keys(&self, pane: &ItermPane) -> bool {
        if self.shared.hooked() {
            return self.command_runs() && self.tty_modes(pane).raw;
        }
        self.tty_modes(pane).raw && self.other_in_front()
    }

    /// Whether the terminal is another program's than the shell's own:
    /// what says a command runs where the shell does not.
    fn other_in_front(&self) -> bool {
        #[cfg(unix)]
        {
            self.master
                .process_group_leader()
                .and_then(|leader| u32::try_from(leader).ok())
                .is_some_and(|leader| Some(leader) != self.pid)
        }
        #[cfg(not(unix))]
        false
    }

    /// The terminal's modes, looked at no more often than
    /// [`MODES_EVERY`] while a command runs (each time where the shell
    /// does not say one ended); taken to be a shell's line when it cannot
    /// be told.
    fn tty_modes(&self, pane: &ItermPane) -> TtyModes {
        if let Some((at, modes)) = *pane.modes.borrow()
            && at.elapsed() < MODES_EVERY
            && self.shared.hooked()
        {
            return modes;
        }
        let modes = tty_of(self.master.as_ref())
            .and_then(|tty| modes_of(&tty))
            .unwrap_or(TtyModes {
                raw: false,
                echo: true,
            });
        *pane.modes.borrow_mut() = Some((Instant::now(), modes));
        modes
    }

    /// Whether the terminal has the whole pane, as any terminal's, the
    /// box hidden: a program on the alternate screen, or a command
    /// running that reads keys one by one.
    /// Whether what comes in is the terminal's, the box not shown: no
    /// iterm, reading back, a full-screen program, or a pane too small
    /// for it as last drawn. The one test every way in asks.
    fn iterm_hidden(&self) -> bool {
        self.iterm.as_ref().is_none_or(|pane| pane.too_small) || self.scrolling || self.iterm_full()
    }

    pub(super) fn iterm_full(&self) -> bool {
        self.shared.parser().screen().alternate_screen()
            || self
                .iterm
                .as_ref()
                .is_some_and(|pane| self.reads_keys(pane))
    }

    /// Whether the iterm should be drawn again though its screen did not
    /// change: the shell has had its time to complete a line.
    pub(super) fn iterm_stale(&self) -> bool {
        self.iterm.as_ref().is_some_and(|pane| {
            pane.clock.stale()
                || pane
                    .handoff
                    .as_ref()
                    .is_some_and(|handoff| handoff.since.elapsed() >= HANDOFF_WAIT)
        })
    }

    /// How long until the time of the command running is to be drawn.
    pub(super) fn iterm_due(&self) -> Option<Duration> {
        self.iterm.as_ref()?.clock.due()
    }

    /// Draws the pane as an iterm into `area`; false when it is drawn as
    /// a terminal instead (no iterm, reading back, a full-screen program,
    /// no room for the box).
    pub(super) fn render_iterm(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        view: &PaneView<'_>,
    ) -> bool {
        let small = area.height < 3 || area.width < 8;
        if let Some(pane) = self.iterm.as_mut() {
            pane.too_small = small;
        }
        if self.iterm.is_none() || self.scrolling || small {
            return false;
        }
        if self.iterm_full() {
            return false;
        }
        let Some(mut pane) = self.iterm.take() else {
            return false;
        };
        // The shell's screen as high as the pane less the box's least
        // (one row and its border): a box grown taller covers the output,
        // never resizes the shell as it grows.
        if view.sizes {
            self.resize(area.height - 2, area.width);
        }
        if view.focused {
            self.shared.bell.store(false, Ordering::Release);
        }
        self.draw_iterm(&mut pane, area, buf, false);
        self.iterm = Some(pane);
        true
    }

    /// The iterm drawn into `area`. `copying`: every line chosen kept
    /// ([`keep_chosen`]) as it is now, those no drawing showed, or that
    /// were written since one did, among them.
    fn draw_iterm(&mut self, pane: &mut ItermPane, area: Rect, buf: &mut Buffer, copying: bool) {
        self.gutter = 0;
        self.shared.dirty.store(false, Ordering::Release);
        self.finish_handoff(pane);
        let running = self.command_runs();
        let echo = !self.unseen_now(pane);
        let hooked = self.shared.hooked();
        let mut parser = self.shared.parser();
        drop_cleared(pane, super::numbering(&parser));
        let cursor = row_of(parser.screen());
        let prompt = prompt_from(&parser, &self.shared, hooked, running)
            .or_else(|| (!hooked && waits_bare(pane, &parser).is_some()).then_some(cursor));
        let (out_end, box_rows) = box_size(pane, cursor, prompt, echo, area.height);
        let out_rows = area.height - box_rows - 1;
        pane.out_rows = out_rows;
        pane.area = area;
        // The output.
        let (pieces, blocks) = pieces(&parser, &self.shared, pane, hooked, out_end);
        let selected = pane
            .edit
            .block
            .and_then(|from_last| blocks.len().checked_sub(from_last + 1));
        // Read back, or walking the blocks: all of it, so the last line
        // drawn is found again, and the block picked is shown.
        let all = pane.edit.back > 0 || selected.is_some() || copying;
        let want = if all {
            usize::MAX
        } else {
            usize::from(out_rows)
        };
        let lines = last_lines(&pieces, want);
        let key_of = |line: &Line| match *line {
            Line::Row(row) => (row, ROW),
            Line::Part(row, _) => (row, PART),
            Line::Header(n) => (blocks[n].line.0, HEADER),
        };
        hold_place(pane, &lines, key_of);
        let back = read_back(pane, &lines, selected, out_rows);
        pane.drawn_back = back;
        let end = lines.len() - back;
        let start = end.saturating_sub(usize::from(out_rows));
        let screen = parser.screen();
        let top = screen.scrolled();
        let was = screen.scrollback();
        let output = Output {
            blocks: &blocks,
            hooked,
            selected,
            top,
            theme: &self.theme,
        };
        pane.headers.clear();
        pane.rows.clear();
        for (y, line) in (area.y..).zip(&lines[start..end]) {
            let key = key_of(line);
            pane.rows.push(key);
            let at = Rect::new(area.x, y, area.width, 1);
            if let Line::Header(n) = *line {
                pane.headers.push((y - area.y, blocks[n].key()));
            }
            let ends = output.draw(pane, &mut parser, *line, at, buf);
            keep_chosen(pane, key, ends, at, buf);
        }
        if copying {
            let at = Rect::new(area.x, area.y, area.width, 1);
            for line in &lines {
                let key = key_of(line);
                if in_chosen(pane.chosen, key) {
                    let mut row = Buffer::empty(at);
                    let ends = output.draw(pane, &mut parser, *line, at, &mut row);
                    keep_chosen(pane, key, ends, at, &mut row);
                }
            }
        }
        forget_unchosen(pane);
        let border_y = area.y + out_rows;
        // The shell's editor's box: its rows from where its line began to
        // the cursor, the last of them if more than the box holds.
        let box_area = Rect::new(area.x, border_y + 1, area.width, box_rows);
        let shell_cursor = pane
            .shell_editor
            .then(|| draw_shell_line(&mut parser, top, out_end.min(cursor), box_area, buf));
        parser.screen_mut().set_scrollback(was);
        drop(parser);
        // The completions, over the output's last rows.
        if let Some(completing) = &pane.edit.completing {
            let over = Rect::new(area.x, area.y, area.width, out_rows);
            Completions::new(&completing.list, completing.at).draw(over, buf, &self.theme);
        }
        pane.clock.drawn(running && hooked);
        let border = self.border_text(pane, running, echo, hooked, blocks.last());
        let rule = Rect::new(area.x, border_y, area.width, 1);
        LabelledRule::new(&border.0, &border.1).draw(rule, buf, &self.theme);
        // The box.
        self.cursor = shell_cursor.or_else(|| {
            let typed = if pane.edit.colon {
                Typed::Colon
            } else if echo {
                Typed::Line(&pane.edit.line)
            } else {
                Typed::Hidden("(hidden: the program is not echoing)")
            };
            blocks::input(&typed, running, box_area, buf, &self.theme)
        });
    }

    /// What the border says: where the shell is, its branch, how the last
    /// command went; what keys do while something is going on.
    fn border_text(
        &self,
        pane: &ItermPane,
        running: bool,
        echo: bool,
        hooked: bool,
        last: Option<&Said>,
    ) -> (String, String) {
        let cwd = self.iterm_cwd(pane);
        let mut left = String::new();
        if let Some((cwd, branch)) = &cwd {
            left.push_str(&iterm::shown_path(cwd));
            if let Some(branch) = branch {
                left.push_str("  ⎇ ");
                left.push_str(branch);
            }
        }
        match last.and_then(|said| said.ended) {
            Some((Some(0), took)) => {
                left.push_str("  ✓");
                if let Some(took) = took {
                    left.push(' ');
                    left.push_str(&iterm::took(took));
                }
            }
            Some((Some(code), _)) => {
                left.push_str("  ✗ ");
                left.push_str(&code.to_string());
            }
            _ => {}
        }
        let right = if let Some(note) = &pane.note {
            note.clone()
        } else if pane.edit.block.is_some() {
            "blocks: j/k · Enter fold · y/Y copy · r run · o page · Esc".to_owned()
        } else if pane.edit.colon {
            ": an imux command (:: or ': ' for the shell)".to_owned()
        } else if running {
            let program = self.foreground().unwrap_or_else(|| "it".to_owned());
            let hidden = if echo { "" } else { " · hidden as typed" };
            format!("to {program}: Enter sends a line{hidden} · Ctrl+C stops")
        } else if !hooked {
            "no command marks: blocks off".to_owned()
        } else {
            String::new()
        };
        (left, right)
    }

    /// The folder the shell is in and its git branch, looked at no more
    /// often than [`BRANCH_EVERY`].
    fn iterm_cwd(&self, pane: &ItermPane) -> Option<(PathBuf, Option<String>)> {
        if let Some((at, cwd, branch)) = &*pane.branch.borrow()
            && at.elapsed() < BRANCH_EVERY
        {
            return cwd.clone().map(|cwd| (cwd, branch.clone()));
        }
        let cwd = self.cwd();
        // As git last said it: nothing read while the frame is drawn.
        let branch = cwd.as_deref().and_then(i3tui_tiles::branch_seen);
        *pane.branch.borrow_mut() = Some((Instant::now(), cwd.clone(), branch.clone()));
        cwd.map(|cwd| (cwd, branch))
    }

    /// A key, typed into the iterm: none when it is the terminal's (no
    /// iterm, a full-screen program, one reading keys one by one).
    pub(super) fn iterm_key(&mut self, chord: Chord, ctx: &mut PaneCtx<'_>) -> Option<Outcome> {
        if self.iterm.as_ref().is_none_or(|pane| pane.too_small) || self.iterm_full() {
            return None;
        }
        match self.shell_editor_key(chord, ctx) {
            ShellKey::Kept(outcome) => return Some(outcome),
            ShellKey::ToShell => return None,
            ShellKey::NotShell => {}
        }
        let mut pane = self.iterm.take()?;
        pane.note = None;
        self.give_up_handoff(&mut pane);
        // A key drops what the mouse chose; Escape does only that.
        let dropped = pane.chosen.take().is_some();
        pane.seen.clear();
        let mut outcome = if dropped && chord == Chord::plain(Key::Esc) {
            Outcome::Handled
        } else {
            self.iterm_key_in(&mut pane, chord, ctx)
        };
        // Up, Down and Tab reach the commands every session ran: the
        // store's read again when they are due, for the next.
        let recalls =
            !chord.ctrl && !chord.alt && matches!(chord.key, Key::Up | Key::Down | Key::Tab);
        if recalls && matches!(outcome, Outcome::Handled) && self.shell.recall_due() {
            outcome = Outcome::Host("input recall".to_owned());
        }
        self.iterm = Some(pane);
        self.shared.dirty.store(true, Ordering::Release);
        Some(outcome)
    }

    fn iterm_key_in(
        &mut self,
        pane: &mut ItermPane,
        chord: Chord,
        ctx: &mut PaneCtx<'_>,
    ) -> Outcome {
        if pane.edit.block.is_some() {
            return self.block_key(pane, chord, ctx);
        }
        // A password is the program's, never a command: not kept for Up.
        pane.modes.replace(None);
        let running = self.unseen_now(pane) || self.command_runs();
        let did = pane.edit.key(chord, running, || self.other_commands());
        match did {
            Did::Nothing => Outcome::Ignored,
            Did::Edited => Outcome::Handled,
            Did::Submit(text) => {
                if running {
                    // A line for the program: as typed, kept as typed is.
                    let mut bytes = text.replace('\n', "\r").into_bytes();
                    bytes.push(b'\r');
                    let _ = self.send_keys(&bytes);
                    pane.edit.line.clear();
                } else {
                    self.run_line(pane, &text);
                }
                Outcome::Handled
            }
            Did::CommandLine(typed) => Outcome::CommandLine(typed),
            Did::ShellComplete => self.complete(pane, ctx),
            Did::Finder => Outcome::Host("input".to_owned()),
            Did::Bytes(bytes) => {
                // Ctrl+C at a password: what was typed of it goes.
                if matches!(pane.typing, Typing::Unseen { .. }) {
                    pane.edit.line.clear();
                }
                let _ = self.send(bytes);
                Outcome::Handled
            }
            Did::Clear => {
                let parser = self.shared.parser();
                let screen = parser.screen();
                let numbering = (parser.callbacks().resets, screen.epoch());
                pane.cleared = Some((numbering, row_of(screen)));
                pane.edit.back = 0;
                Outcome::Handled
            }
            Did::Blocks => {
                if self.blocks_now(pane).is_empty() {
                    ctx.say("no blocks: no command has run here yet");
                } else {
                    pane.edit.block = Some(0);
                }
                Outcome::Handled
            }
            Did::Page(up) => {
                let rows = usize::from(pane.out_rows.max(1));
                pane.edit.back = if up {
                    pane.edit.back.saturating_add(rows)
                } else {
                    pane.edit.back.saturating_sub(rows)
                };
                Outcome::Handled
            }
        }
    }

    /// The commands run outside the box, the oldest first, as Up reaches
    /// them after the box's own: the store's from every session (as last
    /// read), then this session's.
    fn other_commands(&self) -> Vec<String> {
        let typed = self.shell.typed();
        let mut session: Vec<String> = typed
            .search("", Some(crate::typed::Kind::Command), 500)
            .into_iter()
            .map(|entry| entry.text.clone())
            .collect();
        drop(typed);
        // Before this session's, every session's as the store keeps them
        // (asked for after an Up, Down or Tab: [`Self::iterm_key`]).
        let mut others = self.shell.recalled();
        others.reverse();
        session.reverse();
        others.extend(session);
        others
    }

    /// `text` run from the box: to the shell as typed, a text of several
    /// lines (or with a tab) pasted whole where the shell takes pastes,
    /// then Enter ([`box_keys`]).
    fn run_line(&mut self, pane: &mut ItermPane, text: &str) {
        self.empty_shell_line(pane);
        // The next line begins further down.
        pane.emptied = None;
        pane.edit.ran(text);
        if !self.shared.hooked() {
            note_sent(pane, &self.shared.parser(), text);
        }
        if !text.trim().is_empty() {
            *lock(&self.shared.box_sent) = Some(text.to_owned());
        }
        let (mut bytes, paste) = self.box_keys(text);
        bytes.push(b'\r');
        if paste || text.contains('\n') {
            // Kept in the input history as a paste and its Enter, once
            // the shell took them.
            if self.send(&bytes).is_ok() {
                let mut typed = self.shell.typed();
                typed.paste(self.id, text, now_ms());
                typed.key(self.id, b"\r", now_ms());
            }
        } else {
            let _ = self.send_keys(&bytes);
        }
    }

    /// What `text` from the box is sent to this shell as ([`box_keys`]).
    fn box_keys(&self, text: &str) -> (Vec<u8>, bool) {
        let bracketed = self.shared.parser().screen().bracketed_paste();
        box_keys(text, bracketed, quotes_tabs(&self.spawn.program()))
    }

    /// Tab: the box's own completions of the word under the cursor (a
    /// command's name, a path); none, the shell's.
    fn complete(&mut self, pane: &mut ItermPane, ctx: &mut PaneCtx<'_>) -> Outcome {
        let cwd = self.cwd();
        let (from, list) = iterm::completions(pane.edit.line.split().0, cwd.as_deref());
        if !list.is_empty() {
            pane.edit.completed(from, list);
            return Outcome::Handled;
        }
        // None of its own: the commands run before that begin with what is
        // typed, the newest first, as whole lines; else the shell's.
        let (before, after) = pane.edit.line.split();
        let typed = before.to_owned();
        let earlier: Vec<String> = if typed.trim().is_empty() || !after.is_empty() {
            Vec::new()
        } else {
            let mut seen = HashSet::new();
            pane.edit
                .history(&self.other_commands())
                .into_iter()
                .rev()
                .filter(|line| line.starts_with(&typed) && *line != typed)
                .filter(|line| seen.insert(line.clone()))
                .take(EARLIER_OFFERED)
                .collect()
        };
        if pane.edit.completed(0, earlier) == Did::ShellComplete {
            self.hand_to_shell(pane, ctx);
        }
        Outcome::Handled
    }

    /// The line handed to the shell's own editor to complete (its Tab):
    /// typed at its prompt, read back once it has had its time
    /// ([`Self::finish_handoff`]), its line then emptied again.
    fn hand_to_shell(&mut self, pane: &mut ItermPane, ctx: &mut PaneCtx<'_>) {
        let text = pane.edit.line.text().to_owned();
        if !self.shared.hooked() || text.contains('\n') || !pane.edit.line.split().1.is_empty() {
            ctx.say("no completions");
            return;
        }
        // Its line being emptied, the cursor is not where it begins yet.
        self.empty_shell_line(pane);
        let emptied = pane
            .emptied
            .filter(|(since, _)| since.elapsed() < HANDOFF_WAIT);
        match emptied {
            Some((_, Some(at))) => self.type_to_shell(pane, at, text),
            // Handed over once the shell has emptied it.
            Some((_, None)) => {
                pane.handoff = Some(Handoff {
                    since: Instant::now(),
                    at: None,
                    typed: text,
                });
            }
            None => {
                let at = self.shell_cursor_at();
                self.type_to_shell(pane, at, text);
            }
        }
    }

    /// Where the shell's cursor is: its row (counted as [`row_of`] counts)
    /// and column.
    fn shell_cursor_at(&self) -> (u64, u16) {
        let parser = self.shared.parser();
        let screen = parser.screen();
        (row_of(screen), screen.main_cursor_position().1)
    }

    /// `text` and a Tab typed at the shell's prompt, its line begun `at`.
    fn type_to_shell(&mut self, pane: &mut ItermPane, at: (u64, u16), text: String) {
        let (mut bytes, _) = self.box_keys(&text);
        bytes.push(b'\t');
        let _ = self.send(&bytes);
        pane.shell_line_typed = true;
        pane.handoff = Some(Handoff {
            since: Instant::now(),
            at: Some(at),
            typed: text,
        });
    }

    /// The line the shell completed read back into the box, once it has
    /// had its time, and the shell's line emptied (Ctrl+E, Ctrl+U).
    fn finish_handoff(&mut self, pane: &mut ItermPane) {
        let Some(handoff) = pane
            .handoff
            .take_if(|handoff| handoff.since.elapsed() >= HANDOFF_WAIT)
        else {
            return;
        };
        let Some(began) = handoff.at else {
            let at = self.shell_cursor_at();
            self.type_to_shell(pane, at, handoff.typed);
            return;
        };
        let (completed, whole) = {
            let parser = self.shared.parser();
            let screen = parser.screen();
            // Up to the cursor: past it are a right prompt and what the
            // shell suggests, no part of the line.
            let end = screen.main_cursor_position().1;
            let (text, _) = rows_of(screen, began.0, row_of(screen) + 1, Some(end));
            let line = text.trim_end_matches('\n');
            // A word completed whole has the shell's own space after it,
            // the cursor past that; one begun by several has none.
            let row = row_of(screen);
            let (last, _) = rows_of(screen, row, row + 1, Some(end));
            let whole = i3tui_text::cells::width(last.trim_end()).count() < usize::from(end);
            // From where its line began, past the prompt: as many columns
            // as it took (a wide glyph two), not characters.
            (past_columns(line, usize::from(began.1)).to_owned(), whole)
        };
        let completed = completed.trim_end();
        if completed.is_empty() || completed.contains('\n') || completed == handoff.typed.trim_end()
        {
            pane.note = Some("the shell completes nothing more".to_owned());
        } else {
            // A whole word completed, typing goes on after a space; a
            // folder's, inside it.
            let mut line = completed.to_owned();
            if whole && !line.ends_with('/') {
                line.push(' ');
            }
            pane.edit.line.set(&line);
        }
        self.empty_handed(pane, began);
    }

    /// The shell's line, begun at `at`, emptied of what a Tab handed it.
    fn empty_handed(&mut self, pane: &mut ItermPane, at: (u64, u16)) {
        self.empty_shell_line(pane);
        if let Some((_, place)) = pane.emptied.as_mut() {
            *place = Some(at);
        }
    }

    /// The shell's own line emptied (`Ctrl+E`, `Ctrl+U`, which the line
    /// editors of the shells hooked read so) if it may hold anything, so
    /// what the box sends is not put after it. A shell not hooked may
    /// have no line editor, which would take them as typed: left be.
    fn empty_shell_line(&mut self, pane: &mut ItermPane) {
        if pane.shell_line_typed && self.shared.hooked() && !self.command_runs() {
            let _ = self.send(b"\x05\x15");
            pane.emptied = Some((Instant::now(), None));
        }
        pane.shell_line_typed = false;
    }

    /// A Tab handed to the shell and not read back yet, when another key
    /// comes: given up, the shell's line emptied, so the key does not
    /// add to what it typed there.
    fn give_up_handoff(&mut self, pane: &mut ItermPane) {
        if let Some(at) = pane.handoff.take().and_then(|handoff| handoff.at) {
            self.empty_handed(pane, at);
        }
    }

    /// A key while the blocks are walked (Ctrl+Up): on the block picked.
    fn block_key(&mut self, pane: &mut ItermPane, chord: Chord, ctx: &mut PaneCtx<'_>) -> Outcome {
        let blocks = self.blocks_now(pane);
        let Some(from_last) = pane.edit.block else {
            return Outcome::Ignored;
        };
        let Some(n) = blocks.len().checked_sub(from_last + 1) else {
            pane.edit.block = None;
            return Outcome::Handled;
        };
        let said = &blocks[n];
        if chord.ctrl || chord.alt {
            return Outcome::Handled;
        }
        match chord.key {
            Key::Char('k' | '[') | Key::Up => {
                pane.edit.block = Some((from_last + 1).min(blocks.len() - 1));
            }
            Key::Char('j' | ']') | Key::Down => pane.edit.block = Some(from_last.saturating_sub(1)),
            Key::Enter | Key::Space => {
                if !pane.folded.remove(&said.key()) {
                    pane.folded.insert(said.key());
                }
            }
            Key::Char('y') if chord.shift => {
                let Some(command) = said.command.clone().filter(|line| !line.is_empty()) else {
                    ctx.say("its command was not said: nothing to copy");
                    return Outcome::Handled;
                };
                ctx.say("copied the block's command");
                return Outcome::Copy(command);
            }
            Key::Char('y') => {
                let output = self.block_output(said, blocks.get(n + 1));
                // Copied, nothing would empty the clipboard.
                if output.is_empty() {
                    ctx.say("the block has no output to copy");
                    return Outcome::Handled;
                }
                ctx.say("copied the block's output");
                return Outcome::Copy(output);
            }
            Key::Char('r') => {
                let Some(command) = said.command.clone() else {
                    ctx.say("its command was not said: nothing to run again");
                    return Outcome::Handled;
                };
                // Typed now it would go to the program running.
                if self.unseen_now(pane) || self.command_runs() {
                    ctx.say("a command runs: run it again once that is done");
                    return Outcome::Handled;
                }
                pane.edit.block = None;
                self.run_line(pane, &command);
            }
            Key::Char('o') => {
                let text = self.block_output(said, blocks.get(n + 1));
                pane.edit.block = None;
                let paged = self.page(&text, &said.shown_command());
                return paged.unwrap_or_else(|why| {
                    ctx.fail(why);
                    Outcome::Handled
                });
            }
            Key::Esc | Key::Char('q' | 'i') => {
                pane.edit.block = None;
                pane.edit.back = 0;
            }
            _ => {}
        }
        Outcome::Handled
    }

    /// The blocks shown now ([`shown_blocks`]): the ones walked.
    fn blocks_now(&self, pane: &ItermPane) -> Vec<Said> {
        let parser = self.shared.parser();
        let end = row_of(parser.screen()) + 1;
        shown_blocks(&parser, &self.shared, pane, self.shared.hooked(), end).1
    }

    /// The text of block `said`'s output: from its line's end up to where
    /// it ended (the next block's line, or the cursor's row while it
    /// runs).
    fn block_output(&self, said: &Said, next: Option<&Said>) -> String {
        let parser = self.shared.parser();
        let screen = parser.screen();
        let (from, to, cols) = match (said.output.0, said.output_end(screen)) {
            (Some(from), Some((to, cols))) => (from, to, cols),
            _ => (
                said.line.1,
                next.map_or_else(|| row_of(screen) + 1, |next| next.line.0),
                None,
            ),
        };
        rows_of(screen, from, to.max(from), cols).0
    }

    /// `text` opened in a pager (`$PAGER`, else `less`), a pane of its
    /// own named `name`: the file is that pane's, removed when it goes.
    fn page(&self, text: &str, name: &str) -> Result<Outcome, String> {
        let path = std::env::temp_dir().join(format!(
            "imux-{}-{}.txt",
            std::process::id(),
            self.shell.next_id()
        ));
        let mut file = imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::New)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let scratch = crate::shell::Scratch::made(path.clone());
        std::io::Write::write_all(&mut file, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let owns = self.shell.hold_scratch(scratch);
        let mut command = crate::shell::script("${PAGER:-less} \"$1\"");
        command.extend(["sh".to_owned(), path.display().to_string()]);
        Ok(Outcome::Open {
            component: super::NAME.to_owned(),
            saved: serde_json::json!({ "command": command, "owns": owns, "name": name }),
            typed: true,
        })
    }

    /// Text put in the box (a paste, a pick from the input history): never
    /// run by itself. False when the terminal takes it.
    pub(super) fn iterm_paste(&mut self, text: &str) -> bool {
        if self.iterm_hidden() {
            return false;
        }
        let Some(mut pane) = self.iterm.take() else {
            return false;
        };
        // The shell's editor takes it, as a terminal's paste.
        if pane.shell_editor {
            pane.shell_line_typed = true;
            self.iterm = Some(pane);
            return false;
        }
        // Not to be written over by a Tab's reading back.
        self.give_up_handoff(&mut pane);
        // A password's prompt may not be drawn as one yet: looked at now,
        // so the paste is what is hidden, not set aside as typed before.
        pane.modes.replace(None);
        self.unseen_now(&mut pane);
        self.iterm = Some(pane);
        if let Some(pane) = self.iterm.as_mut() {
            pane.edit.pasted(text);
        }
        self.shared.dirty.store(true, Ordering::Release);
        true
    }

    /// The wheel over the iterm: its output read back or on, the box
    /// keeping the typing. False when the terminal takes it.
    pub(super) fn iterm_scroll(&mut self, down: bool, lines: usize) -> bool {
        if self.iterm_hidden() {
            return false;
        }
        let Some(pane) = self.iterm.as_mut() else {
            return false;
        };
        pane.edit.back = if down {
            pane.edit.back.saturating_sub(lines)
        } else {
            pane.edit.back.saturating_add(lines)
        };
        self.shared.dirty.store(true, Ordering::Release);
        true
    }

    /// A press in the iterm: what was chosen dropped; in the output, where
    /// a drag chooses from, and a header folds or unfolds its block when
    /// let go undragged ([`Self::iterm_released`]). False when it is not
    /// in the output.
    pub(super) fn iterm_click(&mut self, at: Position) -> bool {
        if self.iterm_hidden() {
            return false;
        }
        let Some(pane) = self.iterm.as_mut() else {
            return false;
        };
        // A press anywhere drops what was chosen; in the output, a drag
        // may choose from it.
        pane.chosen = None;
        pane.seen.clear();
        // Drawn again, its rows' text kept for a drag from here.
        self.shared.dirty.store(true, Ordering::Release);
        pane.press = pane.rows.get(usize::from(at.y)).map(|key| (*key, at.x));
        pane.press_in = super::numbering(&self.shared.parser());
        // A header folds as the button is let go, unless it was dragged.
        pane.folding = pane
            .headers
            .iter()
            .find(|(row, _)| *row == at.y)
            .map(|(_, key)| *key);
        pane.press.is_some()
    }

    /// A drag in the iterm (or a Shift+click, to move the chosen end):
    /// what it went over chosen, kept to the output. None when it is not
    /// the iterm's (none shown, a full-screen program, reading back).
    pub(super) fn iterm_select(&mut self, at: Position, how: i3tui_tiles::Pick) -> Option<Outcome> {
        if self.iterm_hidden() {
            return None;
        }
        let pane = self.iterm.as_mut()?;
        if drop_cleared(pane, super::numbering(&self.shared.parser())) {
            pane.note = Some(GONE.to_owned());
            return Some(Outcome::Handled);
        }
        let last = *pane.rows.last()?;
        // Past the output (onto the border or the box): its last line's end.
        let spot = pane
            .rows
            .get(usize::from(at.y))
            .map_or((last, u16::MAX), |key| (*key, at.x));
        match how {
            i3tui_tiles::Pick::Drag => {
                let from = pane.press.unwrap_or(spot);
                pane.chosen = Some((from, spot));
            }
            i3tui_tiles::Pick::Extend => {
                let Some((from, _)) = pane.chosen else {
                    return Some(Outcome::Handled);
                };
                pane.chosen = Some((from, spot));
                return Some(self.copy_chosen());
            }
            i3tui_tiles::Pick::Toggle => return Some(Outcome::Ignored),
        }
        self.shared.dirty.store(true, Ordering::Release);
        Some(Outcome::Handled)
    }

    /// What is chosen copied, still shown chosen until a key or a press:
    /// every line of it, drawn while it was chosen or not (a wheel turned
    /// fast, output that came at once), from the output, those gone from
    /// it since as they were drawn.
    fn copy_chosen(&mut self) -> Outcome {
        if let Some(mut pane) = self.iterm.take() {
            let area = pane.area;
            self.draw_iterm(&mut pane, area, &mut Buffer::empty(area), true);
            self.iterm = Some(pane);
            self.shared.dirty.store(true, Ordering::Release);
        }
        let Some(pane) = self.iterm.as_mut() else {
            return Outcome::Handled;
        };
        let text = pane
            .chosen
            .map_or_else(String::new, |(a, b)| chosen_text(&pane.seen, a, b));
        if text.is_empty() {
            return Outcome::Handled;
        }
        let lines = text.lines().count();
        pane.note = Some(if lines > 1 {
            format!("copied {lines} lines")
        } else {
            "copied".to_owned()
        });
        Outcome::Copy(text)
    }

    /// The button let go: what a drag chose copied, still shown chosen
    /// until a key or a press. None when it is not the iterm's.
    pub(super) fn iterm_released(&mut self) -> Option<Outcome> {
        if self.iterm_hidden() {
            return None;
        }
        let pane = self.iterm.as_mut()?;
        let gone = drop_cleared(pane, super::numbering(&self.shared.parser()));
        pane.press = None;
        let folding = pane.folding.take().filter(|_| !gone);
        if pane.chosen.is_none_or(|(a, b)| a == b) {
            // A click: a header's block folded or unfolded.
            pane.chosen = None;
            let key = folding?;
            if !pane.folded.remove(&key) {
                pane.folded.insert(key);
            }
            self.shared.dirty.store(true, Ordering::Release);
            return Some(Outcome::Handled);
        }
        Some(self.copy_chosen())
    }

    /// `pane iterm [on|off]`: the pane shown as an iterm, or as a
    /// terminal; toggled with no word.
    pub(super) fn iterm_command(&mut self, rest: &str, ctx: &mut PaneCtx<'_>) {
        if let Some(editor) = rest.trim().strip_prefix("editor") {
            self.editor_command(editor.trim(), ctx);
            return;
        }
        let on = match rest.trim() {
            "" => !self.is_iterm(),
            "on" => true,
            "off" => false,
            other => {
                ctx.fail(format!("iterm {other}: on, off, or nothing to toggle"));
                return;
            }
        };
        self.set_iterm(on);
        ctx.say(if on {
            "an iterm: type below, output above (: for imux)"
        } else {
            "a terminal"
        });
    }

    /// `pane iterm editor [imux|shell]`: whose line editor the box is;
    /// the other with no word.
    fn editor_command(&mut self, word: &str, ctx: &mut PaneCtx<'_>) {
        let Some(pane) = self.iterm.as_mut() else {
            ctx.fail("iterm editor: this pane is not an iterm (pane iterm)");
            return;
        };
        pane.shell_editor = match word {
            "" => !pane.shell_editor,
            "imux" => false,
            "shell" => true,
            other => {
                ctx.fail(format!(
                    "iterm editor {other}: imux, shell, or nothing to switch"
                ));
                return;
            }
        };
        pane.edit.completing = None;
        pane.handoff = None;
        self.shared.dirty.store(true, Ordering::Release);
        ctx.say(if pane.shell_editor {
            "the shell's line editor: every key goes to it"
        } else {
            "imux's line editor (: for imux)"
        });
    }

    /// A key while the box is the shell's own editor: what the iterm keeps
    /// (the blocks, its output paged, what the mouse chose dropped), else
    /// sent on to the shell by the terminal, its output read back to the
    /// end. Not the shell's when the box is imux's, or blocks are walked
    /// (their keys the iterm's).
    fn shell_editor_key(&mut self, chord: Chord, ctx: &mut PaneCtx<'_>) -> ShellKey {
        let said_none = self
            .iterm
            .as_deref()
            .is_none_or(|pane| self.blocks_now(pane).is_empty());
        let Some(pane) = self.iterm.as_mut() else {
            return ShellKey::NotShell;
        };
        if !pane.shell_editor || pane.edit.block.is_some() {
            return ShellKey::NotShell;
        }
        pane.note = None;
        let dropped = pane.chosen.take().is_some();
        pane.seen.clear();
        self.shared.dirty.store(true, Ordering::Release);
        if dropped && chord == Chord::plain(Key::Esc) {
            return ShellKey::Kept(Outcome::Handled);
        }
        let rows = usize::from(pane.out_rows.max(1));
        match (chord.key, chord.ctrl, chord.alt) {
            (Key::Up, true, false) => {
                if said_none {
                    ctx.say("no blocks: no command has run here yet");
                } else {
                    pane.edit.block = Some(0);
                }
            }
            (Key::PageUp, false, false) => pane.edit.back = pane.edit.back.saturating_add(rows),
            (Key::PageDown, false, false) => pane.edit.back = pane.edit.back.saturating_sub(rows),
            _ => {
                pane.edit.back = 0;
                pane.shell_line_typed = true;
                return ShellKey::ToShell;
            }
        }
        ShellKey::Kept(Outcome::Handled)
    }

    /// `pane blocks`: the iterm's blocks walked from the last.
    pub(super) fn blocks_command(&mut self, ctx: &mut PaneCtx<'_>) -> Outcome {
        let none = self
            .iterm
            .as_deref()
            .map(|pane| self.blocks_now(pane).is_empty());
        let Some(pane) = self.iterm.as_mut() else {
            ctx.fail("blocks: only an iterm has blocks (pane iterm)");
            return Outcome::Handled;
        };
        if none == Some(true) {
            ctx.say("no blocks: no command has run here yet");
            return Outcome::Handled;
        }
        pane.edit.block = Some(0);
        self.shared.dirty.store(true, Ordering::Release);
        // Its keys are typed: into INPUT, where the pane has them.
        "mode input"
            .parse::<i3tui_tiles::Command>()
            .map_or(Outcome::Handled, Outcome::Run)
    }
}

/// The output's pieces: the rows kept, from the first not cleared up to
/// the prompt shown (its rows not drawn, the box in their place) or the
/// cursor's while a command runs; each block's prompt and line rows a
/// header in their place, a folded block's output left out. And the
/// blocks they name.
/// The shell's own line in the box `area`: the terminal's rows from row
/// `from`, where it began, to the cursor, the last of them if more than
/// the box holds. Where the cursor is.
fn draw_shell_line(
    parser: &mut vt100::Parser<Events>,
    top: u64,
    from: u64,
    area: Rect,
    buf: &mut Buffer,
) -> Position {
    let cursor = row_of(parser.screen());
    let col = parser.screen().cursor_position().1;
    let from = cursor
        .saturating_add(1)
        .saturating_sub(u64::from(area.height))
        .max(from);
    for (y, row) in (area.y..).zip(from..=cursor) {
        draw_row(parser, top, row, Rect::new(area.x, y, area.width, 1), buf);
    }
    let last = area.y + u16::try_from(cursor - from).unwrap_or(0);
    Position::new(area.x + col.min(area.width.saturating_sub(1)), last)
}

/// The output read back stays where it is as a command writes: `pane`'s
/// place counted again from the last line drawn (found by its key), and
/// from there as far as it was scrolled since.
fn hold_place(pane: &mut ItermPane, lines: &[Line], key_of: impl Fn(&Line) -> LineKey) {
    if pane.edit.back == 0 {
        return;
    }
    let Some(last) = pane.rows.last() else {
        return;
    };
    // Gone (its block folded, the rows let go): as far back as it was.
    let Some(at) = lines.iter().rposition(|line| key_of(line) == *last) else {
        return;
    };
    let after = lines.len() - at - 1;
    let (back, was) = (pane.edit.back, pane.drawn_back);
    pane.edit.back = (after + back.saturating_sub(was)).saturating_sub(was.saturating_sub(back));
}

/// How far back the output is read (`pane`'s, kept to `lines`), shown
/// `rows` rows at a time: the block walked to (`selected`) shown, its
/// header halfway up, when it would not be.
fn read_back(pane: &mut ItermPane, lines: &[Line], selected: Option<usize>, rows: u16) -> usize {
    let rows = usize::from(rows);
    if let Some(selected) = selected
        && let Some(at) = lines
            .iter()
            .position(|line| *line == Line::Header(selected))
    {
        let after = lines.len() - at;
        if after > rows + pane.edit.back || after <= pane.edit.back {
            pane.edit.back = after.saturating_sub(rows / 2 + 1);
        }
    }
    pane.edit.back = pane.edit.back.min(lines.len().saturating_sub(rows));
    pane.edit.back
}

/// Where the output ends and how many rows the box takes, in a pane
/// `height` rows high, its terminal's cursor on row `cursor`. The output
/// ends where the prompt being shown began (`prompt`); else, with the
/// shell's editor, at the cursor's row (a program's line), else past it.
/// The shell's editor's box shows the rows from there; imux's grows with
/// what is typed (none shown while the terminal does not `echo`).
fn box_size(
    pane: &ItermPane,
    cursor: u64,
    prompt: Option<u64>,
    echo: bool,
    height: u16,
) -> (u64, u16) {
    let out_end = match (prompt, pane.shell_editor) {
        (Some(prompt), _) => prompt,
        (None, true) => cursor,
        (None, false) => cursor + 1,
    };
    let rows = if pane.shell_editor {
        let lines = usize::try_from(cursor.saturating_sub(out_end)).unwrap_or(0);
        iterm::box_rows(&"\n".repeat(lines), height)
    } else {
        iterm::box_rows(if echo { pane.edit.line.text() } else { "" }, height)
    };
    (out_end, rows)
}

/// What a key is, while the box may be the shell's own editor.
enum ShellKey {
    /// The box is imux's: its key.
    NotShell,
    /// The iterm keeps it, with this outcome.
    Kept(Outcome),
    /// The terminal sends it to the shell.
    ToShell,
}

/// `line` from column `cols` on, as a terminal lays it out: the
/// characters that fill those columns left out, a wide one two.
fn past_columns(line: &str, cols: usize) -> &str {
    let mut taken = 0;
    for (at, c) in line.char_indices() {
        if taken >= cols {
            return &line[at..];
        }
        let mut one = [0; 4];
        taken += usize::from(i3tui_text::cells::width(c.encode_utf8(&mut one)).get());
    }
    ""
}

/// `text` sent from the box to a shell without marks: its row (where the
/// cursor stands, after the prompt) kept, and the prompt before it, when
/// the row shows a prompt (the one seen before, or one ending as prompts
/// do); not a line typed to a program reading.
fn note_sent(pane: &mut ItermPane, parser: &vt100::Parser<Events>, text: &str) {
    let screen = parser.screen();
    let row = row_of(screen);
    let col = screen.main_cursor_position().1;
    let numbering = (parser.callbacks().resets, screen.epoch());
    let (prompt, _) = super::rows_of(screen, row, row + 1, Some(col));
    // A line for a program reading (no prompt before it) is not a command.
    let said = prompt.trim_end();
    let prompted = pane.bare_prompt.as_deref().map(str::trim_end) == Some(said)
        || said.ends_with(['$', '#', '%', '>', '❯']);
    if said.is_empty() || !prompted {
        return;
    }
    // The prompt known, after output that ended with no newline; the same
    // after two different lines, it is the prompt that changed.
    let mut sent = pane.sent.iter().rev().map(|sent| sent.line.as_str());
    let repeated =
        matches!((sent.next(), sent.next()), (Some(last), Some(before)) if last == before);
    let unended = unended_before(pane, &prompt).filter(|_| repeated || pane.bare_row != prompt);
    if unended.is_none() {
        pane.bare_prompt = Some(prompt.clone());
    }
    pane.bare_row = prompt;
    let line = text.lines().next().unwrap_or_default().to_owned();
    pane.sent
        .retain(|sent| sent.row != row || sent.numbering != numbering);
    pane.sent.push(Sent {
        row,
        numbering,
        line,
        unended: unended.unwrap_or(0),
    });
    if pane.sent.len() > SENT_KEPT {
        pane.sent.drain(..pane.sent.len() - SENT_KEPT);
    }
}

/// The line sent at `row`, for a shell without marks, if one was.
fn sent_at<'a>(
    pane: &'a ItermPane,
    parser: &vt100::Parser<Events>,
    hooked: bool,
    row: u64,
) -> Option<&'a str> {
    if hooked {
        return None;
    }
    let numbering = (parser.callbacks().resets, parser.screen().epoch());
    pane.sent
        .iter()
        .rev()
        .find(|sent| sent.row == row && sent.numbering == numbering)
        .map(|sent| sent.line.as_str())
}

/// The columns before the prompt of a shell without marks, in `row`, a
/// row's text up to the cursor: more than none when it follows output
/// that ended with no newline. None when the prompt is not at its end.
fn unended_before(pane: &ItermPane, row: &str) -> Option<u16> {
    let prompt = pane.bare_prompt.as_deref()?;
    let before = row.strip_suffix(prompt)?;
    (!prompt.trim().is_empty()).then(|| i3tui_text::cells::width(before).get())
}

/// A shell without marks waiting at its prompt: the cursor's row says
/// what it did when the last line was sent, nothing after it. The columns
/// before the prompt ([`unended_before`]).
fn waits_bare(pane: &ItermPane, parser: &vt100::Parser<Events>) -> Option<u16> {
    let prompt = pane.bare_prompt.as_deref()?;
    let screen = parser.screen();
    let row = row_of(screen);
    let (whole, _) = super::rows_of(screen, row, row + 1, None);
    if !prompt.trim().is_empty() && whole.trim_end() == prompt.trim_end() {
        return Some(0);
    }
    let col = screen.main_cursor_position().1;
    let (typed, _) = super::rows_of(screen, row, row + 1, Some(col));
    (whole.trim_end() == typed.trim_end())
        .then(|| unended_before(pane, &typed))
        .flatten()
}

/// Screen row `row` (counted as [`row_of`] counts) drawn in `at`: from the
/// scrollback, a view set back so far that it is the first shown, or from
/// the screen itself. `top` is the screen's first row, scrolled. How it
/// ends.
fn draw_row(
    parser: &mut vt100::Parser<Events>,
    top: u64,
    row: u64,
    at: Rect,
    buf: &mut Buffer,
) -> RowEnd {
    let back = usize::try_from(top.saturating_sub(row)).unwrap_or(usize::MAX);
    parser.screen_mut().set_scrollback(back);
    let nth = usize::try_from(row.saturating_sub(top)).unwrap_or(usize::MAX);
    let screen = parser.screen();
    let Some(cells) = screen.visible_cells().nth(nth) else {
        return RowEnd::default();
    };
    draw_cells(cells, at.x, at.y, at.width, buf);
    let wrapped = u16::try_from(nth).is_ok_and(|nth| screen.row_wrapped(nth));
    let room = (0..at.width)
        .rev()
        .take_while(|col| {
            cells
                .get(usize::from(*col))
                .is_none_or(|cell| !cell.has_contents() && !cell.is_wide_continuation())
        })
        .count();
    RowEnd {
        wrapped,
        room: if wrapped {
            u16::try_from(room).unwrap_or(at.width)
        } else {
            0
        },
    }
}

/// The row the shell's prompt being shown began on, while a hooked
/// shell waits at it (none while a command runs): where the output
/// ends, the box in its place.
fn prompt_from(
    parser: &vt100::Parser<Events>,
    shared: &Shared,
    hooked: bool,
    running: bool,
) -> Option<u64> {
    let screen = parser.screen();
    let numbering = (parser.callbacks().resets, screen.epoch());
    let first = screen
        .scrolled()
        .saturating_sub(screen.main_scrollback_len() as u64);
    let cursor = row_of(screen);
    let (prompt, at) = (*lock(&shared.prompt_row)).filter(|_| hooked && !running)?;
    (at == numbering && (first..=cursor).contains(&prompt)).then_some(prompt)
}

/// The blocks shown, and the row the output shown starts at: the first
/// row still kept, or the one a Ctrl+L left the screen at (up to `end`);
/// the blocks of the screen's numbering now that end past it, none while
/// the shell writes no marks. The drawing's, and what is walked.
fn shown_blocks(
    parser: &vt100::Parser<Events>,
    shared: &Shared,
    pane: &ItermPane,
    hooked: bool,
    end: u64,
) -> (u64, Vec<Said>) {
    let screen = parser.screen();
    let numbering = (parser.callbacks().resets, screen.epoch());
    let mut start = screen
        .scrolled()
        .saturating_sub(screen.main_scrollback_len() as u64);
    if let Some((at, row)) = pane.cleared
        && at == numbering
    {
        start = start.max(row.min(end));
    }
    let blocks = if hooked {
        lock(&shared.said)
            .iter()
            .filter(|said| said.numbering == numbering && said.line.1 > start)
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    (start, blocks)
}

/// The output's pieces up to (not with) row `end`, and the blocks read.
fn pieces(
    parser: &vt100::Parser<Events>,
    shared: &Shared,
    pane: &ItermPane,
    hooked: bool,
    end: u64,
) -> (Vec<Piece>, Vec<Said>) {
    let (start, blocks) = shown_blocks(parser, shared, pane, hooked, end);
    if !hooked {
        return (bare_pieces(parser, pane, start, end), blocks);
    }
    let mut out = Vec::new();
    let mut row = start;
    // The end of block `n`'s output on row `at`, where the prompt after it
    // begins, when it ended with no newline.
    let part = |n: Option<usize>, at: u64| {
        let said = &blocks[n?];
        let (to, cols) = said.output_end(parser.screen())?;
        let shown = !pane.folded.contains(&said.key());
        (shown && to == at + 1 && at >= start).then_some(Piece::Part(at, cols?))
    };
    for (n, said) in blocks.iter().enumerate() {
        let (from, to) = said.line;
        if from >= end {
            break;
        }
        if row < from {
            out.push(Piece::Rows(row, from));
        }
        out.extend(part(n.checked_sub(1), from));
        out.push(Piece::Header(n));
        row = row.max(to);
        if pane.folded.contains(&said.key()) {
            let next = blocks.get(n + 1).map_or(end, |next| next.line.0);
            row = row.max(next.min(end));
        }
    }
    if row < end {
        out.push(Piece::Rows(row, end));
    }
    // The shell's editor's box shows the row its prompt is on whole.
    if !pane.shell_editor {
        out.extend(part(blocks.len().checked_sub(1), end));
    }
    (out, blocks)
}

/// [`pieces`] from row `start` for a shell without marks: its rows, and
/// before each line sent the output that ended on its row.
fn bare_pieces(
    parser: &vt100::Parser<Events>,
    pane: &ItermPane,
    start: u64,
    end: u64,
) -> Vec<Piece> {
    let numbering = (parser.callbacks().resets, parser.screen().epoch());
    let shown = |row: u64, cols: u16| {
        (cols > 0 && pane.cleared != Some((numbering, row))).then_some(Piece::Part(row, cols))
    };
    let mut out = Vec::new();
    let mut row = start;
    for sent in &pane.sent {
        if sent.numbering == numbering
            && (row..end).contains(&sent.row)
            && let Some(part) = shown(sent.row, sent.unended)
        {
            if row < sent.row {
                out.push(Piece::Rows(row, sent.row));
            }
            out.push(part);
            row = sent.row;
        }
    }
    if row < end {
        out.push(Piece::Rows(row, end));
    }
    if !pane.shell_editor
        && end == row_of(parser.screen())
        && let Some(cols) = waits_bare(pane, parser)
    {
        out.extend(shown(end, cols));
    }
    out
}

/// The last `want` lines of `pieces`, in order.
fn last_lines(pieces: &[Piece], want: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for piece in pieces.iter().rev() {
        if lines.len() >= want {
            break;
        }
        match *piece {
            Piece::Header(n) => lines.push(Line::Header(n)),
            Piece::Part(row, cols) => lines.push(Line::Part(row, cols)),
            Piece::Rows(from, to) => {
                let mut row = to;
                while row > from && lines.len() < want {
                    row -= 1;
                    lines.push(Line::Row(row));
                }
            }
        }
    }
    lines.reverse();
    lines
}

/// What the box sends a shell for `text` (Enter or Tab sent after it),
/// and whether it is a paste: whole, in bracketed-paste marks, where the
/// shell asked for them (`bracketed`) and `text` has several lines or a
/// tab (typed, a tab would complete); else as typed, a line's end as
/// Enter and a tab after Ctrl+V where the shell's editor takes that as a
/// tab put in (`quote_tabs`, [`quotes_tabs`]).
fn box_keys(text: &str, bracketed: bool, quote_tabs: bool) -> (Vec<u8>, bool) {
    if bracketed && (text.contains('\n') || text.contains('\t')) {
        return (pasted(text, true), true);
    }
    let typed = text.replace('\n', "\r");
    let typed = if quote_tabs {
        typed.replace('\t', QUOTED_TAB)
    } else {
        typed
    };
    (typed.into_bytes(), false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_line_with_a_tab_from_the_box_puts_the_tab_in_never_completes() {
        let keys = |text, bracketed, quote| {
            let (bytes, paste) = super::box_keys(text, bracketed, quote);
            (String::from_utf8_lossy(&bytes).into_owned(), paste)
        };
        assert_eq!(
            keys("printf 'a\tb'", true, true),
            ("\x1b[200~printf 'a\tb'\x1b[201~".to_owned(), true)
        );
        assert_eq!(
            keys("printf 'a\tb'", false, true),
            ("printf 'a\x16\tb'".to_owned(), false)
        );
        assert_eq!(keys("ls\tx", false, false), ("ls\tx".to_owned(), false));
        // No tab, one line: typed, paste or not.
        assert_eq!(keys("ls -l", true, true), ("ls -l".to_owned(), false));
        assert_eq!(
            keys("a\nb", true, false),
            ("\x1b[200~a\rb\x1b[201~".to_owned(), true)
        );
        assert_eq!(keys("a\nb", false, false), ("a\rb".to_owned(), false));
    }

    #[test]
    fn what_no_drawing_showed_is_copied_too() {
        use std::sync::Arc;
        let shell = Arc::new(crate::shell::Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = super::super::Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..super::super::Spawn::default()
        };
        let Ok(mut pane) = super::Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.resize(8, 40);
        for n in 0..90 {
            let line = format!("line {n}\r\n");
            pane.shared.parser().process(line.as_bytes());
        }
        pane.set_iterm(true);
        let Ok(id) = serde_json::from_str::<i3tui_tiles::PaneId>("1") else {
            panic!("a pane id");
        };
        let (table, book) = (
            i3tui_tiles::Table::default(),
            i3tui_tiles::metrics::Book::default(),
        );
        let view = i3tui_tiles::PaneView {
            id,
            name: "t",
            focused: true,
            model: &table,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        let draw = |pane: &mut super::Terminal, width: u16, height: u16| {
            let area = ratatui::layout::Rect::new(0, 0, width, height);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            pane.render_iterm(area, &mut buf, &view)
        };
        assert!(draw(&mut pane, 40, 10));
        // Down on a row, then read back past what one drawing shows.
        let at = |x, y| ratatui::layout::Position::new(x, y);
        assert!(pane.iterm_click(at(0, 3)));
        assert!(pane.iterm_scroll(false, 60));
        assert!(draw(&mut pane, 40, 10));
        assert!(
            pane.iterm_select(at(0, 2), i3tui_tiles::Pick::Drag)
                .is_some()
        );
        let Some(super::Outcome::Copy(text)) = pane.iterm_released() else {
            panic!("copied");
        };
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() > 50, "{lines:?}");
        let first = lines[0]
            .strip_prefix("line ")
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or_default();
        for (n, line) in (first..).zip(&lines[..lines.len() - 1]) {
            assert_eq!(*line, format!("line {n}"));
        }
        // The screen cleared under a drag: nothing of the new one copied.
        assert!(pane.iterm_click(at(0, 3)));
        let over = i3tui_tiles::Pick::Drag;
        assert!(pane.iterm_select(at(3, 5), over).is_some());
        pane.shared
            .parser()
            .process(b"\x1b[H\x1b[2J\x1b[3Jnew\r\nlines\r\n");
        assert!(draw(&mut pane, 40, 10));
        assert!(pane.iterm_select(at(4, 6), over).is_some());
        let let_go = pane.iterm_released();
        assert!(!matches!(let_go, Some(super::Outcome::Copy(_))));
        assert!(pane.iterm.as_ref().is_some_and(|pane| pane.note.is_some()));
    }

    #[test]
    fn a_shift_click_copies_what_it_chooses() {
        use std::sync::Arc;
        let shell = Arc::new(crate::shell::Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = super::super::Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..super::super::Spawn::default()
        };
        let Ok(mut pane) = super::Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.resize(8, 40);
        for n in 0..90 {
            let line = format!("line {n}\r\n");
            pane.shared.parser().process(line.as_bytes());
        }
        pane.set_iterm(true);
        let Ok(id) = serde_json::from_str::<i3tui_tiles::PaneId>("1") else {
            panic!("a pane id");
        };
        let (table, book) = (
            i3tui_tiles::Table::default(),
            i3tui_tiles::metrics::Book::default(),
        );
        let view = i3tui_tiles::PaneView {
            id,
            name: "t",
            focused: true,
            model: &table,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        let draw = |pane: &mut super::Terminal, width: u16, height: u16| {
            let area = ratatui::layout::Rect::new(0, 0, width, height);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            pane.render_iterm(area, &mut buf, &view)
        };
        assert!(draw(&mut pane, 40, 10));
        let at = |x, y| ratatui::layout::Position::new(x, y);
        assert!(pane.iterm_click(at(0, 3)));
        let over = i3tui_tiles::Pick::Drag;
        assert!(pane.iterm_select(at(3, 4), over).is_some());
        let Some(super::Outcome::Copy(text)) = pane.iterm_released() else {
            panic!("copied");
        };
        let extend = i3tui_tiles::Pick::Extend;
        let Some(super::Outcome::Copy(more)) = pane.iterm_select(at(5, 0), extend) else {
            panic!("copied");
        };
        assert!(!more.is_empty() && more != text);
    }

    #[test]
    fn a_pane_too_small_for_the_box_leaves_what_comes_in_to_the_terminal() {
        use std::sync::Arc;
        let shell = Arc::new(crate::shell::Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = super::super::Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..super::super::Spawn::default()
        };
        let Ok(mut pane) = super::Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.set_iterm(true);
        let Ok(id) = serde_json::from_str::<i3tui_tiles::PaneId>("1") else {
            panic!("a pane id");
        };
        let (table, book) = (
            i3tui_tiles::Table::default(),
            i3tui_tiles::metrics::Book::default(),
        );
        let view = i3tui_tiles::PaneView {
            id,
            name: "t",
            focused: true,
            model: &table,
            stats: &[],
            metrics: &book,
            sizes: true,
            numbers: false,
        };
        let draw = |pane: &mut super::Terminal, width: u16, height: u16| {
            let area = ratatui::layout::Rect::new(0, 0, width, height);
            let mut buf = ratatui::buffer::Buffer::empty(area);
            pane.render_iterm(area, &mut buf, &view)
        };
        assert!(draw(&mut pane, 40, 10), "the box, with room");
        // Two rows: drawn as a terminal, and what comes in is its.
        assert!(!draw(&mut pane, 40, 2));
        assert!(!pane.iterm_paste("echo hidden"), "the paste the terminal's");
        assert!(!pane.iterm_scroll(true, 3), "the wheel the terminal's");
        let typed = pane.iterm.as_ref().map(|it| it.edit.line.text().to_owned());
        assert_eq!(typed, Some(String::new()));
        // Room again: the box's again.
        assert!(draw(&mut pane, 40, 10));
        assert!(pane.iterm_paste("echo seen"));
    }

    #[test]
    fn a_paste_into_the_box_keeps_its_text_tabs_and_lines_and_drops_controls() {
        use std::sync::Arc;
        let shell = Arc::new(crate::shell::Shell::new(
            i3tui_data::waker::Waker::default(),
            Vec::new(),
            100,
        ));
        let spawn = super::super::Spawn {
            command: vec!["sleep".to_owned(), "30".to_owned()],
            ..super::super::Spawn::default()
        };
        let Ok(mut pane) = super::Terminal::spawn(spawn, &shell) else {
            return;
        };
        pane.set_iterm(true);
        assert!(pane.iterm_paste("echo a\x1b[201~\x03b\tc\r\nd\re\x7f"));
        let typed = pane.iterm.as_ref().map(|it| it.edit.line.text().to_owned());
        assert_eq!(typed.as_deref(), Some("echo a[201~b\tc\nd\ne"));
    }

    fn cells(text: &str) -> Seen {
        // A wide character's second cell is blank, as a buffer has it.
        let cells = text
            .chars()
            .flat_map(|c| {
                let wide = usize::from(i3tui_text::cells::width(&c.to_string()).get()) > 1;
                std::iter::once(c.to_string()).chain(wide.then(String::new))
            })
            .collect();
        Seen {
            cells,
            wrapped: false,
        }
    }

    #[test]
    fn what_follows_a_prompt_is_read_from_its_columns_not_its_characters() {
        assert_eq!(past_columns("$ git checkout ", 2), "git checkout ");
        // 🐍 takes two columns: the prompt is five, four characters.
        assert_eq!(past_columns("🐍 ❯ git checkout ", 5), "git checkout ");
        assert_eq!(past_columns("$ ", 2), "");
        assert_eq!(past_columns("$", 4), "");
    }

    #[test]
    fn a_drag_copies_from_its_first_cell_to_its_last_either_way_blanks_dropped() {
        let mut seen = BTreeMap::new();
        seen.insert((5, HEADER), cells("❯ ls      "));
        seen.insert((7, ROW), cells("a 漢字 b  "));
        seen.insert((8, ROW), cells("last line "));
        let from = ((5, HEADER), 2);
        let to = ((8, ROW), 3);
        assert_eq!(chosen_text(&seen, from, to), "ls\na 漢字 b\nlast");
        assert_eq!(chosen_text(&seen, to, from), "ls\na 漢字 b\nlast");
        // Within a line, past a wide character.
        assert_eq!(chosen_text(&seen, ((7, ROW), 2), ((7, ROW), 5)), "漢字");
        // From a wide character's right half: that character kept, as
        // ending on it keeps it.
        assert_eq!(chosen_text(&seen, ((7, ROW), 3), ((7, ROW), 4)), "漢字");
        assert_eq!(chosen_text(&seen, ((7, ROW), 5), ((7, ROW), 7)), "字 b");
        // A line wrapped over two rows is one, the blank it wrapped at
        // kept, and ends where it ends.
        let mut long = BTreeMap::new();
        for (row, text, wrapped) in [(3, "one ", true), (4, "two  ", false), (5, "six", true)] {
            let seen = Seen {
                wrapped,
                ..cells(text)
            };
            long.insert((row, ROW), seen);
        }
        assert_eq!(
            chosen_text(&long, ((3, ROW), 0), ((5, ROW), 9)),
            "one two\nsix"
        );
        assert!(covers(Some((to, from)), ((7, ROW), 0)));
        assert!(!covers(Some((from, to)), ((8, ROW), 4)));
        assert!(!covers(None, from));
    }

    use super::*;

    fn said(from: u64, to: u64) -> Said {
        Said {
            line: (from, to),
            numbering: (0, 0),
            command: Some(format!("cmd{from}")),
            cwd: None,
            started_ms: 0,
            ended: Some((Some(0), Some(5))),
            output: (None, None),
            unended: 0,
        }
    }

    /// A mark in `numbering`.
    fn at(numbering: (u64, u64)) -> super::super::MarkedAt {
        super::super::MarkedAt {
            row: 5,
            col: 0,
            top: 0,
            numbering,
            erases: 0,
            alternate: false,
            said: 0,
        }
    }

    #[test]
    fn the_last_lines_are_read_from_the_end_of_the_pieces() {
        let pieces = [Piece::Rows(0, 3), Piece::Header(0), Piece::Rows(5, 8)];
        assert_eq!(
            last_lines(&pieces, 5),
            [
                Line::Row(2),
                Line::Header(0),
                Line::Row(5),
                Line::Row(6),
                Line::Row(7)
            ]
        );
        assert_eq!(last_lines(&pieces, usize::MAX).len(), 7);
    }

    #[test]
    fn a_block_ended_is_the_last_started_in_its_numbering() {
        let mut list = VecDeque::new();
        said_started(&mut list, (0, 2), (0, 0), Some("ls"), None);
        said_ended(
            &mut list,
            Some(2),
            Some(40),
            (Some(2), Some((5, None))),
            at((1, 0)),
        );
        assert!(
            list[0].ended.is_none(),
            "another numbering's end is not its"
        );
        said_ended(
            &mut list,
            Some(2),
            Some(40),
            (Some(2), Some((5, None))),
            at((0, 0)),
        );
        assert_eq!(list[0].ended, Some((Some(2), Some(40))));
        // An end said twice is the first's.
        said_ended(&mut list, Some(0), Some(1), (None, None), at((0, 0)));
        assert_eq!(list[0].ended, Some((Some(2), Some(40))));
        for n in 0..KEPT_LINES + 3 {
            said_started(&mut list, (n as u64, n as u64 + 1), (0, 0), None, None);
        }
        assert_eq!(list.len(), KEPT_LINES);
    }

    #[test]
    fn a_header_reads_its_command_on_one_line() {
        let mut block = said(0, 1);
        block.command = Some("for f in *\ndo echo $f\ndone".to_owned());
        assert_eq!(block.shown_command(), "for f in * ⏎ do echo $f ⏎ done");
        block.command = None;
        assert_eq!(block.shown_command(), "(a command)");
    }
}
