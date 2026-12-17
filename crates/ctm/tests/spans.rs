//! What instrumentation's spans say: never a person's text. A file of its
//! own, as recording is one switch for the process.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use ctm::{
    Chord, Component, Components, Config, Event, Manager, Outcome, PaneCtx, PaneView, trace,
};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

/// A terminal: every key its own, and the lines a `pane` command hands it.
struct Raw(Rc<RefCell<Vec<String>>>);

impl Component for Raw {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Raw")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        self.0.borrow_mut().push(chord.to_string());
        Outcome::Handled
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![("send <text>".to_owned(), "types text".to_owned())]
    }

    fn run(&mut self, line: &str, _: &mut PaneCtx<'_>) -> Outcome {
        self.0.borrow_mut().push(line.to_owned());
        Outcome::Handled
    }
}

struct Parts(Rc<RefCell<Vec<String>>>);

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec!["raw".to_owned()]
    }

    fn default_name(&self) -> String {
        "raw".to_owned()
    }

    fn title(&self, _: &str) -> Option<String> {
        Some("Raw".to_owned())
    }

    fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
        Some(Box::new(Raw(Rc::clone(&self.0))))
    }
}

fn manager_with_terminal() -> (Manager, Rc<RefCell<Vec<String>>>) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let config = Config::parse("keys i3").unwrap_or_else(|err| panic!("{err}"));
    let mut m = Manager::new(config, Box::new(Parts(Rc::clone(&seen))));
    for code in [KeyCode::Enter, KeyCode::Char('i')] {
        m.update(Event::Key(KeyEvent::from(code)));
    }
    assert_eq!(m.mode(), "input");
    (m, seen)
}

/// Both checks in one test: recording is the process's, and a second
/// test turning it off would drop the first's spans.
#[test]
fn spans_carry_no_text_a_person_typed_or_sent() {
    let (mut m, seen) = manager_with_terminal();
    trace::set_on(true);

    // A key typed in INPUT (a `read -s` password's): handed on, not kept.
    for c in "hunter2".chars() {
        m.update(Event::Key(KeyEvent::from(KeyCode::Char(c))));
    }
    // A command's arguments: `pane send …`.
    m.command("pane send s3cr3t-text")
        .unwrap_or_else(|err| panic!("{err}"));

    let (spans, _) = trace::drain();
    trace::set_on(false);
    assert_eq!(
        seen.borrow().concat(),
        "hunter2send s3cr3t-text",
        "the keys reached the pane: {:?}",
        seen.borrow()
    );
    assert!(seen.borrow().iter().any(|line| line.contains("s3cr3t")));
    assert!(
        spans.iter().any(|s| s.node == "ctm.key"),
        "keys were recorded"
    );
    assert!(
        spans.iter().any(|s| s.node == "ctm.command"),
        "the command was recorded"
    );
    for span in &spans {
        let detail = span.detail.as_deref().unwrap_or("");
        assert!(
            !detail.contains("hunter") && !detail.contains("s3cr3t"),
            "{} says {detail:?}",
            span.node
        );
        if span.node == "ctm.key" {
            assert!(span.detail.is_none(), "a key's span says {detail:?}");
        }
    }
}
