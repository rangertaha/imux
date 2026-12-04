//! COMMAND mode, as the default config has it (docs/keys.md): `$mod`
//! held down, entered by `$mod+Space` or `$mod+;`, left by Escape or `i`;
//! the keys TERM gave up for the shells' sake are its own.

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
fn a_key_there_is_its_mod_key_and_the_mode_goes_with_the_focus() {
    let mut m = plain_manager();
    press(&mut m, "$mod+Return $mod+Return");
    let right = m.tree().focused();
    // h is $mod+h: the focus left, COMMAND along with it.
    press(&mut m, "$mod+space h");
    assert_ne!(m.tree().focused(), right);
    assert_eq!(m.mode(), COMMAND_MODE);
    // Shift+q is $mod+Shift+q: the pane closed.
    press(&mut m, "Shift+q");
    assert_eq!(m.tree().panes().len(), 1);
    // Return opens a pane and goes back to TERM.
    press(&mut m, "$mod+space Return");
    assert_eq!((m.tree().panes().len(), m.mode()), (2, DEFAULT_MODE));
}

#[test]
fn the_keys_a_shell_edits_with_are_off_term_and_on_command() {
    let m = plain_manager();
    let config = m.config();
    for key in [
        "b", "f", "d", "c", "u", "e", "s", "n", "period", "Left", "Tab",
    ] {
        let held = chord(&format!("$mod+{key}"));
        assert_eq!(
            config.binding(DEFAULT_MODE, &held),
            None,
            "$mod+{key} reaches the program"
        );
    }
    for (key, command) in [
        ("b", "split h"),
        ("f", "fullscreen toggle"),
        ("d", "picker launch"),
        ("u", "undo"),
        ("Tab", "focus predicted"),
        ("bar", "split h"),
        ("minus", "split v"),
        // Not its own: $mod+v's.
        ("v", "split v"),
        ("1", "workspace 1"),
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
    // Zoom is on TERM, as tmux's.
    assert_eq!(
        config
            .binding(DEFAULT_MODE, &chord("$mod+z"))
            .map(ToString::to_string)
            .as_deref(),
        Some("fullscreen toggle")
    );
}
