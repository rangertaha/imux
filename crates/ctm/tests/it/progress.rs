//! A pane's progress on its top line: as much of the line as it has
//! got, in its state's colour, the title's letters as they are.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use ctm::{Component, Components, Manager, PaneView, Progress};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::support::press;

/// A pane whose progress the test sets; its command running 65s.
struct Going(Rc<Cell<Option<Progress>>>);

impl Component for Going {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Job")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn progress(&self) -> Option<Progress> {
        self.0.get()
    }

    fn running(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(65))
    }
}

struct Parts(Rc<Cell<Option<Progress>>>);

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
        Some(Box::new(Going(Rc::clone(&self.0))))
    }
}

/// The bar's cells underlined in `colour`, of an 80 by 12 screen: the
/// progress of a pane at the tiling's top, which has no top line.
fn on_the_bar(m: &mut Manager, colour: ratatui::style::Color) -> Vec<u16> {
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    (0..80)
        .filter(|x| {
            buf.cell((*x, 0)).is_some_and(|cell| {
                cell.underline_color == colour
                    && cell.modifier.contains(ratatui::style::Modifier::UNDERLINED)
            })
        })
        .collect()
}

/// The rows below the bar holding a top line's cells in `colour`.
fn on_a_top_line(m: &mut Manager, colour: ratatui::style::Color) -> usize {
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    (1..12)
        .filter(|y| {
            (0..80).any(|x| {
                buf.cell((x, *y)).is_some_and(|cell| {
                    // A solid bar: the line's cell filled in its colour.
                    // (the focus's heavy, `focus_lines`).
                    cell.fg == colour && cell.bg == colour && matches!(cell.symbol(), "─" | "━")
                })
            })
        })
        .count()
}

#[test]
fn a_pane_s_progress_fills_the_line_above_it_in_its_state_s_colour() {
    let going = Rc::new(Cell::new(None));
    let Ok(config) = crate::support::parse_i3("") else {
        panic!("the config reads");
    };
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(&going))));
    press(&mut m, "Return");
    let theme = *m.theme();
    assert_eq!(on_the_bar(&mut m, theme.ok), Vec::<u16>::new(), "none yet");
    // Half way, at the tiling's top: the bar's row over its first half.
    going.set(Some(Progress::Percent(50)));
    let half = on_the_bar(&mut m, theme.ok);
    assert_eq!(half, (0..40).collect::<Vec<u16>>());
    // Stopped by an error at 80%: the danger's colour, further along.
    going.set(Some(Progress::Error(80)));
    let failed = on_the_bar(&mut m, theme.danger);
    assert!(failed.contains(&63) && !failed.contains(&64), "{failed:?}");
    // A pane below it has a top line: its progress is on that.
    press(&mut m, "$mod+v Return");
    assert_eq!(on_a_top_line(&mut m, theme.danger), 1);
    // Done: the lines as they were.
    going.set(None);
    assert_eq!(on_the_bar(&mut m, theme.danger), Vec::<u16>::new());
    assert_eq!(on_a_top_line(&mut m, theme.danger), 0);
}

#[test]
fn how_long_the_focused_pane_s_command_has_run_is_on_the_bar_before_the_clock() {
    let going = Rc::new(Cell::new(None));
    let Ok(config) = crate::support::parse_i3("") else {
        panic!("the config reads");
    };
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(&going))));
    press(&mut m, "Return");
    let shown = crate::support::screen(&mut m, 80, 12);
    let bar = shown.lines().next().unwrap_or_default();
    // No mark, right before the clock (at the right end, with no clock).
    assert!(bar.contains(" 1m05s"), "{shown}");
    assert!(!shown.contains('⏱'), "{shown}");
    let title = shown.lines().nth(1).unwrap_or_default();
    assert!(!title.contains("1m05s"), "not on its title: {shown}");
}

/// Six jobs one above another on an 80 by 12 screen: too short for all.
fn six_jobs(config: &str, going: &Rc<Cell<Option<Progress>>>) -> Manager {
    let Ok(config) = crate::support::parse_i3(config) else {
        panic!("the config reads");
    };
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(going))));
    let _ = m.command("open");
    let _ = m.command("split vertical");
    for _ in 0..5 {
        let _ = m.command("open");
    }
    let _ = m.command("nop");
    assert_eq!(m.shown(Rect::new(0, 0, 80, 12)).len(), 6, "six panes");
    m
}

/// The rows of an 80 by 12 screen, drawn, and the buffer.
fn drawn(m: &mut Manager) -> (Vec<String>, Buffer) {
    let area = Rect::new(0, 0, 80, 12);
    let mut buf = Buffer::empty(area);
    let _ = m.render(area, &mut buf);
    let rows = (0..12)
        .map(|y| (0..80).map(|x| buf[(x, y)].symbol().to_owned()).collect())
        .collect();
    (rows, buf)
}

#[test]
fn panes_too_small_to_use_are_compact_and_the_focused_one_opens() {
    let going = Rc::new(Cell::new(None));
    let mut m = six_jobs("", &going);
    let (rows, _) = drawn(&mut m);
    let compact: Vec<&String> = rows
        .iter()
        .filter(|row| row.starts_with(" Job ") && row.contains("  Job"))
        .collect();
    // The five not focused a row each: name chip, then the strip (no
    // description: the program's title); the focused one open, lined.
    assert_eq!(compact.len(), 5, "{rows:#?}");
    assert!(
        rows.iter()
            .any(|row| row.contains('─') || row.contains('━')),
        "{rows:#?}"
    );
    // A description is what the strip says.
    let _ = m.command("describe building the docs");
    press(&mut m, "$mod+k");
    let (rows, _) = drawn(&mut m);
    assert!(
        rows.iter()
            .any(|row| row.starts_with(" Job ") && row.contains("building the docs")),
        "{rows:#?}"
    );
    // Off: every pane drawn whole, none compact.
    let _ = m.command("set compact off");
    let (rows, _) = drawn(&mut m);
    assert!(
        !rows.iter().any(|row| row.contains("building the docs")),
        "{rows:#?}"
    );
}

#[test]
fn a_compact_pane_s_strip_is_its_progress_bar() {
    let going = Rc::new(Cell::new(Some(Progress::Percent(50))));
    let mut m = six_jobs("", &going);
    let theme = *m.theme();
    let (rows, buf) = drawn(&mut m);
    let y = rows
        .iter()
        .position(|row| row.starts_with(" Job ") && row.contains("50%"))
        .unwrap_or_else(|| panic!("a compact row says 50%: {rows:#?}"));
    let y = u16::try_from(y).unwrap_or(0);
    let filled = (0..80).filter(|x| buf[(*x, y)].bg == theme.ok).count();
    // Its strip (the row less the chip) half filled.
    assert!(
        (30..=40).contains(&filled),
        "{filled} of {}",
        rows[usize::from(y)]
    );
}

#[test]
fn the_monitor_lists_every_pane_in_progress_and_a_click_reaches_one() {
    let going = Rc::new(Cell::new(None));
    let mut m = six_jobs("", &going);
    let _ = m.command("monitor");
    let (rows, _) = drawn(&mut m);
    assert!(rows[1].contains("Monitor · 0 in progress"), "{rows:#?}");
    assert!(rows[2].contains("nothing in progress"), "{rows:#?}");
    going.set(Some(Progress::Percent(25)));
    let (rows, _) = drawn(&mut m);
    assert!(rows[1].contains("Monitor · 6 in progress"), "{rows:#?}");
    assert!(
        rows[2].contains("1:Job 1") && rows[2].contains("25%"),
        "{rows:#?}"
    );
    // A click on the first row (the focus on the last pane) reaches it.
    let first = m.shown(Rect::new(0, 0, 80, 12))[0].0;
    assert_ne!(m.tree().focused(), Some(first));
    m.update(ctm::Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 79,
        row: 2,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(m.tree().focused(), Some(first), "reached");
    // Hidden again.
    let _ = m.command("monitor");
    let (rows, _) = drawn(&mut m);
    assert!(!rows.iter().any(|row| row.contains("Monitor")), "{rows:#?}");
}

#[test]
fn the_monitor_lists_the_host_s_tasks_under_the_panes() {
    let going = Rc::new(Cell::new(None));
    let mut m = six_jobs("", &going);
    let _ = m.command("monitor");
    let task = |chip: &str, text: &str, progress| ctm::Task {
        chip: chip.to_owned(),
        text: text.to_owned(),
        progress,
    };
    let tasks = vec![
        task("deploy", "copying (prod)", Progress::Percent(40)),
        task("fetch", "waiting", Progress::Busy),
    ];
    assert!(m.set_tasks(tasks.clone()), "changed");
    assert!(!m.set_tasks(tasks), "the same: no change");
    // No pane in progress: the tasks are the rows, none left out.
    let (rows, _) = drawn(&mut m);
    assert!(rows[1].contains("Monitor · 2 in progress"), "{rows:#?}");
    assert!(
        rows[2].contains("deploy") && rows[2].contains("copying (prod)") && rows[2].contains("40%"),
        "{rows:#?}"
    );
    assert!(
        rows[3].contains("fetch") && rows[3].contains("waiting"),
        "{rows:#?}"
    );
    // Panes in progress first, the tasks under them.
    going.set(Some(Progress::Percent(25)));
    let (rows, _) = drawn(&mut m);
    assert!(rows[1].contains("Monitor · 8 in progress"), "{rows:#?}");
    assert!(rows[2].contains("1:Job 1"), "{rows:#?}");
    assert!(rows[8].contains("deploy"), "{rows:#?}");
    assert!(m.set_tasks(Vec::new()));
    let (rows, _) = drawn(&mut m);
    assert!(rows[1].contains("Monitor · 6 in progress"), "{rows:#?}");
}

#[test]
fn panes_split_below_one_inside_another_are_each_shown_compact() {
    let going = Rc::new(Cell::new(None));
    let mut m = Manager::new(
        crate::support::i3_config(),
        Box::new(Parts(Rc::clone(&going))),
    );
    let _ = m.command("open");
    let _ = m.command("label j0");
    for n in 1..10 {
        let _ = m.command("split vertical");
        let _ = m.command("open");
        let _ = m.command(&format!("label j{n}"));
    }
    let _ = m.command("nop");
    let shown = m.shown(Rect::new(0, 0, 120, 34));
    let (rows, _) = {
        let area = Rect::new(0, 0, 120, 34);
        let mut buf = Buffer::empty(area);
        let _ = m.render(area, &mut buf);
        let rows: Vec<String> = (0..34)
            .map(|y| (0..120).map(|x| buf[(x, y)].symbol().to_owned()).collect())
            .collect();
        (rows, buf)
    };
    assert_eq!(shown.len(), 10, "{shown:?}\n{rows:#?}");
    for n in 0..10 {
        let name = format!("j{n}");
        assert!(
            rows.iter().any(|row| row.contains(&name)),
            "{name}: {rows:#?}"
        );
    }
}
