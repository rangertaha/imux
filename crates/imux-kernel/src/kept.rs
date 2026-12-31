//! What a session keeps by its id, and when that may go.
//!
//! A session has an id of its own, kept in its saved layout and through
//! renames; imux's extensions keep records by it (dag's of its runs, agents'
//! of its agents) for the session brought back from that layout. [`may_forget`] is the one answer to whether
//! they may be deleted, asked by every place that deletes them: a session
//! ended on purpose, `imux forget`, and the sweeps of records long left.

use std::path::Path;

/// What a saved layout in imux's database leaves in the state folder, by
/// its extension: `NAME.kept`, JSON with the layout's `id` alone.
pub const MARK: &str = "kept";

/// Whether `id` is plainly an id, as the extensions take one: letters
/// and digits, at most 64.
#[must_use]
pub fn plainly_an_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Whether the records session id `id` keeps in state folder `state`
/// (`$XDG_STATE_HOME/imux`) may be deleted: `id` is plainly an id, no
/// live session holds its lock (`ids/ID.lock`), and no saved layout in
/// `state` names it (one brought back would come back to them). How old
/// they are never answers it. `held_here`: the caller holds the id's
/// lock itself (a session ending, `imux forget`), so the lock is not
/// asked.
#[must_use]
pub fn may_forget(state: &Path, id: &str, held_here: bool) -> bool {
    plainly_an_id(id) && (held_here || !id_held(state, id)) && !named_by_a_layout(state, id)
}

/// Whether a live session holds session id `id`'s lock in `state`.
fn id_held(state: &Path, id: &str) -> bool {
    std::fs::File::open(state.join("ids").join(format!("{id}.lock")))
        .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

/// Whether a saved layout in `state` (`NAME.json`, or the mark of one in
/// the database, [`MARK`]) names `id`.
fn named_by_a_layout(state: &Path, id: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(state) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.extension()
            .is_some_and(|ext| ext == "json" || ext == MARK)
            && crate::dirs::read_kept(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .is_some_and(|saved| saved["id"].as_str() == Some(id))
    })
}

#[cfg(test)]
mod tests {
    use super::may_forget;

    #[test]
    fn records_named_by_a_layout_or_held_are_never_forgotten() {
        let state = std::env::temp_dir().join(format!("imux-kept-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        assert!(std::fs::create_dir_all(state.join("ids")).is_ok());
        assert!(may_forget(&state, "abc", false), "nothing names it");
        assert!(!may_forget(&state, "../x", false), "not plainly an id");
        // A saved layout names it.
        assert!(std::fs::write(state.join("work.json"), r#"{"id":"abc"}"#).is_ok());
        assert!(!may_forget(&state, "abc", false));
        assert!(!may_forget(&state, "abc", true), "named, held here or not");
        assert!(may_forget(&state, "other", false));
        let _ = std::fs::remove_file(state.join("work.json"));
        // A live session holds its id.
        let lock = std::fs::File::create(state.join("ids/abc.lock"));
        let lock = lock.unwrap_or_else(|err| panic!("{err}"));
        assert!(lock.try_lock().is_ok());
        assert!(!may_forget(&state, "abc", false), "held");
        assert!(may_forget(&state, "abc", true), "held by the one asking");
        drop(lock);
        // A program another test starts holds a copy of it until it runs.
        let since = std::time::Instant::now();
        while !may_forget(&state, "abc", false) {
            assert!(since.elapsed().as_secs() < 5, "let go");
            std::thread::yield_now();
        }
        let _ = std::fs::remove_dir_all(&state);
    }
}
