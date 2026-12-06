//! The finder: one fuzzy search over the session's panes, every line of
//! their output (scrollback and screen), and the shell's history.
//!
//! A pane picked takes the focus; a line of output floats its pane in
//! the middle of the screen, in copy mode on that line (`Escape` puts it
//! back); a line of history is typed into the focused terminal.

use std::path::PathBuf;

use ctm::{Choice, ChooserSource, Outcome};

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
    /// Where it is from, shown at the right.
    pub(crate) note: String,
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
        let query: Vec<char> = text.chars().collect();
        if text.trim().is_empty() {
            // Nothing typed: the panes, then the newest of the rest.
            let mut all: Vec<usize> = (0..self.entries.len())
                .filter(|&n| self.in_tab(n))
                .collect();
            all.sort_by_key(|&n| !matches!(self.entries[n].found, Found::Pane(_)));
            all.truncate(SHOWN);
            return all;
        }
        let mut scored: Vec<(i64, usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(n, _)| self.in_tab(*n))
            .filter_map(|(n, entry)| score(&query, &entry.text).map(|score| (score, n)))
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

/// How well `query` matches `text` as a fuzzy search does: each word
/// of it (split at spaces, in any order) its characters in order, each
/// anywhere after the last (smart case: any capital in the query matches
/// case). Each word is placed where it scores best, not where its letters
/// first appear: more for runs, for word starts, for an early start,
/// less for gaps; none when a word does not match.
pub(crate) fn score(query: &[char], text: &str) -> Option<i64> {
    let fold = !query.iter().any(|c| c.is_uppercase());
    let chars: Vec<char> = if fold {
        text.chars().flat_map(char::to_lowercase).collect()
    } else {
        text.chars().collect()
    };
    let query: String = if fold {
        query.iter().flat_map(|c| c.to_lowercase()).collect()
    } else {
        query.iter().collect()
    };
    let mut total = 0i64;
    let mut earliest = usize::MAX;
    let mut words = 0;
    for word in query.split_whitespace() {
        let word: Vec<char> = word.chars().collect();
        let (score, first) = best_alignment(&word, &chars)?;
        total += score;
        earliest = earliest.min(first);
        words += 1;
    }
    (words > 0).then(|| {
        total
            - i64::try_from(earliest.min(30)).unwrap_or(30)
            - i64::try_from(chars.len() / 40).unwrap_or(0)
    })
}

/// A matched character's worth, and what a run or a word start adds.
const HIT: i64 = 10;
const RUN: i64 = 15;
const WORD_START: i64 = 8;
/// A gap's cost, at most.
const GAP_MOST: i64 = 20;

/// The best placement of `word`'s characters, in order, in `text`: its
/// score and where it starts; none when they are not all there. Dynamic
/// programming over (query character, text position), after a quick
/// check that they are there at all.
fn best_alignment(word: &[char], text: &[char]) -> Option<(i64, usize)> {
    let mut at = 0;
    for c in text {
        if at < word.len() && *c == word[at] {
            at += 1;
        }
    }
    if at < word.len() {
        return None;
    }
    let start = |n: usize| n == 0 || !text[n - 1].is_alphanumeric();
    let none = i64::MIN / 4;
    // best[j]: the best score with the current query character at j, and
    // where that placement began.
    let mut best: Vec<(i64, usize)> = text
        .iter()
        .enumerate()
        .map(|(j, c)| {
            if *c == word[0] {
                (HIT + if start(j) { WORD_START } else { 0 }, j)
            } else {
                (none, j)
            }
        })
        .collect();
    for q in &word[1..] {
        let mut next = vec![(none, 0); text.len()];
        // The best placement at least GAP_MOST before j: its gap costs
        // GAP_MOST whatever its length.
        let mut far: (i64, usize) = (none, 0);
        for j in 1..text.len() {
            if let Some(k) = j.checked_sub(usize::try_from(GAP_MOST).unwrap_or(20))
                && best[k].0 > far.0
            {
                far = best[k];
            }
            if text[j] != *q {
                continue;
            }
            let mut here = (none, 0);
            if far.0 > none {
                here = (far.0 + HIT - GAP_MOST, far.1);
            }
            // The nearer ones: a run just before, a gap costing its length.
            let window = usize::try_from(GAP_MOST).unwrap_or(20).min(j);
            for (back, &(prev, began)) in best[j - window..j].iter().rev().enumerate() {
                if prev <= none {
                    continue;
                }
                let gap = back + 1;
                let worth = if gap == 1 {
                    prev + HIT + RUN
                } else {
                    prev + HIT - i64::try_from(gap).unwrap_or(GAP_MOST)
                };
                if worth > here.0 {
                    here = (worth, began);
                }
            }
            if here.0 > none && start(j) {
                here.0 += WORD_START;
            }
            next[j] = here;
        }
        best = next;
    }
    best.into_iter()
        .filter(|(score, _)| *score > none)
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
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
            let from = last.len().saturating_sub(PREVIEW * 2);
            last.drain(..from);
            last.insert(0, format!("▶ pane {pane}: {}", self.entries[n].text));
            return last;
        }
        // The neighbours of the same kind, in the order they were found.
        let around: Vec<usize> = (0..self.entries.len())
            .filter(|&m| same(&self.entries[m]))
            .collect();
        let at = around.iter().position(|&m| m == n).unwrap_or(0);
        let from = at.saturating_sub(PREVIEW);
        around[from..(at + PREVIEW + 1).min(around.len())]
            .iter()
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
        let line = match entry.found {
            Found::Pane(pane) => format!("reveal {pane}"),
            Found::Output(pane) => format!("reveal {pane} {}", entry.text),
            Found::History => format!("pane send {}", crate::shell::escape(&entry.text)),
        };
        if matches!(entry.found, Found::History) {
            return line
                .parse::<ctm::Command>()
                .map_or(Outcome::Handled, Outcome::Run);
        }
        Outcome::Host(line)
    }
}

/// A pane as the pane search lists it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PaneEntry {
    /// Its number.
    pub(crate) pane: u32,
    /// Its title.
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
    /// the title.
    fn label(&self) -> String {
        format!("{} › {}", self.workspace, self.title)
    }

    /// Everything a search looks through: the label, the program, the
    /// folder and the number.
    fn searched(&self) -> String {
        format!(
            "{} {} {} {}",
            self.label(),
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
        let query: Vec<char> = text.chars().collect();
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
            lines.push(format!("  ({} shows nothing yet)", pane.title));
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
fn history_files() -> Vec<PathBuf> {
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
/// `: 1700000000:0;cmd`, fish's `- cmd: cmd`, or the line itself.
fn command_of(line: &str) -> Option<&str> {
    let line = line.trim_end();
    if let Some(rest) = line.strip_prefix(": ")
        && let Some((_, command)) = rest.split_once(';')
    {
        return Some(command);
    }
    if let Some(command) = line.strip_prefix("- cmd: ") {
        return Some(command);
    }
    // fish's other lines (`  when: …`), and a timestamp bash wrote.
    if line.starts_with("  ") || line.starts_with('#') || line.trim().is_empty() {
        return None;
    }
    Some(line)
}

/// The shell's history, the newest first, each command once.
pub(crate) fn history() -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for file in history_files() {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
            .unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for line in lines.iter().rev().take(HISTORY) {
            let Some(command) = command_of(line) else {
                continue;
            };
            if seen.insert(command.to_owned()) {
                entries.push(Entry {
                    found: Found::History,
                    text: command.to_owned(),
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

    fn chars(text: &str) -> Vec<char> {
        text.chars().collect()
    }

    fn pane(pane: u32, title: &str, program: &str, screen: &[&str]) -> PaneEntry {
        PaneEntry {
            pane,
            title: title.to_owned(),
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
        assert!(score(&chars("push git"), "git push origin").is_some());
        assert!(score(&chars("push git"), "git pull origin").is_none());
        assert!(
            score(&chars("  "), "anything").is_none(),
            "no words: no match"
        );
    }

    #[test]
    fn runs_and_word_starts_score_higher() {
        let run = score(&chars("make"), "make test");
        let spread = score(&chars("make"), "my awful kettle exploded");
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
        let rows = finder.rows("cb");
        assert!(matches!(
            finder.pick(vec![rows[0].id.clone()]),
            Outcome::Run(_)
        ));
    }

    #[test]
    fn history_lines_read_from_each_shell() {
        assert_eq!(command_of(": 1700000000:0;ls -la"), Some("ls -la"));
        assert_eq!(command_of("- cmd: git push"), Some("git push"));
        assert_eq!(command_of("  when: 1700000000"), None);
        assert_eq!(command_of("make test"), Some("make test"));
        assert_eq!(command_of("#1700000000"), None);
    }

    #[test]
    fn a_preview_shows_a_line_among_its_neighbours_and_a_pane_by_its_last_lines() {
        let entry = |found: Found, text: &str| Entry {
            found,
            text: text.to_owned(),
            note: String::new(),
        };
        let mut entries = vec![entry(Found::Pane(2), "build")];
        for n in 0..30 {
            entries.push(entry(Found::Output(2), &format!("line {n}")));
        }
        entries.push(entry(Found::Output(3), "elsewhere"));
        let mut finder = Finder::new(entries);
        // Line 15 (entry 16): marked, ten either side, nothing of pane 3.
        let shown = finder.preview("16");
        assert_eq!(shown.len(), 21, "{shown:?}");
        assert_eq!(shown[10], "▶ line 15");
        assert!(shown.iter().all(|line| !line.contains("elsewhere")));
        // The pane: named first, then its last lines.
        let shown = finder.preview("0");
        assert_eq!(shown[0], "▶ pane 2: build");
        assert_eq!(shown.last().map(String::as_str), Some("  line 29"));
        assert_eq!(finder.preview("99"), Vec::<String>::new());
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
