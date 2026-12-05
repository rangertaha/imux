//! COMMAND mode, as the default config has it (docs/keys.md): entered by
//! `$mod+Space` or `$mod+;`, left by Escape or `i`; every i3 key is its
//! own, without `$mod`, and none is TERM's.

use ctm::{COMMAND_MODE, Chord, DEFAULT_MODE};

use crate::support::{plain_manager, press};

fn chord(text: &str) -> Chord {
    text.parse()
        .unwrap_or_else(|err| panic!("{text} is a chord: {err}"))
}

#[test]
fn mod_space_and_mod_semicolon_enter_it_escape_and_i_leave() {
    let mut m = plain_manager();
    press(&mut m, "$mod+Return $mod+space");
    assert_eq!((m.mode(), m.chip().as_str()), (COMMAND_MODE, "COMMAND"));
    press(&mut m, "Escape");
    assert_eq!(m.mode(), DEFAULT_MODE);
    press(&mut m, "$mod+semicolon");
    assert_eq!(m.mode(), COMMAND_MODE);
    press(&mut m, "i");
    assert_eq!(m.mode(), DEFAULT_MODE);
}

#[test]
fn i3_s_keys_are_there_without_mod_and_the_mode_goes_with_the_focus() {
    let mut m = plain_manager();
    press(&mut m, "$mod+space Return $mod+space Return");
    let right = m.tree().focused();
    // j is i3's $mod+j: the focus left, COMMAND along with it.
    press(&mut m, "$mod+space j");
    assert_ne!(m.tree().focused(), right);
    assert_eq!(m.mode(), COMMAND_MODE);
    // semicolon is right again.
    press(&mut m, "semicolon");
    assert_eq!(m.tree().focused(), right);
    // Shift+q is i3's $mod+Shift+q: the pane closed.
    press(&mut m, "Shift+q");
    assert_eq!(m.tree().panes().len(), 1);
    // Return opens a pane and goes back to TERM.
    press(&mut m, "Return");
    assert_eq!((m.tree().panes().len(), m.mode()), (2, DEFAULT_MODE));
}

#[test]
fn every_i3_key_is_off_term_and_on_command() {
    let m = plain_manager();
    let config = m.config();
    // TERM keeps no i3 key, nor a shell's: they reach the program.
    for key in [
        "j",
        "k",
        "l",
        "Shift+j",
        "Shift+l",
        "1",
        "Shift+1",
        "Return",
        "w",
        "z",
        "f",
        "s",
        "e",
        "Shift+space",
        "Shift+q",
        "Shift+e",
        "r",
        "m",
        "t",
        "a",
        "b",
        "d",
        "c",
        "u",
        "n",
        "period",
        "Left",
        "Tab",
    ] {
        let held = chord(&format!("$mod+{key}"));
        assert_eq!(
            config.binding(DEFAULT_MODE, &held),
            None,
            "$mod+{key} reaches the program"
        );
    }
    // But for the owner's two: a new terminal beside, or below.
    for (key, command) in [("h", "split h; open"), ("v", "split v; open")] {
        let bound = config
            .binding(DEFAULT_MODE, &chord(&format!("$mod+{key}")))
            .map(ToString::to_string);
        assert_eq!(bound.as_deref(), Some(command), "$mod+{key}");
    }
    for (key, command) in [
        ("j", "focus left"),
        ("k", "focus down"),
        ("l", "focus up"),
        ("semicolon", "focus right"),
        ("Left", "focus left"),
        ("Shift+j", "move left"),
        ("Shift+Right", "move right"),
        ("1", "workspace 1"),
        ("Shift+1", "move container to workspace 1"),
        ("h", "split h"),
        ("v", "split v"),
        ("f", "fullscreen toggle"),
        ("s", "layout stacking"),
        ("w", "layout tabbed"),
        ("e", "layout toggle split"),
        ("Shift+space", "floating toggle"),
        ("Shift+q", "kill"),
        ("r", "mode resize"),
        ("d", "picker launch"),
        ("a", "focus parent"),
        ("m", "mode move"),
        ("t", "mode tree"),
        ("Tab", "focus predicted"),
        ("bar", "split h"),
        ("minus", "split v"),
        // Not its own: TERM's $mod+g.
        ("g", "map"),
    ] {
        assert_eq!(
            config
                .mode_binding(COMMAND_MODE, &chord(key))
                .map(ToString::to_string)
                .as_deref(),
            Some(command),
            "{key} in COMMAND"
        );
    }
}

#[test]
fn a_node_s_path_typed_in_command_mode_goes_to_it_and_its_label_is_its_last_step() {
    let mut m = crate::support::manager();
    // h[1 v[2 3]]: pane 3 is the v container's second, its path 122.
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    let panes = m.tree().panes();
    let (Some(first), Some(third)) = (panes.first().copied(), panes.get(2).copied()) else {
        panic!("three panes: {panes:?}");
    };
    press(&mut m, "$mod+h $mod+semicolon");
    assert_eq!(m.tree().focused(), Some(first));
    press(&mut m, "1 2 2");
    assert_eq!(m.tree().focused(), Some(third), "1 2 2 is pane 3");
    // Its title says 2, its place in the v container, which says 2 too.
    let shown = crate::support::screen(&mut m, 80, 24);
    let lines: Vec<&str> = shown.lines().collect();
    assert!(lines[1].trim_end().ends_with(" 2 ┐"), "v's label: {shown}");
    assert!(lines[13].contains("│ 2 ─"), "pane 3's label: {shown}");
    // 1 2 alone: the v container focused.
    press(&mut m, "1 2");
    assert!(
        m.tree().scoped_container().is_some(),
        "the container: {shown}"
    );
}

#[test]
fn mod_h_and_mod_v_open_a_terminal_beside_and_below() {
    let mut m = plain_manager();
    assert!(m.command("open").is_ok());
    press(&mut m, "$mod+h");
    assert_eq!(m.tree().panes().len(), 2, "beside");
    press(&mut m, "$mod+v");
    assert_eq!(m.tree().panes().len(), 3, "below");
    assert_eq!(m.mode(), DEFAULT_MODE, "still TERM");
}
