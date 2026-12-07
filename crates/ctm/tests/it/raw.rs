//! A component that takes every key as it is pressed (a terminal): it is
//! handed each key but `$mod`'s, pasted text, `pane <line>`, and its pane
//! closes once it has ended.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use ctm::{Chord, Component, Components, Config, Event, Manager, Outcome, PaneCtx, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::support::{press, screen, some, type_in};

/// What the raw panes were handed, shared with the test.
#[derive(Default)]
struct Seen {
    keys: Vec<String>,
    pasted: String,
    /// What the person pasted, told apart from what a command put in.
    by_person: String,
    lines: Vec<String>,
    ended: bool,
    mice: Vec<(u16, u16)>,
}

struct Raw(Rc<RefCell<Seen>>);

impl Component for Raw {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Raw")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn raw_keys(&self) -> bool {
        true
    }

    fn key(&mut self, chord: Chord, _: &mut PaneCtx<'_>) -> Outcome {
        self.0.borrow_mut().keys.push(chord.to_string());
        Outcome::Handled
    }

    fn paste(&mut self, text: &str, _pane: &mut ctm::PaneCtx<'_>) {
        self.0.borrow_mut().pasted.push_str(text);
    }

    fn person_pasted(&mut self, text: &str, pane: &mut ctm::PaneCtx<'_>) {
        self.0.borrow_mut().by_person.push_str(text);
        self.paste(text, pane);
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("zap <n>".to_owned(), "zaps n".to_owned()),
            ("split".to_owned(), "never run: ctm's split is".to_owned()),
        ]
    }

    fn run(&mut self, line: &str, _: &mut PaneCtx<'_>) -> Outcome {
        self.0.borrow_mut().lines.push(line.to_owned());
        Outcome::Handled
    }

    fn mouse(&mut self, mouse: ratatui::crossterm::event::MouseEvent) -> bool {
        self.0.borrow_mut().mice.push((mouse.column, mouse.row));
        true
    }

    fn ended(&self) -> bool {
        self.0.borrow().ended
    }
}

struct Parts(Rc<RefCell<Seen>>);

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

    fn menu_name(&self) -> String {
        "IMUX".to_owned()
    }

    fn menu(&self) -> Vec<(String, Vec<ctm::MenuEntry>)> {
        vec![(
            "Session".to_owned(),
            vec![ctm::MenuEntry {
                label: "Detach".to_owned(),
                key: String::new(),
                action: ":host detach".to_owned(),
            }],
        )]
    }

    fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
        Some(Box::new(Raw(Rc::clone(&self.0))))
    }
}

fn raw_manager() -> (Manager, Rc<RefCell<Seen>>) {
    let seen = Rc::new(RefCell::new(Seen::default()));
    let manager = Manager::new(Config::default(), Box::new(Parts(Rc::clone(&seen))));
    (manager, seen)
}

#[test]
fn command_types_nothing_into_it_and_input_hands_it_every_key_but_mod_s() {
    let (mut m, seen) = raw_manager();
    press(&mut m, "Return");
    // COMMAND: a key it does not bind is typed nowhere, and says why.
    press(&mut m, "q");
    assert!(seen.borrow().keys.is_empty(), "{:?}", seen.borrow().keys);
    assert!(
        m.message()
            .is_some_and(|said| said.contains("i types into the pane")),
        "{:?}",
        m.message()
    );
    // Esc in COMMAND: where Esc comes back to; nothing said, none typed.
    press(&mut m, "Escape");
    assert_eq!(m.message(), None, "Esc says no miss");
    assert!(seen.borrow().keys.is_empty(), "{:?}", seen.borrow().keys);
    // INPUT: ctm's own plain keys (`:`, Space, `?`, Esc) are the pane's.
    press(&mut m, "i colon space question Escape ctrl+c Up");
    assert_eq!(seen.borrow().keys.len(), 6, "{:?}", seen.borrow().keys);
    assert!(!m.overlay_open(), "no command line, leader or help opened");
    // A `$mod` key is ctm's still: back to COMMAND, a split and a pane.
    press(&mut m, "$mod+Escape s Return");
    assert_eq!(m.tree().panes().len(), 2);
    assert_eq!(seen.borrow().keys.len(), 6);
    // And from INPUT itself: $mod+j is COMMAND's j.
    press(&mut m, "i $mod+k");
    assert_eq!(seen.borrow().keys.len(), 6);
}

#[test]
fn pasted_text_and_pane_lines_reach_the_pane() {
    let (mut m, seen) = raw_manager();
    press(&mut m, "Return");
    // Pasting is typing: in INPUT only.
    m.update(Event::Paste("echo no".to_owned()));
    assert_eq!(seen.borrow().pasted, "");
    press(&mut m, "i");
    m.update(Event::Paste("echo hi".to_owned()));
    assert_eq!(seen.borrow().pasted, "echo hi");
    // Text a command puts in is pasted, but is not the person's.
    let focused = some(m.tree().focused(), "a pane has the focus");
    assert!(m.paste_into(focused, " && ls"));
    assert_eq!(seen.borrow().pasted, "echo hi && ls");
    assert_eq!(seen.borrow().by_person, "echo hi");
    let _ = some(m.command("pane scroll").ok(), "pane is a command");
    assert_eq!(seen.borrow().lines, ["scroll"]);
}

#[test]
fn an_ended_pane_is_reaped() {
    let (mut m, seen) = raw_manager();
    press(&mut m, "Return Return");
    assert_eq!(m.tree().panes().len(), 2);
    assert!(!m.reap());
    seen.borrow_mut().ended = true;
    assert!(m.reap());
    assert!(m.tree().panes().is_empty(), "both panes ended");
}

#[test]
fn the_bar_says_input_the_idle_command_line_is_hidden_and_the_mouse_is_the_pane_s() {
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let (mut m, seen) = raw_manager();
    // A key clears what opening said: nothing on the command line.
    press(&mut m, "Return i a");
    let drawn = screen(&mut m, 60, 12);
    let bar = drawn.lines().next().unwrap_or_default();
    assert!(
        bar.contains(" INPUT ") && bar.trim_end().ends_with("11 · pane 1"),
        "the mode on the bar, then where the focus is: {drawn}"
    );
    let last = drawn.lines().last().unwrap_or_default();
    assert!(!last.starts_with(':'), "no idle command line: {drawn}");
    let Some(inside) = m
        .shown(ratatui::layout::Rect::new(0, 0, 60, 12))
        .first()
        .map(|(_, area)| *area)
    else {
        panic!("a pane is shown");
    };
    let click = |modifiers| MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: inside.x + 5,
        row: inside.y + 3,
        modifiers,
    };
    m.update(Event::Mouse(click(KeyModifiers::NONE)));
    let mice = seen.borrow().mice.clone();
    assert_eq!(mice.len(), 1, "{mice:?}");
    // Shift keeps the mouse ctm's.
    m.update(Event::Mouse(click(KeyModifiers::SHIFT)));
    assert_eq!(seen.borrow().mice.len(), 1);
}

#[test]
fn the_host_s_menu_is_in_the_one_menu_beside_the_pane_s() {
    let (mut m, _) = raw_manager();
    press(&mut m, "Return");
    let bar = screen(&mut m, 90, 20);
    let first = bar.lines().next().unwrap_or_default();
    assert!(first.starts_with("IMUX "), "the host's name first: {bar}");
    let _ = some(
        m.command("menu workspace").ok(),
        "menu workspace is a command",
    );
    let shown = screen(&mut m, 90, 20);
    assert!(
        shown.contains("WORKSPACES") && shown.contains("SESSION"),
        "{shown}"
    );
    // Opened on WORKSPACES: its items show.
    assert!(shown.contains("Explorer"), "{shown}");
    press(&mut m, "Escape Escape Escape");
    let _ = some(m.command("menu").ok(), "menu is a command");
    let shown = screen(&mut m, 90, 20);
    assert!(
        shown.contains("PANE") && shown.contains("SESSION"),
        "{shown}"
    );
    assert!(!shown.contains("Explorer"), "opened on PANE: {shown}");
}

#[test]
fn the_keys_menu_shows_command_s_plain_keys_as_running_in_a_terminal_pane() {
    let (mut m, _) = raw_manager();
    press(&mut m, "Return");
    // COMMAND's `?` runs help in a terminal pane too: its program sees
    // keys only in INPUT.
    press(&mut m, "$mod+shift+m slash h e l p");
    let found = screen(&mut m, 120, 40);
    assert!(found.contains("KEYS › COMMAND › Tools"), "{found}");
    assert!(!found.contains("(dimmed)"), "{found}");
}

#[test]
fn the_command_line_runs_the_focused_pane_s_own_commands_after_ctm_s() {
    let (mut m, seen) = raw_manager();
    press(&mut m, "Return");
    assert!(m.command("zap 3").is_ok());
    assert_eq!(seen.borrow().lines, ["zap 3"]);
    // A name of ctm's is ctm's: the pane is split, not handed `split`.
    assert!(m.command("split v").is_ok());
    assert_eq!(seen.borrow().lines, ["zap 3"]);
    // One neither knows is refused.
    assert!(m.command("frobnicate").is_err());
    // Typed on the line, its argument and all: run as typed, never the
    // first fuzzy row in its place.
    press(&mut m, "colon z a p space 4 Return");
    assert_eq!(seen.borrow().lines, ["zap 3", "zap 4"], "{:?}", m.message());
    // A name ctm takes is never offered or run as the pane's.
    press(&mut m, "colon s p l i t Return");
    assert_eq!(seen.borrow().lines, ["zap 3", "zap 4"]);
}

#[test]
fn a_reload_leaves_the_mode_as_it_was_while_the_config_has_it() {
    let (mut m, _) = raw_manager();
    press(&mut m, "Return i");
    assert_eq!(m.mode(), "input");
    m.set_config(m.config().clone());
    assert_eq!(m.mode(), "input", "typing goes on");
    // A mode the new config has not: COMMAND.
    let read = Config::parse("mode \"mine\" {\nbindsym x nop\n}\n");
    let mine = crate::support::some(read.ok(), "the config reads");
    m.set_config(mine.clone());
    let _ = m.command("mode mine");
    assert_eq!(m.mode(), "mine");
    m.set_config(Config::default());
    assert_eq!(m.mode(), "default");
}

#[test]
fn an_ended_floating_pane_leaves_the_view_and_the_pool_together() {
    let (mut m, _seen) = raw_manager();
    press(&mut m, "Return Return");
    let float = some(m.tree().focused(), "a pane has the focus");
    let _ = m.command("floating toggle");
    assert!(m.tree().float(float).is_some(), "it floats");
    assert!(m.reap_these(vec![float]));
    assert!(m.tree().float(float).is_none(), "its float gone too");
    assert!(!m.all_panes().contains(&float));
    assert_ne!(m.tree().focused(), Some(float), "the focus not on it");
}

#[test]
fn tab_completes_a_pane_command_that_takes_more_to_its_name_never_its_usage() {
    let (mut m, seen) = raw_manager();
    press(&mut m, "Return colon z a Tab");
    type_in(&mut m, "5");
    press(&mut m, "Return");
    assert_eq!(seen.borrow().lines, ["zap 5"], "{:?}", m.message());
}
