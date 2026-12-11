//! Tests' folders: each a folder of its own under the system's temporary
//! folder, taken away when the test ends, failed (a panic part way) as
//! much as passed.

use std::path::{Path, PathBuf};

/// A test's folder, removed when dropped. Made before what is opened in
/// it, it is dropped after (a database closed first).
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    /// `imux-store-NAME-PID`, empty: what a run before left taken away.
    pub(crate) fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("imux-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_that_fails_part_way_leaves_no_folder() {
        let made = std::panic::catch_unwind(|| {
            let scratch = Scratch::new("scratch");
            std::fs::create_dir_all(scratch.path().join("db")).unwrap_or_default();
            assert!(scratch.path().is_dir());
            let path = scratch.path().to_owned();
            std::panic::panic_any(path);
        });
        let path = made
            .err()
            .and_then(|panicked| panicked.downcast::<PathBuf>().ok())
            .map(|path| *path);
        assert!(path.is_some_and(|path| !path.exists()));
    }
}
