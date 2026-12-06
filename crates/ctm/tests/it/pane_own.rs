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
