//! The operator: each command a person's key, click, menu pick or
//! command line runs counts as their action, taken that way; what is
//! typed into a program never does. `operator off` learns nothing.

use crate::support::{manager_with, plain_manager, press, type_in};

fn report(m: &ctm::Manager) -> serde_json::Value {
    m.operator_report()
}

fn via(m: &ctm::Manager, how: &str) -> u64 {
    report(m)["via"][how].as_u64().unwrap_or(0)
}

#[test]
fn keys_and_the_command_line_count_and_typing_into_a_program_never() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    assert_eq!(via(&m, "key"), 2, "{}", report(&m));
    assert_eq!(report(&m)["last"], "open");
    // In INPUT the keys are the program's: entering and leaving count,
    // the typing between does not.
    press(&mut m, "i");
    type_in(&mut m, "secret");
    press(&mut m, "$mod+i");
    let actions: Vec<String> = m.state().model.operator.recent.iter().cloned().collect();
    assert_eq!(actions, ["open", "open", "mode input", "mode default"]);
    assert!(!report(&m).to_string().contains("secret"));
    // A command typed on the command line: the line's, as typed.
    press(&mut m, "colon");
    type_in(&mut m, "split v");
    press(&mut m, "Return");
    assert_eq!(via(&m, "line"), 1, "{}", report(&m));
    assert_eq!(report(&m)["last"], "split v");
    // Done the slow way, with a key: a slow path, its key named.
    assert_eq!(report(&m)["slow"][0]["action"], "split v");
    assert_eq!(report(&m)["slow"][0]["key"], "s");
}

#[test]
fn a_key_bound_to_nothing_is_a_miss_and_esc_after_an_action_a_slip() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    press(&mut m, "Escape");
    assert_eq!(report(&m)["slips"]["esc"], 1, "{}", report(&m));
    press(&mut m, "v F9");
    assert_eq!(report(&m)["misses"]["F9"], 1, "{}", report(&m));
    let events = m.take_operator_events();
    assert!(events.iter().any(|e| e.kind == "miss" && e.what == "F9"));
    assert!(m.take_operator_events().is_empty(), "taken once");
}

#[test]
fn the_next_action_is_predicted_and_shown_in_stats() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    for _ in 0..20 {
        press(&mut m, "Return Shift+q y");
    }
    // Fitted while the person pauses, never on a key.
    assert!(
        report(&m)["next"]["hmm"]
            .as_array()
            .is_some_and(Vec::is_empty)
    );
    std::thread::sleep(std::time::Duration::from_millis(1050));
    let _ = m.tick();
    let next = &report(&m)["next"];
    let first = |by: &str| next[by][0]["action"].as_str().unwrap_or("").to_owned();
    // After a kill, an open; both ways.
    assert_eq!(first("hmm"), "open", "{}", report(&m));
    assert_eq!(first("chain"), "open");
    let levels: Vec<String> = m.stats().into_iter().map(|level| level.level).collect();
    assert!(
        levels.iter().any(|l| l.contains("hidden Markov")),
        "{levels:?}"
    );
}

#[test]
fn operator_off_learns_nothing() {
    let mut m = manager_with("operator off\n");
    press(&mut m, "Return Return F9");
    assert_eq!(report(&m)["actions"], 0);
    assert_eq!(report(&m)["on"], false);
    assert_eq!(m.take_operator_events(), Vec::new());
    assert!(
        m.stats()
            .iter()
            .all(|level| !level.level.starts_with("operator"))
    );
}

#[test]
fn a_pick_in_the_picker_counts_as_a_finder_s_not_the_line_s() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    assert!(m.command("picker commands").is_ok());
    assert!(m.overlay_open());
    type_in(&mut m, "stats");
    press(&mut m, "Return");
    assert_eq!(via(&m, "line"), 0, "{}", report(&m));
    assert_eq!(via(&m, "finder"), 1, "{}", report(&m));
}

#[test]
fn a_chain_counts_its_parts_and_never_the_line_too() {
    let mut m = plain_manager();
    press(&mut m, "Return Return");
    press(&mut m, "colon");
    type_in(&mut m, "split v; split h");
    press(&mut m, "Return");
    let actions: Vec<String> = m.state().model.operator.recent.iter().cloned().collect();
    assert!(!actions.iter().any(|a| a.contains(';')), "{actions:?}");
    assert_eq!(
        actions.iter().filter(|a| a.starts_with("split")).count(),
        2,
        "{actions:?}"
    );
}

#[test]
fn a_leader_key_bound_to_nothing_is_a_miss() {
    let mut m = plain_manager();
    press(&mut m, "Return");
    press(&mut m, "space F9");
    let misses = report(&m)["misses"].to_string();
    assert!(misses.contains("F9"), "{}", report(&m));
}
