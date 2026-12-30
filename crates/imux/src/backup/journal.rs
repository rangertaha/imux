//! What a restore is about to do, written down before it changes
//! anything: one cut short (a kill, a power cut) is undone the next time
//! imux runs, before anything reads the folders.
//!
//! The file lies in the state folder, locked by the restore while it
//! runs. Emptied, the restore is done and there is nothing to undo.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use imux_kernel::dirs;
use imux_kernel::keychain::Keychain;
use serde::{Deserialize, Serialize};

use super::{ASIDE, WAIT, at};

/// The journal, in the state folder: a name no session's layout has
/// (none starts with a dot).
pub(super) const FILE: &str = ".restoring.json";

/// A file's way, from and to: as the system has them, UTF-8 or not.
type Move = (OsString, OsString);

/// Everything a restore changes.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(super) struct Plan {
    /// The time in the names of what it sets aside.
    pub(super) stamp: String,
    /// imux's folders.
    pub(super) roots: Vec<OsString>,
    /// Where in each the backup is unpacked.
    pub(super) staged: String,
    /// The keychain's entries it writes.
    pub(super) secrets: Vec<String>,
    /// What is here, set aside.
    pub(super) aside: Vec<Move>,
    /// Then the backup's files, put in their place.
    pub(super) placed: Vec<Move>,
}

impl Plan {
    /// The moves in their order.
    fn moves(&self) -> impl Iterator<Item = &Move> {
        self.aside.iter().chain(&self.placed)
    }

    /// The folders it moves files in and out of, those above them too, up
    /// to imux's own.
    fn folders(&self) -> BTreeSet<&Path> {
        let roots: Vec<&Path> = self.roots.iter().map(Path::new).collect();
        self.moves()
            .flat_map(|(from, to)| [Path::new(from), Path::new(to)])
            .flat_map(|path| path.ancestors().skip(1))
            .filter(|folder| roots.iter().any(|root| folder.starts_with(root)))
            .collect()
    }
}

/// A plan under way.
pub(super) struct Journal {
    /// Locked while this is.
    file: std::fs::File,
    path: PathBuf,
    plan: Plan,
}

impl Journal {
    /// `plan` written down as `path`, by way of `beside`, on its disk
    /// before this returns.
    pub(super) fn begin(path: PathBuf, beside: &Path, plan: Plan) -> Result<Self, String> {
        if path.exists() {
            return Err("another restore is under way".to_owned());
        }
        let mut file = dirs::private_file(beside, dirs::Private::New).map_err(at(beside))?;
        // Locked and whole before anyone can find it.
        file.lock().map_err(at(beside))?;
        let text = serde_json::to_vec(&plan).map_err(|err| err.to_string())?;
        file.write_all(&text)
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(beside, &path))
            .map_err(at(&path))?;
        path.parent().into_iter().for_each(on_disk);
        Ok(Self { file, path, plan })
    }

    /// The one at `path` a restore left; none when it left nothing to undo.
    fn left(path: &Path) -> Result<Option<Self>, String> {
        let mut file = match std::fs::File::options().read(true).write(true).open(path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            file => file.map_err(at(path))?,
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("imux restore is running: try again once it is done".to_owned());
            }
            Err(std::fs::TryLockError::Error(err)) => return Err(at(path)(err)),
        }
        let mut text = Vec::new();
        file.read_to_end(&mut text).map_err(at(path))?;
        if text.is_empty() {
            let _ = std::fs::remove_file(path);
            return Ok(None);
        }
        let plan =
            serde_json::from_slice(&text).map_err(|err| format!("{}: {err}", path.display()))?;
        Ok(Some(Self {
            file,
            path: path.to_owned(),
            plan,
        }))
    }

    /// How many moves it is.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.plan.moves().count()
    }

    /// The first `most` moves done.
    pub(super) fn go(&self, most: usize) -> Result<(), String> {
        for (from, to) in self.plan.moves().take(most) {
            let to = Path::new(to);
            dirs::folders_above(to).map_err(at(to))?;
            std::fs::rename(from, to).map_err(at(to))?;
        }
        Ok(())
    }

    /// All as it was before: the keychain's entries, then the files. Done
    /// again from the start when it is itself cut short, so each step
    /// looks at what is there.
    pub(super) fn undo(&self, keychain: &Keychain) -> Result<(), String> {
        let plan = &self.plan;
        for name in &plan.secrets {
            let replaced = super::replaced(&plan.stamp, name);
            if let Some(secret) = keychain.get(&replaced, WAIT)? {
                keychain.set(name, &secret, WAIT)?;
                keychain.delete(&replaced, WAIT)?;
            }
        }
        for (staged, place) in plan.placed.iter().rev() {
            let (staged, place) = (Path::new(staged), Path::new(place));
            // Moved from a folder that is there still: with that gone, no
            // telling the backup's file from the one that was here.
            let moved = !there(staged) && staged.parent().is_some_and(there);
            if moved && there(place) {
                std::fs::rename(place, staged).map_err(at(place))?;
            }
        }
        for (place, aside) in plan.aside.iter().rev() {
            let (place, aside) = (Path::new(place), Path::new(aside));
            if there(aside) {
                // A link's place may have a folder made for the backup's.
                prune(place);
                std::fs::rename(aside, place).map_err(at(place))?;
            }
        }
        for root in plan.roots.iter().map(Path::new) {
            prune(&root.join(format!("{ASIDE}{}", plan.stamp)));
        }
        Ok(())
    }

    /// Nothing left to undo: the files are on their disks as they are now.
    /// Only then is what was unpacked taken away: an undo done again tells
    /// by it which files were moved.
    pub(super) fn over(self) -> Result<(), String> {
        self.plan.folders().into_iter().for_each(on_disk);
        self.file
            .set_len(0)
            .and_then(|()| self.file.sync_all())
            .map_err(at(&self.path))?;
        let _ = std::fs::remove_file(&self.path);
        for root in self.plan.roots.iter().map(Path::new) {
            let _ = std::fs::remove_dir_all(root.join(&self.plan.staged));
        }
        Ok(())
    }
}

/// The restore cut short in the state folder `state` undone: whether
/// there was one.
pub(super) fn recover(state: &Path, keychain: &Keychain) -> Result<bool, String> {
    let Some(journal) = Journal::left(&state.join(FILE))? else {
        return Ok(false);
    };
    let undone = || {
        #[cfg(feature = "store")]
        let _unused = super::unused(state)?;
        journal.undo(keychain)
    };
    undone().map_err(|err| {
        format!("a restore was cut short, and putting back what was here failed: {err}")
    })?;
    journal.over()?;
    Ok(true)
}

/// Whether something is at `path`, a link that leads nowhere too.
fn there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Folder `path` taken away with those in it, but for any with a file.
fn prune(path: &Path) {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        prune(&entry.path());
    }
    let _ = std::fs::remove_dir(path);
}

/// What `folder` lists is on its disk, where the system can say so.
fn on_disk(folder: &Path) {
    #[cfg(unix)]
    let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
    #[cfg(not(unix))]
    let _ = folder;
}
