//! The manager, driven by keys as a host drives it.

use ctm::{Effect, Focus, Note, PaneId, STATS, State, StateError};

use crate::shape::{now, shape};
use crate::support::{keys_of, manager, manager_with, press};

fn focused(manager: &ctm::Manager) -> PaneId {
    let Some(pane) = manager.tree().focused() else {
        panic!("a pane has the focus");
    };
    pane
}

#[test]
fn mod_keys_run_tree_commands_and_ask_the_host_to_save() {
    let mut m = manager();
    let effects = press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    assert_eq!(now(m.tree()), "h[1 v[2 3*]]");
    assert!(effects.contains(&Effect::Save));
    assert_eq!(m.message(), Some("New pane: Table"));
    press(&mut m, "$mod+h");
    assert_eq!(now(m.tree()), "h[1* v[2 3]]");
    press(&mut m, "$mod+Shift+Right");
    assert_eq!(now(m.tree()), "h[v[2 3 1*]]");
    assert_eq!(
        m.message(),
        Some("Moved the pane right into the vsplit (down the tree)")
    );
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn a_key_that_is_bound_to_nothing_under_mod_does_nothing() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert_eq!(press(&mut m, "$mod+Shift+y"), Vec::new());
    assert_eq!(keys_of(&m, focused(&m)), "");
}

#[test]
fn every_other_key_goes_to_the_component_of_the_focused_pane_in_input() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    press(&mut m, "i j k Shift+g");
    let second = focused(&m);
    assert_eq!(keys_of(&m, second), "jkG");
    // The focus moved: INPUT ended with it.
    press(&mut m, "$mod+h a");
    assert_eq!(keys_of(&m, focused(&m)), "", "a is COMMAND's");
    press(&mut m, "i a");
    assert_eq!(keys_of(&m, focused(&m)), "a");
    assert_eq!(keys_of(&m, second), "jkG");
}

#[test]
fn with_a_container_focused_plain_keys_still_go_to_the_pane_inside() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+v $mod+Return $mod+a");
    assert_eq!(now(m.tree()), "^v[1 2*]");
    press(&mut m, "q");
    assert_eq!(keys_of(&m, focused(&m)), "q");
    assert!(matches!(m.tree().scope(), Some(Focus::Node(_))));
    press(&mut m, "$mod+Return");
    assert_eq!(now(m.tree()), "v[1 2 3*]");
    assert_eq!(m.message(), Some("New pane in this container"));
}

#[test]
fn with_nothing_open_a_plain_key_says_how_to_open_a_pane() {
    let mut m = manager();
    press(&mut m, "i j");
    assert_eq!(m.message(), Some("Nothing open: Alt+Return opens a pane"));
}

#[test]
fn a_component_taking_text_gets_the_plain_keys_bound_to_commands_too() {
    let mut m = manager();
    // INPUT, then the probe's own i: it takes text.
    press(&mut m, "$mod+Return i i colon ? Space");
    assert_eq!(keys_of(&m, focused(&m)), "i:? ");
    press(&mut m, "$mod+Return");
    assert_eq!(
        now(m.tree()),
        "h[1 2*]",
        "$mod keys are never the component's"
    );
}

#[test]
fn a_component_can_ask_for_a_command_of_ctm_s_or_of_its_host() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    press(&mut m, "i");
    assert_eq!(
        press(&mut m, "y"),
        [Effect::Host("refresh the wire".to_owned()), Effect::Save]
    );
    press(&mut m, "x");
    assert_eq!(now(m.tree()), "h[1*]");
}

#[test]
fn a_binding_mode_reads_its_own_keys_and_the_mod_keys() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+r");
    assert_eq!(m.mode(), "resize");
    // The bar says the mode; no key list unasked.
    assert_eq!(m.message(), None);
    press(&mut m, "z");
    assert_eq!(
        m.message(),
        Some("z is no key in RESIZE · Alt+? shows them"),
        "a key the mode does not bind says so"
    );
    assert_eq!(
        keys_of(&m, focused(&m)),
        "",
        "and does not reach the component"
    );
    // $mod keys work in a mode, and the mode goes along with the focus.
    press(&mut m, "$mod+h");
    assert_eq!(now(m.tree()), "h[1 2* 3]");
    assert_eq!(m.mode(), "resize");
    press(&mut m, "Escape");
    assert_eq!(m.mode(), "default");
    press(&mut m, "$mod+r l l equal Return");
    assert_eq!(m.mode(), "default");
    assert_eq!(m.message(), None);
}

#[test]
fn a_mode_with_a_timeout_ends_by_itself_and_colours_the_bar() {
    let mut m = manager_with(
        "mode \"quick\" --timeout 100ms --colour #e0a030 {\n  bindsym q mode \"default\"\n}\n\
         mode \"slow\" {\n  bindsym q mode \"default\"\n}\n",
    );
    assert!(m.command("mode quick").is_ok());
    assert_eq!(m.mode(), "quick");
    assert_eq!(
        m.mode_colour(),
        Some(ratatui::style::Color::Rgb(0xe0, 0xa0, 0x30))
    );
    assert!(!m.expire_mode(), "not yet");
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(m.expire_mode());
    assert_eq!(m.mode(), "default");
    // A mode without one stays until it is left.
    assert!(m.command("mode slow").is_ok());
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(!m.expire_mode());
    assert_eq!((m.mode(), m.mode_colour()), ("slow", None));
}

#[test]
fn an_unknown_mode_is_refused_by_name() {
    let mut m = manager();
    assert!(m.command("mode sideways").is_ok());
    assert_eq!(
        (m.mode(), m.message()),
        ("default", Some("No mode sideways"))
    );
}

#[test]
fn with_a_prefix_the_key_after_it_is_the_mod_key() {
    let mut m = manager_with("set $mod Ctrl+a\n");
    press(&mut m, "Ctrl+a Return Ctrl+a Return");
    assert_eq!(now(m.tree()), "h[1 2*]");
    press(&mut m, "Ctrl+a");
    assert!(m.prefix_pending());
    assert_eq!(m.message(), Some("Ctrl+a: waiting for a key"));
    press(&mut m, "h");
    assert_eq!(now(m.tree()), "h[1* 2]");
    press(&mut m, "i h");
    assert_eq!(
        keys_of(&m, focused(&m)),
        "h",
        "without the prefix a key is the component's"
    );
    press(&mut m, "Ctrl+a Shift+1");
    assert_eq!(
        m.message(),
        Some("Already on workspace 1"),
        "the character over 1 is read as Shift+1"
    );
    press(&mut m, "Alt+h");
    assert_eq!(now(m.tree()), "h[1* 2]", "Alt is not $mod here");
}

#[test]
fn kill_closes_the_focused_node_and_undo_brings_it_back_as_it_was() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return i a b $mod+Escape");
    let second = focused(&m);
    press(&mut m, "$mod+Shift+q");
    assert_eq!(now(m.tree()), "h[1*]");
    assert_eq!(m.message(), Some("Killed the pane (undo brings it back)"));
    press(&mut m, "u");
    assert_eq!(now(m.tree()), "h[1 2*]");
    assert_eq!(
        keys_of(&m, second),
        "ab",
        "with what its component had saved"
    );
    assert_eq!(m.message(), Some("Undid: kill the pane"));
    press(&mut m, "u");
    assert_eq!(m.message(), Some("Nothing to undo"));
    press(&mut m, "$mod+a $mod+Shift+q");
    assert_eq!(now(m.tree()), "h[]");
    assert_eq!(
        m.message(),
        Some("Closed the container: 2 pane(s) (undo brings them back)")
    );
    press(&mut m, "u");
    assert_eq!(now(m.tree()), "^h[1 2*]");
}

#[test]
fn workspaces_are_gone_to_sent_to_and_named() {
    let mut m = manager_with("workspace 2 mail\n");
    press(&mut m, "$mod+Return $mod+Return $mod+Shift+3 $mod+3");
    assert_eq!(now(m.tree()), "h[2*]");
    // Workspace 2 is made, named, when gone to; empty, it goes when left.
    assert!(m.tree().workspace(2).is_none());
    press(&mut m, "$mod+2");
    assert_eq!(
        m.tree().workspace(2).map(|ws| ws.name.as_str()),
        Some("mail")
    );
    press(&mut m, "$mod+3");
    assert!(m.command("rename workspace to the wire").is_ok());
    assert_eq!(
        m.tree().workspace(3).map(|ws| ws.name.as_str()),
        Some("the wire")
    );
    // Back to the one shown before, 2, made again (i3 keeps its name).
    assert!(m.command("workspace back_and_forth").is_ok());
    assert_eq!(m.tree().current(), 2);
}

#[test]
fn a_label_names_the_focused_pane_or_container() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(m.pane_name(focused(&m)), "Table 2");
    assert!(m.command("label the wire").is_ok());
    assert_eq!(m.pane_name(focused(&m)), "the wire");
    press(&mut m, "$mod+a");
    assert!(m.command("label desk").is_ok());
    let Some(Focus::Node(root)) = m.tree().scope() else {
        panic!("the root is the focused node");
    };
    assert_eq!(m.container_name(root), "desk hsplit (2)");
    assert!(m.command("label").is_ok());
    // Named by typing: Enter names it and closes, as the command line.
    assert!(m.overlay_open(), "the label to type");
    press(&mut m, "Ctrl+u");
    crate::support::type_in(&mut m, "bench");
    press(&mut m, "Return");
    assert_eq!(m.container_name(root), "bench hsplit (2)");
    assert!(!m.overlay_open(), "closed once named");
}

#[test]
fn exit_asks_the_host_to_end() {
    let mut m = manager();
    assert!(press(&mut m, "$mod+Shift+e").contains(&Effect::Exit));
    assert_eq!(m.command("qa"), Ok(vec![Effect::Exit, Effect::Save]));
    assert!(m.command("frobnicate").is_err());
}

#[test]
fn the_model_counts_each_step_command_and_key() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    for _ in 0..3 {
        press(&mut m, "$mod+h $mod+l");
    }
    let model = m.model();
    assert_eq!(
        model.nodes.steps(),
        7,
        "one open and six moves of the focus"
    );
    assert_eq!(
        model.commands.following("focus left"),
        [("focus right".to_owned(), 1.0)]
    );
    assert_eq!(model.keys.following("$mod+l"), [("$mod+h".to_owned(), 1.0)]);
    assert_eq!(
        model
            .nodes
            .emissions
            .get("p2")
            .and_then(|row| row.get("focus")),
        Some(&3)
    );
    press(&mut m, "i j");
    assert_eq!(
        m.model()
            .nodes
            .emissions
            .get("p2")
            .and_then(|row| row.get("plain")),
        Some(&1)
    );
}

#[test]
fn the_chain_of_commands_is_the_person_s_alone() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+h $mod+l");
    // A script's or a client's commands: used, not the person's steps.
    for i in 0..20 {
        m.command(&format!("rename workspace to w{i}"))
            .unwrap_or_else(|err| panic!("{err}"));
    }
    let model = m.model();
    assert_eq!(model.commands.at.as_deref(), Some("focus right"));
    assert!(
        !model
            .commands
            .start
            .keys()
            .chain(model.commands.transitions.keys())
            .any(|state| state.starts_with("rename")),
        "{:?}",
        model.commands.transitions.keys()
    );
    assert!(
        model.command_use.0.contains_key("rename workspace to w3"),
        "still counted as used"
    );
}

#[test]
fn focus_predicted_goes_where_the_focus_usually_goes_from_here() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+Return");
    press(&mut m, "Space n p");
    assert_eq!(
        now(m.tree()),
        "h[1* 2 3]",
        "nothing learned from pane 3: the next in order"
    );
    assert_eq!(
        m.message(),
        Some("Next pane: Table 1 (nothing learned from here yet)")
    );
    for _ in 0..3 {
        press(&mut m, "$mod+l $mod+l $mod+h $mod+h");
    }
    press(&mut m, "$mod+l $mod+l");
    assert_eq!(now(m.tree()), "h[1 2 3*]");
    press(&mut m, "Space n p");
    assert_eq!(now(m.tree()), "h[1 2* 3]", "from 3 it has always gone to 2");
    assert_eq!(m.message(), Some("Predicted next pane: Table 2 (100%)"));
    assert_eq!(
        m.model().nodes.following("p3"),
        [("p2".to_owned(), 1.0)],
        "its own suggestion is not learned"
    );
    let mut alone = manager();
    press(&mut alone, "$mod+Return Space n p");
    assert_eq!(alone.message(), Some("No other pane to go to"));
}

#[test]
fn workspace_predicted_goes_to_the_workspace_that_usually_follows() {
    let mut m = manager();
    // Workspaces 2 and 3 made by going to them, each a pane of its own.
    press(&mut m, "$mod+Return $mod+2 $mod+3");
    for _ in 0..2 {
        press(&mut m, "$mod+1 $mod+3 $mod+2");
    }
    press(&mut m, "$mod+1 $mod+2 $mod+1 Space n P");
    assert_eq!(m.tree().current(), 3);
    assert_eq!(
        m.message(),
        Some("Predicted next workspace: 3 (67%)"),
        "from 1 it went to 3 twice and to 2 once"
    );
    press(&mut m, "Space n P");
    assert_eq!(m.tree().current(), 2);
    let mut alone = manager();
    press(&mut alone, "$mod+Return Space n P");
    assert_eq!(alone.message(), Some("No other workspace to go to"));
}

#[test]
fn a_component_feeds_its_pane_s_model_and_asks_it_what_comes_next() {
    let mut m = manager();
    press(&mut m, "$mod+Return i 1 5 3 1 5 3 1 Tab");
    assert_eq!(m.message(), Some("predicted row 5"));
    let state = m.state();
    let Some(pane) = state.panes.get(&focused(&m)) else {
        panic!("the pane is stored");
    };
    assert_eq!(pane.model.following("1"), [("5".to_owned(), 1.0)]);
    assert_eq!(pane.model.at.as_deref(), Some("5"));
}

#[test]
fn stats_gives_each_level_s_figures_with_its_states_named() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+h $mod+l $mod+h i $mod+a 1 2",
    );
    let stats = m.stats();
    let levels: Vec<&str> = stats.iter().map(|level| level.level.as_str()).collect();
    assert_eq!(
        levels,
        [
            "nodes",
            "workspaces",
            "commands",
            "keys",
            "component · Table 1",
            "operator · next action (hidden Markov model)",
            "operator · next action (Markov chain)",
            "operator · where time goes"
        ]
    );
    let nodes = &stats[0];
    assert_eq!(
        nodes.from.as_deref(),
        Some("workspace 1"),
        "the root is the focused node"
    );
    assert!(
        nodes.most.iter().any(|(name, _)| name == "Table 2"),
        "{:?}",
        nodes.most
    );
    assert_eq!(stats[1].from.as_deref(), Some("workspace 1"));
    assert_eq!(stats[2].from.as_deref(), Some("focus parent"));
    assert_eq!(stats[3].from.as_deref(), Some("2"));
    assert!(nodes.tried > 0 && nodes.accuracy().is_some());
}

#[test]
fn a_session_is_stored_and_restored_with_what_each_component_saved() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+v $mod+Return i a b $mod+Escape $mod+Shift+Space $mod+2 $mod+Return",
    );
    assert!(m.command("label the wire").is_ok());
    let stored = m.state();
    let Some(text) = stored.to_json() else {
        panic!("a session is JSON");
    };
    let Ok(read) = State::from_json(&text) else {
        panic!("its JSON reads back");
    };
    let mut again = manager();
    assert_eq!(again.restore(read), Ok(Vec::new()));
    assert_eq!(
        (shape(again.tree(), 1), shape(again.tree(), 2)),
        (shape(m.tree(), 1), shape(m.tree(), 2))
    );
    assert_eq!(again.pane_name(focused(&again)), "the wire");
    let floating = again
        .tree()
        .workspace(1)
        .and_then(|ws| ws.floating.first())
        .map(|float| float.pane);
    assert_eq!(
        floating.map(|pane| keys_of(&again, pane)).as_deref(),
        Some("ab")
    );
    assert_eq!(again.model().nodes.at, None, "a new session begins");
    assert_eq!(again.model().steps, m.model().steps);
}

#[test]
fn the_last_session_is_offered_and_restored_only_when_asked() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let stored = m.state();
    let mut next = manager();
    assert_eq!(next.offer(stored), Ok(()));
    assert_eq!(now(next.tree()), "h[]", "nothing is restored by itself");
    assert_eq!(
        press(&mut next, "$mod+j"),
        Vec::new(),
        "and nothing is saved over it while nothing is open"
    );
    assert_eq!(next.command("restore"), Ok(vec![Effect::Save]));
    assert_eq!(now(next.tree()), "h[1 2*]");
    assert_eq!(next.message(), Some("Restored the last session"));
    assert!(next.command("restore").is_ok());
    assert_eq!(next.message(), Some("Nothing saved yet"));
    let mut killed = manager();
    press(&mut killed, "$mod+Return $mod+Shift+q");
    assert_eq!(killed.restore(next.state()), Ok(Vec::new()));
    press(&mut killed, "u");
    assert_eq!(
        killed.message(),
        Some("Nothing to undo"),
        "what was closed before a restore belongs to the session it replaced"
    );
}

#[test]
fn a_session_that_cannot_be_restored_stays_offered() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let mut stored = m.state();
    for pane in stored.panes.values_mut() {
        pane.component = "gauge".to_owned();
    }
    let mut next = manager();
    assert_eq!(next.offer(stored), Ok(()));
    let Ok(effects) = next.command("restore") else {
        panic!("restore runs");
    };
    assert_eq!(
        next.message(),
        Some("Cannot restore: the state names a component that is not here: gauge")
    );
    assert!(
        !effects.contains(&Effect::Save) && next.offered().is_some(),
        "still offered, and the empty session is not written over it: {effects:?}"
    );
    assert_eq!(press(&mut next, "$mod+j"), Vec::new());
}

#[test]
fn a_stored_session_that_is_not_one_of_ctm_s_is_refused_whole() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let good = m.state();
    let mut other_version = good.clone();
    other_version.version = 0;
    assert_eq!(m.restore(other_version), Err(StateError::Version(0)));
    let mut no_panes = good.clone();
    no_panes.panes.clear();
    assert_eq!(m.restore(no_panes), Err(StateError::Panes));
    let mut strange = good;
    for pane in strange.panes.values_mut() {
        pane.component = "gauge".to_owned();
    }
    assert_eq!(
        m.restore(strange),
        Err(StateError::Component("gauge".to_owned()))
    );
    assert_eq!(now(m.tree()), "h[1*]", "and the session is as it was");
    assert!(matches!(
        State::from_json("{ not json"),
        Err(StateError::Unreadable { line: 1, .. })
    ));
}

#[test]
fn a_note_reads_as_a_sentence_on_the_command_line() {
    // Nothing binds the focus between floating and tiling by default; a
    // key bound to it is named, as every key a note names is.
    let mut m = manager_with("bindsym $mod+Ctrl+t focus mode_toggle\n");
    press(&mut m, "$mod+Return $mod+Return");
    for (keys, said) in [
        // Up has nothing that way (right wraps round: i3's
        // focus_wrapping).
        ("$mod+k", "No pane up"),
        (
            "$mod+Shift+Right",
            "Already at the right edge of the workspace",
        ),
        ("$mod+Shift+h", "Moved the pane left: swapped"),
        ("$mod+w", "Layout of the pane's container: tabbed"),
        ("$mod+e", "Layout of the pane's container: split h"),
        ("Space l f", "Folded 2 nodes into tabs"),
        ("Space l u", "Unfolded to hsplit"),
        (
            "$mod+a",
            "Focus: container hsplit (2) · Alt+Shift+a goes back down",
        ),
        // `layout tabbed` put the workspace's panes in a container of
        // their own (i3's `con_set_layout` on a workspace): one more up.
        (
            "$mod+a",
            "Focus: container hsplit (2) · Alt+Shift+a goes back down",
        ),
        ("$mod+a", "The workspace: the top of the tree"),
        ("$mod+Shift+h", "The workspace does not move"),
        (
            "Shift+a",
            "Focus: container hsplit (2) · Alt+Shift+a goes back down",
        ),
        ("Shift+a", "Focus: Table 2"),
        (
            "$mod+Shift+Space",
            "Floating: Alt+Shift+h j k l moves it · resize mode sizes it · Alt+Shift+Space back to the tiling",
        ),
        (
            "$mod+h",
            "A floating pane: Alt+Ctrl+t goes back to the tiling",
        ),
        ("$mod+Shift+h", "Floating at 18%, 14%"),
        ("$mod+Ctrl+t", "Focus: tiling"),
        ("$mod+v", "Split vertical: the next pane opens below"),
    ] {
        press(&mut m, keys);
        assert_eq!(m.message(), Some(said), "{keys}");
    }
    assert_eq!(STATS, "stats");
    let _ = Note::Even;
}

#[test]
fn viterbi_names_the_likeliest_path_of_nodes_for_a_run_of_actions() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    for _ in 0..4 {
        press(&mut m, "$mod+h q $mod+l");
    }
    assert_eq!(
        m.decode(&["plain", "focus", "focus"]),
        ["Table 1", "Table 2", "Table 1"],
        "a plain key is only ever typed in pane 1; the focus then goes to pane 2 and back"
    );
    assert_eq!(m.decode(&[]), Vec::<String>::new());
}

#[test]
fn focus_back_and_forward_walk_the_panes_focused_as_vim_s_jump_list() {
    let mut m = manager();
    // Three panes, the third focused; then the first.
    press(&mut m, "$mod+Return $mod+Return $mod+Return $mod+h $mod+h");
    let first = m.tree().focused();
    let third = {
        press(&mut m, "$mod+l $mod+l");
        m.tree().focused()
    };
    press(&mut m, "$mod+h $mod+h");
    assert_eq!(m.tree().focused(), first);
    // Back: where it was before, the third; forward: the first again.
    press(&mut m, "Space n o");
    assert_ne!(m.tree().focused(), first, "back a step");
    press(&mut m, "Space n o");
    press(&mut m, "Space n o");
    press(&mut m, "Space n O");
    press(&mut m, "Space n O");
    press(&mut m, "Space n O");
    assert_eq!(m.tree().focused(), first, "forward to where it was");
    press(&mut m, "Space n O");
    assert_eq!(m.message(), Some("no later pane"));
    // A new focus cuts what was ahead.
    press(&mut m, "Space n o Space n o $mod+h");
    press(&mut m, "Space n O");
    assert_eq!(m.message(), Some("no later pane"));
    let _ = third;
}

#[test]
fn neovim_s_commands_run_as_their_like_here() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    // :vs, :sp: a pane beside, a pane below.
    assert!(m.command("vs").is_ok());
    assert!(m.command("sp").is_ok());
    assert_eq!(m.tree().panes().len(), 3);
    // :bp, :bn: the pane before, after.
    let on = focused(&m);
    assert!(m.command("bp").is_ok());
    assert_ne!(focused(&m), on);
    assert!(m.command("bn").is_ok());
    assert_eq!(focused(&m), on);
    // :tabnew, :tabp, :tabn: workspaces, a pane in the new one.
    assert!(m.command("tabnew").is_ok());
    assert_eq!(m.tree().current(), 2);
    assert_eq!(m.tree().panes().len(), 4);
    assert!(m.command("tabp").is_ok());
    assert_eq!(m.tree().current(), 1);
    assert!(m.command("tabn").is_ok());
    assert_eq!(m.tree().current(), 2);
    assert!(m.command("tabn").is_ok());
    assert_eq!(m.tree().current(), 1, "after the last, the first");
    // :q closes the pane, as vim closes a window.
    assert!(m.command("q").is_ok());
    assert_eq!(m.tree().panes().len(), 3);
    assert_eq!(m.command("qa"), Ok(vec![Effect::Exit, Effect::Save]));
}

#[test]
fn the_command_line_completes_on_tab_recalls_on_up_and_cuts_a_word() {
    let mut m = manager();
    press(&mut m, "$mod+Return colon");
    crate::support::type_in(&mut m, "layout tabb");
    // Tab: the first completion in the line; Enter runs it.
    press(&mut m, "Tab Return");
    assert_eq!(crate::shape::now(m.tree()), "h[t[1*]]");
    // Up: the line run last, again.
    press(&mut m, "colon Up");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains(":layout tabbed"), "{shown}");
    // Ctrl+w: its last word gone.
    press(&mut m, "Ctrl+w");
    let shown = crate::support::screen(&mut m, 80, 24);
    // On the focused pane's status line, the command line now.
    assert!(
        shown
            .lines()
            .any(|line| line.trim_end_matches(['│', ' ']) == ":layout"),
        "{shown}"
    );
    press(&mut m, "Ctrl+c");
    assert!(!m.overlay_open());
}

#[test]
fn mod_digits_walk_down_the_tree_and_tree_mode_moves_as_vim() {
    let mut m = manager();
    // 1 beside a column of 2 over 3.
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return");
    assert_eq!(crate::shape::now(m.tree()), "h[1 v[2 3*]]");
    press(&mut m, "$mod+h");
    assert_eq!(crate::shape::now(m.tree()), "h[1* v[2 3]]");
    // $mod+1 2 2: workspace 1, its second child (the column), that one's
    // second: pane 3.
    press(&mut m, "$mod+1 $mod+2 $mod+2");
    assert_eq!(crate::shape::now(m.tree()), "h[1 v[2 3*]]");
    // A pause, and $mod+2 is workspace 2 again.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    press(&mut m, "$mod+2");
    assert_eq!(m.tree().current(), 2);
    // Made with a pane of its own: `$mod+1` now would walk down its tree.
    assert!(m.command("workspace 1").is_ok());
    // VISUAL: h up to the column, k to its sibling (pane 1), g, digits.
    press(&mut m, "v");
    assert_eq!(m.mode(), "visual");
    press(&mut m, "h");
    assert_eq!(crate::shape::now(m.tree()), "h[1 ^v[2 3*]]");
    press(&mut m, "k");
    assert_eq!(crate::shape::now(m.tree()), "h[1* v[2 3]]");
    press(&mut m, "2 1");
    assert_eq!(crate::shape::now(m.tree()), "h[1 v[2* 3]]");
    press(&mut m, "Escape");
    assert_eq!(m.mode(), "default");
}

#[test]
fn a_timer_takes_the_whole_screen_and_every_key_then_runs_its_line() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(m.command("timer -1s ./done.sh").is_ok());
    assert!(m.overlay_open());
    assert_eq!(m.chip(), "TIMER");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert_eq!(
        shown.lines().filter(|line| line.contains('█')).count(),
        5,
        "big digits: {shown}"
    );
    assert!(
        !shown.contains("done.sh"),
        "no text under it by default: {shown}"
    );
    // Every key held, `$mod`'s and the way out too.
    press(&mut m, "$mod+Return x $mod+Shift+e Escape q");
    assert_eq!(m.tree().panes().len(), 1, "no pane opened");
    assert!(m.overlay_open());
    // Not done yet: nothing to run.
    assert_eq!(m.tick(), (false, Vec::new()));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (ticked, effects) = m.tick();
    assert!(ticked);
    assert!(
        effects.contains(&Effect::Host("exec ./done.sh".into())),
        "{effects:?}"
    );
    assert!(!m.overlay_open(), "done: the screen back");
    // The unlock key stops one early; so does `timer cancel`.
    assert!(m.command("timer +10m").is_ok());
    press(&mut m, "Ctrl+Alt+u");
    assert!(!m.overlay_open());
    assert!(m.command("timer").is_ok());
    assert_eq!(
        crate::support::screen(&mut m, 80, 24)
            .lines()
            .filter(|line| line.contains('█'))
            .count(),
        5,
        "the config's default, 25:00, in big digits"
    );
    assert!(m.command("timer cancel").is_ok());
    assert!(!m.overlay_open());
    assert_eq!(
        m.tick(),
        (false, Vec::new()),
        "a timer stopped runs nothing"
    );
    // With a prefix for `$mod`, the prefix then Ctrl+u.
    let mut m = manager_with("set $mod Ctrl+a\n");
    press(&mut m, "Ctrl+a Return");
    assert!(m.command("timer -5m").is_ok());
    press(&mut m, "Ctrl+u");
    assert!(m.overlay_open(), "Ctrl+u alone holds");
    press(&mut m, "Ctrl+a Ctrl+u");
    assert!(!m.overlay_open(), "the prefix, then Ctrl+u");
    // `unlock none`: no key stops it.
    let mut m = manager_with("timer {\n  unlock none\n  text \"deep work\"\n}\n");
    press(&mut m, "$mod+Return");
    assert!(m.command("timer -5m").is_ok());
    press(&mut m, "Ctrl+Alt+u");
    assert!(m.overlay_open(), "held");
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(shown.contains("deep work"), "the config's text: {shown}");
}

/// The pane shown fullscreen on the workspace showing.
fn fullscreen(m: &ctm::Manager) -> Option<PaneId> {
    m.tree().current_workspace().and_then(|ws| ws.fullscreen)
}

#[test]
fn a_pane_the_person_opens_goes_behind_a_fullscreen_one_too() {
    let mut m = manager();
    m.start();
    press(&mut m, "Return Return f");
    let shown = focused(&m);
    assert_eq!(fullscreen(&m), Some(shown));
    // As i3 opens a window behind a fullscreen one: it stays shown.
    press(&mut m, "Return");
    assert_eq!(fullscreen(&m), Some(shown), "still fullscreen");
    assert_eq!(focused(&m), shown, "the focus where it was");
    assert_eq!(m.tree().tiled(1).len(), 3, "the new pane behind it");
    // A command a key of theirs ran, carried out by the host: the same.
    m.set_person(true);
    m.open(None);
    m.set_person(false);
    assert_eq!((fullscreen(&m), focused(&m)), (Some(shown), shown));
}

#[test]
fn a_pane_anything_else_opens_goes_behind_a_fullscreen_one() {
    let mut m = manager();
    m.start();
    press(&mut m, "Return Return f");
    let shown = focused(&m);
    // A script's, an agent's: no key of the person's ran it.
    m.open(None);
    assert_eq!(fullscreen(&m), Some(shown), "still fullscreen");
    assert_eq!(focused(&m), shown, "the focus where the person is");
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn a_pane_opened_beside_another_leaves_the_focus_and_fullscreen_alone() {
    // A script opening a pane beside pane 1 focused pane 1 first: the
    // pane shown fullscreen was left, the person's focus moved.
    let mut m = manager();
    m.start();
    press(&mut m, "Return Return f");
    let shown = focused(&m);
    let first = m.tree().panes()[0];
    let opened = m.open_saved_beside("table", &serde_json::Value::Null, first);
    assert!(opened.is_some(), "opened");
    assert_eq!(fullscreen(&m), Some(shown), "still fullscreen");
    assert_eq!(focused(&m), shown, "the focus where the person is");
    press(&mut m, "f");
    assert_eq!(shape(m.tree(), 1), "h[1 3 2*]", "beside pane 1");
    assert_eq!(m.tree().check(), Ok(()));
}

#[test]
fn a_popup_floats_over_a_fullscreen_pane_and_gives_the_focus_back() {
    let mut m = manager();
    m.start();
    press(&mut m, "Return Return f");
    let shown = focused(&m);
    let popup = m.open_saved_floating("table", &serde_json::Value::Null);
    let popup = popup.unwrap_or_else(|| panic!("a popup"));
    assert_eq!(fullscreen(&m), Some(shown), "fullscreen stays");
    assert_eq!(focused(&m), popup, "the popup has the focus");
    assert_eq!(m.tree().check(), Ok(()));
    let area = ratatui::layout::Rect::new(0, 0, 80, 24);
    let drawn: Vec<PaneId> = m.shown(area).into_iter().map(|(pane, _)| pane).collect();
    assert_eq!(drawn, [shown, popup], "drawn over it");
    press(&mut m, "Shift+q");
    assert_eq!((fullscreen(&m), focused(&m)), (Some(shown), shown));
}

#[test]
fn a_host_command_that_takes_text_takes_the_rest_of_the_line() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    // `q` after the `;` is the message's, not a close.
    assert_eq!(
        m.command("say ok; q"),
        Ok(vec![Effect::Host("say ok; q".to_owned()), Effect::Save])
    );
    assert_eq!(m.tree().panes().len(), 2, "no pane closed");
    // After a command of ctm's, it still takes all that follows it.
    let effects = m.command("split v; say a; b").unwrap_or_default();
    assert!(
        effects.contains(&Effect::Host("say a; b".to_owned())),
        "{effects:?}"
    );
    assert_eq!(
        m.message(),
        Some("Split vertical: the next pane opens below")
    );
}

#[test]
fn a_pane_gains_no_use_while_no_one_is_there() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let pane = focused(&m);
    std::thread::sleep(std::time::Duration::from_millis(600));
    m.set_away(true);
    let left = m.pane_usage(pane);
    assert!(left > 0.0, "the visit to now counted");
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(
        m.pane_usage(pane) <= left,
        "the time away is no pane's (it only fades): {left} then {}",
        m.pane_usage(pane)
    );
    m.set_away(false);
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(m.pane_usage(pane) > left, "back: a visit again");
}

#[test]
fn undo_puts_back_what_was_closed_and_keeps_every_change_since() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert_eq!(now(m.tree()), "h[1 2*]");
    press(&mut m, "$mod+Shift+q");
    // Since: panes on other workspaces, one floating.
    for line in [
        "workspace 2",
        "open",
        "open",
        "floating toggle",
        "workspace 3",
        "open",
    ] {
        let _ = m.command(line);
    }
    let before_undo = ["2", "3"].map(|n| {
        let _ = m.command(&format!("workspace {n}"));
        now(m.tree())
    });
    let _ = m.command("workspace 3");
    press(&mut m, "u");
    assert_eq!(m.message(), Some("Undid: kill the pane"));
    assert_eq!(now(m.tree()), "h[1 2*]", "back beside 1, on workspace 1");
    let after = ["2", "3"].map(|n| {
        let _ = m.command(&format!("workspace {n}"));
        now(m.tree())
    });
    assert_eq!(after, before_undo, "the other workspaces as they were");
}

#[test]
fn inside_a_locked_group_collapse_expand_and_put_leave_it_as_it_is() {
    let mut m = manager();
    for line in [
        "open",
        "open",
        "split v",
        "open",
        "focus parent",
        "lock",
        "focus child",
    ] {
        let _ = m.command(line);
    }
    let locked = now(m.tree());
    for line in ["collapse", "expand"] {
        let _ = m.command(line);
        assert_eq!(now(m.tree()), locked, "{line}");
    }
    // The group yanked whole, its copy put beside it, never into it.
    let _ = m.command("yank");
    let _ = m.command("put");
    assert_eq!(now(m.tree()), "h[1 v[2 3] v[4* 5]]");
}

#[test]
fn undo_puts_a_pane_back_in_the_split_it_was_in_beside_either_neighbour_and_outside_a_lock() {
    let run = |lines: &[&str]| {
        let mut m = manager();
        for line in lines {
            let _ = m.command(line);
        }
        now(m.tree())
    };
    // The split its going dissolved, made again.
    assert_eq!(
        run(&["open", "open", "split v", "open", "kill", "undo"]),
        "h[1 v[2 3*]]"
    );
    assert_eq!(
        run(&[
            "open",
            "open",
            "split v",
            "open",
            "split h",
            "open",
            "focus parent",
            "kill",
            "undo"
        ]),
        "h[1 v[2 ^h[3 4*]]]"
    );
    // A workspace's only pane: the pane comes back focused, not its root.
    assert_eq!(run(&["open", "kill", "undo"]), "h[1*]");
    // The pane before it gone since: beside the one after.
    assert_eq!(
        run(&[
            "open",
            "open",
            "open",
            "focus left",
            "kill",
            "focus left",
            "floating toggle",
            "undo"
        ]),
        "h[2* 3] ~1"
    );
    // Its neighbour locked in a group since: beside the group.
    assert_eq!(
        run(&[
            "open",
            "open",
            "open",
            "focus left",
            "kill",
            "focus left",
            "split v",
            "open",
            "focus parent",
            "lock",
            "undo"
        ]),
        "h[v[1 4] 2* 3]"
    );
}

#[test]
fn a_gather_neither_takes_from_a_locked_group_nor_builds_inside_one() {
    let mut m = manager();
    for line in [
        "open",
        "open",
        "split v",
        "open",
        "focus parent",
        "lock",
        "focus child",
    ] {
        let _ = m.command(line);
    }
    let locked = now(m.tree());
    let panes = m.tree().panes();
    let (Some(&first), Some(&last)) = (panes.first(), panes.last()) else {
        panic!("panes");
    };
    // From inside the group: no deck made in it.
    assert!(!m.bring(&[first]), "{locked}");
    assert_eq!(now(m.tree()), locked);
    // From outside: none of the group's panes taken out of it.
    assert!(m.focus_pane(first));
    let before = now(m.tree());
    assert!(!m.bring(&[last]), "{before}");
    assert_eq!(now(m.tree()), before);
}

#[test]
fn a_stored_pane_none_can_make_is_left_out_the_rest_restored() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let mut state = m.state();
    let Some(last) = state.panes.values_mut().next_back() else {
        panic!("panes stored");
    };
    last.component = "gauge".to_owned();
    let mut fresh = manager();
    assert_eq!(
        fresh.restore(state),
        Ok(vec!["pane 2 left out: no gauge here".to_owned()]),
        "said for the caller to say"
    );
    assert_eq!(now(fresh.tree()), "h[1*]", "the other pane kept");
}

#[test]
fn a_restore_closes_the_overlay_open_over_the_session_it_replaces() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let stored = m.state();
    let mut next = manager();
    press(&mut next, "$mod+Return $mod+Return $mod+Return");
    assert!(next.command("focus left").is_ok());
    assert!(next.command("focus left").is_ok());
    assert_eq!(now(next.tree()), "h[1* 2 3]");
    assert_eq!(next.offer(stored), Ok(()));
    assert!(next.command("map").is_ok());
    press(&mut next, "Down");
    assert_eq!(now(next.tree()), "h[1 2* 3]", "the map browses");
    assert!(next.command("restore").is_ok());
    press(&mut next, "Escape");
    assert_eq!(
        now(next.tree()),
        "h[1 2*]",
        "the map closed over the session it showed, the focus restored kept"
    );
}

#[test]
fn a_host_command_typed_on_the_command_line_is_counted_as_every_way() {
    let mut m = manager();
    press(&mut m, "$mod+Return :");
    crate::support::type_in(&mut m, "say hi");
    let effects = press(&mut m, "Return");
    assert!(
        effects.contains(&Effect::Host("say hi".to_owned())),
        "{effects:?}"
    );
    let report = m.usage_report().to_string();
    assert!(report.contains("say"), "counted: {report}");
}

#[test]
fn down_and_up_step_the_command_line_s_completions_once_something_is_typed() {
    let mut m = manager();
    press(&mut m, "$mod+Return colon");
    crate::support::type_in(&mut m, "layout");
    // What begins with what is typed, first.
    press(&mut m, "Down");
    let line = |m: &mut ctm::Manager| {
        crate::support::screen(m, 100, 24)
            .lines()
            .find(|line| line.starts_with(':') || line.contains("│:"))
            .map(str::to_owned)
            .unwrap_or_default()
    };
    let first = line(&mut m);
    assert!(first.contains(":layout"), "{first}");
    press(&mut m, "Down");
    let second = line(&mut m);
    assert_ne!(first, second, "Down: the next completion");
    press(&mut m, "Up");
    assert_eq!(line(&mut m), first, "Up: back to the one before");
    // The menu is as wide as its rows, not the whole line.
    let shown = crate::support::screen(&mut m, 100, 24);
    let menu = shown
        .lines()
        .find(|row| row.contains("layout tabbed"))
        .unwrap_or_default();
    assert!(
        menu.trim_end().len() < 90 || menu.ends_with(' '),
        "narrow: {shown}"
    );
    press(&mut m, "Escape");
    // On an empty line Up is the history still.
    press(&mut m, "colon");
    crate::support::type_in(&mut m, "layout tabbed");
    press(&mut m, "Return colon Up");
    assert!(line(&mut m).contains(":layout tabbed"));
}

#[test]
fn containers_nest_ten_deep_at_most() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    // Split the other way and open a pane: a container one deeper each
    // time, until the tenth; the next split is refused, the tree as it was.
    for turn in 0..14 {
        let split = if turn % 2 == 0 { "split v" } else { "split h" };
        let before = m.tree().nesting();
        let _ = m.command(split);
        press(&mut m, "$mod+Return");
        assert!(m.tree().nesting() <= ctm::tree::MAX_NESTING, "turn {turn}");
        if before == ctm::tree::MAX_NESTING {
            assert_eq!(m.tree().nesting(), before, "turn {turn}");
        }
    }
    assert_eq!(m.tree().nesting(), ctm::tree::MAX_NESTING);
    let _ = m.command("split v");
    assert_eq!(m.message(), Some("containers nest 10 deep at most"));
}

/// Runs `commands` one after another, drawing at 200x60 after each, as
/// a person sees them: each may be refused.
fn run_drawn(m: &mut ctm::Manager, commands: &[&str]) {
    for command in commands {
        let _ = m.command(command);
        let _ = crate::support::screen(m, 200, 60);
    }
}

#[test]
fn a_put_refused_for_nesting_puts_back_all_it_changed() {
    let mut m = manager();
    run_drawn(
        &mut m,
        &[
            "open",
            "open",
            "split v",
            "open",
            "split h",
            "open",
            "focus parent",
            "focus parent",
            "delete",
            "open",
        ],
    );
    for _ in 0..10 {
        run_drawn(&mut m, &["split h", "layout tabbed", "open"]);
    }
    let before = m.state();
    assert!(!before.deleted.is_empty(), "{}", now(m.tree()));
    let _ = m.command("put");
    assert_eq!(m.message(), Some("containers nest 10 deep at most"));
    let after = m.state();
    assert_eq!(after.deleted, before.deleted, "still deleted, to put");
    assert_eq!(
        after.places, before.places,
        "no place left that no view shows"
    );
    assert_eq!(after.check(), Ok(()));
    // Put elsewhere, what was deleted comes back as it was.
    run_drawn(&mut m, &["focus pane next", "put"]);
    assert_eq!(m.state().check(), Ok(()));
    assert!(now(m.tree()).contains("v[2* h[3 4]]"), "{}", now(m.tree()));
}

#[test]
fn a_put_of_a_yank_refused_for_nesting_leaves_no_place_behind() {
    let mut m = manager();
    run_drawn(
        &mut m,
        &["open", "open", "split v", "open", "focus parent", "yank"],
    );
    for _ in 0..10 {
        run_drawn(&mut m, &["split h", "layout tabbed", "open"]);
    }
    let before = m.state();
    let _ = m.command("put");
    assert_eq!(m.message(), Some("containers nest 10 deep at most"));
    let after = m.state();
    assert_eq!(after.places, before.places, "{:?}", after.places);
    assert_eq!(after.check(), Ok(()));
}

#[test]
fn restoring_a_deep_session_never_splits_tree_from_panes() {
    let mut a = manager();
    a.start();
    crate::support::ok(a.command("open"), "open");
    for _ in 0..10 {
        for c in ["split h", "layout tabbed", "open"] {
            crate::support::ok(a.command(c), c);
        }
    }
    let mut saved = a.state();
    saved.tree.split(ctm::Layout::SplitV);
    assert_eq!(saved.tree.check(), Ok(()));
    assert!(saved.tree.nesting() > ctm::tree::MAX_NESTING);
    let mut b = manager();
    b.start();
    for c in ["open", "open"] {
        crate::support::ok(b.command(c), c);
    }
    crate::support::ok(b.offer(saved), "offer");
    crate::support::ok(b.command("restore"), "restore");
    let shown: std::collections::BTreeSet<_> = b.tree().panes().into_iter().collect();
    assert!(
        b.state().panes.keys().all(|p| shown.contains(p)),
        "{}",
        now(b.tree())
    );
    assert_eq!(b.state().check(), Ok(()));
}

#[test]
fn a_pane_s_description_is_kept_and_read_but_never_shown() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let pane = focused(&m);
    assert!(m.command("describe tails the build's logs").is_ok());
    assert_eq!(
        m.pane_description(pane).as_deref(),
        Some("tails the build's logs")
    );
    let shown = crate::support::screen(&mut m, 80, 24);
    assert!(!shown.contains("tails"), "never on the screen: {shown}");
    // Kept with the session.
    let Some(text) = m.state().to_json() else {
        panic!("a session is JSON");
    };
    let Ok(read) = State::from_json(&text) else {
        panic!("its JSON reads back");
    };
    let mut again = manager();
    assert_eq!(again.restore(read), Ok(Vec::new()));
    assert_eq!(
        again.pane_description(focused(&again)).as_deref(),
        Some("tails the build's logs")
    );
    // Taken away by describe alone.
    assert!(m.command("describe").is_ok());
    assert_eq!(m.pane_description(pane), None);
}

#[test]
fn set_changes_a_setting_here_and_asks_the_host_to_keep_it() {
    let mut m = manager();
    assert!(!m.config().hints, "off by default");
    // A name alone: its value now, and what it takes.
    assert!(m.command("set hints").is_ok());
    assert_eq!(m.message(), Some("hints off (on, off)"));
    // A name and a value: set here, handed to the host to keep.
    let effects = m.command("set hints on").unwrap_or_default();
    assert!(m.config().hints);
    assert!(
        effects.contains(&Effect::Host("setting hints on".to_owned())),
        "{effects:?}"
    );
    let _ = m.command("set lines middle");
    assert_eq!(m.config().lines, ctm::config::Lines::Middle);
    // Refused, as the config refuses it: nothing set, nothing kept.
    let effects = m.command("set lines thick").unwrap_or_default();
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Host(_)))
    );
    assert!(
        m.message()
            .is_some_and(|said| said.contains("rounded, middle or edge"))
    );
    let _ = m.command("set nosuch on");
    assert!(
        m.message()
            .is_some_and(|said| said.starts_with("no setting nosuch: theme, statusbars")),
        "{:?}",
        m.message()
    );
    // Every setting with its value, in the command line's completions.
    press(&mut m, "colon");
    crate::support::type_in(&mut m, "set ");
    let shown = crate::support::screen(&mut m, 100, 40);
    assert!(
        shown.contains("set hints") && shown.contains("on · on|off"),
        "{shown}"
    );
    press(&mut m, "Escape colon");
    crate::support::type_in(&mut m, "set lines ");
    let shown = crate::support::screen(&mut m, 100, 40);
    assert!(
        shown.contains("set lines edge") && shown.contains("set lines middle"),
        "{shown}"
    );
}

#[test]
fn a_workspace_made_by_going_to_it_starts_with_a_pane() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(m.command("workspace 2").is_ok());
    assert_eq!(
        m.tree().tiled(2).len(),
        1,
        "a pane of the default component"
    );
    assert_eq!(
        m.tree()
            .focused()
            .and_then(|pane| m.tree().workspace_of(pane)),
        Some(2),
        "focused"
    );
    // Back to one that is there: nothing more opened, on either.
    assert!(m.command("workspace 1").is_ok());
    assert!(m.command("workspace 2").is_ok());
    assert_eq!(m.tree().tiled(1).len(), 1);
    assert_eq!(m.tree().tiled(2).len(), 1);
    // `workspace new` opens its one pane, not two.
    assert!(m.command("workspace new").is_ok());
    assert_eq!(m.tree().tiled(3).len(), 1);
    // A pane sent to a workspace makes it without opening another.
    assert!(m.command("move container to workspace 5").is_ok());
    assert_eq!(m.tree().tiled(5).len(), 1);
}

#[test]
fn rank_walks_no_ranking_with_a_closed_pane_in_it() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let ok = |m: &mut ctm::Manager, line: &str| {
        m.command(line)
            .unwrap_or_else(|err| panic!("{line}: {err}"));
    };
    ok(&mut m, "rank less");
    let first = m.tree().focused();
    // The other pane closed while the walk's ranking is kept.
    let other = m
        .tree()
        .tiled(1)
        .into_iter()
        .find(|id| Some(*id) != first)
        .unwrap_or_else(|| panic!("two panes"));
    assert!(m.focus_pane(other));
    ok(&mut m, "kill");
    assert_eq!(m.tree().focused(), first);
    ok(&mut m, "rank more");
    assert_eq!(m.tree().focused(), first);
    assert_eq!(m.message(), Some("no other pane on this workspace"));
}
