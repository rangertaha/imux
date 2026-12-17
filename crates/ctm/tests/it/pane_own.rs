//! Keys and commands registered for panes: for a kind of pane in the
//! config (`pane "table" { bindsym ...; command ... }`), and for one pane
//! while it runs (`bind`, `unbind`, `define`). A pane's own key comes
//! before COMMAND's; its commands are `:name` while it has the focus.

use crate::support::{manager_with, plain_manager, press, type_in};

#[test]
fn a_kind_of_pane_s_keys_and_commands_come_from_the_config() {
    let mut m = manager_with(
        "pane \"table\" {\n    bindsym x split v; open\n    bindsym $mod+g split h; open\n    command two split h; open\n}\n",
    );
    press(&mut m, "Return");
    // x is COMMAND's kill-ish key elsewhere; in a table, its own.
    press(&mut m, "x");
    assert_eq!(m.tree().panes().len(), 2, "x opened one below");
    // A $mod key from INPUT too.
    press(&mut m, "i $mod+g");
    assert_eq!(m.tree().panes().len(), 3);
    // :two, the table's own command.
    press(&mut m, "$mod+Escape colon");
    type_in(&mut m, "two");
    press(&mut m, "Return");
    assert_eq!(m.tree().panes().len(), 4);
}

#[test]
fn one_pane_s_own_keys_and_commands_are_bound_while_it_runs() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    assert!(m.command("bind ctrl+g split v; open").is_ok());
    assert_eq!(m.message(), Some("Ctrl+g runs split v; open in this pane"));
    press(&mut m, "ctrl+g");
    assert_eq!(m.tree().panes().len(), 2);
    // The new pane has none of its own.
    press(&mut m, "ctrl+g");
    assert_eq!(m.tree().panes().len(), 2, "not this pane's");
    assert!(m.command("define wide split h; open").is_ok());
    press(&mut m, "colon");
    type_in(&mut m, "wide");
    press(&mut m, "Return");
    assert_eq!(m.tree().panes().len(), 3);
    // Run as a program runs a line (`imux cmd`, the API): read as the
    // command line reads it, the pane's own first.
    assert!(m.command("define wider split h; open").is_ok());
    assert!(m.command("wider").is_ok(), "the pane's own, by any way");
    assert_eq!(m.tree().panes().len(), 4);
    // unbind lets a key go; one never bound is said.
    assert!(m.command("unbind ctrl+g").is_ok());
    assert_eq!(m.message(), Some("Ctrl+g is no key of this pane's own"));
}

#[test]
fn bind_and_define_read_back_as_written() {
    for text in [
        "bind Ctrl+g split v; open",
        "define gs pane send git status",
        "unbind Ctrl+g",
    ] {
        let Ok(command) = text.parse::<ctm::Command>() else {
            panic!("{text} reads");
        };
        assert_eq!(command.to_string(), text);
    }
    assert!(
        "bind Ctrl+g".parse::<ctm::Command>().is_err(),
        "a key needs a command"
    );
    assert!("define".parse::<ctm::Command>().is_err());
}

#[test]
fn a_pane_s_own_command_runs_by_every_way_to_the_pane() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    let Some(first) = m.tree().focused() else {
        panic!("a pane has the focus");
    };
    assert!(m.command("define wide split h; open").is_ok());
    // As `imux pane`, the API's pane.run and the pane's box run a line:
    // its own commands first, as the command line reads them.
    assert_eq!(m.pane_run(first, "wide"), Ok(()));
    assert_eq!(m.tree().panes().len(), 2);
    // One that runs where the focus is runs for the focused pane only.
    assert!(m.pane_run(first, "wide").is_err(), "the focus moved on");
    assert_eq!(m.tree().panes().len(), 2);
    // A command wrapping the component's own of its name is the
    // component's, never itself again.
    assert!(m.focus_pane(first));
    assert!(m.command("define echo pane echo").is_ok());
    assert_eq!(
        m.pane_run(first, "echo")
            .map_err(|why| why.starts_with("no command echo")),
        Err(true)
    );
    // Wrapped in a chain, too: the rest runs once, then the component's.
    assert!(m.command("define echo host hello; pane echo").is_ok());
    let _ = m.pane_run(first, "echo");
    let effects = m.command("nop").unwrap_or_default();
    let hellos = effects
        .iter()
        .filter(|effect| matches!(effect, ctm::Effect::Host(said) if said == "hello"))
        .count();
    assert_eq!(hellos, 1, "{effects:?}");
    // A `pane LINE` in one is the component's, as on the command line:
    // the pane's own `b` runs by neither way.
    assert!(m.command("define b host B").is_ok());
    assert!(m.command("define a pane b").is_ok());
    let ran = m.pane_run(first, "a");
    let by_call = m.command("nop").unwrap_or_default();
    let by_line = m.command("a").unwrap_or_default();
    let host_b = |effects: &[ctm::Effect]| {
        effects
            .iter()
            .any(|effect| matches!(effect, ctm::Effect::Host(said) if said == "B"))
    };
    assert!(ran.is_err(), "the component has no b");
    assert!(!host_b(&by_call), "{by_call:?}");
    assert!(!host_b(&by_line), "{by_line:?}");
}

#[test]
fn a_pane_s_keys_and_commands_are_read_as_its_kind_s_block_reads_them() {
    let mut m = manager_with("pane \"table\" {\n    bindsym f split v; open\n}\n");
    press(&mut m, "Return");
    // Alt as `$mod`, as the config reads it: the key that arrives.
    assert!(m.command("bind Alt+g split h; open").is_ok());
    press(&mut m, "$mod+g");
    assert_eq!(m.tree().panes().len(), 2, "Alt+g bound as $mod+g");
    let _ = m.command("focus left");
    // A key no terminal sends, refused as the config refuses it.
    let _ = m.command("bind Shift+comma split v");
    assert!(
        m.message()
            .is_some_and(|said| said.contains("no terminal sends")),
        "{:?}",
        m.message()
    );
    // Its kind's key let go here as its own is.
    assert!(m.command("unbind f").is_ok());
    assert_eq!(m.message(), Some("f let go"));
    press(&mut m, "f");
    assert_eq!(m.tree().panes().len(), 2, "f no longer opens one here");
    // A name of ctm's is the pane's own here: looked up first, as every
    // way to the pane looks it up.
    let before = m.tree().panes().len();
    assert!(m.command("define kill split h; open").is_ok());
    assert!(m.command("kill").is_ok());
    assert_eq!(
        m.tree().panes().len(),
        before + 1,
        "the pane's kill, not ctm's"
    );
    assert!(crate::support::parse_i3("pane \"table\" {\n    command kill split h\n}\n").is_ok());
}

#[test]
fn a_call_s_pane_line_is_done_and_told_with_the_call() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    let Some(first) = m.tree().focused() else {
        panic!("a pane has the focus");
    };
    assert!(m.command("define rn host renamed").is_ok());
    // What it leaves for the host comes back with it, not with the next.
    let (effects, ran) = m.pane_line(first, "rn");
    assert_eq!(ran, Ok(()));
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, ctm::Effect::Host(said) if said == "renamed")),
        "{effects:?}"
    );
    // Nothing said before it is its answer.
    assert!(m.command("define other host x").is_ok());
    let _ = m.pane_line(first, "rn");
    assert_ne!(m.message(), Some("defined other"));
    // The quitting words read as the pane's box reads them.
    let (_, quit) = m.pane_line(first, "q");
    assert_eq!(quit, Ok(()));
    assert!(m.tree().panes().is_empty(), "q closed it");
}

#[test]
fn a_pane_s_own_q_comes_before_the_quitting_word_every_way() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    let Some(first) = m.tree().focused() else {
        panic!("a pane has the focus");
    };
    assert!(m.command("define q split h; open").is_ok());
    // From a call: the pane's q, not ctm's.
    let (_, ran) = m.pane_line(first, "q");
    assert_eq!(ran, Ok(()));
    assert_eq!(m.tree().panes().len(), 2, "the pane's q opened one");
    // What a caller is checked against is the pane's q too.
    assert_ne!(m.pane_line_command(first, "q"), Some(ctm::Command::Kill));
    // A word it does not own is still the quitting word.
    assert_eq!(m.pane_line_command(first, "qa"), Some(ctm::Command::Exit));
}
