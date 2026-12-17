//! A line's text is read as written: a command that takes the rest of
//! its line keeps its spaces and quotes (`exec printf 'a  b'`), and a
//! name given whole in quotes is the name (`workspace 2 "my mail"`), in
//! the config and on the command line alike.

use ctm::{Chord, Command, Config, DEFAULT_MODE, Key};

fn bound(config: &Config, keys: &str) -> Option<String> {
    let chord: Chord = keys.parse().unwrap_or(Chord::plain(Key::F(12)));
    config
        .binding(DEFAULT_MODE, &chord)
        .map(ToString::to_string)
}

fn parsed(text: &str) -> Config {
    crate::support::parse_i3(text).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn a_bound_command_keeps_the_spaces_written() {
    let config = parsed("bindsym x exec printf 'a  b'\nbindsym y pane send echo \"a  b\"\\n\n");
    assert_eq!(
        bound(&config, "x").as_deref(),
        Some("host exec printf 'a  b'")
    );
    assert_eq!(
        bound(&config, "y").as_deref(),
        Some("pane send echo \"a  b\"\\n")
    );
    let typed: Command = "pane send echo \"a  b\"\\n".parse().unwrap_or(Command::Nop);
    assert_eq!(
        typed.to_string(),
        "pane send echo \"a  b\"\\n",
        "the : line"
    );
    let typed: Command = "notify two  spaces".parse().unwrap_or(Command::Nop);
    assert_eq!(typed.to_string(), "notify info two  spaces");
}

#[test]
fn a_quoted_workspace_name_is_the_name() {
    let config = parsed("workspace 2 \"my mail\"\nset $ws \"3: web\"\nworkspace 3 $ws\n");
    assert_eq!(
        config.workspaces.get(&2).map(String::as_str),
        Some("my mail")
    );
    assert_eq!(
        config.workspaces.get(&3).map(String::as_str),
        Some("3: web")
    );
    let typed: Command = "rename workspace to \"my mail\""
        .parse()
        .unwrap_or(Command::Nop);
    assert_eq!(typed, Command::RenameWorkspace("my mail".to_owned()));
}

#[test]
fn a_timers_text_and_exec_and_a_panes_command_keep_their_spaces() {
    let config = parsed(
        "timer {\n text \"deep  work\"\n exec notify-send 'time  up'\n}\npane \"terminal\" {\n command gs pane send git  status\\n\n}\n",
    );
    assert_eq!(config.timer.text, "deep  work");
    assert_eq!(config.timer.exec.as_deref(), Some("notify-send 'time  up'"));
    let command = config
        .pane_commands
        .get("terminal")
        .and_then(|commands| commands.first())
        .map(|(_, command)| command.to_string());
    assert_eq!(command.as_deref(), Some("pane send git  status\\n"));
}
