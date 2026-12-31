//! The finder: one fuzzy search over the session's panes, every line of
//! their output (scrollback and screen), and the shell's history.
//!
//! A pane picked takes the focus; a line of output floats its pane in
//! the middle of the screen, in copy mode on that line (`Escape` puts it
//! back); a line of history is typed into the focused terminal.

use std::path::PathBuf;

use i3tui_tiles::{Choice, ChooserSource, Outcome};

/// The most rows the finder shows.
const SHOWN: usize = 200;
/// The most lines of history read from the end of each file.
const HISTORY: usize = 5000;

/// What a row of the finder is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Found {
    /// A pane, by number.
    Pane(u32),
    /// A line of a pane's output.
    Output(u32),
    /// A command from the shell's history.
    History,
}

/// One thing to find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    /// What it is.
    pub(crate) found: Found,
    /// The text searched and shown.
    pub(crate) text: String,
    /// Where it is from, shown at the right. A pane's holds the title its
    /// program set, searched too: found by its name or its title.
    pub(crate) note: String,
}

/// Between a pane's title and where it is, in its note.
const AT_PANE: &str = " · pane ";

/// A pane's note: the title its program set (none when it is the
/// pane's name), then its number and workspace.
pub(crate) fn pane_note(
    name: &str,
    title: &str,
    pane: u32,
    workspace: impl std::fmt::Display,
) -> String {
    let title = if title.is_empty() || title == name {
        String::new()
    } else {
        format!("{title}{AT_PANE}")
    };
    let at = if title.is_empty() { "pane " } else { "" };
    format!("{title}{at}{pane} · workspace {workspace}")
}

/// The title in a pane's note ([`pane_note`]): none, empty.
fn title_of(note: &str) -> &str {
    note.split_once(AT_PANE).map_or("", |(title, _)| title)
}

/// Lines a preview shows each side of the one found.
const PREVIEW: usize = 10;

/// The finder over `entries`, gathered as it opened.
pub(crate) struct Finder {
    entries: Vec<Entry>,
    /// The tab searched: all, panes, output, history.
    tab: usize,
    /// The last search and what it found, by index: asked again at each
    /// draw, answered from here.
    last: Option<(String, Vec<usize>)>,
}

impl Finder {
    pub(crate) fn new(entries: Vec<Entry>) -> Self {
        Self {
            entries,
            tab: 0,
            last: None,
        }
    }

    /// The finder's tabs, as search.nvim has them.
    const TABS: [&str; 4] = ["All", "Panes", "Output", "History"];

    /// Whether entry `n` is in the tab searched.
    fn in_tab(&self, n: usize) -> bool {
        matches!(
            (self.tab, &self.entries[n].found),
            (0, _) | (1, Found::Pane(_)) | (2, Found::Output(_)) | (3, Found::History)
        )
    }

    /// The indexes of the entries matching `text`, best first.
    fn search(&self, text: &str) -> Vec<usize> {
        let query = i3tui_tiles::fuzzy::Query::new(text);
        if query.is_empty() {
            // Nothing typed: the panes, then the newest of the rest.
            let mut all: Vec<usize> = (0..self.entries.len())
                .filter(|&n| self.in_tab(n))
                .collect();
            all.sort_by_key(|&n| !matches!(self.entries[n].found, Found::Pane(_)));
            all.truncate(SHOWN);
            return all;
        }
        // What is not wanted (`!word`) is in neither a pane's name nor
        // its title.
        let not: Vec<&str> = text
            .split_whitespace()
            .filter(|word| word.starts_with('!'))
            .collect();
        let without = (!text.contains('|')).then(|| i3tui_tiles::fuzzy::Query::new(&not.join(" ")));
        let mut scored: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(n, _)| self.in_tab(*n))
            .filter_map(|(n, entry)| {
                let by_title = matches!(entry.found, Found::Pane(_))
                    .then(|| title_of(&entry.note))
                    .filter(|title| !title.is_empty());
                if let Some(without) = &without
                    && ![Some(entry.text.as_str()), by_title]
                        .into_iter()
                        .flatten()
                        .all(|text| without.matches(text).is_some())
                {
                    return None;
                }
                let by_title = by_title.and_then(|title| score(&query, title));
                score(&query, &entry.text)
                    .max(by_title)
                    .map(|score| (score, n))
            })
            .collect();
        // Best first; of equals, panes then the newest line.
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0).then_with(|| {
                let pane = |n: usize| !matches!(self.entries[n].found, Found::Pane(_));
                pane(a.1).cmp(&pane(b.1)).then(a.1.cmp(&b.1))
            })
        });
        scored.into_iter().take(SHOWN).map(|(_, n)| n).collect()
    }
}

/// How well `query` matches `text`: i3tui's matcher, every finder's
/// ([`i3tui_tiles::fuzzy`]: fzf's terms, smart case); none when it does not.
pub(crate) fn score(query: &i3tui_tiles::fuzzy::Query, text: &str) -> Option<i64> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a score: whole, and far within i64"
    )]
    query.matches(text).map(|found| found.score as i64)
}

impl ChooserSource for Finder {
    fn title(&self) -> String {
        "Find: panes, output, history".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<Choice> {
        let found = match &self.last {
            Some((asked, found)) if asked == text => found.clone(),
            _ => {
                let found = self.search(text);
                self.last = Some((text.to_owned(), found.clone()));
                found
            }
        };
        found
            .into_iter()
            .map(|n| {
                let entry = &self.entries[n];
                Choice {
                    id: n.to_string(),
                    label: entry.text.clone(),
                    note: entry.note.clone(),
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip: String::new(),
                }
            })
            .collect()
    }

    fn tabs(&self) -> Vec<String> {
        Self::TABS.iter().map(|tab| (*tab).to_owned()).collect()
    }

    fn set_tab(&mut self, tab: usize) {
        self.tab = tab.min(Self::TABS.len() - 1);
        self.last = None;
    }

    fn total(&mut self) -> Option<usize> {
        Some((0..self.entries.len()).filter(|&n| self.in_tab(n)).count())
    }

    fn preview_title(&self) -> String {
        match self.tab {
            0 => "Preview".to_owned(),
            tab => format!("{} Preview", Self::TABS[tab]),
        }
    }

    /// The entry in its place: a line of output among the lines around it,
    /// a pane by its last lines, a command among those run around it.
    fn preview(&mut self, id: &str) -> Vec<String> {
        let Some(n) = id.parse::<usize>().ok().filter(|n| *n < self.entries.len()) else {
            return Vec::new();
        };
        let same = |entry: &Entry| match (&entry.found, &self.entries[n].found) {
            (Found::Output(a), Found::Output(b) | Found::Pane(b)) => a == b,
            (Found::History, Found::History) => true,
            _ => false,
        };
        if let Found::Pane(pane) = self.entries[n].found {
            let mut last: Vec<String> = self
                .entries
                .iter()
                .filter(|entry| matches!(entry.found, Found::Output(p) if p == pane))
                .map(|entry| format!("  {}", entry.text))
                .collect();
            // Its entries run newest first: the newest lines, read down
            // as the pane shows them, the last at the bottom.
            last.truncate(PREVIEW * 2);
            last.reverse();
            last.insert(0, format!("▶ pane {pane}: {}", self.entries[n].text));
            return last;
        }
        // The neighbours of the same kind; the entries run newest first,
        // so read back, top down, as they were written.
        let around: Vec<usize> = (0..self.entries.len())
            .filter(|&m| same(&self.entries[m]))
            .collect();
        let at = around.iter().position(|&m| m == n).unwrap_or(0);
        let from = at.saturating_sub(PREVIEW);
        around[from..(at + PREVIEW + 1).min(around.len())]
            .iter()
            .rev()
            .map(|&m| {
                let mark = if m == n { "▶ " } else { "  " };
                format!("{mark}{}", self.entries[m].text)
            })
            .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        let Some(entry) = ids
            .first()
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|n| self.entries.get(n))
        else {
            return Outcome::Handled;
        };
        Outcome::Host(match entry.found {
            Found::Pane(pane) => format!("reveal {pane}"),
            Found::Output(pane) => format!("reveal {pane} {}", entry.text),
            // Put back on the prompt as `:input` puts it: pasted, so a
            // line of a multi-line entry never runs before Enter.
            Found::History => format!(
                "input put {}",
                serde_json::Value::String(entry.text.clone())
            ),
        })
    }
}

/// A pane as the pane search lists it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaneEntry {
    /// Its number.
    pub(crate) pane: u32,
    /// What it is called on the screen: the name it was given, else what
    /// it holds and its number (`zsh 2`).
    pub(crate) name: String,
    /// The title its program set (a shell's `user@host:~/dir`): searched,
    /// never shown.
    pub(crate) title: String,
    /// The workspace it is on.
    pub(crate) workspace: u16,
    /// The program running in it now (the shell's child, else the shell).
    pub(crate) program: String,
    /// The folder it is in, `~` for home.
    pub(crate) dir: String,
    /// What its screen shows, line by line.
    pub(crate) screen: Vec<String>,
    /// How much it is used (frecency): the order with nothing typed, and
    /// of equal matches.
    pub(crate) used: f64,
}

impl PaneEntry {
    /// Its row's label, as Telescope's a file's path: the workspace and
    /// the name.
    fn label(&self) -> String {
        format!("{} › {}", self.workspace, self.name)
    }

    /// Everything a search looks through: the label, the program's
    /// title, the program, the folder and the number.
    fn searched(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.label(),
            self.title,
            self.program,
            self.dir,
            self.pane
        )
    }
}

/// The pane search (`/` in COMMAND): Telescope's `find_files` over the
/// session's panes, every pane on every workspace and view, the one
/// picked focused; its preview the pane's screen as it is.
pub(crate) struct PaneFinder {
    panes: Vec<PaneEntry>,
}

impl PaneFinder {
    pub(crate) fn new(panes: Vec<PaneEntry>) -> Self {
        Self { panes }
    }

    /// The indexes of the panes matching `text`, best first, of equals
    /// the most used; with nothing typed, all, the most used first.
    fn search(&self, text: &str) -> Vec<usize> {
        let used = |n: usize| self.panes[n].used;
        if text.trim().is_empty() {
            let mut all: Vec<usize> = (0..self.panes.len()).collect();
            all.sort_by(|a, b| used(*b).total_cmp(&used(*a)).then(a.cmp(b)));
            return all;
        }
        let query = i3tui_tiles::fuzzy::Query::new(text);
        let mut scored: Vec<(i64, usize)> = self
            .panes
            .iter()
            .enumerate()
            .filter_map(|(n, pane)| score(&query, &pane.searched()).map(|score| (score, n)))
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(used(b.1).total_cmp(&used(a.1)))
                .then(a.1.cmp(&b.1))
        });
        scored.into_iter().map(|(_, n)| n).collect()
    }

    fn of(&self, id: &str) -> Option<&PaneEntry> {
        self.panes.get(id.parse::<usize>().ok()?)
    }
}

impl ChooserSource for PaneFinder {
    fn title(&self) -> String {
        "Find Panes".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<Choice> {
        self.search(text)
            .into_iter()
            .map(|n| {
                let pane = &self.panes[n];
                Choice {
                    id: n.to_string(),
                    label: pane.label(),
                    note: format!("{} · {} · pane {}", pane.program, pane.dir, pane.pane),
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip: String::new(),
                }
            })
            .collect()
    }

    fn total(&mut self) -> Option<usize> {
        Some(self.panes.len())
    }

    fn preview_title(&self) -> String {
        "Pane Preview".to_owned()
    }

    /// The pane itself, as it draws.
    fn preview_pane(&mut self, id: &str) -> Option<u32> {
        self.of(id).map(|pane| pane.pane)
    }

    /// The pane's screen, its blank rows at the end left off: what shows
    /// where the pane itself cannot be drawn.
    fn preview(&mut self, id: &str) -> Vec<String> {
        let Some(pane) = self.of(id) else {
            return Vec::new();
        };
        let end = pane
            .screen
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map_or(0, |at| at + 1);
        let mut lines: Vec<String> = pane.screen[..end]
            .iter()
            .map(|line| format!("  {line}"))
            .collect();
        if lines.is_empty() {
            lines.push(format!("  ({} shows nothing yet)", pane.name));
        }
        lines
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        ids.first()
            .and_then(|id| self.of(id))
            .map_or(Outcome::Handled, |pane| {
                Outcome::Host(format!("reveal {}", pane.pane))
            })
    }
}

/// The shell history files there are: `$HISTFILE`, zsh's, bash's, fish's.
pub(crate) fn history_files() -> Vec<PathBuf> {
    let home = crate::paths::home();
    let mut files: Vec<PathBuf> = std::env::var_os("HISTFILE")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(home) = home {
        for name in [
            ".zsh_history",
            ".bash_history",
            ".histfile",
            ".local/share/fish/fish_history",
        ] {
            files.push(home.join(name));
        }
    }
    // PowerShell's, on Windows.
    if let Some(appdata) = imux_kernel::dirs::folder_var("APPDATA") {
        files.push(appdata.join("Microsoft/Windows/PowerShell/PSReadLine/ConsoleHost_history.txt"));
    }
    let mut seen = Vec::new();
    files.retain(|file| {
        let fresh = file.is_file() && !seen.contains(file);
        seen.push(file.clone());
        fresh
    });
    files
}

/// A line of a history file as the command it holds: zsh's extended
/// `: 1700000000:0;cmd`, or the line itself; of fish's, its `- cmd: cmd`
/// alone.
fn command_of(line: &str, fish: bool) -> Option<&str> {
    let line = line.trim_end();
    if fish {
        return line.strip_prefix("- cmd: ");
    }
    if let Some(rest) = line.strip_prefix(": ")
        && let Some((when, command)) = rest.split_once(';')
        && let Some((began, took)) = when.split_once(':')
        && [began, took]
            .iter()
            .all(|part| part.trim().parse::<u64>().is_ok())
    {
        return Some(command);
    }
    // When the next one ran, as bash writes it.
    let when = line
        .strip_prefix('#')
        .is_some_and(|when| !when.is_empty() && when.bytes().all(|b| b.is_ascii_digit()));
    (!when && !line.trim().is_empty()).then_some(line)
}

/// The commands history file `name` holds (`bytes`), the oldest first,
/// each whole: zsh's unmetafied (a byte it keeps as 0x83 and itself
/// xor 0x20, so UTF-8 reads true) and its lines that end in `\` joined
/// to the next, as zsh keeps a command of several lines; fish's `\n`
/// and `\\` read back.
fn commands_of(bytes: &[u8], name: &str) -> Vec<String> {
    let zsh = is_zsh(name, bytes);
    let fish = !zsh && name.contains("fish");
    let bytes = if zsh { unmetafy(bytes) } else { bytes.to_vec() };
    let text = String::from_utf8_lossy(&bytes);
    let mut commands = Vec::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        if let Some(mut command) = pending.take() {
            command.push('\n');
            command.push_str(line.trim_end());
            if line.ends_with('\\') {
                command.pop();
                pending = Some(command);
            } else {
                commands.push(command);
            }
            continue;
        }
        let Some(command) = command_of(line, fish) else {
            continue;
        };
        // One that ends in a `\` of its own has a space written after it.
        if zsh && line.ends_with('\\') {
            pending = Some(command[..command.len() - 1].to_owned());
        } else if fish {
            commands.push(fish_unescaped(command));
        } else {
            commands.push(command.to_owned());
        }
    }
    commands.extend(pending);
    commands
}

/// Whether history file `name` (its file name) is zsh's: by its name (zsh's
/// own, `.histfile` as zsh-newuser-install names it, `.zhistory`), or by
/// zsh's extended lines (`: 1700000000:0;ls`) where `$HISTFILE` names it
/// anything.
fn is_zsh(name: &str, bytes: &[u8]) -> bool {
    let named = ["zsh", "histfile", "zhistory"]
        .iter()
        .any(|word| name.contains(word));
    let extended = bytes.starts_with(b": ")
        && bytes
            .iter()
            .skip(2)
            .take_while(|b| **b != b';')
            .all(|b| b.is_ascii_digit() || *b == b':');
    named || extended
}

/// zsh's history bytes as they were typed: a byte it would read as one
/// of its own tokens is kept as 0x83 then that byte xor 0x20.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        if byte == 0x83 {
            if let Some(&next) = iter.next() {
                out.push(next ^ 0x20);
            }
        } else {
            out.push(byte);
        }
    }
    out
}

/// A fish history command as typed: `\n` a new line, `\\` a backslash.
fn fish_unescaped(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push(c);
                    out.push(other);
                }
                None => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A history file's own name, its dot let go: what tells its shell,
/// never its folders' names (a home named zshfan holds bash's history).
fn name_of(file: &std::path::Path) -> String {
    file.file_name()
        .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
        .unwrap_or_default()
}

/// The shell's history, the newest first, each command once.
pub(crate) fn history() -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in history_files() {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let name = name_of(&file);
        for command in commands_of(&bytes, &name).iter().rev().take(HISTORY) {
            if seen.insert(command.clone()) {
                entries.push(Entry {
                    found: Found::History,
                    text: command.clone(),
                    note: format!("history · {name}"),
                });
            }
        }
    }
    entries
}

/// The lines of pane `pane`'s output `text` (its scrollback and screen,
/// oldest first) as entries, the newest first, each line once.
pub(crate) fn output(pane: u32, title: &str, text: &str) -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .rev()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty() && seen.insert(*line))
        .map(|line| Entry {
            found: Found::Output(pane),
            text: line.to_owned(),
            note: format!("pane {pane} · {title}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(text: &str) -> i3tui_tiles::fuzzy::Query {
        i3tui_tiles::fuzzy::Query::new(text)
    }

    fn pane(pane: u32, name: &str, program: &str, screen: &[&str]) -> PaneEntry {
        PaneEntry {
            pane,
            name: name.to_owned(),
            title: format!("user@host:~/{name}"),
            workspace: 1,
            program: program.to_owned(),
            dir: "~/src".to_owned(),
            screen: screen.iter().map(|line| (*line).to_owned()).collect(),
            used: 0.0,
        }
    }

    #[test]
    fn the_pane_search_finds_by_title_program_and_folder() {
        let mut finder = PaneFinder::new(vec![
            pane(1, "zsh", "zsh", &["$ ls", "", ""]),
            pane(2, "logs", "tail", &[]),
        ]);
        assert_eq!(finder.rows("").len(), 2, "all, with nothing typed");
        assert_eq!(finder.total(), Some(2));
        let rows = finder.rows("tail");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "1 › logs");
        assert_eq!(finder.rows("src").len(), 2, "the folder is searched");
        assert_eq!(
            finder.preview("0"),
            ["  $ ls"],
            "blank rows at the end left off"
        );
        assert_eq!(finder.preview("1"), ["  (logs shows nothing yet)"]);
        assert!(
            matches!(finder.pick(vec!["1".to_owned()]), Outcome::Host(line) if line == "reveal 2")
        );
    }

    #[test]
    fn the_pane_search_finds_a_pane_by_the_name_it_was_given_and_shows_that_name() {
        let mut named = pane(1, "build logs", "zsh", &[]);
        named.title = "me@box:~/src".to_owned();
        let mut finder = PaneFinder::new(vec![named, pane(2, "zsh 2", "zsh", &[])]);
        let rows = finder.rows("build");
        assert_eq!(rows.len(), 1, "the name is searched");
        assert_eq!(rows[0].label, "1 › build logs", "and shown, not the title");
        assert_eq!(finder.rows("me@box").len(), 1, "the title is searched too");
    }

    #[test]
    fn the_most_used_pane_comes_first_and_wins_a_tie() {
        let mut used = pane(2, "zsh", "zsh", &[]);
        used.used = 5.0;
        let mut finder = PaneFinder::new(vec![pane(1, "zsh", "zsh", &[]), used]);
        let first = |rows: Vec<Choice>| rows.first().map(|row| row.note.clone());
        assert_eq!(
            first(finder.rows("")),
            Some("zsh · ~/src · pane 2".to_owned())
        );
        assert_eq!(
            first(finder.rows("zsh")),
            Some("zsh · ~/src · pane 2".to_owned())
        );
    }

    #[test]
    fn a_fuzzy_match_takes_the_letters_in_order() {
        assert!(score(&chars("gco"), "git checkout main").is_some());
        assert!(score(&chars("ogc"), "git checkout main").is_none());
        assert!(score(&chars("GIT"), "git status").is_none(), "smart case");
        assert!(score(&chars("git"), "GIT status").is_some());
    }

    #[test]
    fn the_best_placement_wins_not_the_first_letters_found() {
        let word = score(&chars("test"), "the latest test passed");
        let scattered = score(&chars("test"), "the east side tower");
        assert!(word > scattered, "{word:?} {scattered:?}");
    }

    #[test]
    fn each_word_of_the_query_matches_in_any_order() {
        let q = |text: &str| i3tui_tiles::fuzzy::Query::new(text);
        assert!(score(&q("push git"), "git push origin").is_some());
        assert!(score(&q("push git"), "git pull origin").is_none());
    }

    #[test]
    fn runs_and_word_starts_score_higher() {
        let q = i3tui_tiles::fuzzy::Query::new("make");
        let run = score(&q, "make test");
        let spread = score(&q, "my awful kettle exploded");
        assert!(run > spread);
    }

    #[test]
    fn the_finder_ranks_and_picks() {
        let mut finder = Finder::new(vec![
            Entry {
                found: Found::Output(2),
                text: "error: linking failed".to_owned(),
                note: String::new(),
            },
            Entry {
                found: Found::History,
                text: "cargo build".to_owned(),
                note: String::new(),
            },
            Entry {
                found: Found::Pane(1),
                text: "vim".to_owned(),
                note: String::new(),
            },
        ]);
        let rows = finder.rows("");
        assert_eq!(rows[0].label, "vim", "the panes first with nothing typed");
        let rows = finder.rows("err");
        assert_eq!(rows.len(), 1);
        assert!(matches!(
            finder.pick(vec![rows[0].id.clone()]),
            Outcome::Host(line) if line == "reveal 2 error: linking failed"
        ));
        // A pane found by the title its program set, as by its name.
        let mut named = Finder::new(vec![Entry {
            found: Found::Pane(3),
            text: "history".to_owned(),
            note: pane_note("history", "user@host:~/src", 3, 1),
        }]);
        assert_eq!(named.rows("hist")[0].label, "history");
        assert_eq!(named.rows("~/src")[0].label, "history");
        assert!(named.rows("workspace").is_empty(), "the title only");
        assert_eq!(pane_note("zsh 2", "zsh 2", 2, 1), "pane 2 · workspace 1");
        assert_eq!(
            pane_note("history", "user@host:~/src", 3, 1),
            "user@host:~/src · pane 3 · workspace 1"
        );
        assert!(finder.rows("~/src").is_empty(), "never a line by its note");
        // A shell's history put back as a paste, its text whole (a
        // multi-line entry never run line by line).
        let rows = finder.rows("cb");
        assert!(matches!(
            finder.pick(vec![rows[0].id.clone()]),
            Outcome::Host(line) if line == r#"input put "cargo build""#
        ));
    }

    #[test]
    fn history_lines_read_from_each_shell() {
        assert_eq!(command_of(": 1700000000:0;ls -la", false), Some("ls -la"));
        assert_eq!(command_of(":  1700000000:12;ls;pwd", false), Some("ls;pwd"));
        let kept = ": > app.log; ./run";
        assert_eq!(command_of(kept, false), Some(kept), "no time: a command");
        assert_eq!(command_of("- cmd: git push", true), Some("git push"));
        assert_eq!(command_of("  when: 1700000000", true), None);
        assert_eq!(command_of("make test", false), Some("make test"));
        assert_eq!(command_of("#1700000000", false), None);
        // A line of a command of several, a note: commands to bash.
        assert_eq!(command_of("  done", false), Some("  done"));
        assert_eq!(command_of("# later", false), Some("# later"));
    }

    #[test]
    fn a_history_file_gives_each_command_whole_and_as_typed() {
        // zsh keeps → (e2 86 92) with its last two bytes metafied, and a
        // command of three lines as three lines ending in `\`.
        let mut zsh = b": 1:0;echo \"fix \xe2\x83\xa6\x83\xb2 done\"\n".to_vec();
        zsh.extend_from_slice(b": 2:0;for i in 1 2\\\ndo echo $i\\\ndone\n: 3:0;ls\n");
        assert_eq!(
            commands_of(&zsh, "zsh_history"),
            [
                "echo \"fix \u{2192} done\"",
                "for i in 1 2\ndo echo $i\ndone",
                "ls"
            ]
        );
        let fish = b"- cmd: printf 'a\\nb' \\\\ x\n  when: 1\n- cmd: ls\n";
        assert_eq!(
            commands_of(fish, "fish_history"),
            ["printf 'a\nb' \\ x", "ls"]
        );
        assert_eq!(
            commands_of(b": 1:0;echo a\\\\ \n: 2:0;ls\n", "zsh_history"),
            ["echo a\\\\", "ls"]
        );
        // zsh's by its other names, or by its lines.
        assert_eq!(commands_of(b"a\\\nb\n", "histfile"), ["a\nb"]);
        assert_eq!(commands_of(b": 1:0;a\\\nb\n", "history"), ["a\nb"]);
        // bash's lines are as they are, wherever the file is.
        assert_eq!(
            commands_of(b"make \\\nls\n", "bash_history"),
            ["make \\", "ls"]
        );
        let name = name_of(std::path::Path::new("/home/zshfan/fish/.bash_history"));
        assert_eq!(name, "bash_history");
        assert_eq!(commands_of("у \\\nls\n".as_bytes(), &name), ["у \\", "ls"]);
    }

    #[test]
    fn a_preview_shows_a_line_among_its_neighbours_and_a_pane_by_its_last_lines() {
        let entry = |found: Found, text: &str| Entry {
            found,
            text: text.to_owned(),
            note: String::new(),
        };
        // As `output` makes them: the newest line first.
        let text = (0..30)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut entries = vec![entry(Found::Pane(2), "build")];
        entries.extend(output(2, "build", &text));
        entries.push(entry(Found::Output(3), "elsewhere"));
        let mut finder = Finder::new(entries);
        // Line 15 (entry 15): marked, ten either side, read down as it
        // was written, nothing of pane 3.
        let shown = finder.preview("15");
        assert_eq!(shown.len(), 21, "{shown:?}");
        assert_eq!(shown[10], "▶ line 15");
        assert_eq!(shown[9], "  line 14", "the line before above it");
        assert!(shown.iter().all(|line| !line.contains("elsewhere")));
        // The pane: named first, then its last lines, the last at the
        // bottom.
        let shown = finder.preview("0");
        assert_eq!(shown[0], "▶ pane 2: build");
        assert_eq!(shown[1], "  line 10");
        assert_eq!(shown.last().map(String::as_str), Some("  line 29"));
        assert_eq!(finder.preview("99"), Vec::<String>::new());
    }

    #[test]
    fn a_huge_line_among_many_is_found_and_shown_whole_in_bounded_time() {
        let huge = "ab".repeat(150_000);
        let mut entries: Vec<Entry> = (0..20_000)
            .map(|n| Entry {
                found: Found::Output(1),
                text: format!("line {n}: cargo build --release finished in {n}s"),
                note: String::new(),
            })
            .collect();
        entries.push(Entry {
            found: Found::History,
            text: huge.clone(),
            note: String::new(),
        });
        let mut finder = Finder::new(entries);
        let started = std::time::Instant::now();
        let rows = finder.rows("abababababababababab");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, huge, "shown whole");
        assert_eq!(finder.rows("cargo release fin").len(), SHOWN);
    }

    #[test]
    fn tabs_search_panes_output_or_history_alone() {
        let entry = |found: Found, text: &str| Entry {
            found,
            text: text.to_owned(),
            note: String::new(),
        };
        let mut finder = Finder::new(vec![
            entry(Found::Pane(1), "build"),
            entry(Found::Output(1), "build failed"),
            entry(Found::History, "make build"),
        ]);
        assert_eq!(finder.rows("build").len(), 3, "All");
        assert_eq!(finder.total(), Some(3));
        finder.set_tab(2);
        let rows = finder.rows("build");
        assert_eq!(
            rows.iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["build failed"]
        );
        assert_eq!(finder.total(), Some(1));
        assert_eq!(finder.preview_title(), "Output Preview");
        finder.set_tab(3);
        assert_eq!(finder.rows("")[0].label, "make build");
    }
}
