//! VISUAL over a pane's reading mode, as over a terminal's scrollback: a
//! pane in a mode not its first (and not taking text) is in VISUAL, its
//! keys first; the wheel or `scroll` takes it there from any mode and
//! back where it was from; out of VISUAL, the pane leaves its mode too.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use ctm::{
    Act, Bind, Chord, Component, Components, DEFAULT_MODE, INPUT_MODE, Keymaps, Manager, ModeMap,
    Outcome, PaneCtx, PaneView, VISUAL_MODE,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::support::press;

/// What the reader was handed, shared with the test.
#[derive(Default)]
struct Seen {
    typed: Vec<String>,
    acts: Vec<String>,
    scrolled: Vec<usize>,
    left: usize,
}

/// A terminal's like: it takes every key while it is not reading back,
/// and reads back in SCROLL, entered by the wheel or `pane scroll`.
struct Reader {
    seen: Rc<RefCell<Seen>>,
    reading: bool,
}

impl Component for Reader {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Reader")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn raw_keys(&self) -> bool {
        !self.reading
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        self.seen.borrow_mut().typed.push(chord.to_string());
        Outcome::Handled
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "reader".to_owned(),
            modes: vec![
                ModeMap::new("term", "TERM"),
                ModeMap::new("scroll", "SCROLL").binds([
                    Bind::act("j", "down", "a line on"),
                    Bind::act("y", "copy", "copy"),
                    Bind::act("q", "exit", "back up"),
                    Bind::act("Escape", "exit", "back up"),
                ]),
            ],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.seen.borrow_mut().acts.push(act.action.clone());
        if act.action == "exit" {
            self.reading = false;
            pane.set_mode("term");
        }
        Outcome::Handled
    }

    fn scroll(&mut self, _down: bool, lines: usize, pane: &mut PaneCtx<'_>) -> Outcome {
        self.seen.borrow_mut().scrolled.push(lines);
        self.reading = true;
        pane.set_mode("scroll");
        Outcome::Handled
    }

    fn run(&mut self, line: &str, pane: &mut PaneCtx<'_>) -> Outcome {
        if line == "scroll" {
            self.reading = true;
            pane.set_mode("scroll");
        }
        Outcome::Handled
    }

    fn focus_lost(&mut self) {
        self.reading = false;
        self.seen.borrow_mut().left += 1;
    }
}

struct Parts(Rc<RefCell<Seen>>);

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec!["reader".to_owned()]
    }

    fn default_name(&self) -> String {
        "reader".to_owned()
    }

    fn title(&self, _: &str) -> Option<String> {
        Some("Reader".to_owned())
    }

    fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
        Some(Box::new(Reader {
            seen: Rc::clone(&self.0),
            reading: false,
        }))
    }
}

fn reader() -> (Manager, Rc<RefCell<Seen>>) {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let Ok(config) =
        crate::support::parse_i3("mode \"visual\" {\n    bindsym Return pane scroll\n}\n")
    else {
        panic!("the test's config reads");
    };
    let mut manager = Manager::new(config, Box::new(Parts(Rc::clone(&seen))));
    press(&mut manager, "Return");
    (manager, seen)
}

#[test]
fn enter_goes_into_the_reading_mode_its_keys_first_and_escape_back_up_to_visual() {
    let (mut m, seen) = reader();
    press(&mut m, "v Return");
    assert_eq!(
        (m.mode(), m.chip().as_str()),
        (VISUAL_MODE, "VISUAL › SCROLL")
    );
    // j is the pane's here, not VISUAL's sibling; y its copy, not a yank.
    press(&mut m, "j y");
    assert_eq!(seen.borrow().acts, ["down", "copy"]);
    assert!(seen.borrow().typed.is_empty(), "nothing typed");
    press(&mut m, "Escape");
    assert_eq!((m.mode(), m.chip().as_str()), (VISUAL_MODE, "VISUAL"));
    press(&mut m, "Escape");
    assert_eq!(m.mode(), DEFAULT_MODE);
}

#[test]
fn scrolling_from_visual_goes_into_the_pane_s_history() {
    let (mut m, seen) = reader();
    press(&mut m, "v Ctrl+u");
    assert_eq!(
        seen.borrow().scrolled.len(),
        1,
        "scrolled, as the wheel does"
    );
    assert_eq!(m.chip(), "VISUAL › SCROLL");
    press(&mut m, "q");
    assert_eq!(m.chip(), "VISUAL", "back up to the tree");
}

#[test]
fn a_pane_going_into_its_reading_mode_on_its_own_is_in_visual_and_back_after() {
    let (mut m, _) = reader();
    // From INPUT, as the wheel or `pane scroll` takes a terminal there.
    press(&mut m, "i");
    assert!(m.command("pane scroll").is_ok());
    assert_eq!(m.mode(), VISUAL_MODE);
    press(&mut m, "Escape");
    assert_eq!(m.mode(), INPUT_MODE, "back where it was from");
}

#[test]
fn leaving_visual_takes_the_pane_out_of_its_reading_mode() {
    let (mut m, seen) = reader();
    press(&mut m, "v Return");
    // i is no key of SCROLL's: VISUAL's, into INPUT, the pane out of it.
    press(&mut m, "i");
    assert_eq!((m.mode(), m.chip().as_str()), (INPUT_MODE, "INPUT"));
    assert_eq!(seen.borrow().left, 1, "told, as when the focus leaves");
    press(&mut m, "k");
    assert_eq!(seen.borrow().typed, ["k"], "typed: it reads back no more");
}
