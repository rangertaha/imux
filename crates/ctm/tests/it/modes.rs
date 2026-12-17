//! A component's modes: shown in its border's line, its title and the
//! bar, read through its keymap, back to the default when the pane loses
//! the focus, and the person's `map` lines over its keys.

use ctm::{Manager, PaneId};

use crate::support::{keys_of, manager, manager_with, press, screen, some};

fn focused(m: &Manager) -> PaneId {
    some(m.tree().focused(), "a pane is focused")
}

#[test]
fn a_mode_shows_in_the_border_s_line_its_title_and_the_bar() {
    // Each node by its place, as node_numbers on shows it.
    let mut m = manager_with("node_numbers on\n");
    press(&mut m, "$mod+Return");
    // NORMAL's plain line: the focus shows by its colour alone.
    let normal = screen(&mut m, 60, 12);
    assert!(
        normal.contains('─') && !normal.contains("INPUT"),
        "{normal}"
    );
    assert_eq!(m.chip(), "COMMAND");
    // INPUT, then the probe's own i: its INPUT mode.
    press(&mut m, "i i");
    let input = screen(&mut m, 60, 12);
    // Every mode's line thin: INPUT tells by its colour and the bar.
    assert!(!input.contains('═'), "INPUT's line thin: {input}");
    // Its number alone on its line, no mode word.
    assert!(
        input.contains(" 1 ─") && !input.contains("INPUT"),
        "its number, not its mode: {input}"
    );
    assert_eq!(m.chip(), "INPUT");
    // Escape is the pane's in INPUT: its own mode ends.
    press(&mut m, "Escape");
    assert!(screen(&mut m, 60, 12).contains('─'));
    press(&mut m, "$mod+Escape");
    assert_eq!(m.chip(), "COMMAND");
}

#[test]
fn a_mode_taking_text_takes_the_keys_ctm_would() {
    let mut m = manager();
    press(&mut m, "$mod+Return i i");
    // `:`, Space and `?` open ctm's command line, leader and help in
    // NORMAL; in INPUT they are typed.
    press(&mut m, ": ? Space q");
    assert!(!m.overlay_open(), "nothing opened");
    assert_eq!(keys_of(&m, focused(&m)), "i:? q");
    // `$mod` keys stay the tree's.
    press(&mut m, "$mod+Return");
    assert_eq!(m.tree().panes().len(), 2);
}

#[test]
fn a_pane_that_loses_the_focus_goes_back_to_its_default_mode() {
    let mut m = manager();
    press(&mut m, "$mod+Return i i");
    let first = focused(&m);
    assert_eq!(
        m.pane_mode(first).map(|(word, ..)| word),
        Some("INPUT".into())
    );
    press(&mut m, "$mod+Return");
    assert_eq!(
        m.pane_mode(first).map(|(word, ..)| word),
        Some("NORMAL".into())
    );
    // Back to it: NORMAL, so `x` is an action again, not text.
    press(&mut m, "$mod+j i x");
    assert_eq!(m.tree().panes().len(), 1);
}

#[test]
fn a_key_no_sequence_names_says_so_in_the_mode() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    press(&mut m, "i ~");
    assert_eq!(m.message(), Some("~: not a key in NORMAL"));
}

#[test]
fn a_map_line_moves_an_action_to_the_person_s_key() {
    let mut m = manager_with("map probe.normal Q input\n");
    press(&mut m, "$mod+Return");
    press(&mut m, "i i");
    let word = |m: &ctm::Manager| m.pane_mode(focused(m)).map(|(word, ..)| word);
    assert_eq!(
        word(&m).as_deref(),
        Some("NORMAL"),
        "i is no longer the action's key"
    );
    press(&mut m, "Shift+q");
    assert_eq!(word(&m).as_deref(), Some("INPUT"));
    assert!(
        m.help()
            .iter()
            .any(|row| row.place == "Table · INPUT" && row.does == "stop taking text"),
        "help lists the mode's keys"
    );
}

#[test]
fn a_map_line_that_names_no_mode_is_refused() {
    let Err(err) = crate::support::parse_i3("map probe gh kill\n") else {
        panic!("a map without a mode reads");
    };
    assert_eq!(err.line, 1);
    assert!(crate::support::parse_i3("map probe.normal gh\n").is_err());
}

#[test]
fn keys_pending_past_timeoutlen_show_what_can_follow() {
    let mut m = manager_with("timeoutlen 0\nmap probe.normal !i input\n");
    press(&mut m, "$mod+Return i !");
    let shown = screen(&mut m, 80, 20);
    assert!(
        shown.contains("!…") && shown.contains(" i ") && shown.contains("take text"),
        "{shown}"
    );
    // Backspace steps back: nothing pending, no panel.
    press(&mut m, "Backspace");
    assert!(!screen(&mut m, 80, 20).contains("!…"));
    press(&mut m, "! i");
    assert_eq!(m.chip(), "INPUT");
}

#[test]
fn a_map_that_makes_a_key_wait_is_said_when_the_pane_opens() {
    let mut m = manager_with("map probe.normal gq kill\n");
    press(&mut m, "$mod+Return");
    let said = m.message().unwrap_or_default().to_owned();
    assert!(
        said.contains("your map") && said.contains("starts gq"),
        "{said}"
    );
}

#[test]
fn help_finds_across_its_tabs() {
    let mut m = manager();
    press(&mut m, "$mod+Return ?");
    let before = screen(&mut m, 100, 40);
    assert!(before.contains("This pane | Tree"), "{before}");
    crate::support::type_in(&mut m, "fullscreen");
    let found = screen(&mut m, 100, 40);
    assert!(
        found.contains("fullscreen"),
        "a command, found from This pane: {found}"
    );
    // Above the command line, whose hint lists the pane's keys.
    let above: String = found.lines().take(39).collect::<Vec<_>>().join("\n");
    assert!(!above.contains("go to that row"), "{found}");
}

#[test]
fn help_finds_a_key_by_its_name_too() {
    let mut m = manager();
    press(&mut m, "$mod+Return ?");
    crate::support::type_in(&mut m, "alt+shift+q");
    let found = screen(&mut m, 100, 40);
    let above: String = found.lines().take(39).collect::<Vec<_>>().join("\n");
    assert!(above.contains("Alt+Shift+q"), "{found}");
}

#[test]
fn a_resize_or_a_pane_past_the_minimum_is_refused() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    // Eight columns: two panes of four, at least two each (a cell
    // inside and the right line).
    let _ = screen(&mut m, 8, 8);
    press(&mut m, "$mod+r");
    // Each step grows the weight a fifth; 3:1 still leaves three cells.
    // RESIZE's keys, h j k l as the arrows: l grows the width.
    for _ in 0..40 {
        press(&mut m, "l");
    }
    assert_eq!(m.message(), Some("refused: no room"));
    press(&mut m, "Escape");
    let shown = m.shown(ratatui::layout::Rect::new(0, 0, 8, 8));
    assert!(shown.iter().all(|(_, area)| area.width >= 2), "{shown:?}");
    // Two more fit (four of two); a fifth does not.
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(m.tree().panes().len(), 4);
    press(&mut m, "$mod+Return");
    assert_eq!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 4);
}

#[test]
fn resize_takes_a_pane_under_its_minimum_and_keeps_the_size_chosen() {
    // Every pane at least 30 across; RESIZE goes past it, to a cell.
    let mut m = manager_with("min_width 30\n");
    press(&mut m, "$mod+Return $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+r");
    for _ in 0..6 {
        press(&mut m, "l");
    }
    assert_ne!(m.message(), Some("refused: no room"));
    press(&mut m, "Escape");
    let _ = screen(&mut m, 80, 24);
    let narrowest = |m: &Manager| {
        m.shown(area)
            .iter()
            .map(|(_, area)| area.width)
            .min()
            .unwrap_or(0)
    };
    let kept = narrowest(&m);
    assert!(kept < 30, "the other pane is under its minimum: {kept}");
    // Drawn again, the layout keeps the size chosen.
    let _ = screen(&mut m, 80, 24);
    assert_eq!(narrowest(&m), kept);
    // Down to the least share a weight allows, and no further.
    press(&mut m, "$mod+r");
    for _ in 0..200 {
        press(&mut m, "l");
    }
    assert_eq!(m.message(), Some("Nothing to resize that way"));
    press(&mut m, "Escape");
    assert!(narrowest(&m) >= 2);
}

#[test]
fn the_config_sets_each_kind_of_pane_s_minimum() {
    // Every pane at least 30 cells across: in 80 columns two fit (31
    // each with its line), a third does not.
    let mut m = crate::support::manager_with("min_width 30\n");
    press(&mut m, "$mod+Return $mod+Return");
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+Return");
    assert_eq!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 2);
    // A kind's own, in its pane block, in place of the config's: tables
    // at least 10 lines down, so two fit in 24 lines and a third not.
    let mut m = crate::support::manager_with(
        "min_width 30\npane \"table\" {\n    min_width 4\n    min_height 10\n}\n",
    );
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let _ = screen(&mut m, 80, 24);
    assert_eq!(m.tree().panes().len(), 3, "narrow tables fit side by side");
    press(&mut m, "$mod+v $mod+Return");
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+v $mod+Return");
    assert_eq!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 4);
    // Read back as written, and refused past its bounds.
    let config = m.config();
    assert_eq!(config.pane_min_size("table"), (4, 10));
    assert_eq!(config.pane_min_size("chart"), (30, 1));
    assert!(crate::support::parse_i3("min_width 0\n").is_err());
    assert!(crate::support::parse_i3("min_height lots\n").is_err());
}

#[test]
fn a_chooser_searches_as_typed_and_runs_what_a_pick_comes_to() {
    let mut m = manager();
    press(&mut m, "$mod+Return i Ctrl+o");
    let shown = screen(&mut m, 80, 20);
    assert!(
        shown.contains("Choose a word") && shown.contains("beta"),
        "{shown}"
    );
    assert_eq!(m.chip(), "CHOOSE");
    crate::support::type_in(&mut m, "ga");
    let shown = screen(&mut m, 80, 20);
    assert!(
        shown.contains("gamma") && !shown.contains("beta"),
        "{shown}"
    );
    press(&mut m, "Return");
    assert!(!m.overlay_open());
    assert_eq!(m.pane_label(focused(&m)).as_deref(), Some("gamma"));
}

#[test]
fn a_chooser_of_several_ticks_with_tab() {
    let mut m = manager();
    // The rows run up from the prompt: Up is the next.
    press(&mut m, "$mod+Return Ctrl+k Tab Up Tab");
    assert!(screen(&mut m, 80, 20).contains("[x] beta"));
    press(&mut m, "Return");
    assert_eq!(m.pane_label(focused(&m)).as_deref(), Some("alpha,beta"));
}

#[test]
fn an_undo_with_no_room_is_refused_and_kept() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+Return");
    let _ = screen(&mut m, 8, 8);
    let _ = m.command("kill");
    // Its room taken since.
    press(&mut m, "$mod+Return");
    let _ = m.command("label two");
    let open = focused(&m);
    assert_eq!(m.tree().panes().len(), 4);
    let _ = m.command("undo");
    assert_eq!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 4);
    assert_eq!(
        m.pane_label(open).as_deref(),
        Some("two"),
        "every open pane as it was"
    );
    let _ = m.command("kill");
    let _ = m.command("kill");
    let _ = m.command("undo");
    assert_eq!(m.message(), Some("Undid: kill the pane"));
}

#[test]
fn a_sequence_a_longer_one_begins_with_runs_whole_when_no_more_comes() {
    let mut m = manager_with("bindsym $mod+z q split v\nbindsym $mod+z q q split h\n");
    press(&mut m, "$mod+Return");
    // q, then a key that goes no further: $mod+z q runs, not $mod+z's.
    press(&mut m, "$mod+z q Escape $mod+Return");
    assert_eq!(crate::shape::now(m.tree()), "v[1 2*]", "split v ran");
}

#[test]
fn a_mod_sequence_is_commands_in_every_mode_and_a_panes_keys_are_one_each() {
    let mut m = manager_with("bindsym $mod+z q split v\n");
    press(&mut m, "$mod+Return");
    press(&mut m, "$mod+i");
    assert_eq!(m.mode(), "input");
    press(&mut m, "$mod+z q");
    press(&mut m, "$mod+Return");
    assert_eq!(
        crate::shape::now(m.tree()),
        "v[1 2*]",
        "split v ran from INPUT"
    );
    let refused = crate::support::parse_i3("pane \"probe\" {\n  bindsym z q kill\n}\n")
        .err()
        .map(|err| err.to_string())
        .unwrap_or_default();
    assert!(refused.contains("one key each"), "{refused}");
}

#[test]
fn a_size_chosen_in_one_view_is_kept_when_another_view_resizes() {
    let mut m = manager_with("min_width 30\n");
    press(&mut m, "$mod+Return $mod+Return");
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+r");
    for _ in 0..6 {
        press(&mut m, "l");
    }
    press(&mut m, "Escape");
    let narrowest = |m: &Manager| {
        m.shown(area)
            .iter()
            .map(|(_, area)| area.width)
            .min()
            .unwrap_or(0)
    };
    let _ = screen(&mut m, 80, 24);
    let kept = narrowest(&m);
    assert!(kept < 30, "under its minimum here: {kept}");
    // Another client shows the same panes, each at its minimum or more,
    // and resizes there.
    let panes = m.tree().panes();
    let mut bob = m.new_view();
    m.swap_view(&mut bob);
    for pane in panes {
        assert!(m.bring_into_view(pane).is_ok());
    }
    let _ = screen(&mut m, 80, 24);
    press(&mut m, "$mod+r h");
    press(&mut m, "Escape");
    let _ = screen(&mut m, 80, 24);
    m.swap_view(&mut bob);
    let _ = screen(&mut m, 80, 24);
    assert_eq!(narrowest(&m), kept, "the size chosen here, kept");
    // A pane opened here fits beside it, as it did before bob resized:
    // the size chosen here is this view's minimum, never reset by his.
    assert!(m.command("split h").is_ok());
    press(&mut m, "$mod+Return");
    assert_ne!(m.message(), Some("refused: no room"));
    assert_eq!(m.tree().panes().len(), 3);
}
