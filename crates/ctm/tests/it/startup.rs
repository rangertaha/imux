//! A pane's startup script (`startup`): kept with it, run each time it
//! loads (its session or a layout bringing it back), and carried by a
//! layout with its name and description, nothing learned from using it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use ctm::{Component, Components, Config, Manager, PaneView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::support::ok;

/// The scripts each pane was asked to run.
type Ran = Rc<RefCell<Vec<String>>>;

struct Shell(Ran);

impl Component for Shell {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("Shell")
    }

    fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}

    fn start(&mut self, script: &str) -> bool {
        self.0.borrow_mut().push(script.to_owned());
        true
    }
}

struct Parts(Ran);

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec!["shell".to_owned()]
    }

    fn default_name(&self) -> String {
        "shell".to_owned()
    }

    fn title(&self, _: &str) -> Option<String> {
        Some("Shell".to_owned())
    }

    fn create(&mut self, name: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
        (name == "shell").then(|| Box::new(Shell(Rc::clone(&self.0))) as Box<dyn Component>)
    }
}

fn manager(ran: &Ran) -> Manager {
    let Ok(config) = Config::parse("") else {
        panic!("the config reads");
    };
    Manager::new(config, Box::new(Parts(Rc::clone(ran))))
}

/// Two panes: `dev` with a startup script, `logs` without.
fn two_panes(ran: &Ran) -> Manager {
    let mut m = manager(ran);
    ok(m.command("open"), "open");
    ok(m.command("label dev"), "label");
    ok(m.command("describe the dev server"), "describe");
    ok(m.command("startup ~/bin/dev.sh"), "startup");
    ok(m.command("open"), "open");
    ok(m.command("label logs"), "label");
    m
}

#[test]
fn a_startup_script_is_kept_and_runs_when_its_session_loads() {
    let ran = Ran::default();
    let m = two_panes(&ran);
    // Set, it does not run: it runs when the pane loads.
    assert!(ran.borrow().is_empty());
    let state = m.state();
    let stored: Vec<Option<String>> = state
        .panes
        .values()
        .map(|pane| pane.startup.clone())
        .collect();
    assert!(
        stored.contains(&Some("~/bin/dev.sh".to_owned())),
        "{stored:?}"
    );
    let ran_again = Ran::default();
    let mut again = manager(&ran_again);
    ok(again.restore(state), "restored");
    assert_eq!(*ran_again.borrow(), vec!["~/bin/dev.sh".to_owned()]);
    // Taken away: nothing runs.
    let _ = again.command("focus left");
    ok(again.command("startup"), "startup cleared");
    let cleared = Ran::default();
    ok(manager(&cleared).restore(again.state()), "restored");
    assert!(cleared.borrow().is_empty(), "{:?}", cleared.borrow());
}

#[test]
fn a_layout_carries_names_descriptions_and_scripts_not_what_was_learned() {
    let ran = Ran::default();
    let m = two_panes(&ran);
    let layout = m.layout();
    let json = layout.to_json().unwrap_or_default();
    for said in ["\"dev\"", "the dev server", "~/bin/dev.sh", "\"logs\""] {
        assert!(json.contains(said), "{said} in {json}");
    }
    assert!(
        layout
            .panes
            .values()
            .all(|pane| pane.usage == ctm_core::usage::Usage::default()),
        "no usage"
    );
    // Read back beside what is open: its own workspace, the script run.
    let read = ok(ctm::State::from_json(&json), "the layout reads");
    let added = Ran::default();
    let mut other = manager(&added);
    ok(other.command("open"), "open");
    let made = ok(other.add_layout(&read), "added");
    assert_eq!(made, vec![2]);
    assert_eq!(*added.borrow(), vec!["~/bin/dev.sh".to_owned()]);
    let names: Vec<String> = other
        .tree()
        .panes()
        .into_iter()
        .map(|id| other.pane_name(id))
        .collect();
    assert!(
        names.contains(&"dev".to_owned()) && names.contains(&"logs".to_owned()),
        "{names:?}"
    );
}

#[test]
fn a_layout_pane_not_made_is_left_out_and_the_rest_run_their_scripts() {
    let ran = Ran::default();
    let m = two_panes(&ran);
    // `logs` names a component this host cannot make: left out, `dev`
    // beside it made, placed, and only then started.
    let json = m
        .layout()
        .to_json()
        .unwrap_or_default()
        .replacen("\"shell\"", "\"gone\"", 2)
        .replacen("\"gone\"", "\"shell\"", 1);
    let read = ok(ctm::State::from_json(&json), "the layout reads");
    let added = Ran::default();
    let mut other = manager(&added);
    ok(other.command("open"), "open");
    let made = ok(other.add_layout(&read), "added");
    assert_eq!(made, vec![2]);
    assert_eq!(*added.borrow(), vec!["~/bin/dev.sh".to_owned()]);
    assert_eq!(other.state().panes.len(), 2, "the pane open and dev");
}
