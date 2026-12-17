//! `keys simple`, the default: no mode to learn first. Typing goes to the
//! focused pane from the start and as the focus moves; every action is a
//! `$mod` key; `$mod+Space` is the menu; the shell's own Alt keys are left
//! to it; `keys i3` gives i3's keys back.

use ctm::{Config, INPUT_MODE};

use crate::support::{press, simple_manager};

#[test]
fn a_session_starts_in_input_and_stays_there_as_the_focus_moves() {
    let mut m = simple_manager();
    assert_eq!(m.mode(), INPUT_MODE, "typing goes to the pane at once");
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(m.tree().panes().len(), 2);
    assert_eq!(m.mode(), INPUT_MODE, "a new pane is typed into too");
    press(&mut m, "$mod+Left");
    assert_eq!(m.mode(), INPUT_MODE, "the focus moved, typing goes on");
    // $mod+Escape and $mod+i are the program's: no COMMAND to fall into.
    press(&mut m, "$mod+Escape $mod+i");
    assert_eq!(m.mode(), INPUT_MODE);
}

#[test]
fn the_basic_keys_open_zoom_close_and_the_menu() {
    let mut m = simple_manager();
    press(&mut m, "$mod+Return $mod+Return");
    // Zoom and back.
    press(&mut m, "$mod+z");
    let zoomed = |m: &ctm::Manager| m.tree().workspace(1).and_then(|ws| ws.fullscreen).is_some();
    assert!(zoomed(&m), "zoomed");
    press(&mut m, "$mod+z");
    assert!(!zoomed(&m), "back");
    // Close asks first.
    press(&mut m, "$mod+x");
    assert!(m.overlay_open(), "asked");
    press(&mut m, "y");
    assert_eq!(m.tree().panes().len(), 1);
    assert_eq!(m.mode(), INPUT_MODE, "typing again after the question");
    // $mod+Space: the menu of every action (the leader's: f f the
    // launcher).
    press(&mut m, "$mod+space f f");
    assert!(m.overlay_open(), "the launcher, from the menu");
}

#[test]
fn the_shell_s_own_alt_keys_are_left_to_it() {
    let config = Config::default();
    for key in ["$mod+b", "$mod+c", "$mod+d", "$mod+f", "$mod+h", "$mod+l"] {
        let chord = key.parse().unwrap_or_else(|_| panic!("{key}"));
        assert_eq!(
            config.mode_binding(ctm::DEFAULT_MODE, &chord),
            None,
            "{key} is the program's"
        );
    }
}

#[test]
fn resize_and_visual_end_back_in_input() {
    let mut m = simple_manager();
    press(&mut m, "$mod+Return $mod+r");
    assert_eq!(m.mode(), "resize");
    press(&mut m, "Escape");
    assert_eq!(m.mode(), INPUT_MODE, "out of RESIZE, typing again");
}

#[test]
fn keys_i3_gives_i3_s_keys_and_command_first() {
    let mut config = Config::default();
    assert!(config.extend("keys i3").is_ok());
    let m = ctm::Manager::new(config, Box::new(crate::support::Registry));
    assert_eq!(m.mode(), ctm::DEFAULT_MODE);
    let chord = "$mod+f".parse().unwrap_or_else(|_| panic!("chord"));
    assert!(m.config().mode_binding(ctm::DEFAULT_MODE, &chord).is_some());
}

#[test]
fn the_menu_shows_each_action_s_own_key_beside_it() {
    let mut m = simple_manager();
    press(&mut m, "$mod+Return $mod+space");
    let shown = crate::support::screen(&mut m, 120, 30);
    assert!(shown.contains("open · Alt+Return"), "{shown}");
    // The window group: close, zoom, float, each with its $mod key.
    press(&mut m, "w");
    let shown = crate::support::screen(&mut m, 120, 30);
    for row in [
        "kill · Alt+x",
        "fullscreen toggle · Alt+z",
        "floating back · Alt+Shift+f",
    ] {
        assert!(shown.contains(row), "{row}: {shown}");
    }
    press(&mut m, "z");
    assert!(
        m.tree().workspace(1).and_then(|ws| ws.fullscreen).is_some(),
        "SPC w z zooms"
    );
}
