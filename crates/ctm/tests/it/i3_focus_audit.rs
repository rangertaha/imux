//! Audit: where imux's focus, workspaces, default keys and command/config
//! language differ from i3 4.25. Each test asserts i3's behaviour; one
//! ignored names the phase that ports it.

use ctm::{Chord, Command, DEFAULT_MODE, Key};

use crate::shape::{now, opened};
use crate::support::{manager, manager_with, press};

fn chord(text: &str) -> Chord {
    text.parse().unwrap_or(Chord::plain(Key::F(12)))
}

/// What a key runs from COMMAND with the default config.
fn bound(keys: &str) -> String {
    crate::support::i3_config()
        .mode_binding(DEFAULT_MODE, &chord(keys))
        .map_or_else(|| "(nothing)".to_owned(), ToString::to_string)
}

fn bound_in(mode: &str, keys: &str) -> String {
    crate::support::i3_config()
        .mode_binding(mode, &chord(keys))
        .map_or_else(|| "(nothing)".to_owned(), ToString::to_string)
}

// ---------------------------------------------------------------- keys

#[test]
fn key_mod_b_is_split_h() {
    // i3's $mod+h; $mod+h is vim's focus left here.
    assert_eq!(bound("$mod+b"), "split h");
    assert_eq!(bound("$mod+h"), "focus left");
}

#[test]
fn key_mod_s_is_layout_stacking() {
    assert_eq!(bound("$mod+s"), "layout stacking");
}

#[test]
fn key_mod_space_is_focus_mode_toggle() {
    assert_eq!(bound("$mod+space"), "focus mode_toggle");
}

#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn key_mod_shift_c_is_reload() {
    assert_eq!(bound("$mod+Shift+c"), "reload");
}

#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn key_mod_shift_r_is_restart() {
    assert_eq!(bound("$mod+Shift+r"), "restart");
}

#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn key_mod_minus_is_scratchpad_show() {
    assert_eq!(bound("$mod+minus"), "scratchpad show");
}

#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn key_mod_shift_minus_is_move_scratchpad() {
    assert_eq!(bound("$mod+Shift+minus"), "move scratchpad");
}

#[test]
fn key_mod_digit_is_workspace_number() {
    // i3: `workspace number $ws1`: on the workspace showing, nothing.
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+2 $mod+Return $mod+2");
    assert_eq!(m.tree().current(), 2, "$mod+2 on workspace 2 stays on 2");
}

#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn resize_mode_mod_digit_does_nothing() {
    // i3: a mode holds only its own bindings; $mod+1 in resize is nothing.
    assert_eq!(bound_in("resize", "$mod+1"), "(nothing)");
}

// ---------------------------------------------------------- focus

/// i3 `focus_wrapping yes` (the default): past the edge of the
/// workspace (one output), the focus wraps to the other end of the
/// innermost container running that way.
#[test]
fn focus_right_at_the_edge_wraps() {
    let mut tree = opened(3);
    assert_eq!(now(&tree), "h[1 2 3*]");
    tree.focus_direction(ctm::Direction::Right);
    assert_eq!(now(&tree), "h[1* 2 3]");
}

#[test]
fn focus_down_at_the_edge_wraps_in_the_inner_column() {
    // i3's default; imux's is `focus_wrapping no`.
    let mut m = manager_with("focus_wrapping yes\n");
    press(&mut m, "$mod+Return $mod+Return");
    let _ = m.command("split v");
    press(&mut m, "$mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    let _ = m.command("focus down");
    assert_eq!(now(m.tree()), "h[1 v[2* 3]]");
}

/// i3 `focus left|right` on a floating window: the previous/next
/// floating window, around the end.
#[test]
fn focus_left_on_a_float_goes_to_the_other_float() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let _ = m.command("floating toggle");
    let panes = m.tree().panes();
    assert!(m.focus_pane(panes[1]));
    let _ = m.command("floating toggle");
    // floats 3 and 2 now; 2 focused (last floated).
    let before = m.tree().focused();
    assert_eq!(now(m.tree()), "h[1] ~3 ~2*", "setup");
    let _ = m.command("focus left");
    assert_ne!(m.tree().focused(), before, "focus moves to the other float");
    assert!(
        m.tree()
            .focused()
            .is_some_and(|p| m.tree().float(p).is_some()),
        "still on a float"
    );
}

/// i3 `focus next`: `focus right|down` by the parent's orientation, so
/// in the column it wraps within the column with `focus_wrapping yes`,
/// and stops at its end with `no` (imux's default), as the directions.
#[test]
fn focus_next_follows_the_parent_orientation() {
    for (config, after) in [
        ("focus_wrapping yes\n", "h[1 v[2* 3]]"),
        ("focus_wrapping no\n", "h[1 v[2 3*]]"),
    ] {
        let mut m = manager_with(config);
        press(&mut m, "$mod+Return $mod+Return");
        let _ = m.command("split v");
        press(&mut m, "$mod+Return");
        assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
        let _ = m.command("focus next");
        assert_eq!(now(m.tree()), after, "{config}");
    }
}

/// i3 `focus next sibling` / `focus prev sibling`.
#[test]
fn focus_next_sibling_parses() {
    assert!("focus next sibling".parse::<Command>().is_ok());
    assert!("focus prev sibling".parse::<Command>().is_ok());
}

/// i3 `focus next sibling` stops at the last sibling (no wrap).
#[test]
fn focus_sibling_next_does_not_wrap() {
    let mut tree = opened(3);
    assert_eq!(now(&tree), "h[1 2 3*]");
    tree.focus_sibling(ctm::command::Sibling::Next);
    assert_eq!(now(&tree), "h[1 2 3*]");
}

#[test]
fn focus_floating_and_tiling_parse() {
    assert!("focus floating".parse::<Command>().is_ok());
    assert!("focus tiling".parse::<Command>().is_ok());
}

// ---------------------------------------------------------- workspaces

/// i3 `workspace_auto_back_and_forth no` (the default): `workspace N`
/// on workspace N does nothing.
#[test]
fn workspace_n_on_itself_stays() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = m.command("workspace 2");
    press(&mut m, "$mod+Return");
    let _ = m.command("workspace 2");
    assert_eq!(m.tree().current(), 2);
}

/// i3 keeps the previous workspace's name: `back_and_forth` goes back to
/// an empty workspace left (made again).
#[test]
fn back_and_forth_returns_to_an_empty_workspace_left() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = m.command("workspace 2");
    let _ = m.command("workspace 1");
    let _ = m.command("workspace back_and_forth");
    assert_eq!(m.tree().current(), 2);
}

/// i3 destroys an empty workspace when it is left, whatever its name.
#[test]
fn a_named_empty_workspace_is_removed_when_left() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = m.command("workspace 2");
    // Made with a pane of its own: closed, the workspace is empty.
    let _ = m.command("kill");
    let _ = m.command("rename workspace to mail");
    let _ = m.command("workspace 1");
    assert!(m.tree().workspace(2).is_none());
}

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn workspace_by_name_parses() {
    for line in [
        "workspace mail",
        "workspace \"2: mail\"",
        "workspace number 2: mail",
        "workspace 11",
        "workspace number 42",
        "workspace next_on_output",
        "workspace prev_on_output",
        "workspace --no-auto-back-and-forth 3",
        "workspace number \"1\"",
    ] {
        assert!(line.parse::<Command>().is_ok(), "{line} does not parse");
    }
}

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn move_container_to_workspace_forms_parse() {
    for line in [
        "move container to workspace number 3",
        "move window to workspace 3",
        "move to workspace 3",
        "move container to workspace next",
        "move container to workspace prev",
        "move container to workspace back_and_forth",
        "move container to workspace mail",
        "move --no-auto-back-and-forth container to workspace 3",
        "move workspace to output left",
        "move container to output right",
    ] {
        assert!(line.parse::<Command>().is_ok(), "{line} does not parse");
    }
}

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn rename_workspace_forms_parse() {
    for line in [
        "rename workspace 2 to mail",
        "rename workspace to \"2: mail\"",
    ] {
        assert!(line.parse::<Command>().is_ok(), "{line} does not parse");
    }
}

/// i3 `move container to workspace`: placed after the focused window of
/// the target workspace, in its parent (`con_move_to_workspace` →
/// _`con_move_to_con` `behind_focused`), not at the end of the root.
#[test]
fn move_to_workspace_lands_after_the_target_s_focused_window() {
    let mut m = manager();
    // workspace 2: h[1 v[2* 3]] (its first pane its own, made with it)
    let _ = m.command("workspace 2");
    press(&mut m, "$mod+Return");
    let _ = m.command("split v");
    press(&mut m, "$mod+Return");
    let panes = m.tree().panes();
    assert!(m.focus_pane(panes[1]));
    assert_eq!(now(m.tree()), "h[1 v[2* 3]]");
    // Workspace 1, empty and so gone, made again with pane 4.
    let _ = m.command("workspace 1");
    let _ = m.command("move container to workspace 2");
    let _ = m.command("workspace 2");
    assert_eq!(now(m.tree()), "h[1 v[2 4* 3]]");
}

// ------------------------------------------------- command language

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn comma_chains_commands_on_the_same_match() {
    assert!("split h, layout tabbed".parse::<Command>().is_ok());
}

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn criteria_parse() {
    for line in [
        "[class=\"Firefox\"] focus",
        "[con_mark=\"m\"] focus",
        "[title=\"vim\"] kill",
        "[urgent=latest] focus",
    ] {
        assert!(line.parse::<Command>().is_ok(), "{line} does not parse");
    }
}

#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn i3_command_list_parses() {
    let mut refused = Vec::new();
    for line in [
        // from the user guide's list of commands
        "exec --no-startup-id dmenu_run",
        "exec i3-sensible-terminal",
        "split toggle",
        "split t",
        "layout toggle",
        "layout toggle all",
        "layout toggle split tabbed stacking",
        "layout tabbed",
        "focus output left",
        "focus output primary",
        "move left 10 px",
        "move position center",
        "move absolute position center",
        "move window to mark m",
        "swap container with mark m",
        "sticky toggle",
        "floating enable",
        "floating disable",
        "fullscreen enable",
        "fullscreen disable",
        "fullscreen toggle global",
        "resize grow width 10 px or 10 ppt",
        "resize shrink height 10 px",
        "resize set 640 480",
        "resize set width 50 ppt",
        "mark m",
        "mark --add m",
        "unmark",
        "title_format \"%title\"",
        "border pixel 1",
        "border toggle",
        "scratchpad show",
        "move scratchpad",
        "reload",
        "restart",
        "nop a comment",
        "mode default",
        "gaps inner current plus 5",
        "bar mode toggle",
        "shmlog off",
        "debuglog toggle",
        "kill window",
        "kill client",
        "focus child",
        "workspace back_and_forth",
        "workspace prev",
    ] {
        if line.parse::<Command>().is_err() {
            refused.push(line);
        }
    }
    assert!(refused.is_empty(), "refused: {refused:#?}");
}

// ------------------------------------------------- config language

/// i3's whole default config (etc/config without comments) reads.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn i3_default_config_reads() {
    let i3 = r#"
set $mod Mod1
font pango:monospace 8
exec --no-startup-id nm-applet
set $refresh_i3status killall -SIGUSR1 i3status
bindsym XF86AudioMute exec --no-startup-id pactl set-sink-mute @DEFAULT_SINK@ toggle && $refresh_i3status
set $up l
set $down k
set $left j
set $right semicolon
floating_modifier $mod
tiling_drag modifier titlebar
bindsym $mod+Return exec i3-sensible-terminal
bindsym $mod+Shift+q kill
bindsym $mod+d exec --no-startup-id dmenu_run
bindsym $mod+$left focus left
bindsym $mod+Shift+$right move right
bindsym $mod+h split h
bindsym $mod+space focus mode_toggle
bindsym $mod+Shift+minus move scratchpad
bindsym $mod+minus scratchpad show
set $ws1 "1"
set $ws10 "10"
bindsym $mod+1 workspace number $ws1
bindsym $mod+0 workspace number $ws10
bindsym $mod+Shift+1 move container to workspace number $ws1
bindsym $mod+Shift+c reload
bindsym $mod+Shift+r restart
bindsym $mod+Shift+e exec "i3-nagbar -t warning -m 'Exit?' -B 'Yes, exit i3' 'i3-msg exit'"
mode "resize" {
        bindsym $left       resize shrink width 10 px or 10 ppt
        bindsym Return mode "default"
        bindsym $mod+r mode "default"
}
bindsym $mod+r mode "resize"
bar {
        status_command i3status
}
exec i3-config-wizard
"#;
    if let Err(err) = crate::support::parse_i3(i3) {
        panic!("i3's default config does not read: {err:?}");
    }
}

/// Each i3 config directive in my area, one at a time.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn i3_config_directives_read() {
    let mut refused = Vec::new();
    for line in [
        "font pango:monospace 8",
        "exec --no-startup-id nm-applet",
        "exec_always ~/bin/x",
        "for_window [class=\"x\"] floating enable",
        "assign [class=\"Firefox\"] 2",
        "workspace 1 output HDMI-1",
        "default_orientation vertical",
        "workspace_layout tabbed",
        "hide_edge_borders smart",
        "default_border pixel 1",
        "gaps inner 5",
        "focus_follows_mouse no",
        "mouse_warping none",
        "focus_wrapping no",
        "focus_wrapping workspace",
        "workspace_auto_back_and_forth yes",
        "focus_on_window_activation smart",
        "popup_during_fullscreen smart",
        "floating_modifier Mod1",
        "bindsym --release $mod+x kill",
        "bindsym --whole-window $mod+button2 kill",
        "bindcode 214 kill",
        "include ~/.config/i3/more",
        "client.focused #4c7899 #285577 #ffffff #2e9ef4 #285577",
    ] {
        if crate::support::parse_i3(line).is_err() {
            refused.push(line);
        }
    }
    assert!(refused.is_empty(), "refused: {refused:#?}");
}

/// `workspace 1 output HDMI-1` in i3 assigns an output; imux reads it
/// as the workspace's name.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn workspace_output_line_is_not_a_name() {
    let Ok(config) = crate::support::parse_i3("workspace 1 output HDMI-1\n") else {
        return;
    };
    assert_ne!(
        config.workspaces.get(&1).map(String::as_str),
        Some("output HDMI-1")
    );
}

/// i3: a line that does not read is reported and skipped; the rest of
/// the config still applies.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn a_bad_line_leaves_the_rest_of_the_config() {
    let m = manager_with_fallback("bindsym $mod+x kill\nnot_a_directive yes\n");
    assert_eq!(m.as_deref(), Some("kill"));
}

fn manager_with_fallback(config: &str) -> Option<String> {
    let config = crate::support::parse_i3(config).ok()?;
    config
        .mode_binding(DEFAULT_MODE, &chord("$mod+x"))
        .map(ToString::to_string)
}

/// The default config's own RESIZE keys as i3 writes them.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn i3_resize_mode_lines_read() {
    let ok = crate::support::parse_i3(
        "mode \"resize\" {\n bindsym j resize shrink width 10 px or 10 ppt\n}\n",
    );
    assert!(ok.is_ok(), "{ok:?}");
}

/// i3: `focus left` with a container focused descends to a window in
/// the target (`tree_next`: `con_activate(con_descend_focused(next)))`: a
/// container beside is not focused as a unit.
#[test]
fn focus_left_from_a_focused_container_lands_on_a_window() {
    use ctm::ops::{Owns, Shape};
    use ctm::{Layout, Tree};
    fn split(layout: Layout, parts: Vec<Shape>) -> Shape {
        Shape::Container {
            layout,
            parts: parts.into_iter().map(|p| (1.0, p)).collect(),
            locked: false,
            owns: Owns::default(),
        }
    }
    let mut tree = Tree::new();
    let [a, b, c, d] = [
        tree.new_pane(),
        tree.new_pane(),
        tree.new_pane(),
        tree.new_pane(),
    ];
    let shape = split(
        Layout::SplitH,
        vec![
            split(Layout::SplitV, vec![Shape::pane(a), Shape::pane(b)]),
            split(Layout::SplitV, vec![Shape::pane(c), Shape::pane(d)]),
        ],
    );
    tree.graft_workspace(1, Some(&shape), &[], "", None);
    assert!(tree.set_focus(b));
    assert!(tree.set_focus(d));
    tree.focus_parent();
    assert_eq!(now(&tree), "h[v[1 2] ^v[3 4*]]");
    tree.focus_direction(ctm::Direction::Left);
    assert_eq!(now(&tree), "h[v[1 2*] v[3 4]]");
}

/// i3 `exec --no-startup-id CMD`: the flag is i3's, not the command's.
#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn exec_no_startup_id_is_not_run_as_part_of_the_line() {
    let Ok(Command::Host(line)) = "exec --no-startup-id dmenu_run".parse::<Command>() else {
        panic!("exec reads");
    };
    assert!(!line.contains("--no-startup-id"), "runs {line:?}");
}

/// i3 `nop <comment>`: does nothing, the comment logged.
#[test]
#[ignore = "i3 parity, phase D: the command grammar"]
fn nop_takes_a_comment() {
    assert!("nop do nothing here".parse::<Command>().is_ok());
}

/// i3's default `bindsym $mod+Shift+c reload` and `restart` read.
#[test]
#[ignore = "i3 parity, phase C: keys, reload, restart, scratchpad"]
fn bindsym_reload_and_restart_read() {
    assert!(
        crate::support::parse_i3("bindsym $mod+Shift+c reload\n").is_ok(),
        "reload"
    );
    assert!(
        crate::support::parse_i3("bindsym $mod+Shift+r restart\n").is_ok(),
        "restart"
    );
}

/// i3 `focus_follows_mouse yes` (the default): the pointer moving onto
/// a window focuses it.
#[test]
#[ignore = "i3 parity, phase F: the mouse, renumbering"]
fn focus_follows_the_mouse() {
    use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*]");
    let _ = crate::support::terminal(&mut m, 80, 24);
    m.update(ctm::Event::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(now(m.tree()), "h[1* 2]");
}

/// i3 keysym and modifier names in a bindsym.
#[test]
#[ignore = "i3 parity, phase E: the config language"]
fn i3_key_names_read() {
    let mut refused = Vec::new();
    for key in [
        "Control+x",
        "Ctrl+x",
        "Mod1+Shift+Return",
        "BackSpace",
        "Prior",
        "Next",
        "apostrophe",
        "slash",
        "backslash",
        "period",
        "comma",
        "equal",
        "plus",
        "grave",
        "bracketleft",
        "Escape",
        "Delete",
        "Tab",
        "F5",
        "Home",
        "End",
        "Insert",
        "KP_Enter",
        "Page_Up",
        "Page_Down",
        "space",
        "minus",
        "semicolon",
        "Return",
    ] {
        if key.parse::<Chord>().is_err() {
            refused.push(key);
        }
    }
    assert!(refused.is_empty(), "refused: {refused:#?}");
}

/// i3: with the workspace focused (`focus parent` up to it), `move
/// container to workspace 2` moves its whole tiling there.
#[test]
fn move_the_whole_workspace_to_another() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let _ = m.command("focus parent");
    assert_eq!(now(m.tree()), "^h[1 2*]");
    let _ = m.command("move container to workspace 2");
    assert!(
        m.tree()
            .workspace(2)
            .is_some_and(|ws| m.tree().panes_under(ws.root).len() == 2)
    );
}

/// i3: the window focused after one is moved away is the one focused
/// before it (`con_next_focused`: the focus stack), not its neighbour.
#[test]
fn move_to_workspace_leaves_focus_on_the_one_focused_before() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let panes = m.tree().panes();
    assert!(m.focus_pane(panes[0]));
    assert!(m.focus_pane(panes[1]));
    // focus history: 2, then 1, then 3
    assert_eq!(now(m.tree()), "h[1 2* 3]");
    let _ = m.command("move container to workspace 2");
    assert_eq!(now(m.tree()), "h[1* 3]");
}

/// i3: renaming a workspace to "5: mail" makes it workspace number 5.
#[test]
#[ignore = "i3 parity, phase F: the mouse, renumbering"]
fn rename_to_a_numbered_name_renumbers() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let _ = m.command("rename workspace to \"5: mail\"");
    assert_eq!(m.tree().current(), 5);
}

#[allow(dead_code)]
fn _unused() {
    let _ = manager_with("");
}

/// i3 `$mod+Shift+space floating toggle`: the focused pane floats, and
/// the same key puts it back in the tiling, in COMMAND and in INPUT.
#[test]
fn key_mod_shift_space_floats_and_unfloats_the_focused_pane() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*]", "setup");
    press(&mut m, "$mod+Shift+space");
    assert_eq!(now(m.tree()), "h[1] ~2*", "floated");
    press(&mut m, "$mod+Shift+space");
    assert_eq!(now(m.tree()), "h[1 2*]", "back in the tiling");
    press(&mut m, "i $mod+Shift+space");
    assert_eq!(now(m.tree()), "h[1] ~2*", "floated from INPUT");
    press(&mut m, "$mod+Shift+space");
    assert_eq!(now(m.tree()), "h[1 2*]", "unfloated from INPUT");
}

/// imux's `$mod+Shift+f floating back`: a floating pane goes back where
/// it floated from in the tree, beside the node it was next to, not
/// beside the focused pane as i3's `floating toggle` puts it; on a tiled
/// pane it floats it.
#[test]
fn key_mod_shift_f_puts_a_floating_pane_back_where_it_floated_from() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2 3*]", "setup");
    // Pane 2 floats, the focus goes to 3 and then 1.
    press(&mut m, "$mod+h $mod+Shift+f");
    assert_eq!(now(m.tree()), "h[1 3] ~2*", "floated");
    press(&mut m, "$mod+space $mod+h $mod+space");
    assert_eq!(now(m.tree()), "h[1 3] ~2*", "back on the float");
    press(&mut m, "$mod+Shift+f");
    assert_eq!(now(m.tree()), "h[1 2* 3]", "where it was, between 1 and 3");
    // From INPUT too.
    press(&mut m, "i $mod+Shift+f");
    assert_eq!(now(m.tree()), "h[1 3] ~2*", "floated from INPUT");
    press(&mut m, "$mod+Shift+f");
    assert_eq!(now(m.tree()), "h[1 2* 3]", "back from INPUT");
}
