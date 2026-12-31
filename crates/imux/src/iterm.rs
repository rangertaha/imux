//! The iterm: a terminal pane typed into from an input box at its foot,
//! what the shell writes above it in blocks, one a command.
//!
//! This module is the box: the line being typed, which may run over
//! several lines (`\` at a line's end, a quote or a bracket left open,
//! Shift+Enter or Ctrl+J), its history, its completions and the keys
//! that act on the output's blocks. The terminal it is a way of showing
//! (`term.rs`) draws it and sends what it makes to the shell.
//!
//! What the box does with a key is told back as a [`Did`]: the terminal
//! knows whether a command runs, the screen, and the shell.

use std::path::{Path, PathBuf};

use i3tui_tiles::{Chord, Key};

/// The kind of terminal pane an iterm is, as a pane saves it
/// (`"kind": "iterm"`), `open` names it (`open iterm`) and the config's
/// `default_pane` sets it.
pub(crate) const KIND: &str = "iterm";

/// The most rows the input box grows to; past them, its text scrolls
/// inside it.
pub(crate) const MOST_ROWS: u16 = 10;

/// How many of the pane's own commands the box keeps, for Up.
const KEPT_SENT: usize = 500;

/// What the box made of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Did {
    /// Nothing: the key is not the box's.
    Nothing,
    /// The box changed: drawn again.
    Edited,
    /// A line to run (Enter, its text whole): to the shell, or to the
    /// program running, which reads lines.
    Submit(String),
    /// imux's command line, with this typed in it already (`:` on an
    /// empty box, then a key).
    CommandLine(String),
    /// Tab with the box's own completions found none: the shell's
    /// editor is asked to complete the line.
    ShellComplete,
    /// The input history's finder (Ctrl+R): a pick is put in the box.
    Finder,
    /// These bytes to the program as they are (Ctrl+D on an empty box,
    /// Ctrl+C with nothing typed, Ctrl+Z while a command runs).
    Bytes(&'static [u8]),
    /// The output hidden up to now (Ctrl+L), as `clear` would.
    Clear,
    /// The output's blocks, the last one picked (Ctrl+Up).
    Blocks,
    /// The output a page back (`true`) or on.
    Page(bool),
}

/// Tab's completions of a word: the word's place in the line, the
/// completions, and the one in the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completing {
    /// Where the word completed begins, a byte offset into the line.
    pub(crate) from: usize,
    /// The completions, each the whole word.
    pub(crate) list: Vec<String>,
    /// The one in the line now.
    pub(crate) at: usize,
}

/// `text` pasted into the box as it may hold it: its line ends as `\n`,
/// tabs kept, every other control character (an escape, a Ctrl+C) dropped
/// as a terminal's paste drops them (`pasted`). The box sends its
/// line to the shell as typed, so a control kept here would reach the
/// shell's editor as a key.
fn box_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|&c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect()
}

/// The input box.
#[derive(Debug, Default)]
pub(crate) struct Iterm {
    /// What is typed: one line, or several, `\n` between them.
    pub(crate) line: i3tui_tiles::LineEdit,
    /// Up and Down through the commands run before.
    recall: i3tui_tiles::Recall,
    /// The commands this pane ran from the box, the oldest first.
    sent: Vec<String>,
    /// A `:` typed on an empty box: the next key says whether it is
    /// imux's command line (a letter), a `:` for the shell (`::`, `: `),
    /// or nothing (Escape, Backspace).
    pub(crate) colon: bool,
    /// Tab's completions, while Tab steps through them.
    pub(crate) completing: Option<Completing>,
    /// How many rows back the output is read (the wheel, Page Up).
    pub(crate) back: usize,
    /// The block picked, counted from the last (0: the last), while the
    /// blocks are walked (Ctrl+Up): keys act on it, not the box.
    pub(crate) block: Option<usize>,
}

impl Iterm {
    /// A box holding `text`.
    #[cfg(test)]
    pub(crate) fn holding(text: &str) -> Self {
        Self {
            line: i3tui_tiles::LineEdit::of(text),
            ..Self::default()
        }
    }

    /// The commands Up steps through, the oldest first: the session's
    /// (`others`, the oldest first), then this pane's own, so Up finds
    /// the pane's first; each line once, at its latest.
    pub(crate) fn history(&self, others: &[String]) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut list: Vec<String> = others
            .iter()
            .chain(self.sent.iter())
            .rev()
            .filter(|line| seen.insert(line.as_str()))
            .cloned()
            .collect();
        list.reverse();
        list
    }

    /// `text` pasted into the box, never run by itself.
    pub(crate) fn pasted(&mut self, text: &str) {
        self.line.insert(&box_text(text));
        self.colon = false;
        self.completing = None;
    }

    /// `line` was run from the box: kept for Up, the box emptied.
    pub(crate) fn ran(&mut self, line: &str) {
        if !line.trim().is_empty() {
            self.sent.retain(|sent| sent != line);
            self.sent.push(line.to_owned());
            if self.sent.len() > KEPT_SENT {
                self.sent.remove(0);
            }
        }
        self.line.clear();
        self.recall.reset();
        self.completing = None;
        self.back = 0;
    }

    /// A key, typed into the box. `running`: a command runs and reads its
    /// input a line at a time, so `:` and the history are not the box's
    /// and Enter always sends. `others`: the commands run outside this
    /// box, the oldest first, asked for only when Up or Down needs them;
    /// the box's own come after them.
    pub(crate) fn key(
        &mut self,
        chord: Chord,
        running: bool,
        others: impl FnOnce() -> Vec<String>,
    ) -> Did {
        if self.colon {
            return self.after_colon(chord);
        }
        // The completions offered are for the line as Tab left it: any
        // other key (but Escape, which closes them) leaves them behind.
        if !matches!(chord.key, Key::Tab | Key::Esc) {
            self.completing = None;
        }
        let empty = self.line.is_empty();
        match (chord.key, chord.ctrl, chord.alt, chord.shift) {
            (Key::Char(':'), false, false, _) if empty && !running => {
                self.colon = true;
                Did::Edited
            }
            (Key::Enter, false, false, true) | (Key::Char('j'), true, false, false) => {
                self.line.insert("\n");
                self.completing = None;
                Did::Edited
            }
            (Key::Enter, false, false, false) => {
                let text = self.line.text().to_owned();
                if !running && continues(&text) {
                    self.line.insert("\n");
                    return Did::Edited;
                }
                Did::Submit(text)
            }
            (Key::Esc, ..) if self.completing.is_some() => {
                self.completing = None;
                Did::Edited
            }
            (Key::Tab, false, false, back) if !running => self.tab(back),
            (Key::Char('c'), true, false, false) if !empty && !running => {
                self.line.clear();
                self.recall.reset();
                self.completing = None;
                Did::Edited
            }
            (Key::Char('c'), true, false, false) => Did::Bytes(b"\x03"),
            (Key::Char('d'), true, false, false) if empty => Did::Bytes(b"\x04"),
            (Key::Char('d'), true, false, false) => {
                self.line.key(Chord::plain(Key::Delete));
                Did::Edited
            }
            (Key::Char('z'), true, false, false) if running => Did::Bytes(b"\x1a"),
            (Key::Char('\\'), true, false, false) if running => Did::Bytes(b"\x1c"),
            (Key::Char('l'), true, false, false) => Did::Clear,
            (Key::Char('r'), true, false, false) if !running => Did::Finder,
            (Key::Up, true, false, false) if !running => Did::Blocks,
            (Key::PageUp, ..) => Did::Page(true),
            (Key::PageDown, ..) => Did::Page(false),
            (Key::Up | Key::Down, false, false, false) => {
                let up = chord.key == Key::Up;
                // Inside a text of several lines, a line up or down.
                if !self.recall.recalling() && move_line(&mut self.line, up) {
                    return Did::Edited;
                }
                if running {
                    return Did::Nothing;
                }
                let history = self.history(&others());
                self.recall.step(&mut self.line, up, &history);
                self.completing = None;
                Did::Edited
            }
            _ => {
                if self.line.key(chord) {
                    self.recall.reset();
                    self.completing = None;
                    Did::Edited
                } else {
                    Did::Nothing
                }
            }
        }
    }

    /// The key after a `:` on an empty box.
    fn after_colon(&mut self, chord: Chord) -> Did {
        self.colon = false;
        if chord.ctrl || chord.alt {
            return Did::Edited;
        }
        match chord.key {
            // `::` and `: `: the shell's (its `:` builtin, a word with a
            // colon), typed on as text.
            Key::Char(':') => {
                self.line.set(":");
                Did::Edited
            }
            Key::Space => {
                self.line.set(": ");
                Did::Edited
            }
            Key::Char(c) if chord.shift => Did::CommandLine(c.to_uppercase().to_string()),
            Key::Char(c) => Did::CommandLine(c.to_string()),
            Key::Tab | Key::Enter => Did::CommandLine(String::new()),
            _ => Did::Edited,
        }
    }

    /// Tab (`back`: Shift+Tab): the next completion of the word under the
    /// cursor, from the list found at the first Tab; none found, the
    /// shell's own.
    fn tab(&mut self, back: bool) -> Did {
        if let Some(mut completing) = self.completing.take() {
            let len = completing.list.len();
            completing.at = if back {
                (completing.at + len - 1) % len
            } else {
                (completing.at + 1) % len
            };
            self.put_word(completing.from, &completing.list[completing.at]);
            self.completing = Some(completing);
            return Did::Edited;
        }
        Did::ShellComplete
    }

    /// The completions found for the word under the cursor (`from`, its
    /// start): one put in; several, what they share put in and the list
    /// kept for Tab to step through.
    pub(crate) fn completed(&mut self, from: usize, list: Vec<String>) -> Did {
        match list.len() {
            0 => Did::ShellComplete,
            1 => {
                self.put_word(from, &list[0]);
                Did::Edited
            }
            _ => {
                let shared = common_prefix(&list);
                let typed = self.line.split().0.get(from..).unwrap_or_default();
                if shared.len() > typed.len() {
                    self.put_word(from, &shared);
                }
                // The first Tab after shows the list's first.
                self.completing = Some(Completing {
                    from,
                    at: list.len() - 1,
                    list,
                });
                Did::Edited
            }
        }
    }

    /// The word from `from` up to the cursor made `word`.
    fn put_word(&mut self, from: usize, word: &str) {
        let (before, after) = self.line.split();
        let Some(kept) = before.get(..from) else {
            return;
        };
        let text = format!("{kept}{word}{after}");
        // The cursor after the word, where it was typed.
        self.line = cursor_at(&text, from + word.len());
    }
}

/// Whether `text` goes on onto another line rather than running when
/// Enter is pressed, as a shell reads it: its last line ends in a `\`
/// that is not escaped, or a quote (`'`, `"`, `` ` ``) or a bracket
/// (`(`, `{`, `[`, `$(`) is left open.
pub(crate) fn continues(text: &str) -> bool {
    let mut quote: Option<char> = None;
    let mut depth: i32 = 0;
    let mut escaped = false;
    let mut comment = false;
    let mut before: Option<char> = None;
    for c in text.chars() {
        let prev = before.replace(c);
        if comment {
            // A comment runs to its line's end, nothing in it counted.
            comment = c != '\n';
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            // `'` ends single quotes, and `$'…'` (in which a `\` escapes).
            (Some('\'' | '$'), '\'') => quote = None,
            // Inside single quotes nothing is special, a `\` too.
            (Some('\''), _) => {}
            (_, '\\') => escaped = true,
            // Inside `$'…'` only its `'` ends it (a `$` in it is text).
            (Some('$'), _) => {}
            (Some(open), c) if c == open => quote = None,
            (None, '\'') if prev == Some('$') => quote = Some('$'),
            (None, '\'' | '"' | '`') => quote = Some(c),
            // `#` beginning a word: a comment, as the shell reads it.
            (None, '#') if prev.is_none_or(char::is_whitespace) => comment = true,
            (None, '(' | '{' | '[') => depth += 1,
            (None, ')' | '}' | ']') => depth -= 1,
            _ => {}
        }
    }
    // A `\` last, its newline the next line's.
    escaped || quote.is_some() || depth > 0
}

/// The line up or down (`up`) in a text of several lines, the cursor at
/// the same column or the line's end: false on the first line going up,
/// or the last going down.
pub(crate) fn move_line(line: &mut i3tui_tiles::LineEdit, up: bool) -> bool {
    let text = line.text();
    let at = line.cursor();
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let column = text[start..at].chars().count();
    let target = if up {
        if start == 0 {
            return false;
        }
        let end = start - 1;
        let from = text[..end].rfind('\n').map_or(0, |n| n + 1);
        (from, end)
    } else {
        let Some(end) = text[at..].find('\n').map(|n| at + n) else {
            return false;
        };
        let from = end + 1;
        let to = text[from..].find('\n').map_or(text.len(), |n| from + n);
        (from, to)
    };
    let (from, to) = target;
    let to = text[from..to]
        .char_indices()
        .nth(column)
        .map_or(to, |(n, _)| from + n);
    *line = cursor_at(text, to);
    true
}

/// A line holding `text`, the cursor at byte `at` (a character's
/// boundary): moved there as keys move it.
fn cursor_at(text: &str, at: usize) -> i3tui_tiles::LineEdit {
    let mut edit = i3tui_tiles::LineEdit::of(text);
    for _ in 0..text[at..].chars().count() {
        edit.key(Chord::plain(Key::Left));
    }
    edit
}

/// The word the cursor ends in the text before it (`before`): where it
/// begins, and the word. Words are split by spaces not escaped, and by
/// `;`, `|`, `&`, `(`, `<` and `>`, none of them in quotes.
pub(crate) fn word_at(before: &str) -> (usize, &str) {
    let mut from = 0;
    let mut escaped = false;
    let mut quote = None;
    for (at, c) in before.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' if quote != Some('\'') => escaped = true,
            '"' | '\'' if quote.is_none() => quote = Some(c),
            _ if quote.is_some() => quote = quote.filter(|open| *open != c),
            ' ' | '\t' | '\n' | ';' | '|' | '&' | '(' | '<' | '>' => from = at + c.len_utf8(),
            _ => {}
        }
    }
    (from, &before[from..])
}

/// Whether `word` has a quote in it that is not escaped.
fn quoted(word: &str) -> bool {
    let mut escaped = false;
    word.chars().any(|c| {
        let quote = !escaped && matches!(c, '"' | '\'' | '`');
        escaped = c == '\\' && !escaped;
        quote
    })
}

/// Whether the word beginning at `from` in `before` is a command's name:
/// the first of its line or after `;`, `|`, `&&`, `(`.
pub(crate) fn names_a_command(before: &str, from: usize) -> bool {
    let lead = before[..from].trim_end();
    lead.is_empty() || lead.ends_with([';', '|', '&', '(', '\n'])
}

/// What the word before the cursor completes to: a command's name from
/// the folders of `PATH` (the first word, without a `/`), else a path
/// from `cwd` (`~` the home folder), a folder's with a `/` after it.
/// Sorted, at most 200. None in quotes: the shell completes those.
pub(crate) fn completions(before: &str, cwd: Option<&Path>) -> (usize, Vec<String>) {
    let (from, word) = word_at(before);
    if quoted(word) {
        return (from, Vec::new());
    }
    let mut found = if names_a_command(before, from) && !word.contains('/') && !word.is_empty() {
        commands()
            .iter()
            .filter(|name| name.starts_with(word))
            .cloned()
            .collect()
    } else {
        paths(word, cwd)
    };
    found.sort();
    found.dedup();
    found.truncate(200);
    (from, found)
}

/// The commands in `PATH`'s folders, read once, at the first Tab that
/// asks: nothing is read while no one completes a command.
fn commands() -> &'static [String] {
    static COMMANDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    COMMANDS.get_or_init(|| {
        let mut names = Vec::new();
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str()
                    && executable(&entry.path())
                {
                    names.push(name.to_owned());
                }
            }
        }
        names.sort();
        names.dedup();
        names
    })
}

/// Whether `path` is a file that can be run.
fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The paths `word` completes to, from `cwd`: the entries of its folder
/// beginning with its last part, hidden ones only when that part begins
/// with a `.`; a folder's with a `/` after it. As typed: `~/` stays.
fn paths(word: &str, cwd: Option<&Path>) -> Vec<String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    paths_from(word, cwd, home.as_deref())
}

/// [`paths`] with `home` given, so a test needs no `HOME` of its own.
fn paths_from(word: &str, cwd: Option<&Path>, home: Option<&Path>) -> Vec<String> {
    let unescaped = word.replace("\\ ", " ");
    let (folder, part) = match unescaped.rfind('/') {
        Some(n) => (&unescaped[..=n], &unescaped[n + 1..]),
        None => ("", unescaped.as_str()),
    };
    let look: PathBuf = if let Some(rest) = folder.strip_prefix("~/") {
        match home {
            Some(home) => home.join(rest),
            None => return Vec::new(),
        }
    } else if folder.starts_with('/') {
        PathBuf::from(folder)
    } else {
        match cwd {
            Some(cwd) => cwd.join(folder),
            None => PathBuf::from(if folder.is_empty() { "." } else { folder }),
        }
    };
    let Ok(entries) = std::fs::read_dir(&look) else {
        return Vec::new();
    };
    // As typed again: a folder's spaces escaped, as an entry's are, or the
    // line would read it as two words. A leading `~/` stays bare, as the
    // shell only reads it as home unescaped.
    let typed_folder = match folder.strip_prefix("~/") {
        Some(rest) => format!("~/{}", shell_escaped(rest)),
        None => shell_escaped(folder),
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_owned();
            if !name.starts_with(part) || (name.starts_with('.') && !part.starts_with('.')) {
                return None;
            }
            let slash = if entry.path().is_dir() { "/" } else { "" };
            Some(format!("{typed_folder}{}{slash}", shell_escaped(&name)))
        })
        .collect()
}

/// `name` as the shell reads it back as one word: each character it
/// would take apart or act on (a space, a quote, `( ) & ; $ *` and the
/// rest) escaped with a `\`.
fn shell_escaped(name: &str) -> String {
    let mut typed = String::with_capacity(name.len());
    for c in name.chars() {
        if c.is_whitespace() || " '\"\\$`!*?[](){}<>|&;#~=".contains(c) {
            typed.push('\\');
        }
        typed.push(c);
    }
    typed
}

/// What every one of `words` begins with.
pub(crate) fn common_prefix(words: &[String]) -> String {
    let Some(first) = words.first() else {
        return String::new();
    };
    let mut end = first.len();
    for word in &words[1..] {
        end = first
            .char_indices()
            .zip(word.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map_or(0, |((n, a), _)| n + a.len_utf8())
            .min(end);
    }
    first[..end].to_owned()
}

/// A duration in milliseconds as the border says it: `850ms`, `4.2s`,
/// `3m05s`, `2h04m`.
pub(crate) fn took(ms: u64) -> String {
    match ms {
        0..1_000 => format!("{ms}ms"),
        1_000..60_000 => format!("{}.{}s", ms / 1_000, ms % 1_000 / 100),
        60_000..3_600_000 => format!("{}m{:02}s", ms / 60_000, ms / 1_000 % 60),
        _ => format!("{}h{:02}m", ms / 3_600_000, ms / 60_000 % 60),
    }
}

/// `path` as the border shows it: under the home folder, from `~`.
pub(crate) fn shown_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

/// The rows the box takes in a pane `height` rows high: its text's lines,
/// at most [`MOST_ROWS`] and a third of the pane, at least one.
pub(crate) fn box_rows(text: &str, height: u16) -> u16 {
    let lines = u16::try_from(text.split('\n').count()).unwrap_or(u16::MAX);
    lines.min(MOST_ROWS).min((height / 3).max(1)).max(1)
}

/// The lines of `line`'s text to show in `rows` rows of `width` cells,
/// the cursor's among them, and where the cursor is (row, column): each
/// line cut to the width, the cursor's line shifted to show the cursor.
pub(crate) fn box_lines(
    line: &i3tui_tiles::LineEdit,
    rows: u16,
    width: u16,
) -> (Vec<String>, (u16, u16)) {
    let text = line.text();
    let at = line.cursor();
    let lines: Vec<&str> = text.split('\n').collect();
    let on = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let rows = usize::from(rows.max(1));
    // The window of lines holding the cursor's, as low as it can be.
    let first = (on + 1).saturating_sub(rows);
    let width = usize::from(width);
    let mut shown = Vec::new();
    let mut cursor = (0, 0);
    for (n, text_line) in lines.iter().enumerate().skip(first).take(rows) {
        if n == on {
            // The cursor where it is in its line.
            let edit = cursor_at(text_line, at - start);
            let (visible, column) = i3tui_tiles::text::shown(&edit, width);
            cursor = (
                u16::try_from(n - first).unwrap_or(0),
                u16::try_from(column).unwrap_or(0),
            );
            shown.push(visible);
        } else {
            shown.push(cut(text_line, width));
        }
    }
    (shown, cursor)
}

/// `text` cut to `width` cells.
fn cut(text: &str, width: usize) -> String {
    let mut used = 0;
    let mut buf = [0; 4];
    text.chars()
        .take_while(|c| {
            used += usize::from(i3tui_text::cells::width(c.encode_utf8(&mut buf)).get());
            used <= width
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(key: Key) -> Chord {
        Chord::plain(key)
    }

    fn typed(box_: &mut Iterm, text: &str) {
        for c in text.chars() {
            box_.key(chord(Key::Char(c)), false, Vec::new);
        }
    }

    #[test]
    fn a_dollar_in_dollar_quotes_leaves_them_open() {
        assert!(!continues("$'($n) crates in ($env.PWD | path basename)'"));
        assert!(!continues("echo $'a $b'"));
        assert!(continues("echo $'a $b"));
    }

    #[test]
    fn a_line_goes_on_past_a_backslash_an_open_quote_or_bracket() {
        assert!(continues("echo a \\"));
        assert!(!continues("echo a \\\\"));
        assert!(continues("echo 'it"));
        assert!(!continues("echo 'it'"));
        assert!(continues("echo \"a $(date"));
        assert!(continues("for f in *; do {"));
        assert!(
            !continues("echo 'a \\' b"),
            "no escape inside single quotes"
        );
        assert!(!continues("ls"));
        assert!(continues("echo a \\\n b \\"));
        assert!(!continues("echo a \\\n b"));
        // A comment's quotes and brackets are no one's; a `#` inside a
        // word is no comment.
        assert!(!continues("echo hi # it's"));
        assert!(!continues("ls # (later"));
        assert!(continues("echo a#'b"));
        assert!(continues("# done\necho 'it"));
        // `$'…'`: its `\'` escaped.
        assert!(!continues("echo $'it\\'s'"));
    }

    #[test]
    fn enter_runs_a_whole_line_and_adds_one_to_an_unfinished_one() {
        let mut box_ = Iterm::default();
        typed(&mut box_, "echo a \\");
        assert_eq!(box_.key(chord(Key::Enter), false, Vec::new), Did::Edited);
        typed(&mut box_, "b");
        assert_eq!(
            box_.key(chord(Key::Enter), false, Vec::new),
            Did::Submit("echo a \\\nb".to_owned())
        );
        // A program reading lines gets the line, whatever it holds.
        let mut box_ = Iterm::holding("say 'it");
        assert_eq!(
            box_.key(chord(Key::Enter), true, Vec::new),
            Did::Submit("say 'it".to_owned())
        );
    }

    #[test]
    fn shift_enter_and_ctrl_j_always_add_a_line() {
        let mut box_ = Iterm::holding("ls");
        let shift = Chord {
            shift: true,
            ..chord(Key::Enter)
        };
        assert_eq!(box_.key(shift, false, Vec::new), Did::Edited);
        let ctrl_j = Chord {
            ctrl: true,
            ..chord(Key::Char('j'))
        };
        assert_eq!(box_.key(ctrl_j, false, Vec::new), Did::Edited);
        assert_eq!(box_.line.text(), "ls\n\n");
    }

    #[test]
    fn a_colon_on_an_empty_box_is_imux_unless_doubled_or_spaced() {
        let mut box_ = Iterm::default();
        assert_eq!(
            box_.key(chord(Key::Char(':')), false, Vec::new),
            Did::Edited
        );
        assert_eq!(
            box_.key(chord(Key::Char('s')), false, Vec::new),
            Did::CommandLine("s".to_owned())
        );
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Char(':')), false, Vec::new);
        box_.key(chord(Key::Char(':')), false, Vec::new);
        assert_eq!(box_.line.text(), ":", "`::` is a `:` for the shell");
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Char(':')), false, Vec::new);
        box_.key(chord(Key::Space), false, Vec::new);
        assert_eq!(box_.line.text(), ": ");
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Char(':')), false, Vec::new);
        let capital = Chord {
            shift: true,
            ..chord(Key::Char('w'))
        };
        assert_eq!(
            box_.key(capital, false, Vec::new),
            Did::CommandLine("W".to_owned())
        );
        // Mid-line, and while a program reads, a `:` is a `:`.
        let mut box_ = Iterm::holding("a");
        box_.key(chord(Key::Char(':')), false, Vec::new);
        assert_eq!(box_.line.text(), "a:");
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Char(':')), true, Vec::new);
        assert_eq!(box_.line.text(), ":");
        // Escape takes it back.
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Char(':')), false, Vec::new);
        assert_eq!(box_.key(chord(Key::Esc), false, Vec::new), Did::Edited);
        assert!(!box_.colon && box_.line.is_empty());
    }

    #[test]
    fn completions_offered_go_with_any_other_key_so_tab_never_puts_one_where_it_was() {
        // Offered at the second line's word, then the cursor moved up a
        // line: Tab must not put one at a place the first line lacks.
        let mut box_ = Iterm::holding("echo a\nls s");
        assert_eq!(
            box_.completed(10, vec!["src/".to_owned(), "setup.sh".to_owned()]),
            Did::Edited
        );
        box_.key(chord(Key::Up), false, Vec::new);
        assert!(box_.completing.is_none(), "gone with the key");
        assert_eq!(
            box_.key(chord(Key::Tab), false, Vec::new),
            Did::ShellComplete
        );
        assert_eq!(box_.line.text(), "echo a\nls s");
        // Tab steps through them still, and Escape closes them.
        let mut box_ = Iterm::holding("ls s");
        box_.completed(3, vec!["src/".to_owned(), "setup.sh".to_owned()]);
        box_.key(chord(Key::Tab), false, Vec::new);
        assert_eq!(box_.line.text(), "ls src/");
        box_.key(chord(Key::Esc), false, Vec::new);
        assert!(box_.completing.is_none());
    }

    #[test]
    fn up_finds_this_panes_commands_first_then_the_sessions_by_prefix() {
        let mut box_ = Iterm::default();
        box_.ran("cargo test");
        box_.ran("ls");
        let others = vec!["cargo build".to_owned(), "git status".to_owned()];
        let up = || chord(Key::Up);
        let history = box_.history(&others);
        box_.key(up(), false, || history.clone());
        assert_eq!(box_.line.text(), "ls");
        assert_eq!(
            history,
            ["cargo build", "git status", "cargo test", "ls"],
            "the pane's own last"
        );
        // Typed text: only what begins so, as fish's.
        let mut box_ = Iterm::holding("car");
        box_.key(up(), false, || history.clone());
        assert_eq!(box_.line.text(), "cargo test");
        box_.key(up(), false, || history.clone());
        assert_eq!(box_.line.text(), "cargo build");
    }

    #[test]
    fn up_and_down_move_between_lines_before_the_history() {
        let mut box_ = Iterm::holding("one\ntwo");
        let history = vec!["old".to_owned()];
        box_.key(chord(Key::Up), false, || history.clone());
        assert_eq!(box_.line.text(), "one\ntwo", "the line above first");
        assert_eq!(box_.line.split().0, "one");
        // Past the first line, the history: only what begins with the
        // text typed, as fish's, so a text of its own stays.
        box_.key(chord(Key::Up), false, || history.clone());
        assert_eq!(box_.line.text(), "one\ntwo");
        let mut box_ = Iterm::default();
        box_.key(chord(Key::Up), false, || history.clone());
        assert_eq!(box_.line.text(), "old");
    }

    #[test]
    fn ctrl_keys_go_to_the_program_as_a_terminal_sends_them() {
        let ctrl = |c| Chord {
            ctrl: true,
            ..chord(Key::Char(c))
        };
        let mut box_ = Iterm::holding("half typed");
        assert_eq!(box_.key(ctrl('c'), false, Vec::new), Did::Edited);
        assert!(box_.line.is_empty(), "Ctrl+C drops what is typed");
        assert_eq!(box_.key(ctrl('c'), false, Vec::new), Did::Bytes(b"\x03"));
        assert_eq!(box_.key(ctrl('d'), false, Vec::new), Did::Bytes(b"\x04"));
        assert_eq!(box_.key(ctrl('z'), true, Vec::new), Did::Bytes(b"\x1a"));
        let mut box_ = Iterm::holding("typed");
        assert_eq!(box_.key(ctrl('c'), true, Vec::new), Did::Bytes(b"\x03"));
    }

    #[test]
    fn tab_takes_one_completion_shares_several_then_steps() {
        let mut box_ = Iterm::holding("cat sr");
        assert_eq!(box_.completed(4, vec!["src/".to_owned()]), Did::Edited);
        assert_eq!(box_.line.text(), "cat src/");
        let mut box_ = Iterm::holding("git ch");
        let list = vec!["checkout".to_owned(), "cherry".to_owned()];
        box_.completed(4, list);
        assert_eq!(box_.line.text(), "git che", "what they share");
        box_.key(chord(Key::Tab), false, Vec::new);
        assert_eq!(box_.line.text(), "git checkout");
        box_.key(chord(Key::Tab), false, Vec::new);
        assert_eq!(box_.line.text(), "git cherry");
        let mut box_ = Iterm::holding("zzq");
        assert_eq!(box_.completed(0, Vec::new()), Did::ShellComplete);
    }

    #[test]
    fn words_split_as_a_shell_reads_them() {
        assert_eq!(word_at("ls -l src/ma"), (6, "src/ma"));
        assert_eq!(word_at("cat my\\ fi"), (4, "my\\ fi"));
        assert_eq!(word_at("a|gre"), (2, "gre"));
        assert_eq!(word_at("cat \"my fi"), (4, "\"my fi"));
        assert_eq!(word_at("cat 'a b' c"), (10, "c"));
        assert_eq!(word_at("cat \"it's\" c"), (11, "c"));
        assert!(names_a_command("a | gre", 4));
        assert!(names_a_command("gre", 0));
        assert!(!names_a_command("ls src", 3));
    }

    #[test]
    fn paths_complete_from_the_folder_folders_with_a_slash() {
        let dir = std::env::temp_dir().join(format!("imux-iterm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(dir.join("src")).is_ok());
        assert!(std::fs::write(dir.join("setup.sh"), "").is_ok());
        assert!(std::fs::write(dir.join(".secret"), "").is_ok());
        assert!(std::fs::write(dir.join("my file"), "").is_ok());
        let (from, mut found) = completions("cat s", Some(&dir));
        found.sort();
        assert_eq!(
            (from, found),
            (4, vec!["setup.sh".to_owned(), "src/".to_owned()])
        );
        assert_eq!(completions("cat .s", Some(&dir)).1, [".secret"]);
        assert_eq!(completions("cat m", Some(&dir)).1, ["my\\ file"]);
        // In quotes it is the shell's to complete, never the last word's.
        let none: Vec<String> = Vec::new();
        assert_eq!(completions("cat \"my s", Some(&dir)).1, none);
        // Inside a folder of a space: the folder as typed, escaped too.
        assert!(std::fs::create_dir_all(dir.join("my dir")).is_ok());
        assert!(std::fs::write(dir.join("my dir/one"), "").is_ok());
        assert_eq!(completions("ls my\\ dir/", Some(&dir)).1, ["my\\ dir/one"]);
        // Every character the shell would act on: escaped, one word.
        assert!(std::fs::write(dir.join("it's (1) & $x.txt"), "").is_ok());
        assert_eq!(
            completions("cat it", Some(&dir)).1,
            ["it\\'s\\ \\(1\\)\\ \\&\\ \\$x.txt"]
        );
        assert!(!continues(&format!(
            "cat {}",
            completions("cat it", Some(&dir)).1[0]
        )));
        // Under home: `~/` stays as typed, its folder's spaces escaped.
        assert_eq!(paths_from("~/sr", None, Some(&dir)), ["~/src/"]);
        assert_eq!(
            paths_from("~/my\\ dir/o", None, Some(&dir)),
            ["~/my\\ dir/one"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_box_grows_to_ten_rows_or_a_third_of_the_pane() {
        assert_eq!(box_rows("", 40), 1);
        assert_eq!(box_rows("a\nb\nc", 40), 3);
        assert_eq!(box_rows(&"a\n".repeat(30), 60), MOST_ROWS);
        assert_eq!(box_rows(&"a\n".repeat(30), 12), 4);
        assert_eq!(box_rows("a\nb", 2), 1);
    }

    #[test]
    fn the_box_shows_the_cursors_line_and_where_it_is() {
        let line = i3tui_tiles::LineEdit::of("one\ntwo\nthree");
        let (lines, cursor) = box_lines(&line, 2, 20);
        assert_eq!(lines, ["two", "three"]);
        assert_eq!(cursor, (1, 5));
    }

    #[test]
    fn durations_read_short() {
        assert_eq!(took(850), "850ms");
        assert_eq!(took(4_200), "4.2s");
        assert_eq!(took(185_000), "3m05s");
        assert_eq!(took(7_440_000), "2h04m");
    }
}
