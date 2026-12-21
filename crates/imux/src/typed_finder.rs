//! `:input`: the input history found, as Telescope finds files. The
//! entries in a list, the newest first, a prompt under it, the one on
//! shown whole beside it (a multi-line paste or snippet, all its lines)
//! with when, where and how it ended; Enter pastes it into the focused
//! terminal, in INPUT, not run until Enter there.

use std::fmt::Write as _;

use i3tui_tiles::{Choice, ChooserSource, Outcome};

use crate::typed::{Entry, Kind};

/// The most rows shown.
const SHOWN: usize = 300;

/// An entry, with the pane it went to.
pub(crate) struct Found {
    pub(crate) entry: Entry,
    pub(crate) pane: Option<u32>,
}

/// The finder over the entries kept as it opened, the newest first.
pub(crate) struct Finder {
    found: Vec<Found>,
    /// Whether each entry is its text's newest of every kind: All lists
    /// each text once, the other tabs once each in their own kind.
    newest: Vec<bool>,
    tab: usize,
    last: Option<(String, Vec<usize>)>,
    now_ms: u64,
}

impl Finder {
    const TABS: [&str; 5] = ["All", "Commands", "Lines", "Pastes", "Snippets"];

    pub(crate) fn new(found: Vec<Found>, now_ms: u64) -> Self {
        let mut seen = std::collections::HashSet::new();
        let newest = found
            .iter()
            .map(|found| seen.insert(found.entry.text.clone()))
            .collect();
        Self {
            found,
            newest,
            tab: 0,
            last: None,
            now_ms,
        }
    }

    fn in_tab(&self, n: usize) -> bool {
        let kind = self.found[n].entry.kind;
        match self.tab {
            1 => kind == Kind::Command,
            2 => kind == Kind::Line,
            3 => kind == Kind::Paste,
            4 => kind == Kind::Snippet,
            _ => self.newest[n],
        }
    }

    /// The entries matching `text`, best first, the newest of equals.
    fn search(&self, text: &str) -> Vec<usize> {
        let query = i3tui_tiles::fuzzy::Query::new(text);
        let mut scored: Vec<(i64, usize)> = (0..self.found.len())
            .filter(|&n| self.in_tab(n))
            .filter_map(|n| {
                if text.trim().is_empty() {
                    return Some((0, n));
                }
                crate::find::score(&query, &self.found[n].entry.text).map(|score| (score, n))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(SHOWN).map(|(_, n)| n).collect()
    }

    fn ago(&self, at_ms: u64) -> String {
        let secs = self.now_ms.saturating_sub(at_ms) / 1000;
        match secs {
            0..60 => format!("{secs}s"),
            60..3600 => format!("{}m", secs / 60),
            3600..86_400 => format!("{}h", secs / 3600),
            _ => format!("{}d", secs / 86_400),
        }
    }
}

/// An entry's kind, as a word.
const fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Line => "line",
        Kind::Paste => "paste",
        Kind::Command => "command",
        Kind::Snippet => "snippet",
    }
}

impl ChooserSource for Finder {
    fn title(&self) -> String {
        "Input".to_owned()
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
                let Found { entry, pane } = &self.found[n];
                let lines = entry.text.lines().count();
                let mut label = entry.text.lines().next().unwrap_or_default().to_owned();
                if lines > 1 {
                    let _ = write!(label, "  ⏎ +{}", lines - 1);
                }
                let mut note = format!("{} · {}", kind_word(entry.kind), self.ago(entry.at_ms));
                if let Some(pane) = pane {
                    let _ = write!(note, " · {pane}");
                }
                if let Some(code) = entry.status.filter(|code| *code != 0) {
                    let _ = write!(note, " · ✗{code}");
                }
                Choice {
                    id: n.to_string(),
                    label,
                    note,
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
        Some((0..self.found.len()).filter(|&n| self.in_tab(n)).count())
    }

    fn preview_title(&self) -> String {
        "Preview".to_owned()
    }

    /// The entry whole, then when, where and how it ended.
    fn preview(&mut self, id: &str) -> Vec<String> {
        let Some(Found { entry, pane }) = id.parse::<usize>().ok().and_then(|n| self.found.get(n))
        else {
            return Vec::new();
        };
        let mut lines: Vec<String> = entry.text.lines().map(str::to_owned).collect();
        lines.push(String::new());
        lines.push(format!(
            "{} {}, {} ago",
            kind_word(entry.kind),
            entry.id,
            self.ago(entry.at_ms)
        ));
        if let Some(pane) = pane {
            lines.push(format!("in pane {pane}"));
        }
        match (entry.status, entry.took_ms) {
            (Some(0), Some(took)) => lines.push(format!("ran {took} ms")),
            (Some(code), Some(took)) => lines.push(format!("failed ({code}) after {took} ms")),
            (Some(0), None) => lines.push("ran".to_owned()),
            (Some(code), None) => lines.push(format!("failed ({code})")),
            _ => {}
        }
        lines.push("Enter pastes it into the focused terminal".to_owned());
        lines
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        ids.first()
            .and_then(|id| id.parse::<usize>().ok())
            .and_then(|n| self.found.get(n))
            .map_or(Outcome::Handled, |found| {
                Outcome::Host(format!("input paste {}", found.entry.id))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, kind: Kind, text: &str, status: Option<u32>) -> Found {
        Found {
            entry: Entry {
                cause: None,
                id,
                at_ms: 1000 * id,
                terminal: Some(1),
                kind,
                text: text.to_owned(),
                status,
                took_ms: None,
            },
            pane: Some(3),
        }
    }

    fn finder() -> Finder {
        // The newest first, as the history gives them.
        Finder::new(
            vec![
                entry(4, Kind::Snippet, "error: x\n  at y", None),
                entry(3, Kind::Command, "cargo test", Some(101)),
                entry(2, Kind::Paste, "docker run -it alpine", None),
                entry(1, Kind::Command, "cargo build", Some(0)),
            ],
            10_000,
        )
    }

    #[test]
    fn the_newest_first_found_fuzzily_by_tab() {
        let mut f = finder();
        let labels = |f: &mut Finder, text: &str| -> Vec<String> {
            f.rows(text).into_iter().map(|row| row.label).collect()
        };
        assert_eq!(labels(&mut f, "")[0], "error: x  ⏎ +1");
        assert_eq!(labels(&mut f, "cgo"), ["cargo test", "cargo build"]);
        f.set_tab(3);
        assert_eq!(labels(&mut f, ""), ["docker run -it alpine"]);
        assert_eq!(f.total(), Some(1));
        f.set_tab(1);
        let rows = f.rows("test");
        assert_eq!(rows[0].note, "command · 7s · 3 · ✗101");
    }

    #[test]
    fn all_lists_each_text_once_and_each_tab_its_own_kind() {
        let mut f = Finder::new(
            vec![
                entry(2, Kind::Command, "cargo build", Some(0)),
                entry(1, Kind::Paste, "cargo build", None),
            ],
            10_000,
        );
        assert_eq!(f.rows("").len(), 1, "All: once");
        f.set_tab(3);
        assert_eq!(f.rows("").len(), 1, "Pastes: the paste");
    }

    #[test]
    fn the_preview_shows_it_whole_and_enter_pastes_it() {
        let mut f = finder();
        let preview = f.preview("0");
        assert_eq!(&preview[..2], ["error: x", "  at y"]);
        assert!(preview.iter().any(|line| line == "in pane 3"));
        let preview = f.preview("1");
        assert!(
            preview.iter().any(|line| line == "failed (101)"),
            "{preview:?}"
        );
        assert!(matches!(
            f.pick(vec!["1".to_owned()]),
            Outcome::Host(line) if line == "input paste 3"
        ));
    }
}
