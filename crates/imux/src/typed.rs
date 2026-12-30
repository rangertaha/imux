//! Input history: everything the person types or pastes into a
//! terminal, kept as the lines they entered, their pastes, the commands
//! their shell ran (its own words, OSC 133;C's `cmdline_url`, with how
//! each ended), and the snippets they kept from VISUAL. Searchable here
//! (`input.history`), published for imux store (`input.history`, kept
//! thirty days), and measured: typing speed, backspaces, pauses.
//!
//! What a program asks for with its echo off (a password) is typed like
//! anything else, and kept like anything else: `input-history off` in
//! the config keeps nothing.
//!
//! Only the person's own keys and pastes count: what a script, a host or
//! an extension types (`send`, `pane.type`) is theirs, not the person's.

use std::collections::{HashMap, VecDeque};

use serde::Serialize;
use serde_json::{Value, json};

use crate::script::Chain;

/// The entries kept in the session; the store keeps more.
const KEPT: usize = 5000;
/// The longest line kept as it is typed.
const LONGEST: usize = 4096;
/// A gap between two keys this long is a pause, not typing.
const PAUSE_MS: u64 = 2000;
/// A command its shell said within this of a line typed in the same
/// terminal is that line, as the shell read it.
const SAME_MS: u64 = 3000;

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    /// A line typed, ended by Enter.
    Line,
    /// Text pasted.
    Paste,
    /// A command its shell ran.
    Command,
    /// Text kept from a pane's screen (VISUAL).
    Snippet,
}

impl Kind {
    /// Every kind.
    pub(crate) const ALL: [Self; 4] = [Self::Line, Self::Paste, Self::Command, Self::Snippet];

    /// The kind named `word`, as every reader names it
    /// ([`imux_kernel::typed::kind`]).
    pub(crate) fn named(word: &str) -> Result<Self, String> {
        let name = imux_kernel::typed::kind(word)?;
        Self::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| format!("no kind {word}"))
    }

    /// Its name, as it is stored and said.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Paste => "paste",
            Self::Command => "command",
            Self::Snippet => "snippet",
        }
    }
}

/// One entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Entry {
    /// What caused it, as it was kept or last changed: a script's chain,
    /// none for a person's doing. Its publish is heard in this, however
    /// late it is told, so a listener keeping what it hears stops.
    #[serde(skip)]
    pub(crate) cause: Option<Chain>,
    /// Its number, counted from 1 in the session.
    pub(crate) id: u64,
    /// When, in milliseconds since 1970.
    pub(crate) at_ms: u64,
    /// The terminal it went to, by its number among the session's.
    pub(crate) terminal: Option<u64>,
    /// What it is.
    pub(crate) kind: Kind,
    /// Its text.
    pub(crate) text: String,
    /// How the command ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<u32>,
    /// How long the command ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) took_ms: Option<u64>,
}

/// A terminal's line as it is typed.
#[derive(Debug, Default)]
struct Typing {
    line: String,
    /// More came than is kept of a line: it is not one to keep in part.
    over: bool,
    /// When its last key came.
    last_ms: Option<u64>,
    /// The entry its shell runs now (from OSC 133;C to 133;D): the line
    /// typed it was, or the command said at its start; its end and, from
    /// a shell that says its words only then (bash), its words go to it.
    running: Option<u64>,
}

impl Typing {
    fn add(&mut self, text: &str) {
        if self.line.len() + text.len() <= LONGEST {
            self.line.push_str(text);
        } else {
            self.over = true;
        }
    }

    fn clear(&mut self) {
        self.line.clear();
        self.over = false;
    }
}

/// How the person types.
#[derive(Debug, Default, Clone, Serialize)]
struct Stats {
    keys: u64,
    chars: u64,
    backspaces: u64,
    /// Time between keys, pauses left out.
    typing_ms: u64,
    pauses: u64,
    pause_ms: u64,
    lines: u64,
    pastes: u64,
    pasted_chars: u64,
    commands: u64,
    failed: u64,
    snippets: u64,
}

/// The session's input history.
#[derive(Debug)]
pub(crate) struct History {
    on: bool,
    entries: VecDeque<Entry>,
    next: u64,
    typing: HashMap<u64, Typing>,
    /// Added or changed since last taken, for the store.
    posted: Vec<Entry>,
    stats: Stats,
}

impl Default for History {
    fn default() -> Self {
        Self {
            on: true,
            entries: VecDeque::new(),
            next: 0,
            typing: HashMap::new(),
            posted: Vec::new(),
            stats: Stats::default(),
        }
    }
}

/// The text a person's key sent, one step of editing: what it does to
/// the line being typed.
enum Step<'a> {
    Text(&'a str),
    Erase,
    EraseWord,
    Clear,
    Enter,
    Cancel,
    Nothing,
}

fn step(bytes: &[u8]) -> Step<'_> {
    match bytes {
        b"\r" | b"\n" | b"\r\n" => Step::Enter,
        [0x7f | 0x08] => Step::Erase,
        [0x17] => Step::EraseWord,
        [0x15] => Step::Clear,
        [0x03] => Step::Cancel,
        // An escape sequence (an arrow, Alt and a key), a control key:
        // nothing the line can show.
        [0x1b, ..] => Step::Nothing,
        [first, ..] if *first < 0x20 => Step::Nothing,
        _ => std::str::from_utf8(bytes).map_or(Step::Nothing, Step::Text),
    }
}

impl History {
    /// Whether anything is kept (`input-history off`: nothing).
    pub(crate) fn set_on(&mut self, on: bool) {
        if self.on && !on {
            self.typing.clear();
        }
        self.on = on;
    }

    fn push(
        &mut self,
        terminal: Option<u64>,
        kind: Kind,
        text: String,
        now: u64,
        cause: Option<Chain>,
    ) -> u64 {
        self.next += 1;
        let entry = Entry {
            cause,
            id: self.next,
            at_ms: now,
            terminal,
            kind,
            text,
            status: None,
            took_ms: None,
        };
        if self.entries.len() == KEPT {
            self.entries.pop_front();
        }
        self.posted.push(entry.clone());
        self.entries.push_back(entry);
        self.next
    }

    /// Terminal `terminal` closed: its line typed and the entry it runs
    /// let go, so a session that opens and closes many keeps none.
    pub(crate) fn forget(&mut self, terminal: u64) {
        self.typing.remove(&terminal);
    }

    /// The person's key, as the bytes it sent to terminal `terminal`: a
    /// line it ends is kept in the cause in effect now
    /// ([`crate::script::cause_now`]), what its key reaches the terminal
    /// in.
    pub(crate) fn key(&mut self, terminal: u64, bytes: &[u8], now: u64) {
        if !self.on {
            return;
        }
        // Text sent with its Enter (a line from the iterm box, each of its
        // lines ended): the text, then the Enter, never `\r` kept as text.
        if bytes.len() > 1
            && bytes.first() != Some(&0x1b)
            && !matches!(bytes, b"\r\n")
            && bytes.contains(&b'\r')
        {
            for (at, part) in bytes.split(|byte| *byte == b'\r').enumerate() {
                if at > 0 {
                    self.key(terminal, b"\r", now);
                }
                if !part.is_empty() {
                    self.key(terminal, part, now);
                }
            }
            return;
        }
        let typing = self.typing.entry(terminal).or_default();
        if let Some(last) = typing.last_ms {
            let gap = now.saturating_sub(last);
            if gap >= PAUSE_MS {
                self.stats.pauses += 1;
                self.stats.pause_ms += gap;
            } else {
                self.stats.typing_ms += gap;
            }
        }
        typing.last_ms = Some(now);
        self.stats.keys += 1;
        match step(bytes) {
            Step::Text(text) => {
                self.stats.chars += text.chars().count() as u64;
                typing.add(text);
            }
            Step::Erase => {
                self.stats.backspaces += 1;
                typing.line.pop();
            }
            Step::EraseWord => {
                let kept = typing.line.trim_end().rfind(' ').map_or(0, |at| at + 1);
                typing.line.truncate(kept);
            }
            Step::Clear | Step::Cancel => typing.clear(),
            Step::Enter => {
                let line = std::mem::take(&mut typing.line);
                if !std::mem::take(&mut typing.over) && !line.trim().is_empty() {
                    self.stats.lines += 1;
                    let cause = crate::script::cause_now();
                    self.push(Some(terminal), Kind::Line, line, now, cause);
                }
            }
            Step::Nothing => {}
        }
    }

    /// The person's paste into terminal `terminal`: kept whole, its line
    /// ends as `\n` (a terminal sends them as `\r`, some as `\r\n`), and
    /// what follows its last line end is the line being typed. Kept in
    /// the cause in effect now, as a key's line is.
    pub(crate) fn paste(&mut self, terminal: u64, text: &str, now: u64) {
        if !self.on || text.is_empty() {
            return;
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.stats.pastes += 1;
        self.stats.pasted_chars += text.chars().count() as u64;
        let typing = self.typing.entry(terminal).or_default();
        if let Some(end) = text.rfind('\n') {
            typing.clear();
            typing.add(&text[end + 1..]);
        } else {
            typing.add(&text);
        }
        let cause = crate::script::cause_now();
        self.push(Some(terminal), Kind::Paste, text, now, cause);
    }

    /// Terminal `terminal`'s shell started a command (OSC 133;C), saying
    /// its words (`cmdline`) or not (bash says them at its end): the line
    /// typed just before is that command, however long it runs. `cause`:
    /// what started it, kept with it when its words are said.
    pub(crate) fn started(
        &mut self,
        terminal: u64,
        cmdline: Option<&str>,
        now: u64,
        cause: Option<Chain>,
    ) {
        if !self.on {
            return;
        }
        let line = self
            .entries
            .iter()
            .rev()
            .take(8)
            .find(|entry| {
                entry.terminal == Some(terminal)
                    && entry.kind == Kind::Line
                    && now.saturating_sub(entry.at_ms) <= SAME_MS
            })
            .map(|entry| entry.id);
        let running = match cmdline.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => Some(self.as_command(terminal, line, text, now, cause)),
            None => line,
        };
        self.typing.entry(terminal).or_default().running = running;
    }

    /// Terminal `terminal`'s command ended (OSC 133;D) with `status`,
    /// after `took_ms`, its words said now (`cmdline`) or at its start:
    /// kept on the entry it started as, or a command of its own when its
    /// start was not seen. `cause`: the command's, as it ran (not what
    /// the terminal's is once it ended), kept with the entry changed.
    /// The command's words when it ended well (status 0), for what
    /// follows a command ([`crate::warmup`]).
    pub(crate) fn finished(
        &mut self,
        terminal: u64,
        cmdline: Option<&str>,
        status: Option<u32>,
        took_ms: Option<u64>,
        now: u64,
        cause: Option<Chain>,
    ) -> Option<String> {
        if !self.on {
            return None;
        }
        let running = self
            .typing
            .get_mut(&terminal)
            .and_then(|typing| typing.running.take())
            .filter(|id| self.entries.iter().any(|entry| entry.id == *id));
        let id = match cmdline.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => Some(self.as_command(terminal, running, text, now, cause)),
            // Its start's words, or none ever said: the line stays a line.
            None => running.filter(|id| {
                self.entries
                    .iter()
                    .any(|entry| entry.id == *id && entry.kind == Kind::Command)
            }),
        };
        let entry = id.and_then(|id| self.entries.iter_mut().find(|entry| entry.id == id))?;
        if entry.status.is_some() {
            return None;
        }
        // Not said (or not a status): ended, neither passed nor failed.
        let Some(status) = status else {
            entry.took_ms = took_ms;
            return None;
        };
        if status != 0 {
            self.stats.failed += 1;
        }
        entry.status = Some(status);
        entry.took_ms = took_ms;
        entry.cause = cause;
        let entry = entry.clone();
        let ended_well = (status == 0).then(|| entry.text.clone());
        self.posted.retain(|posted| posted.id != entry.id);
        self.posted.push(entry);
        ended_well
    }

    /// Entry `id` (a line typed, or a command already) made the command
    /// `text` its shell read, in `cause`; a new command when there is
    /// none. Its id.
    fn as_command(
        &mut self,
        terminal: u64,
        id: Option<u64>,
        text: &str,
        now: u64,
        cause: Option<Chain>,
    ) -> u64 {
        let entry = id.and_then(|id| self.entries.iter_mut().find(|entry| entry.id == id));
        let Some(entry) = entry else {
            self.stats.commands += 1;
            return self.push(Some(terminal), Kind::Command, text.to_owned(), now, cause);
        };
        if entry.kind != Kind::Command {
            self.stats.commands += 1;
        }
        entry.kind = Kind::Command;
        entry.cause = cause;
        text.clone_into(&mut entry.text);
        let entry = entry.clone();
        self.posted.retain(|posted| posted.id != entry.id);
        let id = entry.id;
        self.posted.push(entry);
        id
    }

    /// Text kept from a pane's screen. Gives its number. Kept in the
    /// cause in effect now ([`crate::script::cause_now`]): what kept it,
    /// a script's call or a person's key, whatever the pane's terminal
    /// does meanwhile.
    pub(crate) fn snippet(&mut self, terminal: Option<u64>, text: &str, now: u64) -> Option<u64> {
        if !self.on || text.trim().is_empty() {
            return None;
        }
        self.stats.snippets += 1;
        let cause = crate::script::cause_now();
        Some(self.push(terminal, Kind::Snippet, text.to_owned(), now, cause))
    }

    /// The entries added or changed since last taken.
    pub(crate) fn take_posted(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.posted)
    }

    /// The newest entries first holding every word of `text` (case
    /// ignored), of `kind` when given, each text once: at most `limit`.
    pub(crate) fn search(&self, text: &str, kind: Option<Kind>, limit: usize) -> Vec<&Entry> {
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut seen = std::collections::HashSet::new();
        self.entries
            .iter()
            .rev()
            .filter(|entry| kind.is_none_or(|kind| entry.kind == kind))
            .filter(|entry| {
                let lower = entry.text.to_lowercase();
                words.iter().all(|word| lower.contains(word.as_str()))
            })
            .filter(|entry| seen.insert(entry.text.as_str()))
            .take(limit)
            .collect()
    }

    /// How many times `build` ran (as a command, ended well) and of them
    /// how many the same terminal's next command was one `tests` takes:
    /// what [`crate::warmup`] trusts.
    pub(crate) fn followed(&self, build: &str, tests: impl Fn(&str) -> bool) -> (u32, u32) {
        let build = build.trim();
        let commands: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Command)
            .collect();
        let (mut seen, mut followed) = (0, 0);
        for (at, entry) in commands.iter().enumerate() {
            if entry.text.trim() != build || entry.status != Some(0) {
                continue;
            }
            seen += 1;
            let next = commands[at + 1..]
                .iter()
                .find(|next| next.terminal == entry.terminal);
            if next.is_some_and(|next| tests(&next.text)) {
                followed += 1;
            }
        }
        (seen, followed)
    }

    /// The entry numbered `id`.
    pub(crate) fn entry(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    /// How the person types, as `input.read` answers.
    pub(crate) fn report(&self) -> Value {
        let s = &self.stats;
        #[expect(clippy::cast_precision_loss, reason = "counts far below 2^52")]
        let wpm = (s.typing_ms > 0)
            .then(|| (s.chars as f64 / 5.0) / (s.typing_ms as f64 / 60_000.0))
            .map(|wpm| (wpm * 10.0).round() / 10.0);
        #[expect(clippy::cast_precision_loss, reason = "counts far below 2^52")]
        let backspace_rate = (s.keys > 0)
            .then(|| s.backspaces as f64 / s.keys as f64)
            .map(|rate| (rate * 1000.0).round() / 1000.0);
        json!({
            "on": self.on,
            "kept": self.entries.len(),
            "wpm": wpm,
            "backspace_rate": backspace_rate,
            "stats": s,
        })
    }

    /// How the person types, as `stats` charts it.
    pub(crate) fn charts(&self) -> Vec<(String, Vec<(String, u32)>)> {
        let s = &self.stats;
        let n = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
        let report = self.report();
        let wpm = report["wpm"].as_f64().unwrap_or(0.0);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a typing speed, rounded"
        )]
        let wpm = wpm.round() as u32;
        vec![
            (
                "typing".to_owned(),
                vec![
                    ("words a minute".to_owned(), wpm),
                    ("keys".to_owned(), n(s.keys)),
                    ("backspaces".to_owned(), n(s.backspaces)),
                    ("pauses (2 s or more)".to_owned(), n(s.pauses)),
                ],
            ),
            (
                "entered".to_owned(),
                vec![
                    ("lines".to_owned(), n(s.lines)),
                    ("commands".to_owned(), n(s.commands)),
                    ("commands failed".to_owned(), n(s.failed)),
                    ("pastes".to_owned(), n(s.pastes)),
                    ("snippets".to_owned(), n(s.snippets)),
                ],
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_is_named_as_it_is_stored_and_as_the_store_reads_it() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::to_value(kind).ok(), Some(kind.name().into()));
            assert_eq!(Kind::named(&format!("{}s", kind.name())), Ok(kind));
        }
        assert_eq!(imux_kernel::typed::KINDS, Kind::ALL.map(Kind::name));
    }

    /// A line longer than is kept is left out, never kept in part.
    #[test]
    fn a_line_too_long_is_not_kept_in_part() {
        let mut history = History {
            on: true,
            ..History::default()
        };
        let now = typed(&mut history, 1, "echo ", 0);
        history.paste(1, &"x".repeat(LONGEST), now);
        typed(&mut history, 1, "\necho b\n", now + 1);
        let lines = history.entries.iter().filter(|it| it.kind == Kind::Line);
        let lines: Vec<&str> = lines.map(|it| it.text.as_str()).collect();
        assert_eq!(lines, ["echo b"]);
    }

    fn typed(history: &mut History, terminal: u64, text: &str, mut now: u64) -> u64 {
        for c in text.chars() {
            let mut buf = [0; 4];
            let bytes: &[u8] = match c {
                '\u{8}' => b"\x7f",
                '\n' => b"\r",
                c => c.encode_utf8(&mut buf).as_bytes(),
            };
            history.key(terminal, bytes, now);
            now += 100;
        }
        now
    }

    #[test]
    fn a_closed_terminal_is_forgotten_and_what_it_kept_stays() {
        let mut h = History::default();
        for terminal in 0..100 {
            typed(&mut h, terminal, "half a li", 1000);
            h.forget(terminal);
        }
        assert!(h.typing.is_empty(), "{}", h.typing.len());
        typed(&mut h, 1, "kept\n", 1000);
        h.forget(1);
        assert_eq!(h.search("", None, 10).len(), 1);
    }

    #[test]
    fn a_line_is_kept_as_it_was_edited_and_enter_on_nothing_keeps_nothing() {
        let mut h = History::default();
        typed(&mut h, 1, "ls -k\u{8}la\n\n", 1000);
        let lines: Vec<&str> = h
            .search("", None, 10)
            .iter()
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(lines, ["ls -la"]);
        assert_eq!(h.stats.backspaces, 1);
        // An arrow is nothing the line shows; Ctrl+U clears it.
        h.key(1, b"\x1b[A", 5000);
        typed(&mut h, 1, "oops", 5100);
        h.key(1, &[0x15], 6000);
        typed(&mut h, 1, "pwd\n", 6100);
        assert_eq!(h.search("", None, 1)[0].text, "pwd");
    }

    #[test]
    fn a_line_sent_with_its_enter_is_kept_as_a_line() {
        // As the iterm box sends a line: its text and Enter in one.
        let mut h = History::default();
        h.key(1, b"ls -la\r", 1000);
        h.key(1, b"one\rtwo\r", 2000);
        typed(&mut h, 1, "pwd\n", 3000);
        let lines: Vec<&str> = h
            .search("", None, 10)
            .iter()
            .map(|e| e.text.as_str())
            .collect();
        assert_eq!(lines, ["pwd", "two", "one", "ls -la"]);
    }

    #[test]
    fn the_shell_s_command_takes_the_place_of_the_line_typed_and_its_end_is_kept() {
        let mut h = History::default();
        let now = typed(&mut h, 1, "make\n", 1000);
        h.started(1, Some("make test"), now + 10, None);
        h.finished(1, None, Some(2), Some(1500), now + 1510, None);
        let all = h.search("", None, 10);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].kind, Kind::Command);
        assert_eq!(all[0].text, "make test");
        assert_eq!(all[0].status, Some(2));
        // Recalled with Up: no line typed, the command kept alone.
        h.key(1, b"\x1b[A", now + 5000);
        h.key(1, b"\r", now + 5100);
        h.started(1, Some("make test"), now + 5110, None);
        h.finished(1, None, Some(0), None, now + 5200, None);
        assert_eq!(
            h.search("make", Some(Kind::Command), 10).len(),
            1,
            "each text once"
        );
        let posted = h.take_posted();
        assert!(posted.iter().any(|e| e.status == Some(2)));
    }

    #[test]
    fn a_build_is_counted_followed_by_its_terminals_next_command_alone() {
        let mut h = History::default();
        let mut at = 1000;
        let mut ran = |h: &mut History, terminal: u64, line: &str, code: u32| {
            at += 100;
            h.finished(terminal, Some(line), Some(code), None, at, None);
        };
        ran(&mut h, 1, "cargo build", 0);
        ran(&mut h, 2, "ls", 0); // another terminal's: not next
        ran(&mut h, 1, "cargo test", 0);
        ran(&mut h, 1, "cargo build", 0);
        ran(&mut h, 1, "git status", 0);
        ran(&mut h, 1, "cargo build", 101); // failed: not counted
        ran(&mut h, 1, "cargo test", 0);
        ran(&mut h, 1, "cargo build", 0); // nothing next yet
        let tests = |line: &str| line.starts_with("cargo test");
        assert_eq!(h.followed("cargo build", tests), (3, 1));
        assert_eq!(h.followed("make", tests), (0, 0));
    }

    #[test]
    fn a_command_its_shell_names_at_its_end_is_the_line_typed_however_long_it_ran() {
        // bash: 133;C says nothing, 133;D the words, ten seconds on.
        let mut h = History::default();
        let now = typed(&mut h, 1, "sleep 10\n", 1000);
        h.started(1, None, now + 5, None);
        h.finished(
            1,
            Some("sleep 10"),
            Some(0),
            Some(10_000),
            now + 10_005,
            None,
        );
        let all = h.search("", None, 10);
        assert_eq!(all.len(), 1, "kept once: {all:?}");
        assert_eq!((all[0].kind, all[0].status), (Kind::Command, Some(0)));
        assert_eq!(h.stats.commands, 1);
        // A shell that says no words at all: the line stays a line.
        let now = typed(&mut h, 2, "ls\n", 20_000);
        h.started(2, None, now + 5, None);
        h.finished(2, None, Some(0), None, now + 50, None);
        assert_eq!(h.search("ls", None, 10)[0].kind, Kind::Line);
    }

    #[test]
    fn pastes_and_snippets_are_kept_whole_and_off_keeps_nothing() {
        let mut h = History::default();
        h.paste(1, "line one\nline two\n", 1000);
        h.snippet(Some(1), "error: x\n  at y", 2000);
        assert_eq!(h.search("two", Some(Kind::Paste), 5).len(), 1);
        assert_eq!(h.search("at y", Some(Kind::Snippet), 5).len(), 1);
        h.set_on(false);
        typed(&mut h, 1, "secret\n", 3000);
        h.paste(1, "more", 4000);
        assert_eq!(h.search("secret", None, 5), Vec::<&Entry>::new());
        assert_eq!(h.report()["kept"], 2);
    }

    #[test]
    fn a_paste_ended_by_cr_ends_the_line() {
        let mut h = History::default();
        h.paste(1, "echo one\recho two\r", 1000);
        typed(&mut h, 1, "echo four\n", 2000);
        assert_eq!(h.search("four", Some(Kind::Line), 1)[0].text, "echo four");
        let paste = &h.search("", Some(Kind::Paste), 1)[0].text;
        assert_eq!(paste, "echo one\necho two\n");
        // \r\n is one line end; what follows the last is being typed.
        h.paste(1, "a\r\nb\r\necho fi", 3000);
        typed(&mut h, 1, "ve\n", 4000);
        assert_eq!(h.search("", Some(Kind::Line), 1)[0].text, "echo five");
        assert_eq!(h.search("", Some(Kind::Paste), 1)[0].text, "a\nb\necho fi");
    }

    #[test]
    fn each_entry_keeps_the_cause_it_was_kept_or_changed_in() {
        let mut h = History::default();
        let (typing, command) = (Chain::deep(1), Chain::deep(2));
        let mut now = 1000;
        crate::script::causing(typing, || {
            for c in "make\r".bytes() {
                h.key(1, &[c], now);
                now += 10;
            }
        });
        assert_eq!(h.take_posted()[0].cause, Some(typing));
        // Its command's words and end: in the command's cause, not what
        // the terminal's is when it is told.
        h.started(1, Some("make all"), now, Some(command));
        assert_eq!(h.take_posted()[0].cause, Some(command));
        h.finished(1, None, Some(0), Some(5), now + 5, Some(command));
        assert_eq!(h.take_posted()[0].cause, Some(command));
        // A snippet: in the cause in effect as it is kept, with no
        // terminal to ask; none outside a script.
        let script = Chain::deep(3);
        crate::script::causing(script, || h.snippet(None, "kept", now + 10));
        h.snippet(Some(1), "mine", now + 20);
        let causes: Vec<Option<Chain>> = h.take_posted().iter().map(|e| e.cause).collect();
        assert_eq!(causes, [Some(script), None]);
    }

    #[test]
    fn typing_speed_leaves_pauses_out() {
        let mut h = History::default();
        // Ten characters a tenth of a second apart, a pause, ten more.
        let now = typed(&mut h, 1, "abcdefghij", 0);
        typed(&mut h, 1, "abcdefghij", now + 10_000);
        assert_eq!(h.stats.pauses, 1);
        // 20 chars = 4 words in 1.8 s of typing.
        assert_eq!(h.report()["wpm"], 133.3);
    }
}
