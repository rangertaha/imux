//! The list of panes and how each is: active (focused, shown, or written
//! to lately) or inactive, and its status (running a command, idle,
//! ringing, in copy mode). It is searched as the finder is; Enter goes to
//! a pane; Tab ticks several and Enter brings them here as a deck of
//! cards (the bring list brings even one).

use i3tui_tiles::{Choice, ChooserSource, Outcome};
use serde_json::Value;

/// Output within this long makes a pane active.
const LATELY_MS: u64 = 10_000;

/// A pane as the list shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    /// Its number.
    pub(crate) pane: u32,
    /// What it is called on the screen: the name it was given, else what
    /// it holds and its number (`zsh 2`).
    pub(crate) title: String,
    /// The workspace it is on: none for a pane in no view's tree.
    pub(crate) workspace: Option<u16>,
    /// It has the focus.
    pub(crate) focused: bool,
    /// It shows now.
    pub(crate) shown: bool,
    /// What its component reports ([`i3tui_tiles::Component::report`]).
    pub(crate) report: Option<Value>,
    /// The views that show it, by name: none, shown nowhere.
    pub(crate) views: Vec<String>,
}

impl Row {
    /// How long since it last wrote, in milliseconds.
    fn idle_ms(&self) -> Option<u64> {
        self.report.as_ref()?.get("idle_ms")?.as_u64()
    }

    /// Whether it is active: focused, shown, or written to lately.
    pub(crate) fn active(&self) -> bool {
        self.focused || self.shown || self.idle_ms().is_some_and(|ms| ms < LATELY_MS)
    }

    /// Its status, in words: `running make`, `idle`, `bell`, `copy mode`.
    pub(crate) fn status(&self) -> String {
        let Some(report) = &self.report else {
            return "a script's pane".to_owned();
        };
        let mut words = Vec::new();
        if report["exited"] == true {
            words.push("exited".to_owned());
        } else if let Some(running) = report["running"].as_str() {
            words.push(format!("running {running}"));
        } else {
            words.push("idle".to_owned());
        }
        if report["bell"] == true {
            words.push("bell".to_owned());
        }
        if report["copy_mode"] == true {
            words.push("copy mode".to_owned());
        }
        words.join(", ")
    }

    /// Where it is and how lately it wrote.
    fn note(&self) -> String {
        let place = if self.focused {
            "focused".to_owned()
        } else if self.shown {
            "shown".to_owned()
        } else if self.views.is_empty() {
            "shown nowhere".to_owned()
        } else {
            format!("in {}", self.views.join(", "))
        };
        let state = if self.active() { "active" } else { "inactive" };
        let wrote = self
            .idle_ms()
            .map(|ms| format!(" · wrote {} ago", ago(ms)))
            .unwrap_or_default();
        // A pane in no tree is on no workspace: it says only where it is.
        let workspace = self
            .workspace
            .map(|n| format!("ws {n} · "))
            .unwrap_or_default();
        format!("{state} · {workspace}{place}{wrote}")
    }

    /// A pane as `pane.list` (`Control::Panes`) tells of it.
    pub(crate) fn of_json(pane: &Value) -> Option<Self> {
        Some(Self {
            pane: u32::try_from(pane["pane"].as_u64()?).ok()?,
            // Its name; a session from before names had only titles.
            title: pane["name"]
                .as_str()
                .or_else(|| pane["title"].as_str())
                .unwrap_or_default()
                .to_owned(),
            workspace: pane["workspace"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok()),
            focused: pane["focused"] == true,
            shown: pane["shown"] == true,
            report: Some(pane["status"].clone()).filter(|report| !report.is_null()),
            views: pane["views"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|view| view.as_str().map(str::to_owned))
                .collect(),
        })
    }

    /// Its line as `imux panes` prints it: what `:panes` shows of it.
    pub(crate) fn line(&self) -> String {
        format!(
            "{}: {} [{}] {}",
            self.pane,
            self.title,
            self.status(),
            self.note()
        )
    }
}

/// `ms` in a few characters: `4s`, `12m`, `3h`.
fn ago(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The list of panes, to go to one or bring them here.
pub(crate) struct Panes {
    rows: Vec<Row>,
    /// Picking brings, even one.
    bring: bool,
}

impl Panes {
    /// The list over `rows`: the active first, then by number.
    pub(crate) fn new(mut rows: Vec<Row>, bring: bool) -> Self {
        rows.sort_by_key(|row| (!row.active(), row.pane));
        Self { rows, bring }
    }
}

impl ChooserSource for Panes {
    /// One list, gone to or brought from: one history and one ranking.
    fn key(&self) -> String {
        "Panes".to_owned()
    }

    fn title(&self) -> String {
        if self.bring {
            "Bring panes here as cards (Tab ticks)".to_owned()
        } else {
            "Panes: Enter goes · Tab ticks, Enter brings them here".to_owned()
        }
    }

    fn rows(&mut self, text: &str) -> Vec<Choice> {
        let query = i3tui_tiles::fuzzy::Query::new(text);
        let mut found: Vec<(i64, usize)> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(n, row)| {
                if text.trim().is_empty() {
                    return Some((0, n));
                }
                let text = format!("{} {} {} {}", row.pane, row.title, row.status(), row.note());
                crate::find::score(&query, &text).map(|score| (score, n))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        found
            .into_iter()
            .map(|(_, n)| {
                let row = &self.rows[n];
                Choice {
                    id: row.pane.to_string(),
                    label: format!("{:>3}  {} · {}", row.pane, row.title, row.status()),
                    note: row.note(),
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip: String::new(),
                }
            })
            .collect()
    }

    fn several(&self) -> bool {
        true
    }

    fn row_when_none_ticked(&self) -> bool {
        true
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        match ids.as_slice() {
            [] => Outcome::Handled,
            [one] if !self.bring => Outcome::Host(format!("reveal {one}")),
            many => Outcome::Host(format!("bring {}", many.join(" "))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pane: u32, focused: bool, idle_ms: u64, running: Option<&str>) -> Row {
        Row {
            pane,
            title: format!("pane {pane}"),
            workspace: Some(1),
            focused,
            shown: focused,
            views: vec!["me".to_owned()],
            report: Some(serde_json::json!({
                "idle_ms": idle_ms,
                "running": running,
                "bell": false,
                "exited": false,
                "copy_mode": false,
            })),
        }
    }

    #[test]
    fn the_active_come_first_with_their_status() {
        let mut list = Panes::new(
            vec![
                row(1, false, 600_000, None),
                row(2, false, 1_000, Some("make")),
                row(3, true, 900_000, None),
            ],
            false,
        );
        let rows = list.rows("");
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["2", "3", "1"]);
        assert!(rows[0].label.contains("running make"));
        assert!(rows[2].note.starts_with("inactive"));
        assert_eq!(list.rows("inactive")[0].id, "1", "the inactive one best");
    }

    #[test]
    fn one_picked_goes_several_are_brought() {
        let mut list = Panes::new(vec![row(1, true, 0, None)], false);
        assert!(matches!(list.pick(vec!["4".into()]), Outcome::Host(line) if line == "reveal 4"));
        assert!(matches!(
            list.pick(vec!["4".into(), "6".into()]),
            Outcome::Host(line) if line == "bring 4 6"
        ));
        let mut bring = Panes::new(Vec::new(), true);
        assert!(matches!(bring.pick(vec!["4".into()]), Outcome::Host(line) if line == "bring 4"));
    }

    #[test]
    fn imux_panes_prints_what_the_list_shows_a_hidden_pane_on_no_workspace() {
        let told = serde_json::json!({
            "pane": 3, "title": "make", "workspace": null, "focused": false,
            "shown": false, "views": [],
            "status": {"exited": true, "idle_ms": 120_000},
        });
        assert_eq!(
            Row::of_json(&told).map(|row| row.line()).as_deref(),
            Some("3: make [exited] inactive · shown nowhere · wrote 2m ago")
        );
    }
}
