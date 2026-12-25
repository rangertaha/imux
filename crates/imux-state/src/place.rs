//! Where one text is kept: a row of imux's database, or a file where that
//! database cannot be (no keychain, an imux built without it).

use std::path::{Path, PathBuf};

use imux_kernel::dirs::{private_dir, read_kept, write_whole};
use imux_kernel::keychain::Keychain;

/// A state folder (`$XDG_STATE_HOME/imux`), and the keychain its database's
/// key is in.
#[derive(Debug, Clone)]
pub struct Place {
    folder: PathBuf,
    keychain: fn(&Path) -> Option<Keychain>,
}

/// One text kept in a [`Place`].
#[derive(Debug, Clone)]
#[cfg_attr(
    not(feature = "database"),
    expect(dead_code, reason = "a file needs no kind or name")
)]
pub struct Slot {
    place: Place,
    kind: &'static str,
    name: String,
    file: PathBuf,
}

impl Place {
    /// This machine's; none with neither `XDG_STATE_HOME` nor `HOME`.
    /// Never for a unit test: it asks the person's keychain.
    #[must_use]
    pub fn here() -> Option<Self> {
        let folder = imux_kernel::dirs::state_home()?.join("imux");
        Some(Self::of(&folder, |_| Some(Keychain::here())))
    }

    /// State folder `folder`, the key in what `keychain` gives for it.
    #[must_use]
    pub fn of(folder: &Path, keychain: fn(&Path) -> Option<Keychain>) -> Self {
        Self {
            folder: folder.to_owned(),
            keychain,
        }
    }

    /// State folder `folder`, all of it in files.
    #[must_use]
    pub fn files(folder: &Path) -> Self {
        Self::of(folder, |_| None)
    }

    /// The state folder.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The database, opened when it was not; none where files are used.
    #[cfg(feature = "database")]
    pub fn state(&self) -> Result<Option<std::sync::Arc<crate::state::State>>, String> {
        crate::kept::state(&self.folder, self.keychain)
    }

    /// The text kept as `name` of `kind`. `file`, in the state folder, is
    /// where it is without the database, and where an older imux left it.
    #[must_use]
    pub fn slot(&self, kind: &'static str, name: &str, file: &str) -> Slot {
        Slot {
            place: self.clone(),
            kind,
            name: name.to_owned(),
            file: self.folder.join(file),
        }
    }

    /// The names kept of `kind` in the database, and when each was; none
    /// where files are used.
    pub fn names(&self, kind: &str) -> Result<Vec<(String, u64)>, String> {
        #[cfg(feature = "database")]
        if let Some(state) = self.state()? {
            return state.names(kind);
        }
        let _ = (kind, self.keychain);
        Ok(Vec::new())
    }
}

impl Slot {
    /// Its file: where the text is without the database.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The text, when one is kept.
    pub fn read(&self) -> Result<Option<String>, String> {
        self.read_as(|_| Ok(()))
    }

    /// The text, when one is kept, as `check` takes it: one it refuses is
    /// an error, and a file it refuses is left where it is.
    pub fn read_as(
        &self,
        check: impl Fn(&str) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        #[cfg(feature = "database")]
        if let Some(state) = self.place.state()? {
            self.move_in(&state, &check)?;
            let kept = state.get(self.kind, &self.name)?.map(|kept| kept.text);
            kept.as_deref().map_or(Ok(()), &check)?;
            return Ok(kept);
        }
        if !self.file.exists() {
            return Ok(None);
        }
        let text = read_kept(&self.file).map_err(|err| self.said(&err))?;
        check(&text)?;
        Ok(Some(text))
    }

    /// `text` kept, whole over the last.
    pub fn keep(&self, text: &str) -> Result<(), String> {
        #[cfg(feature = "database")]
        if let Some(state) = self.place.state()? {
            // An older imux's file first: left there, it would be taken
            // for a newer one the next time.
            self.move_in(&state, &|_| Ok(()))?;
            return state.put(self.kind, &self.name, text, now_ms());
        }
        self.file
            .parent()
            .map_or(Ok(()), private_dir)
            .and_then(|()| write_whole(&self.file, text.as_bytes()))
            .map_err(|err| self.said(&err))
    }

    /// Nothing kept any more.
    pub fn forget(&self) -> Result<(), String> {
        #[cfg(feature = "database")]
        if let Some(state) = self.place.state()? {
            state.delete(self.kind, &self.name)?;
        }
        match std::fs::remove_file(&self.file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(self.said(&err)),
            _ => Ok(()),
        }
    }

    /// The file, when an older imux wrote one, put in the database over
    /// what is there (it is the later) and set aside once read back.
    #[cfg(feature = "database")]
    fn move_in(
        &self,
        state: &crate::state::State,
        check: &impl Fn(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        use imux_kernel::dirs::{Private, private_file, set_aside};
        if !self.file.exists() {
            return Ok(());
        }
        let lock = self
            .place
            .folder
            .join(crate::kept::FOLDER)
            .join("move.lock");
        let _lock = private_file(&lock, Private::Append)
            .and_then(|lock| lock.lock().map(|()| lock))
            .map_err(|err| format!("{}: {err}", lock.display()))?;
        // Another session moved it while the lock was waited for.
        if !self.file.exists() {
            return Ok(());
        }
        let text = read_kept(&self.file).map_err(|err| self.said(&err))?;
        check(&text)?;
        state.put(self.kind, &self.name, &text, now_ms())?;
        let back = state.get(self.kind, &self.name)?;
        if back.is_none_or(|kept| kept.text != text) {
            return Err(format!(
                "imux's database did not give {} back as it was",
                self.file.display()
            ));
        }
        set_aside(&self.file).map_err(|err| self.said(&err))
    }

    fn said(&self, err: &std::io::Error) -> String {
        format!("{}: {err}", self.file.display())
    }
}

#[cfg(feature = "database")]
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(all(test, feature = "database"))]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a test fails by it")]

    use super::*;
    use crate::scratch::Scratch;

    fn sealed(dir: &Path) -> Place {
        Place::of(dir, |dir| Some(Keychain::Folder(dir.join("keychain"))))
    }

    #[test]
    fn a_file_moves_in_a_later_one_counts_and_one_refused_stays() {
        let dir = Scratch::new("place");
        let slot = sealed(dir.path()).slot("agents", "abc", "agents/abc.json");
        let write = |text: &str| {
            private_dir(slot.file().parent().unwrap()).unwrap();
            write_whole(slot.file(), text.as_bytes()).unwrap();
        };
        assert_eq!(slot.read().unwrap(), None);
        write("one");
        let refused = slot.read_as(|_| Err("no".to_owned()));
        assert_eq!(refused, Err("no".to_owned()));
        assert!(slot.file().exists(), "left to be set aside");
        assert_eq!(slot.read().unwrap().unwrap(), "one");
        assert!(!slot.file().exists());
        assert!(dir.path().join("agents/abc.json.moved").exists());
        slot.keep("").unwrap();
        assert_eq!(slot.read().unwrap().unwrap(), "", "empty is not none");
        write("two");
        slot.keep("three").unwrap();
        assert_eq!(slot.read().unwrap().unwrap(), "three");
        write("four");
        slot.forget().unwrap();
        assert_eq!(slot.read().unwrap(), None);
    }

    #[test]
    fn a_locked_keychain_is_an_error_and_nothing_is_written_in_the_open() {
        let dir = Scratch::new("place-locked");
        private_dir(&dir.path().join("keychain")).unwrap();
        std::fs::write(dir.path().join("keychain/LOCKED"), "").unwrap();
        let slot = sealed(dir.path()).slot("chat", "me", "chat/me.json");
        assert!(slot.read().is_err());
        assert!(slot.keep("me").is_err());
        assert!(!slot.file().exists());
    }

    #[test]
    fn with_no_keychain_it_is_a_file() {
        let dir = Scratch::new("place-files");
        let slot = Place::files(dir.path()).slot("chat", "me", "chat/me.json");
        assert_eq!(slot.read().unwrap(), None);
        slot.keep("me").unwrap();
        assert!(slot.file().exists());
        assert_eq!(slot.read().unwrap().unwrap(), "me");
        slot.forget().unwrap();
        assert_eq!(slot.read().unwrap(), None);
    }
}
