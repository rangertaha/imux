//! The chrome, driven by keys: the picker, the command line, the leader,
//! settings, help, the map and the stats pane.

use ctm::{Effect, Focus, MapNode, PaneId, STATS};

use crate::shape::{now, shape};
use crate::support::{keys_of, manager, manager_with, press, screen, type_in};

fn focused(m: &ctm::Manager) -> PaneId {
    let Some(pane) = m.tree().focused() else {
        panic!("a pane has the focus");
    };
    pane
}

/// The row the map has selected: the one drawn as selected is the focused
/// node, so the focused node is what a test reads.
fn map_names(m: &ctm::Manager) -> Vec<String> {
    m.map()
        .into_iter()
        .map(|row| format!("{}{}", "  ".repeat(row.depth), row.name))
        .collect()
}

#[test]
fn a_session_starts_with_the_picker_and_nothing_open() {
    let mut m = manager();
    m.start();
    assert!(m.overlay_open());
    assert_eq!(m.chip(), "PROMPT");
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("Results") && shown.contains("Launch 2") && !shown.contains("Start"),
        "no session offered, no Start tab: {shown}"
    );
    assert_eq!(m.model().steps, 0, "opening it is not a step");
    press(&mut m, "Return");
    assert_eq!(
        now(m.tree()),
        "h[1*]",
        "the Launch tab's first entry opens a table"
    );
    assert!(!m.overlay_open());
}

#[test]
fn the_picker_offers_the_last_session_first() {
    let mut before = manager();
    press(&mut before, "$mod+Return $mod+Return");
    let mut m = manager();
    assert_eq!(m.offer(before.state()), Ok(()));
    m.start();
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("restore the last session") && shown.contains("2 panes"),
        "{shown}"
    );
    assert!(press(&mut m, "Return").contains(&Effect::Save));
    assert_eq!(now(m.tree()), "h[1 2*]");
}

#[test]
fn the_picker_finds_in_every_tab_and_shows_the_first_tab_with_a_match() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+2 $mod+Return $mod+d");
    type_in(&mut m, "table 1");
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("Open 1") && shown.contains("Launch 0"),
        "{shown}"
    );
    assert!(
        shown.contains("workspace 1"),
        "the Open tab is showing: {shown}"
    );
    press(&mut m, "Return");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (1, "h[1* 2]".to_owned()),
        "it goes to the pane"
    );
    press(&mut m, "$mod+d Tab");
    type_in(&mut m, "kil");
    press(&mut m, "Return");
    assert_eq!(now(m.tree()), "h[2*]", "the Commands tab ran kill");
    press(&mut m, "$mod+d Escape");
    assert_eq!(now(m.tree()), "h[2*]");
}

#[test]
fn the_picker_matches_names_only() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+d");
    type_in(&mut m, "workspace 1");
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("nothing matches"),
        "the pane's note says workspace 1, but a note is not a name: {shown}"
    );
}

#[test]
fn the_command_line_runs_what_is_typed() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return colon");
    assert!(m.overlay_open());
    type_in(&mut m, "kill");
    press(&mut m, "Return");
    assert_eq!(now(m.tree()), "h[1*]");
    press(&mut m, "colon");
    type_in(&mut m, "workspace 3");
    assert!(
        screen(&mut m, 80, 24).contains("workspace 3"),
        "a whole command is offered though no list has it"
    );
    press(&mut m, "Return");
    assert_eq!(m.tree().current(), 3);
    press(&mut m, "colon");
    type_in(&mut m, "zzz");
    press(&mut m, "Return");
    assert_eq!(m.message(), Some("no command \"zzz\""));
    press(&mut m, "colon BackSpace");
    assert!(!m.overlay_open(), "Backspace on an empty line leaves it");
}

#[test]
fn with_nothing_typed_the_command_line_lists_what_usually_comes_next_first() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    for _ in 0..3 {
        press(&mut m, "$mod+w $mod+e");
    }
    press(&mut m, "$mod+w colon");
    let shown = screen(&mut m, 100, 24);
    let Some(first) = shown.lines().find(|line| line.contains("% next")) else {
        panic!("a likely command is listed: {shown}");
    };
    assert!(
        first.contains("layout toggle split") && first.contains("100% next"),
        "{first}"
    );
    press(&mut m, "Return");
    assert_eq!(
        m.message(),
        Some("Layout of the pane's container: split h"),
        "Enter runs the first"
    );
}

#[test]
fn the_leader_reads_its_keys_and_says_when_one_is_not_bound() {
    let mut m = manager();
    // The leader's own keys first, on every pane; the pane's a Tab away.
    press(&mut m, "$mod+Return Space");
    let shown = screen(&mut m, 80, 24);
    assert!(shown.contains("Actions [App] · Tab"), "{shown}");
    assert!(
        shown.contains("[App]") && shown.contains("+find") && shown.contains("s +session"),
        "{shown}"
    );
    press(&mut m, "f");
    assert!(screen(&mut m, 80, 24).contains("SPC f"));
    press(&mut m, "o");
    assert!(
        screen(&mut m, 80, 24).contains("Open 1"),
        "Space f o is the picker's Open tab"
    );
    // On the App tab, a key the leader has not.
    press(&mut m, "Escape Space z");
    assert_eq!(m.message(), Some("SPC z: not bound"));
    assert!(!m.overlay_open());
    press(&mut m, "Space BackSpace");
    assert!(!m.overlay_open());
    assert_eq!(
        m.model().keys.following("Space f"),
        [("Space f o".to_owned(), 1.0)]
    );
    assert_eq!(
        keys_of(&m, focused(&m)),
        "",
        "none of it reached the component"
    );
}

#[test]
fn the_leader_lists_the_likeliest_next_key_first() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let order = |m: &mut ctm::Manager| {
        press(m, "Space");
        let shown = screen(m, 80, 24);
        press(m, "Escape");
        (shown.find("g map"), shown.find("? help"))
    };
    let (map, help) = order(&mut m);
    assert!(help < map, "in the config's order at first");
    for _ in 0..2 {
        press(&mut m, "Space g Escape");
        assert!(!m.overlay_open(), "back to the tiling");
    }
    let (map, help) = order(&mut m);
    assert!(map < help, "g has followed Space each time");
}

#[test]
fn settings_change_the_focused_container_s_layout_label_and_size() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+v $mod+Return $mod+a Space s comma",
    );
    let shown = screen(&mut m, 120, 24);
    assert!(
        shown.contains("Settings · [Node]  Colours · container vsplit (2)"),
        "{shown}"
    );
    press(&mut m, "Return");
    assert_eq!(
        now(m.tree()),
        "^v[t[1 2*]]",
        "Enter on layout takes the next one: the workspace stays a split, tabs in it"
    );
    press(&mut m, "j Return");
    type_in(&mut m, "desk");
    press(&mut m, "Return j + + Escape");
    let Some(Focus::Node(root)) = m.tree().scope() else {
        panic!("the container is still the focused node");
    };
    assert_eq!(m.container_name(root), "desk tabbed (2)");
    assert_eq!(m.tree().node(root).map(|node| node.weight), Some(1.5));
}

#[test]
fn label_opens_the_settings_on_the_label_with_what_it_is_now() {
    let mut m = manager();
    press(&mut m, "$mod+Return Space t l");
    type_in(&mut m, "the wire");
    press(&mut m, "Return");
    assert!(!m.overlay_open(), "named, closed");
    assert_eq!(m.pane_name(focused(&m)), "the wire");
    press(&mut m, "Space t l");
    let shown = screen(&mut m, 80, 24);
    assert!(shown.contains("label: the wire"), "{shown}");
    press(
        &mut m,
        "BackSpace BackSpace BackSpace BackSpace BackSpace Return",
    );
    assert_eq!(m.pane_name(focused(&m)), "the");
    press(&mut m, "Space t l Ctrl+u Return");
    assert_eq!(
        m.pane_name(focused(&m)),
        "Table 1",
        "an empty label takes the name away"
    );
    let mut empty = manager();
    press(&mut empty, "Space s comma");
    assert_eq!(empty.message(), Some("Nothing to configure"));
}

#[test]
fn help_lists_the_keys_of_the_config_the_leader_and_the_component() {
    let mut m = manager();
    press(&mut m, "$mod+Return ?");
    let shown = screen(&mut m, 120, 40);
    assert!(
        shown.contains("This pane | Tree") && shown.contains("go to that row"),
        "help opens on the pane's keys: {shown}"
    );
    // One tab on: This pane, Tree (Motions and Marks, with nothing in
    // them for this pane, are left out).
    press(&mut m, "Tab");
    let shown = screen(&mut m, 120, 40);
    assert!(
        shown.contains("Help · COMMAND") && shown.contains("↓|j") && shown.contains("focus left"),
        "{shown}"
    );
    let Some(top) = shown
        .lines()
        .position(|line| line.contains("Help · COMMAND"))
    else {
        panic!("{shown}");
    };
    let Some(left) = shown
        .lines()
        .nth(top)
        // Its rounded corner, its first cell.
        .and_then(|line| line.chars().position(|c| c == '╭'))
    else {
        panic!("{shown}");
    };
    assert_eq!(
        (top, left),
        (4, 12),
        "four fifths of the 120 by 40 screen, in its middle: {shown}"
    );
    press(&mut m, "Escape");
    assert!(!m.overlay_open());
    let rows = m.help();
    let has = |place: &str, keys: &str, does: &str| {
        rows.iter()
            .any(|row| row.place == place && row.keys == keys && row.does == does)
    };
    assert!(has("COMMAND", ":", "cmdline"));
    assert!(has("leader", "Space :", "cmdline"));
    // Keys that run the same command share a row: Shift+q|Ctrl+w c|….
    assert!(rows.iter().any(|row| row.place == "COMMAND"
        && row.does == "kill"
        && row.keys.split('|').any(|key| key == "Shift+q")));
    assert!(has("leader", "Space f o", "picker open"));
    assert!(has("Table · NORMAL", "3", "go to that row"));
    press(&mut m, "v");
    assert!(
        m.help().iter().any(|row| row.place == "VISUAL"
            && row.keys == "↓|j"
            && row.does == "focus sibling next")
    );
}

/// Workspace 1 holds `h[1 v[2 3]]`, workspace 2 pane 4, which has the
/// focus.
fn two_workspaces() -> ctm::Manager {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return $mod+2");
    m
}

#[test]
fn the_map_lists_every_workspace_s_tree() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+Shift+Space $mod+1");
    assert_eq!(
        map_names(&m),
        [
            "workspace 1",
            "  Table 1",
            "  container",
            "    Table 2",
            "    Table 3",
            "workspace 2",
            "  floating Table 4"
        ]
    );
    let whats: Vec<String> = m.map().into_iter().map(|row| row.what).collect();
    assert_eq!(whats[0], "hsplit · 2");
    assert_eq!(whats[6], "pane · table · floating");
    press(&mut m, "$mod+g");
    // Wide enough for the notes beside the preview.
    let shown = screen(&mut m, 160, 30);
    assert!(
        shown.contains("─ Map ─") && shown.contains("hjkl go") && shown.contains("└ Table 3"),
        "{shown}"
    );
    assert!(shown.contains("◂ focused"));
    // Wide, every key on its status line; at 80 columns the least needed
    // left out, the rest whole.
    assert!(
        shown.contains("send") && shown.contains("Esc back"),
        "{shown}"
    );
    let narrow = screen(&mut m, 80, 30);
    let Some(foot) = narrow.lines().find(|line| line.contains("hjkl go")) else {
        panic!("{narrow}");
    };
    assert!(
        foot.contains("HJKL mark") && foot.contains("Esc back") && !foot.contains("send"),
        "{narrow}"
    );
    // On the terminal's own background, as the bar is.
    let terminal = crate::support::terminal(&mut m, 80, 30);
    let buffer = terminal.backend().buffer();
    assert!(
        (0..80).all(|x| buffer[(x, 29)].bg == ratatui::style::Color::Reset),
        "{narrow}"
    );
}

#[test]
fn the_node_selected_in_the_map_is_the_focused_node_on_screen() {
    let mut m = two_workspaces();
    let steps = m.model().steps;
    press(&mut m, "$mod+g");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (2, "h[4*]".to_owned()),
        "it opens on the focused node"
    );
    press(&mut m, "Up");
    assert_eq!(now(m.tree()), "^h[4*]", "the workspace's root, as a unit");
    press(&mut m, "Up Up");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (1, "h[1 v[2* 3]]".to_owned()),
        "the screen follows"
    );
    press(&mut m, "Up");
    assert_eq!(
        now(m.tree()),
        "h[1 ^v[2* 3]]",
        "a container is focused as one"
    );
    assert_eq!(
        m.model().steps,
        steps + 1,
        "only opening the map was a step"
    );
    press(&mut m, "Escape");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (2, "h[4*]".to_owned()),
        "Escape puts the focus back"
    );
    assert_eq!(m.model().steps, steps + 1);
}

#[test]
fn enter_in_the_map_stays_on_the_node_and_remembers_where_it_came_from() {
    let mut m = two_workspaces();
    let steps = m.model().steps;
    press(&mut m, "$mod+g Up Up Up Return");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (1, "h[1 v[2* 3]]".to_owned())
    );
    assert_eq!(m.tree().previous(), Some(2));
    assert_eq!(
        m.model().steps,
        steps + 2,
        "one step: from where the map opened to where it closed"
    );
    assert!(m.command("workspace back_and_forth").is_ok());
    assert_eq!(m.tree().current(), 2);
}

#[test]
fn the_map_moves_by_vim_s_keys_and_has_no_search() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+g");
    // The rows: workspace 1, Table 1, container, Table 2, Table 3,
    // workspace 2, floating Table 4 (on).
    press(&mut m, "k k");
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (1, "h[1 v[2 3*]]".to_owned()),
        "k goes up a row"
    );
    press(&mut m, "h");
    assert_eq!(now(m.tree()), "h[1 ^v[2 3*]]", "h to the parent");
    press(&mut m, "l");
    assert_eq!(now(m.tree()), "h[1 v[2* 3]]", "l to the first child");
    press(&mut m, "g g");
    assert_eq!(now(m.tree()), "^h[1 v[2* 3]]", "gg to the first row");
    press(&mut m, "Shift+g");
    assert_eq!(m.tree().current(), 2, "G to the last");
    press(&mut m, "j");
    assert_eq!(m.tree().current(), 2, "j stays on the last");
    // A letter is a key, never typed into a search.
    let shown = screen(&mut m, 120, 30);
    assert!(!shown.contains("> find"), "{shown}");
    assert!(shown.contains("HJKL mark"), "{shown}");
}

#[test]
fn shift_hjkl_marks_nodes_in_the_map_and_y_yanks_them_all() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+g g g j");
    // From Table 1, J marks it and the container passed onto.
    press(&mut m, "Shift+j");
    let shown = screen(&mut m, 120, 30);
    assert!(shown.contains("2 marked"), "{shown}");
    // Back over the container takes its mark off.
    press(&mut m, "Shift+k");
    assert!(screen(&mut m, 120, 30).contains("1 marked"));
    press(&mut m, "Shift+j Shift+j y");
    assert!(
        m.message()
            .is_some_and(|said| said.starts_with("Yanked 3 panes")),
        "Table 1 and the container (holding Table 2 and 3), the pane in it once: {:?}",
        m.message()
    );
    // Esc takes marks off first, then closes.
    press(&mut m, "Shift+j Escape");
    assert!(m.overlay_open());
    press(&mut m, "Escape");
    assert!(!m.overlay_open());
}

#[test]
fn the_map_deletes_and_puts_nodes_and_visual_mode_does_not() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+g g g j d");
    assert_eq!(
        shape(m.tree(), 1),
        "h[v[2 3*]]",
        "Table 1 taken out, the focus on the pane focused before it"
    );
    // To workspace 2's floating Table 4, and put after it there.
    press(&mut m, "Shift+g p");
    assert_eq!(m.tree().current(), 2);
    let put = crate::support::some(m.tree().focused(), "the pane put");
    assert_eq!(m.tree().workspace_of(put), Some(2), "put on workspace 2");
    press(&mut m, "Return");
    // VISUAL keeps its motions and has no y, d or p.
    press(&mut m, "v y");
    assert!(
        m.message()
            .is_some_and(|said| said.contains("no key in VISUAL")),
        "{:?}",
        m.message()
    );
}

#[test]
fn the_selected_node_moves_from_the_map_by_the_same_keys_and_rules() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+g k k");
    press(&mut m, "$mod+Shift+h");
    assert_eq!(
        now(m.tree()),
        "h[1 3* v[2]]",
        "out of its container, which stays with one, as in i3"
    );
    assert!(m.overlay_open(), "the map stays open");
    let shown = screen(&mut m, 90, 30);
    assert!(
        shown.contains("Moved the pane left out of its container"),
        "{shown}"
    );
    press(&mut m, "$mod+Shift+2");
    assert_eq!(
        shape(m.tree(), 2),
        "h[4 3*]",
        "sent to workspace 2, and still the selected node"
    );
    assert_eq!(m.tree().current(), 2);
    press(&mut m, "Escape");
    assert_eq!(
        now(m.tree()),
        "h[4 3*]",
        "Escape after a move stays where the move left it"
    );
    assert_eq!(
        m.model().commands.following("move left"),
        [("move container to workspace 2".to_owned(), 1.0)]
    );
}

#[test]
fn an_empty_workspace_the_map_opened_on_stays_listed_until_the_map_closes() {
    let mut m = two_workspaces();
    // Workspace 3 made with a pane of its own, closed: empty, showing.
    press(&mut m, "$mod+3 $mod+Shift+q $mod+g");
    assert!(map_names(&m).contains(&"workspace 3".to_owned()));
    press(&mut m, "Up");
    assert_eq!(m.tree().current(), 2);
    assert!(
        map_names(&m).contains(&"workspace 3".to_owned()),
        "though it is empty and no longer showing"
    );
    assert!(matches!(
        m.map().first().map(|row| row.node),
        Some(MapNode::Node(_))
    ));
    press(&mut m, "Return");
    assert!(
        m.tree().workspace(3).is_none(),
        "and goes once the map has closed"
    );
}

#[test]
fn stats_opens_the_model_in_a_floating_pane_or_goes_to_the_one_open() {
    let mut m = manager();
    press(
        &mut m,
        "$mod+Return $mod+Return $mod+h $mod+l $mod+h Space s s",
    );
    assert_eq!(now(m.tree()), "h[1 2] ~3*");
    assert_eq!(m.pane_component(focused(&m)), Some(STATS));
    assert_eq!(m.pane_name(focused(&m)), "Stats 3");
    let stats = m.stats();
    assert_eq!(
        stats[0].from.as_deref(),
        Some("Table 1"),
        "it reports on the pane under it, not on itself"
    );
    let shown = screen(&mut m, 100, 80);
    assert!(
        shown.contains("NODES") && shown.contains("next from Table 1") && shown.contains("KEYS"),
        "{shown}"
    );
    assert!(
        shown.contains("Alt+h"),
        "keys are named with the real modifier: {shown}"
    );
    assert!(m.command("focus mode_toggle").is_ok(), "back to the tiling");
    assert!(m.command("stats").is_ok());
    assert_eq!(now(m.tree()), "h[1 2] ~3*", "the one open gets the focus");
    assert_eq!(m.message(), Some("Stats"));
    press(&mut m, "$mod+Shift+Space");
    assert_eq!(
        now(m.tree()),
        "h[1 3* 2]",
        "it is a pane like any other: tiled"
    );
    let mut again = manager();
    assert_eq!(again.restore(m.state()), Ok(Vec::new()));
    assert_eq!(
        again.pane_component(focused(&again)),
        Some(STATS),
        "and restored with the layout"
    );
    press(&mut again, "$mod+Shift+q");
    assert_eq!(
        now(again.tree()),
        "h[1* 2]",
        "the focus back on the pane focused before it, as i3's focus stack has it"
    );
}

#[test]
fn the_picker_does_not_offer_the_stats_component_to_launch() {
    let mut m = manager();
    press(&mut m, "$mod+d");
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("Launch 2") && !shown.contains("Stats"),
        "table and chart only: {shown}"
    );
}

#[test]
fn the_mod_key_that_exits_leaves_from_inside_any_overlay() {
    for open in [
        "",
        "$mod+Return $mod+d",
        "$mod+Return $mod+g",
        "$mod+Return colon",
        "$mod+Return Space",
        "$mod+Return ?",
    ] {
        let mut m = manager();
        m.start();
        press(&mut m, open);
        assert!(m.overlay_open(), "{open:?} leaves an overlay open");
        assert!(
            press(&mut m, "$mod+Shift+e").contains(&Effect::Exit),
            "from {open:?}"
        );
    }
    let mut prefixed = crate::support::manager_with("set $mod Ctrl+a\n");
    prefixed.start();
    assert!(
        press(&mut prefixed, "Ctrl+a Shift+e").contains(&Effect::Exit),
        "with a prefix too"
    );
    let mut typing = manager();
    typing.start();
    press(&mut typing, "Shift+e");
    assert!(
        typing.overlay_open(),
        "without $mod it is a letter typed into the picker"
    );
}

#[test]
fn the_leader_has_the_layouts_and_the_tree_s_modes() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return Space l");
    let shown = screen(&mut m, 80, 24);
    assert!(
        shown.contains("split v") && shown.contains("layout tabbed"),
        "{shown}"
    );
    press(&mut m, "v");
    press(&mut m, "Space l e");
    assert_eq!(m.mode(), "default");
    press(&mut m, "Space m r");
    assert_eq!(m.mode(), "resize");
}

#[test]
fn esc_in_command_goes_up_a_level_and_shift_a_comes_back_down() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    let pane = m.tree().focused();
    assert!(m.tree().scoped_container().is_none());
    press(&mut m, "Escape");
    assert!(m.tree().scoped_container().is_some(), "up: the container");
    press(&mut m, "Shift+a");
    assert!(m.tree().scoped_container().is_none(), "down: the pane");
    assert_eq!(m.tree().focused(), pane);
    // In INPUT, Esc is the pane's: not up.
    press(&mut m, "i Escape");
    assert!(m.tree().scoped_container().is_none());
}

#[test]
fn what_was_picked_in_a_finder_comes_first_next_time() {
    let mut m = manager();
    press(&mut m, "$mod+d");
    assert!(
        screen(&mut m, 80, 24).contains(">Table"),
        "Table first at the start"
    );
    type_in(&mut m, "chart");
    press(&mut m, "Return");
    assert!(!m.overlay_open());
    press(&mut m, "$mod+d");
    let shown = screen(&mut m, 80, 24);
    assert!(shown.contains(">Chart"), "picked, so first: {shown}");
    // What was typed comes back with Ctrl+Up.
    press(&mut m, "Ctrl+Up");
    assert!(
        screen(&mut m, 80, 24).contains("> chart"),
        "the query recalled"
    );
}

#[test]
fn enter_runs_the_row_moved_to_not_the_line_typed() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    // `split` is vim's: `split v; open`, a pane below.
    press(&mut m, ":");
    type_in(&mut m, "split");
    press(&mut m, "Return");
    assert_eq!(m.tree().panes().len(), 2, "the line typed, as typed");
    // The next row (Ctrl+n), then Enter: that row,
    // which is no `split v; open`.
    press(&mut m, ":");
    type_in(&mut m, "split");
    press(&mut m, "Ctrl+n Return");
    assert_eq!(m.tree().panes().len(), 2, "the row picked, opening none");
}

#[test]
fn the_host_s_way_out_leaves_from_inside_an_overlay_as_exit_does() {
    let mut m = crate::support::manager_with("bindsym $mod+Shift+e host bye\n");
    press(&mut m, "$mod+Return ?");
    assert!(m.overlay_open(), "help is open");
    let effects = press(&mut m, "$mod+Shift+e");
    assert!(
        effects.contains(&Effect::Host("bye".to_owned())),
        "{effects:?}"
    );
}

#[test]
fn help_counts_its_matches_out_of_every_tab_it_searches() {
    let mut m = manager();
    press(&mut m, "$mod+Return ?");
    let count = |m: &mut ctm::Manager| -> (usize, usize) {
        let shown = screen(m, 100, 40);
        let at = shown
            .find(" / ")
            .unwrap_or_else(|| panic!("a count: {shown}"));
        let before: String = shown[..at]
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let after: String = shown[at + 3..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (before.parse().unwrap_or(0), after.parse().unwrap_or(0))
    };
    let (_, tab_total) = count(&mut m);
    type_in(&mut m, "a");
    let (found, total) = count(&mut m);
    assert!(found <= total, "{found} / {total}");
    assert!(total > tab_total, "every tab's rows while finding");
}

#[test]
fn enter_on_nothing_found_in_the_menu_closes_it_as_every_finder() {
    let mut m = manager();
    press(&mut m, "$mod+Return Space s m /");
    type_in(&mut m, "zzqqxx");
    assert!(m.overlay_open());
    press(&mut m, "Return");
    assert!(!m.overlay_open(), "closed: {}", screen(&mut m, 100, 30));
    // And what was typed kept, as every finder keeps it: Ctrl+Up again.
    press(&mut m, "Space s m / Ctrl+Up");
    let shown = screen(&mut m, 100, 30);
    assert!(shown.contains("zzqqxx"), "{shown}");
}

#[test]
fn the_map_previews_a_container_and_names_its_send_keys_as_bound() {
    let mut m = manager_with("set $mod Ctrl+a\n");
    press(&mut m, "Ctrl+a Return Ctrl+a Return");
    assert!(m.command("map").is_ok());
    // Up to the workspace row, first: what it holds.
    press(&mut m, "g g");
    let shown = screen(&mut m, 120, 30);
    assert!(shown.contains("workspace 1"), "{shown}");
    // Its panes laid out over the workspace's area, each boxed and
    // named, above the panel.
    let above: String = shown.lines().take(8).collect::<Vec<_>>().join("\n");
    assert!(
        above.contains(" Table 1 ") && above.contains(" Table 2 "),
        "{shown}"
    );
    assert!(shown.contains("Ctrl+a Shift+1…0 send"), "{shown}");
}

#[test]
fn enter_after_tab_runs_the_completion_not_a_row_of_tab_s_list() {
    let mut m = manager();
    press(&mut m, "$mod+Return :");
    type_in(&mut m, "k");
    // Tab to a completion past the first: the line is it.
    press(&mut m, "Tab Tab");
    let shown = screen(&mut m, 100, 30);
    let line = shown
        .lines()
        .find(|line| line.starts_with(':'))
        .unwrap_or_default()
        .trim_end_matches(['│', ' '])
        .trim_start_matches(':')
        .to_owned();
    press(&mut m, "Return");
    assert_eq!(line, "lock", "{shown}");
    assert_eq!(m.message(), Some("locked: it stays where it is"));
    assert_eq!(now(m.tree()), "h[1*]", "no layout changed");
}

#[test]
fn a_chooser_that_makes_one_says_how_and_enter_on_a_new_name_makes_it() {
    let mut m = manager();
    // In INPUT the pane's own keys: Ctrl+o its chooser.
    press(&mut m, "$mod+Return i Ctrl+o");
    assert!(m.overlay_open(), "the chooser");
    type_in(&mut m, "delta");
    let shown = screen(&mut m, 100, 30);
    assert!(shown.contains("Alt+Return makes “delta”"), "{shown}");
    press(&mut m, "Return");
    assert!(!m.overlay_open());
    assert_eq!(m.pane_name(focused(&m)), "new delta");
}

#[test]
fn enter_with_rows_ticked_picks_them_though_what_is_typed_matches_none() {
    let mut m = manager();
    press(&mut m, "$mod+Return i Ctrl+k Tab");
    assert!(m.overlay_open(), "the chooser, alpha ticked");
    // Typed on to a word none has: Enter still gives what was ticked.
    type_in(&mut m, "delta");
    press(&mut m, "Return");
    assert!(!m.overlay_open());
    assert_eq!(m.pane_name(focused(&m)), "alpha");
}

#[test]
fn colours_kept_stay_when_the_config_is_read_again() {
    let mut m = manager();
    press(&mut m, "$mod+Return Space s comma Tab");
    let shown = screen(&mut m, 120, 24);
    assert!(shown.contains("Ctrl+s keeps"), "{shown}");
    let before = *m.theme();
    press(&mut m, "t Ctrl+s");
    let kept = *m.theme();
    assert_ne!(kept, before, "t chose another theme");
    assert!(
        m.message().is_some_and(|said| said.contains("theme ")),
        "{:?}",
        m.message()
    );
    m.set_config(crate::support::i3_config());
    assert_eq!(*m.theme(), kept, "a reload keeps it");
}

#[test]
fn help_lists_the_key_sequences_and_the_containers_keys_too() {
    let m = crate::support::manager_with(
        "bindsym bracketright e errors next\ntabbed bindsym Left tab previous\n",
    );
    let rows = m.help();
    let has = |place: &str, keys: &str, does: &str| {
        rows.iter()
            .any(|row| row.place == place && row.keys == keys && row.does == does)
    };
    assert!(has("COMMAND", "] e", "errors next"), "{rows:#?}");
    // An arrow drawn as its arrow, its letter twin (the default
    // config's h) on the same row.
    assert!(
        rows.iter().any(|row| row.place == "tabbed containers"
            && row.keys.split('|').next() == Some("←")
            && row.does == "tab previous"),
        "{rows:#?}"
    );
    let next = crate::support::some("errors next".parse().ok(), "a command");
    assert_eq!(
        m.key_of(&next).as_deref(),
        Some("] e"),
        "a command a sequence runs has a key"
    );
}

#[test]
fn a_colour_reset_shows_the_config_s_as_keeping_it_would() {
    let mut m = crate::support::manager_with("theme amber\n");
    let configured = *m.theme();
    let first = crate::support::some(ctm::Role::all().next(), "a role");
    // `r` on the first role: the config's amber shows, not tron's.
    press(&mut m, "$mod+Return Space s comma Tab r");
    assert_eq!(m.theme().colour(first), configured.colour(first));
}

#[test]
fn a_colour_reset_kept_is_the_config_s_own_line_as_it_showed() {
    let mut m = crate::support::manager_with("theme amber\nclient.focused #ff0000\n");
    let focused = ctm::Role::Focused;
    let configured = m.theme().colour(focused);
    assert_eq!(configured, ratatui::style::Color::Rgb(0xff, 0, 0));
    press(&mut m, "$mod+Return Space s comma Tab");
    assert_eq!(ctm::Role::all().next(), Some(focused), "on the first role");
    press(&mut m, "r");
    assert_eq!(m.theme().colour(focused), configured, "shown");
    press(&mut m, "Ctrl+s");
    assert_eq!(m.theme().colour(focused), configured, "kept as shown");
    m.set_config(m.config().clone());
    assert_eq!(m.theme().colour(focused), configured, "and over a reload");
}

#[test]
fn an_overlay_opened_over_another_closes_it_as_any_way_out_would() {
    let mut m = two_workspaces();
    press(&mut m, "$mod+g Up Up Up");
    assert_eq!(m.tree().current(), 1, "browsed to workspace 1");
    // Help opened from outside (a program's command) over the map: the
    // map closed as Escape closes it, the focus back where it opened.
    assert!(m.command("help").is_ok());
    assert_eq!(
        (m.tree().current(), now(m.tree())),
        (2, "h[4*]".to_owned()),
        "the map's browsing undone"
    );
    assert_eq!(m.chip(), "HELP");
}

#[test]
fn nothing_opens_over_the_timer() {
    let mut m = two_workspaces();
    assert!(m.command("timer 5m").is_ok());
    let chip = m.chip();
    let _ = m.command("help");
    assert_eq!(m.chip(), chip, "the timer still holds the screen");
    // Nor does a restore close it: it is no view of the session replaced.
    let state = m.state();
    assert!(m.restore(state).is_ok());
    assert_eq!(m.chip(), chip, "the timer stays through a restore");
}

#[test]
fn settings_change_a_locked_container_no_more_than_its_commands_do() {
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return $mod+v $mod+Return $mod+a");
    press(&mut m, "Space t x");
    assert!(m.tree().focused_lock().is_some(), "{:?}", m.message());
    let locked = now(m.tree());
    press(&mut m, "Space s comma Return");
    assert_eq!(
        now(m.tree()),
        locked,
        "its layout kept, as :layout keeps it"
    );
    press(&mut m, "Escape");
}

#[test]
fn tab_narrows_help_s_search_to_a_tab() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(m.command("help").is_ok());
    type_in(&mut m, "a");
    let every = screen(&mut m, 100, 40);
    press(&mut m, "Tab");
    let narrowed = screen(&mut m, 100, 40);
    assert_ne!(every, narrowed, "Tab shows another tab's matches");
}

#[test]
fn tab_completes_a_pane_s_own_command_to_its_name_whatever_it_runs() {
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(m.command("define tq cmdline timer").is_ok());
    press(&mut m, ":");
    type_in(&mut m, "tq");
    press(&mut m, "Tab");
    let shown = screen(&mut m, 100, 30);
    let line = shown
        .lines()
        .find(|line| line.starts_with(':'))
        .unwrap_or_default()
        .trim_end_matches(['│', ' '])
        .trim_start_matches(':')
        .to_owned();
    assert_eq!(line, "tq", "{shown}");
}

/// q closes the map as Esc does, the browsing undone.
#[test]
fn q_in_the_map_puts_the_focus_back() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "$mod+Return $mod+Return");
    let before = m.tree().focused();
    crate::support::press(&mut m, "$mod+g k");
    assert_ne!(m.tree().focused(), before, "browsing moved the focus");
    crate::support::press(&mut m, "q");
    assert!(!m.overlay_open());
    assert_eq!(m.tree().focused(), before, "put back");
}

/// The menu's item of the workspace showing is where it is: Enter on it
/// leaves the workspace as it is (`workspace N` on it would go back).
#[test]
fn the_menus_current_workspace_does_nothing() {
    let mut m = crate::support::manager();
    crate::support::press(&mut m, "$mod+Return $mod+2 $mod+Return $mod+1");
    assert_eq!(m.tree().current(), 1);
    let _ = m.command("menu workspace");
    crate::support::press(&mut m, "Return");
    assert_eq!(m.tree().current(), 1, "still on the one showing");
}

/// A host whose command takes arguments it completes (imux's `trigger
/// NAME key=value`): Tab puts its completions in the line.
mod host_completes {
    use std::borrow::Cow;

    use ctm::{Component, Components, Manager, PaneView};
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    use crate::support::{press, screen, type_in};

    struct Blank;

    impl Component for Blank {
        fn title(&self) -> Cow<'_, str> {
            Cow::Borrowed("blank")
        }
        fn render(&mut self, _: Rect, _: &mut Buffer, _: &PaneView<'_>) {}
    }

    struct Parts;

    impl Components for Parts {
        fn names(&self) -> Vec<String> {
            vec!["blank".to_owned()]
        }
        fn default_name(&self) -> String {
            "blank".to_owned()
        }
        fn title(&self, _: &str) -> Option<String> {
            Some("Blank".to_owned())
        }
        fn create(&mut self, _: &str, _: Option<&serde_json::Value>) -> Option<Box<dyn Component>> {
            Some(Box::new(Blank))
        }
        fn commands(&self) -> Vec<String> {
            vec!["trigger".to_owned()]
        }
        fn complete(&self, line: &str) -> Vec<(String, String)> {
            match line.trim_start() {
                "trigger de" => vec![("trigger deploy ".to_owned(), "ship it".to_owned())],
                "trigger deploy " => vec![("trigger deploy env=".to_owned(), "string".to_owned())],
                _ => Vec::new(),
            }
        }
    }

    /// The command line's text, as drawn.
    fn line(m: &mut Manager) -> String {
        let shown = screen(m, 100, 30);
        shown
            .lines()
            .find(|line| line.starts_with(':'))
            .unwrap_or_default()
            .trim_end_matches(['│', ' '])
            .trim_start_matches(':')
            .to_owned()
    }

    #[test]
    fn tab_completes_a_host_command_s_arguments_as_the_host_says() {
        let mut m = Manager::new(crate::support::i3_config(), Box::new(Parts));
        press(&mut m, "$mod+Return");
        press(&mut m, ":");
        type_in(&mut m, "trigger de");
        let shown = screen(&mut m, 100, 30);
        assert!(shown.contains("ship it"), "its note shown: {shown}");
        press(&mut m, "Tab");
        assert_eq!(line(&mut m), "trigger deploy");
        press(&mut m, "Escape");
        press(&mut m, ":");
        type_in(&mut m, "trigger deploy ");
        press(&mut m, "Tab");
        assert_eq!(line(&mut m), "trigger deploy env=");
    }
}

/// Rows that change while the chooser is open (the sessions that
/// answer): one above the selection gone, Enter picks the row that was
/// selected, never the next one down.
#[test]
fn a_row_gone_above_the_selection_leaves_it_on_its_row() {
    use std::cell::RefCell;
    use std::rc::Rc;
    struct Changing(Rc<RefCell<Vec<&'static str>>>);
    impl ctm::ChooserSource for Changing {
        fn title(&self) -> String {
            "Sessions".to_owned()
        }
        fn rows(&mut self, _: &str) -> Vec<ctm::Choice> {
            self.0
                .borrow()
                .iter()
                .map(|word| ctm::Choice {
                    id: (*word).to_owned(),
                    label: (*word).to_owned(),
                    note: String::new(),
                    ticked: false,
                    tone: ctm::Tone::Plain,
                    chip: String::new(),
                })
                .collect()
        }
        fn pick(&mut self, ids: Vec<String>) -> ctm::Outcome {
            ctm::Outcome::Run(ctm::Command::Label(Some(ids.join(","))))
        }
    }
    let words = Rc::new(RefCell::new(vec!["one", "two", "three"]));
    let mut m = manager();
    press(&mut m, "$mod+Return");
    m.choose(Box::new(Changing(Rc::clone(&words))));
    press(&mut m, "Down");
    screen(&mut m, 80, 20);
    words.borrow_mut().remove(0);
    press(&mut m, "Return");
    assert_eq!(m.pane_name(focused(&m)), "two");
}
