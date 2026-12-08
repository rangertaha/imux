//! A pane's progress on its top line: as much of the line as it has
//! got, in its state's colour, the title's letters as they are.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use ctm::{Component, Components, Config, Manager, PaneView, Progress};
use ratatui::buffer::Buffer;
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
                    cell.fg == colour && cell.bg == colour && cell.symbol() == "─"
                })
            })
        })
        .count()
}

#[test]
fn a_pane_s_progress_fills_the_line_above_it_in_its_state_s_colour() {
    let going = Rc::new(Cell::new(None));
    let Ok(config) = Config::parse("") else {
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
    let Ok(config) = Config::parse("") else {
        panic!("the config reads");
    };
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(&going))));
    press(&mut m, "Return");
    let shown = crate::support::screen(&mut m, 80, 12);
    let bar = shown.lines().next().unwrap_or_default();
    // No mark, right before the clock (or the mode, with no clock).
    assert!(bar.contains(" 1m05s "), "{shown}");
    assert!(!shown.contains('⏱'), "{shown}");
    let title = shown.lines().nth(1).unwrap_or_default();
    assert!(!title.contains("1m05s"), "not on its title: {shown}");
}
