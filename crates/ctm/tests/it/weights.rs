//! The tree weighed by failures: a pane weighs its component's failures
//! since it was last cleared, a container and a workspace the sum of
//! their panes'; `]e` and `[e` go to them, `Shift+c` clears one, and the
//! weights show on the workspaces' chips and the panes' titles.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ctm::{Component, Components, Manager, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::support::{press, screen};

/// Each pane's failures, in the order the panes opened.
type Counts = Rc<RefCell<Vec<Rc<Cell<u64>>>>>;

/// A pane whose failures the test sets; its matches are the same count
/// times ten, while it is watching.
struct Failing(Rc<Cell<u64>>, Option<String>);

impl Component for Failing {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Job")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn failures(&self) -> u64 {
        self.0.get()
    }

    fn matches(&self) -> u64 {
        if self.1.is_some() {
            self.0.get() * 10
        } else {
            0
        }
    }

    fn watch(&mut self, pattern: Option<&str>) {
        self.1 = pattern.map(str::to_owned);
    }
}

struct Parts(Counts);

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec!["job".to_owned()]
    }

    fn default_name(&self) -> String {
        "job".to_owned()
    }

    fn title(&self, _: &str) -> Option<String> {
        Some("Job".to_owned())
    }

    fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
        let count = Rc::new(Cell::new(0));
        self.0.borrow_mut().push(Rc::clone(&count));
        Some(Box::new(Failing(count, None)))
    }
}

/// Panes 1 and 2 on workspace 1, pane 3 on workspace 2; the focus back
/// on pane 1.
fn jobs(config: &str) -> (Manager, Counts) {
    let counts = Counts::default();
    // The lines alone: no mode's letter on them (`mode_chip off`).
    let Ok(config) = crate::support::parse_i3(&format!("mode_chip off\n{config}")) else {
        panic!("the test's config reads");
    };
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(&counts))));
    press(&mut m, "Return Return 2 1");
    assert!(m.command("focus left").is_ok());
    assert_eq!(counts.borrow().len(), 3, "three panes");
    (m, counts)
}

fn pane(m: &Manager, n: u32) -> ctm::PaneId {
    let Some(id) = m.all_panes().into_iter().find(|id| id.get() == n) else {
        panic!("pane {n}");
    };
    id
}

#[test]
fn a_container_and_a_workspace_weigh_the_sum_of_their_panes() {
    let (m, counts) = jobs("");
    counts.borrow()[0].set(2);
    counts.borrow()[1].set(1);
    counts.borrow()[2].set(3);
    assert_eq!(m.pane_errors(pane(&m, 1)), 2);
    let Some(root) = m.tree().workspace(1).map(|ws| ws.root) else {
        panic!("workspace 1");
    };
    assert_eq!(m.node_errors(root), 3, "panes 1 and 2");
    assert_eq!((m.workspace_errors(1), m.workspace_errors(2)), (3, 3));
    assert_eq!(m.workspace_errors(3), 0);
}

#[test]
fn bracket_e_goes_to_the_panes_with_errors_and_shift_c_clears_one() {
    let (mut m, counts) = jobs("");
    counts.borrow()[1].set(1);
    counts.borrow()[2].set(2);
    press(&mut m, "Space e n");
    assert_eq!(m.tree().focused(), Some(pane(&m, 2)));
    press(&mut m, "Space e n");
    assert_eq!(m.tree().focused(), Some(pane(&m, 3)), "on workspace 2");
    assert_eq!(m.tree().current(), 2);
    press(&mut m, "Space e p");
    assert_eq!(m.tree().focused(), Some(pane(&m, 2)), "and back");
    press(&mut m, "Space e c");
    assert_eq!(m.pane_errors(pane(&m, 2)), 0, "cleared");
    assert_eq!(m.workspace_errors(1), 0);
    assert!(
        m.message()
            .is_some_and(|said| said.contains("1 error cleared")),
        "{:?}",
        m.message()
    );
    // It fails again: weighed from where it was cleared.
    counts.borrow()[1].set(3);
    assert_eq!(m.pane_errors(pane(&m, 2)), 2);
}

#[test]
fn bracket_alone_still_focuses_the_next_after_another_key_or_the_wait() {
    // A config's `]` alone and `] e` (COMMAND binds neither now: the
    // leader's Space n ] and Space e n).
    let keys = "bindsym bracketright focus pane next\nbindsym bracketright e errors next\n";
    let (mut m, _) = jobs(&format!("timeoutlen 0\n{keys}"));
    // `]` then a key that is no sequence: `]`'s own, then the key's.
    press(&mut m, "bracketright");
    assert_eq!(m.tree().focused(), Some(pane(&m, 1)), "waiting");
    let _ = m.tick();
    assert_eq!(
        m.tree().focused(),
        Some(pane(&m, 2)),
        "focus next, past the wait"
    );
    let (mut m, _) = jobs(keys);
    press(&mut m, "bracketright l");
    assert_eq!(
        m.tree().focused(),
        Some(pane(&m, 2)),
        "focus next ran; l found nothing further right"
    );
}

#[test]
fn the_weights_show_on_the_workspace_chips_and_the_titles() {
    let (mut m, counts) = jobs("");
    counts.borrow()[1].set(2);
    counts.borrow()[2].set(1);
    let shown = screen(&mut m, 80, 12);
    let top = shown.lines().next().unwrap_or_default();
    assert!(top.contains(" 1✗2 ") && top.contains(" 2✗1"), "{top}");
    assert!(shown.contains("✗2"), "pane 2's title: {shown}");
}

#[test]
fn a_failing_pane_s_lines_take_its_weight_s_colour_up_to_the_workspace_s_edge() {
    // The 12 rows' tiling whole: no status line of the screen's own.
    let (mut m, counts) = jobs("statusbars off");
    // A pane right of pane 2: its right line is its own, apart from the
    // focused pane 1's outline (a pane at the screen's edge has none).
    press(&mut m, "$mod+l Return $mod+h $mod+h");
    counts.borrow()[1].set(4);
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    let hot = m.theme().weighed(4, 4);
    let lines = area
        .rows()
        .flat_map(Rect::columns)
        .filter(|at| {
            buf.cell(*at)
                .is_some_and(|cell| cell.fg == hot && "─│┐┘┌└┬┴├┤┼▁▔▏▕".contains(cell.symbol()))
        })
        .count();
    assert!(
        lines > 10,
        "pane 2's outline in the danger's colour: {lines} cells"
    );
    counts.borrow()[1].set(0);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    assert!(
        !area
            .rows()
            .flat_map(Rect::columns)
            .any(|at| buf.cell(at).is_some_and(|cell| cell.fg == hot)),
        "gone with its errors"
    );
}

#[test]
fn a_watch_marks_the_panes_whose_output_matches_until_they_are_seen() {
    let (mut m, counts) = jobs("");
    assert!(m.command("/ ERROR").is_ok(), "the command line's / watches");
    assert!(
        m.message().is_some_and(|said| said.contains("/ERROR/")),
        "{:?}",
        m.message()
    );
    counts.borrow()[2].set(1);
    assert_eq!(m.workspace_weight(2, ctm::Signal::Matches), 10);
    let shown = screen(&mut m, 80, 12);
    let top = shown.lines().next().unwrap_or_default();
    assert!(top.contains(" 2✗1◆10"), "{top}");
    // ]m goes there; looked at, its matches are seen.
    press(&mut m, "Space e m");
    assert_eq!(m.tree().focused(), Some(pane(&m, 3)));
    let _ = screen(&mut m, 80, 12);
    assert_eq!(m.workspace_weight(2, ctm::Signal::Matches), 0);
    assert_eq!(m.workspace_errors(2), 1, "errors stay until cleared");
    // `:/` alone: nothing watched.
    assert!(m.command("/").is_ok());
    counts.borrow()[0].set(5);
    assert_eq!(m.workspace_weight(1, ctm::Signal::Matches), 0);
}

#[test]
fn rank_keys_walk_the_panes_by_use_and_the_ranking_holds_while_walking() {
    let (mut m, _) = jobs("");
    // Pane 2 used most here, then pane 1.
    let _ = m.focus_pane(pane(&m, 2));
    let _ = m.command("nop");
    std::thread::sleep(std::time::Duration::from_millis(600));
    let _ = m.focus_pane(pane(&m, 1));
    let _ = m.command("nop");
    assert!(m.pane_usage(pane(&m, 2)) > m.pane_usage(pane(&m, 1)));
    assert_eq!(m.ranked(Some(1)).first(), Some(&pane(&m, 2)));
    // From pane 1, the more used is pane 2; less from there, round to 1:
    // The leader's Space n: navigate.
    press(&mut m, "Space n l");
    assert_eq!(m.tree().focused(), Some(pane(&m, 2)));
    assert!(
        m.message().is_some_and(|said| said.contains("#1 of 2")),
        "{:?}",
        m.message()
    );
    press(&mut m, "Space n h");
    assert_eq!(m.tree().focused(), Some(pane(&m, 1)));
    // The session's ranking takes in workspace 2.
    press(&mut m, "Space n j");
    assert_eq!(
        m.tree().focused(),
        Some(pane(&m, 3)),
        "least used, on workspace 2"
    );
    assert_eq!(m.tree().current(), 2);
    assert_eq!(m.mode(), "default");
    // Tab with nothing learned: the most used other pane.
    let report = m.usage_report();
    assert!(
        report["panes"]
            .as_array()
            .is_some_and(|panes| panes.len() == 3)
    );
    assert!(
        report["commands"].as_array().is_some_and(|c| !c.is_empty()),
        "commands counted"
    );
}
