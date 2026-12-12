//! The state file: written whole, read back, and set aside when it does
//! not read.

use ctm::StateError;
use ctm::persist::{Loaded, load, save};

use crate::shape::now;
use crate::support::{manager, press};

#[test]
fn a_saved_session_is_read_back() {
    let Ok(folder) = tempfile::tempdir() else {
        panic!("a folder for the test");
    };
    let path = folder.path().join("nested").join("state.json");
    assert!(matches!(load(&path), Ok(Loaded::Missing)));
    let mut m = manager();
    press(&mut m, "$mod+Return $mod+Return");
    assert!(save(&path, &m.state()).is_ok(), "the folder is made");
    let Ok(Loaded::Session(state)) = load(&path) else {
        panic!("the session reads back");
    };
    assert_eq!(now(&state.tree), "h[1 2*]");
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap_or(folder.path()))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["state.json"], "nothing is left beside it");
}

#[test]
fn a_file_that_does_not_read_is_set_aside_and_named() {
    let Ok(folder) = tempfile::tempdir() else {
        panic!("a folder for the test");
    };
    let path = folder.path().join("state.json");
    assert!(std::fs::write(&path, "{\"version\": 1, \"tree\": 7}").is_ok());
    let Ok(Loaded::SetAside { to, why }) = load(&path) else {
        panic!("the file is set aside");
    };
    assert!(matches!(why, StateError::Unreadable { line: 1, .. }));
    assert_eq!(
        to.file_name().and_then(|name| name.to_str()),
        Some("state.json.unreadable")
    );
    assert!(to.exists() && !path.exists());
    assert!(
        matches!(load(&path), Ok(Loaded::Missing)),
        "the next save starts afresh"
    );
}

#[test]
#[cfg(unix)]
fn a_saved_session_is_the_person_s_alone() {
    use std::os::unix::fs::PermissionsExt;
    let Ok(folder) = tempfile::tempdir() else {
        panic!("a folder for the test");
    };
    let path = folder.path().join("state.json");
    let mut m = manager();
    press(&mut m, "$mod+Return");
    // Over an old one any could read, too.
    assert!(std::fs::write(&path, "{}").is_ok());
    assert!(std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).is_ok());
    assert!(save(&path, &m.state()).is_ok());
    let mode = std::fs::metadata(&path).map(|meta| meta.permissions().mode() & 0o777);
    assert_eq!(mode.ok(), Some(0o600));
}

/// `text`, a saved session with one pane, its pane put `depth`
/// containers down a chain under its workspace's root.
fn nested(text: &str, depth: usize) -> String {
    use serde_json::{Value, json};
    let Ok(mut doc) = serde_json::from_str::<Value>(text) else {
        panic!("the session is JSON");
    };
    let Some(nodes) = doc["tree"]["nodes"].as_array_mut() else {
        panic!("the arena is a list of slots");
    };
    // Slot 1 the root, slot 2 its pane; the chain goes in after them.
    let first = nodes.len();
    let key = |idx: usize| json!({ "idx": idx, "version": 1 });
    for level in 0..depth {
        let idx = first + level;
        let parent = if level == 0 { 1 } else { idx - 1 };
        let child = if level + 1 == depth { 2 } else { idx + 1 };
        nodes.push(json!({
            "value": {
                "parent": key(parent),
                "weight": 1.0,
                "kind": { "container": {
                    "layout": if level % 2 == 0 { "splitv" } else { "splith" },
                    "children": [key(child)],
                    "focus": 0, "label": null, "last_split": null,
                } },
            },
            "version": 1,
        }));
    }
    nodes[1]["value"]["kind"]["container"]["children"] = json!([key(first)]);
    nodes[2]["value"]["parent"] = key(first + depth - 1);
    doc.to_string()
}

#[test]
fn a_session_nested_too_deep_is_set_aside_as_one_that_does_not_read() {
    let Ok(folder) = tempfile::tempdir() else {
        panic!("a folder for the test");
    };
    let path = folder.path().join("state.json");
    let mut m = manager();
    press(&mut m, "$mod+Return");
    let Some(text) = m.state().to_json() else {
        panic!("the session is JSON");
    };
    // A chain a few deep reads: the fixture is a session ctm takes.
    assert!(std::fs::write(&path, nested(&text, 3)).is_ok());
    assert!(
        matches!(load(&path), Ok(Loaded::Session(_))),
        "three deep reads"
    );
    assert!(std::fs::write(&path, nested(&text, 1000)).is_ok());
    let Ok(Loaded::SetAside { to, why }) = load(&path) else {
        panic!("the file is set aside");
    };
    assert!(
        matches!(&why, StateError::Tree(invalid) if invalid.0.contains("deep")),
        "{why}"
    );
    assert!(to.exists() && !path.exists());
}

#[test]
fn a_save_that_fails_leaves_no_part_behind() {
    let Ok(folder) = tempfile::tempdir() else {
        panic!("a folder for the test");
    };
    // The name taken by a folder with something in it: the rename over
    // it is refused once the part is written.
    let path = folder.path().join("state.json");
    assert!(std::fs::create_dir_all(path.join("inside")).is_ok());
    let mut m = manager();
    press(&mut m, "$mod+Return");
    assert!(save(&path, &m.state()).is_err(), "the save says it failed");
    assert!(
        !folder.path().join("state.json.part").exists(),
        "the part is taken away"
    );
}

#[test]
fn a_restored_session_names_its_new_workspaces_as_the_config_does() {
    // A tree read back from a file holds no names of the config's.
    let mut m = crate::support::manager_with("workspace 5 mail\n");
    press(&mut m, "$mod+Return");
    let Some(text) = m.state().to_json() else {
        panic!("a session is JSON");
    };
    let Ok(read) = ctm::State::from_json(&text) else {
        panic!("its JSON reads back");
    };
    let mut again = crate::support::manager_with("workspace 5 mail\n");
    assert!(again.restore(read).is_ok());
    press(&mut again, "$mod+5");
    assert_eq!(
        again.tree().workspace(5).map(|ws| ws.name.as_str()),
        Some("mail")
    );
}
