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
