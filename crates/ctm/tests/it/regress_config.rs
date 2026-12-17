//! Regressions in the config, keys, commands and input: each test holds a
//! bug the bug hunt of 2026-11-28 found and that is fixed, its comment
//! saying what went wrong.

use ctm::{Chord, Command, Config, DEFAULT_MODE, Event, Key, Leader};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::support::{manager_with, press};

fn chord(text: &str) -> Chord {
    text.parse().unwrap_or(Chord::plain(Key::F(12)))
}

fn bound(config: &Config, keys: &str) -> Option<String> {
    config
        .binding(DEFAULT_MODE, &chord(keys))
        .map(ToString::to_string)
}

// 1. `bindsym Mod1+x` with $mod = Mod1 can never fire.
#[test]
fn mod1_binding_fires_when_mod_is_mod1() {
    let mut m = manager_with("set $mod Mod1\nbindsym Mod1+y mode \"resize\"\n");
    press(&mut m, "Alt+y");
    assert_eq!(m.mode(), "resize");
}

// 2. An upper-case key name is read as the lower-case key without
// Shift, so it silently replaces the lower-case binding.
#[test]
fn upper_case_key_does_not_replace_the_lower_case_binding() {
    let Ok(config) = crate::support::parse_i3("bindsym $mod+G kill\n") else {
        panic!("reads");
    };
    assert_eq!(bound(&config, "$mod+g").as_deref(), Some("map"));
}

#[test]
fn upper_case_leader_key_does_not_replace_the_find_group() {
    let Ok(config) = crate::support::parse_i3("leader F kill\n") else {
        panic!("reads");
    };
    assert!(matches!(
        config.leader.get(&Key::Char('f')),
        Some(Leader::Group(..))
    ));
}

// 2b. A non-ASCII upper-case letter stays upper case, which no event
// ever is (input lowercases it and adds Shift).
#[test]
fn non_ascii_upper_case_key_can_fire() {
    let mut m = manager_with("bindsym $mod+É mode \"resize\"\n");
    m.update(Event::Key(KeyEvent::new(
        KeyCode::Char('É'),
        KeyModifiers::ALT,
    )));
    assert_eq!(m.mode(), "resize");
}

// 3. `Shift+1` in a mode (no $mod) can never fire: the terminal sends
// `!` and only `$mod` reads it back as Shift+1.
#[test]
fn shift_digit_fires_in_a_mode_without_mod() {
    let mut m = manager_with(
        "bindsym $mod+z mode \"x\"\nmode \"x\" {\n bindsym Shift+1 mode \"resize\"\n}\n",
    );
    press(&mut m, "$mod+z");
    assert_eq!(m.mode(), "x");
    press(&mut m, "Shift+1"); // the support sends '!' with SHIFT
    assert_eq!(m.mode(), "resize");
}

// 3b. Bindings that can never fire are accepted.
#[test]
fn a_binding_that_can_never_fire_is_refused() {
    for text in [
        "bindsym $mod+! kill\n",           // rewritten to $mod+Shift+1
        "bindsym $mod+Shift+comma kill\n", // arrives as $mod+<
        "bindsym Shift+question kill\n",   // Shift is dropped from '?'
    ] {
        assert!(
            crate::support::parse_i3(text).is_err(),
            "{text:?} was taken"
        );
    }
}

// 4. `set $mod` with more than one word becomes a plain variable: taken
// silently, $mod stays Alt, and the error lands on a later line.
#[test]
fn set_mod_with_two_words_is_refused() {
    assert!(crate::support::parse_i3("set $mod Ctrl a\n").is_err());
}

#[test]
fn set_mod_with_two_words_is_named_on_its_own_line() {
    let err = crate::support::parse_i3("set $mod Ctrl a\nbindsym $mod+h kill\n");
    assert_eq!(err.map_err(|err| err.line).err(), Some(1));
}

// 5. Workspaces are numbered 1-10 (spec), yet 11 and more read.
#[test]
fn workspace_beyond_ten_is_refused() {
    for text in [
        "workspace 11",
        "workspace 65535",
        "move container to workspace 11",
        "workspace +5",
    ] {
        assert!(text.parse::<Command>().is_err(), "{text:?} was taken");
    }
    assert!(crate::support::parse_i3("workspace 11 far\n").is_err());
}

// 6. A colour with `+` signs reads (from_str_radix takes a sign).
#[test]
fn colour_with_signs_is_refused() {
    assert!(crate::support::parse_i3("client.focused #+1+2+3\n").is_err());
}

// 7. `mode ""` reads, but its text does not read back.
#[test]
fn mode_text_reads_back() {
    for text in ["mode \"\"", "mode \""] {
        let Ok(command) = text.parse::<Command>() else {
            continue;
        };
        assert_eq!(
            command.to_string().parse::<Command>(),
            Ok(command.clone()),
            "{text:?} -> {command}"
        );
    }
}

// 8. A block never closed is named at the last line of the text, not
// the line that opened it.
#[test]
fn an_unclosed_block_is_named_where_it_opens() {
    let err = crate::support::parse_i3("mode \"x\" {\n  bindsym h focus left\n\n# end\n\n");
    assert_eq!(err.map_err(|err| err.line).err(), Some(1));
}

// 9. A tab after `set` stops a variable being set again: the name is
// substituted with its old value.
#[test]
fn a_variable_set_with_a_tab_can_be_set_again() {
    let config = crate::support::parse_i3("set\t$t table\nset\t$t chart\nbindsym $mod+t open $t\n");
    let Ok(config) = config else {
        panic!("reads: {config:?}");
    };
    assert_eq!(bound(&config, "$mod+t").as_deref(), Some("open chart"));
}

// No panic on odd input.
#[test]
fn odd_input_never_panics() {
    let long = "x".repeat(100_000);
    let texts = [
        String::new(),
        "\n\n\n".to_owned(),
        "mode \"x {".to_owned(),
        "mode \"x\" {\nmode \"y\" {\n}\n}\n".to_owned(),
        "set $a $a\nbindsym $mod+t open $a\n".to_owned(),
        "set $a $b\nset $b $a\nbindsym $mod+t open $a$b$\n".to_owned(),
        "bindsym $mod+é open ünïcødé 名前\n".to_owned(),
        "bindsym $é+h kill\nset $ x\n$\n$$$\n".to_owned(),
        format!("bindsym $mod+t open {long}\n"),
        format!("{long}\n"),
        "client.focused #ééé\nclient.focused #\u{1F600}aa\n".to_owned(),
        "bindsym +++ kill\nbindsym $mod+ kill\nbindsym F255 kill\nbindsym F0 kill\n".to_owned(),
        "leader + +\nleader\u{0} kill\nleader f f f f f +a\n".to_owned(),
        "}\n{\nbar {\n}\n}\n".to_owned(),
        "workspace 99999999999 x\nworkspace -1 x\n".to_owned(),
        "\r\nbindsym $mod+h kill\r\n".to_owned(),
    ];
    for text in &texts {
        let _ = crate::support::parse_i3(text);
    }
    for text in ["", "+", "++", "+++", "$mod+", "F", "f0", "F99999", "\u{0}"] {
        let _ = text.parse::<Chord>();
        let _ = text.parse::<Key>();
        let _ = text.parse::<ctm::ModKey>();
    }
}

// A key bound by default ($mod+z) and again as i3 writes it, `Mod1+z`:
// the person's line wins.
#[test]
fn mod1_binding_replaces_the_default_mod_binding() {
    let mut m = manager_with("set $mod Mod1\nbindsym Mod1+z mode \"resize\"\n");
    press(&mut m, "Alt+z");
    assert_eq!(m.mode(), "resize");
}

#[test]
fn a_config_put_in_place_renames_only_what_it_changed() {
    let mut m = crate::support::manager_with("workspace 1 one\nworkspace 2 two\n");
    crate::support::press(&mut m, "$mod+Return");
    let _ = m.command("rename workspace to mine");
    let name = |m: &ctm::Manager, n: u16| m.tree().workspace(n).map(|ws| ws.name.clone());
    // The same config again (a key bound by a program): the rename kept.
    m.set_config(m.config().clone());
    assert_eq!(name(&m, 1).as_deref(), Some("mine"));
    // A config that renames 2 and drops 1's line: 2 renamed, 1 kept as
    // renamed at runtime.
    let config =
        crate::support::parse_i3("workspace 2 deux\n").unwrap_or_else(|err| panic!("{err:?}"));
    m.set_config(config);
    assert_eq!(name(&m, 1).as_deref(), Some("mine"));
    // Workspace 2 is made when gone to (empty, it went), named so.
    let _ = m.command("workspace 2");
    assert_eq!(name(&m, 2).as_deref(), Some("deux"));
    // Its line gone, a name the config gave goes with it.
    m.set_config(crate::support::i3_config());
    assert_eq!(name(&m, 2).as_deref().unwrap_or(""), "", "unnamed");
}
