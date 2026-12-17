//! The four modes, as the default config has them (docs/keys.md):
//! COMMAND, the default, holds every i3 key without `$mod`; INPUT (`i`)
//! hands every key but the `$mod` layer's to the pane, `$mod+Escape`
//! back; VISUAL (`v`) moves on the tree's nodes as vim moves; RESIZE
//! (`r`) is the config's own. The `$mod` layer is
//! i3's keys, from any mode.

use ctm::{Chord, DEFAULT_MODE, INPUT_MODE, VISUAL_MODE};

use crate::support::{keys_of, plain_manager, press, some};

fn chord(text: &str) -> Chord {
    text.parse()
        .unwrap_or_else(|err| panic!("{text} is a chord: {err}"))
}

#[test]
fn command_is_where_it_starts_and_where_escape_comes_back_to() {
    let mut m = plain_manager();
    assert_eq!((m.mode(), m.chip().as_str()), (DEFAULT_MODE, "COMMAND"));
    assert!(m.command("open").is_ok());
    press(&mut m, "v");
    assert_eq!((m.mode(), m.chip().as_str()), (VISUAL_MODE, "VISUAL"));
    press(&mut m, "Escape");
    assert_eq!(m.mode(), DEFAULT_MODE);
    press(&mut m, "r");
    assert_eq!(m.chip(), "RESIZE");
    press(&mut m, "Escape");
    assert_eq!(m.mode(), DEFAULT_MODE);
    // `mode command` is COMMAND, as `mode default` is.
    press(&mut m, "v");
    assert!(m.command("mode command").is_ok());
    assert_eq!(m.mode(), DEFAULT_MODE);
}

#[test]
fn i3_s_keys_are_command_s_without_mod_and_with_it_from_any_mode() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    assert_eq!(m.tree().panes().len(), 2, "Return opens");
    let right = m.tree().focused();
    // $mod+h is the $mod layer's focus left, whatever the probe binds.
    press(&mut m, "$mod+h");
    assert_ne!(m.tree().focused(), right);
    press(&mut m, "Right");
    assert_eq!(m.tree().focused(), right, "Right is COMMAND's");
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes().len(), 1, "Shift+q kills");
    // From VISUAL and RESIZE as well, the mode kept.
    press(&mut m, "Return v $mod+h");
    assert_ne!(m.tree().focused(), right);
    assert_eq!(m.mode(), VISUAL_MODE);
}

#[test]
fn the_default_config_has_the_four_modes_and_no_other() {
    let m = plain_manager();
    let config = m.config();
    for (mode, key, command) in [
        (DEFAULT_MODE, "i", "mode input"),
        (DEFAULT_MODE, "v", "mode visual"),
        (DEFAULT_MODE, "r", "mode resize"),
        (DEFAULT_MODE, "h", "focus left"),
        (DEFAULT_MODE, "Shift+l", "move right"),
        (DEFAULT_MODE, "b", "split h"),
        (DEFAULT_MODE, "s", "split v"),
        (DEFAULT_MODE, "Shift+s", "layout stacking"),
        (DEFAULT_MODE, "Shift+q", "kill"),
        (INPUT_MODE, "$mod+i", "mode default"),
        (INPUT_MODE, "$mod+Escape", "mode default"),
        (VISUAL_MODE, "j", "focus sibling next"),
        ("resize", "h", "resize shrink width"),
        ("resize", "j", "resize grow height"),
        ("resize", "k", "resize shrink height"),
        ("resize", "l", "resize grow width"),
    ] {
        assert_eq!(
            config
                .binding(mode, &chord(key))
                .map(ToString::to_string)
                .as_deref(),
            Some(command),
            "{key} in {mode}"
        );
    }
    for gone in ["move", "tree", "command"] {
        assert!(!config.modes.contains_key(gone), "no {gone} mode");
    }
    // Besides RESIZE's key, $mod+o: the leader, the third layer.
    for (key, command) in [("$mod+r", "mode resize"), ("$mod+o", "leader")] {
        assert_eq!(
            config
                .binding(DEFAULT_MODE, &chord(key))
                .map(ToString::to_string)
                .as_deref(),
            Some(command),
            "{key}"
        );
    }
}

#[test]
fn input_hands_every_key_to_the_pane_and_ends_when_the_focus_moves() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    let right = some(m.tree().focused(), "a pane");
    press(&mut m, "i");
    assert_eq!((m.mode(), m.chip().as_str()), (INPUT_MODE, "INPUT"));
    // Keys COMMAND binds are the pane's here.
    press(&mut m, "q");
    assert!(keys_of(&m, right).ends_with('q'), "{}", keys_of(&m, right));
    assert_eq!(m.tree().panes().len(), 2);
    // $mod+i leaves, as i came in, and so does $mod+Escape.
    press(&mut m, "$mod+i");
    assert_eq!(m.mode(), DEFAULT_MODE);
    assert!(!keys_of(&m, right).ends_with('i'), "{}", keys_of(&m, right));
    press(&mut m, "$mod+i");
    assert_eq!(m.mode(), INPUT_MODE, "$mod+i from COMMAND is i");
    press(&mut m, "$mod+Escape");
    assert_eq!(m.mode(), DEFAULT_MODE);
    // A $mod key moving the focus ends INPUT: the pane come to starts
    // in COMMAND.
    press(&mut m, "i $mod+h");
    assert_ne!(m.tree().focused(), Some(right));
    assert_eq!(m.mode(), DEFAULT_MODE);
}

#[test]
fn visual_moves_on_the_tree_as_vim_does() {
    let mut m = plain_manager();
    // h[1 v[2 3]]
    press(&mut m, "Return Return s Return");
    let panes = m.tree().panes();
    assert_eq!(panes.len(), 3);
    press(&mut m, "v");
    // h: the v container; h again: the root; l back down.
    press(&mut m, "h");
    assert!(m.tree().scoped_container().is_some(), "the parent");
    press(&mut m, "k");
    assert_eq!(
        m.tree().focused(),
        panes.first().copied(),
        "its sibling before"
    );
    press(&mut m, "Shift+g");
    assert!(m.tree().scoped_container().is_some(), "the last sibling");
    press(&mut m, "l");
    assert_eq!(m.mode(), VISUAL_MODE, "VISUAL kept");
}

#[test]
fn yank_and_put_show_the_same_pane_again_delete_and_put_move_it() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    let first = some(m.tree().focused(), "a pane");
    press(&mut m, "i a b $mod+Escape");
    assert_eq!(keys_of(&m, first), "ab");
    // Yank and put: another place showing that very pane, never a copy.
    press(&mut m, "$mod+g y p");
    assert_eq!(m.tree().panes().len(), 2, "a place put after it");
    let place = some(m.tree().focused(), "the place focused");
    assert_ne!(place, first);
    assert_eq!(m.state().panes.len(), 1, "one pane running");
    assert_eq!(m.state().places.get(&place), Some(&first));
    // Typed into from the place, the one pane has it.
    press(&mut m, "Return i c $mod+Escape");
    assert_eq!(keys_of(&m, first), "abc");
    // Closing the place closes that place alone.
    press(&mut m, "Shift+q y");
    assert_eq!(m.tree().panes(), [first]);
    assert_eq!(keys_of(&m, first), "abc", "it runs on");
    // Delete takes the pane out; on another workspace, put places it.
    press(&mut m, "$mod+g d");
    assert_eq!(m.tree().panes(), Vec::new());
    assert!(m.all_panes().contains(&first), "it runs on");
    press(&mut m, "Return $mod+2 $mod+g");
    assert!(m.overlay_open(), "the map, on workspace 2");
    press(&mut m, "p");
    assert_eq!(m.tree().focused(), Some(first), "the very pane, moved");
    assert_eq!(m.tree().workspace_of(first), Some(2));
    // Put again: another place showing it, before it.
    press(&mut m, "Shift+p");
    // Workspace 2's own pane, made with it, the moved one and its place.
    assert_eq!(m.tree().tiled(2).len(), 3);
    assert_eq!(m.tree().tiled(2).last().copied(), Some(first), "before it");
    assert_eq!(m.state().places.len(), 1);
}

#[test]
fn a_container_is_yanked_and_put_whole() {
    let mut m = plain_manager();
    press(&mut m, "Return Return s Return");
    press(&mut m, "$mod+g h y Return $mod+3 $mod+g p");
    // Workspace 3's own pane, made with it, and both of the v container.
    assert_eq!(m.tree().tiled(3).len(), 3, "both panes of the v container");
    assert_eq!(m.tree().panes().len(), 6);
}

#[test]
fn put_with_nothing_yanked_says_so() {
    let mut m = plain_manager();
    press(&mut m, "Return $mod+g p");
    assert_eq!(m.tree().panes().len(), 1);
}

#[test]
fn mod_b_and_mod_v_say_where_the_next_pane_opens_and_open_none() {
    let mut m = plain_manager();
    assert!(m.command("open").is_ok());
    // Below first, so beside after it is a change the tree shows.
    press(&mut m, "$mod+v");
    assert_eq!(m.tree().panes().len(), 1, "no pane opened");
    assert_eq!(
        m.message(),
        Some("Split vertical: the next pane opens below")
    );
    assert!(m.command("open").is_ok());
    assert_eq!(crate::shape::now(m.tree()), "v[1 2*]", "the next below");
    press(&mut m, "$mod+b");
    assert_eq!(m.tree().panes().len(), 2, "no pane opened");
    assert_eq!(
        m.message(),
        Some("Split horizontal: the next pane opens to the right")
    );
    assert!(m.command("open").is_ok());
    assert_eq!(
        crate::shape::now(m.tree()),
        "v[1 h[2 3*]]",
        "the next beside"
    );
    assert_eq!(m.mode(), DEFAULT_MODE, "still COMMAND");
}

#[test]
fn shift_n_turns_the_focused_pane_s_line_numbers_on_and_off() {
    let mut m = plain_manager();
    press(&mut m, "Return Space t N");
    assert_eq!(m.message(), Some("line numbers on"));
    press(&mut m, "v Shift+n");
    assert_eq!(m.message(), Some("line numbers off"), "in VISUAL too");
    assert!(m.command("numbers on").is_ok());
    assert_eq!(m.message(), Some("line numbers on"));
}

#[test]
fn mod_i_just_after_input_ended_on_its_own_leaves_it_ended() {
    let mut m = plain_manager();
    press(&mut m, "Return Return i");
    assert_eq!(m.mode(), INPUT_MODE);
    // The focus moves (as a pane opening takes it): INPUT ends.
    press(&mut m, "$mod+h");
    assert_eq!(m.mode(), DEFAULT_MODE);
    // $mod+i, pressed to leave INPUT as the person saw it, stays out.
    press(&mut m, "$mod+i");
    assert_eq!(m.mode(), DEFAULT_MODE);
    // Once taken, the next is i again.
    press(&mut m, "$mod+i");
    assert_eq!(m.mode(), INPUT_MODE);
}

#[test]
fn mod_keys_b_lays_out_beside_v_below_and_h_focuses_left() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    let right = m.tree().focused();
    press(&mut m, "$mod+h");
    assert_ne!(m.tree().focused(), right, "the pane to the left");
    press(&mut m, "$mod+k $mod+l");
    assert_eq!(m.tree().focused(), right);
    let split = |m: &mut ctm::Manager, key: &str| {
        press(m, key);
        m.config()
            .binding(DEFAULT_MODE, &chord(key))
            .map(ToString::to_string)
    };
    assert_eq!(split(&mut m, "$mod+b").as_deref(), Some("split h"));
    assert_eq!(split(&mut m, "$mod+v").as_deref(), Some("split v"));
    // From INPUT too: the $mod layer is imux's there.
    assert_eq!(
        m.config()
            .mode_binding(INPUT_MODE, &chord("$mod+b"))
            .map(ToString::to_string)
            .as_deref(),
        Some("split h")
    );
}

/// COMMAND's vim keys on the tree: folds (zc zo za zM zR), siblings (gg
/// G { }), the node yanked, deleted and put (y d x p P), and vim's
/// window keys (Ctrl+w, then one).
#[test]
fn command_s_vim_keys_fold_walk_and_move_the_tree_s_nodes() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    let after = |m: &mut ctm::Manager, keys: &str| {
        press(m, keys);
        crate::shape::now(m.tree())
    };
    assert_eq!(after(&mut m, "z c"), "h[t[1 2 3*]]");
    assert_eq!(after(&mut m, "z o"), "h[1 2 3*]");
    assert_eq!(after(&mut m, "z a"), "h[t[1 2 3*]]");
    assert_eq!(after(&mut m, "z a"), "h[1 2 3*]");
    assert_eq!(after(&mut m, "g g"), "h[1* 2 3]");
    assert_eq!(after(&mut m, "Shift+g"), "h[1 2 3*]");
    assert_eq!(after(&mut m, "braceleft"), "h[1 2* 3]");
    // Deleted, its pane running on; put after the node focused.
    assert_eq!(after(&mut m, "d"), "h[1 3*]");
    assert_eq!(after(&mut m, "p"), "h[1 3 2*]");
    // The workspace's tiling yanked (a: its parent), put before the
    // focused pane: the same terminals shown again, in places of their
    // own.
    press(&mut m, "a y Shift+p");
    assert_eq!(crate::shape::now(m.tree()), "h[h[4* 5 6] 1 3 2]");
    // Every container but the workspace's own, and back: the tree as it
    // was, no level added.
    assert_eq!(after(&mut m, "z Shift+m"), "h[t[4* 5 6] 1 3 2]");
    assert_eq!(after(&mut m, "z Shift+r"), "h[h[4* 5 6] 1 3 2]");
    // vim's window keys: the next pane, focus right, close.
    assert_eq!(after(&mut m, "ctrl+w w"), "h[h[4 5* 6] 1 3 2]");
    assert_eq!(after(&mut m, "ctrl+w l"), "h[h[4 5 6*] 1 3 2]");
    assert_eq!(after(&mut m, "x"), "h[h[4 5*] 1 3 2]");
    // A locked group is never folded by zM, nor what is in it.
    press(&mut m, "a");
    let _ = m.command("lock");
    let _ = m.command("focus right");
    let _ = m.command("split v");
    let _ = m.command("open");
    assert_eq!(after(&mut m, "z Shift+m"), "h[h[4 5] t[1 7*] 3 2]");
}

/// COMMAND's other vim keys: a pane below (o), the split's way turned
/// (~), the jump list (Ctrl+o, Tab); every pane's own z S still reached.
#[test]
fn command_s_vim_keys_open_below_turn_jump_and_change_workspace() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return");
    let after = |m: &mut ctm::Manager, keys: &str| {
        press(m, keys);
        crate::shape::now(m.tree())
    };
    assert_eq!(after(&mut m, "o"), "h[1 v[2 3*]]");
    assert_eq!(after(&mut m, "asciitilde"), "h[1 h[2 3*]]");
    assert_eq!(after(&mut m, "ctrl+o"), "h[1 h[2* 3]]");
    assert_eq!(after(&mut m, "Tab"), "h[1 h[2 3*]]");
    // Every pane's own z S and g t, beside COMMAND's z and g keys: the
    // status bar pinned, the next tab.
    let before = m.tree().focused();
    press(&mut m, "z Shift+s");
    assert!(
        !m.message().unwrap_or_default().contains("stacking"),
        "z S pins the status bar, not S's stacking"
    );
    // gt: the next tab of a tabbed container.
    press(&mut m, "w g t");
    assert_ne!(m.tree().focused(), before, "the next tab");
}

/// A prefix bound to nothing alone (g, z, Ctrl+w) with a key that goes
/// no further: both dropped, as vim drops a command it does not know,
/// never the second run as a key of its own (`g d` is not `d`).
#[test]
fn an_unknown_key_after_a_prefix_runs_nothing() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return");
    let was = crate::shape::now(m.tree());
    for keys in ["g d", "z d", "ctrl+w x"] {
        press(&mut m, keys);
        assert_eq!(crate::shape::now(m.tree()), was, "{keys}");
    }
    // A key that has a binding of its own still runs after a prefix that
    // has one too: nothing else changed.
    press(&mut m, "d");
    assert_ne!(crate::shape::now(m.tree()), was, "d alone deletes");
}

/// The map's d passes the gates COMMAND's d does: a pane in a locked
/// group takes the group whole, a pane locked in its place stays.
#[test]
fn the_map_s_delete_takes_a_locked_group_whole_and_leaves_a_pane_locked_in_place() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return o");
    assert_eq!(crate::shape::now(m.tree()), "h[1 v[2 3*]]");
    press(&mut m, "a");
    let _ = m.command("lock");
    let _ = m.command("focus child");
    let _ = m.command("map");
    press(&mut m, "d");
    assert_eq!(m.tree().panes().len(), 1, "{}", crate::shape::now(m.tree()));
    press(&mut m, "Escape");

    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return");
    let _ = m.command("lock");
    let _ = m.command("map");
    press(&mut m, "d");
    assert_eq!(m.tree().panes().len(), 2, "locked in its place: it stays");
}

/// Undo never puts a pane into a group locked since it was killed: it
/// comes back beside the group.
#[test]
fn undo_puts_a_pane_beside_a_group_locked_since_never_in_it() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return o");
    let _ = m.command("kill");
    let before = crate::shape::now(m.tree());
    press(&mut m, "a");
    let _ = m.command("lock");
    let _ = m.command("undo");
    let after = crate::shape::now(m.tree());
    assert_eq!(m.tree().panes().len(), 3, "{before} → {after}");
    assert_eq!(m.tree().check(), Ok(()));
    // The locked group holds what it held when it was locked.
    assert_eq!(
        (before.as_str(), after.as_str()),
        ("h[1 v[2*]]", "h[1 v[2] 3*]")
    );
}

/// zc on the workspace's panes folds them into tabs (in a container: the
/// workspace's own is never tabs), and zo gives them back to it, no
/// level left over: moves at the edge stay at the edge.
#[test]
fn the_workspace_s_panes_fold_and_unfold_with_no_level_left_over() {
    let mut m = crate::support::manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(crate::shape::now(m.tree()), "h[1 2*]");
    press(&mut m, "z c");
    assert_eq!(crate::shape::now(m.tree()), "h[t[1 2*]]");
    press(&mut m, "z o");
    assert_eq!(crate::shape::now(m.tree()), "h[1 2*]");
    assert_eq!(m.tree().check(), Ok(()));
}
