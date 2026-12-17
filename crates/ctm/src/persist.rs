//! The state file: one JSON document, written atomically, and set aside
//! when it no longer reads.
//!
//! The host decides where the file is and when to write it (after an
//! [`Effect::Save`], debounced). Reading never restores by itself: the
//! host hands what was read to [`Manager::offer`], and the person
//! chooses to restore it.
//!
//! [`Effect::Save`]: crate::Effect::Save
//! [`Manager::offer`]: crate::Manager::offer

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::state::{State, StateError};

/// What reading the state file found.
#[derive(Debug)]
pub enum Loaded {
    /// There is no file: nothing was saved yet.
    Missing,
    /// A session, read and checked.
    Session(Box<State>),
    /// The file does not hold a session this build reads. It was moved
    /// aside, to `to`, so the next save does not write over it.
    SetAside {
        /// Where the file is now.
        to: PathBuf,
        /// Why it was refused.
        why: StateError,
    },
}

/// Reads the state file at `path`.
///
/// # Errors
///
/// The file exists and cannot be read, or cannot be moved aside.
pub fn load(path: &Path) -> io::Result<Loaded> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(missing) if missing.kind() == io::ErrorKind::NotFound => return Ok(Loaded::Missing),
        Err(other) => return Err(other),
    };
    // A file that is not UTF-8 is one that does not read, set aside as
    // any other rather than an error that stops the start.
    let read = String::from_utf8(bytes)
        .map_err(|bad| {
            let good = &bad.as_bytes()[..bad.utf8_error().valid_up_to()];
            let line_start = good
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1);
            StateError::Unreadable {
                line: good.split(|b| *b == b'\n').count(),
                column: good.len() - line_start + 1,
            }
        })
        .and_then(|text| State::from_json(&text));
    match read {
        Ok(state) => Ok(Loaded::Session(Box::new(state))),
        Err(why) => {
            let to = aside(path);
            fs::rename(path, &to)?;
            Ok(Loaded::SetAside { to, why })
        }
    }
}

/// Where a file that does not read is moved: beside it, `.unreadable`
/// added to its name, and a number after that when a file set aside
/// before already has the name, so none is written over.
fn aside(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".unreadable");
    let first = path.with_file_name(&name);
    if !first.exists() {
        return first;
    }
    let numbered = |n: u128| {
        let mut numbered = name.clone();
        numbered.push(format!(".{n}"));
        path.with_file_name(numbered)
    };
    (1..=999)
        .map(numbered)
        .find(|candidate| !candidate.exists())
        // Every number taken: the time's, never one set aside before.
        .unwrap_or_else(|| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            numbered(now)
        })
}

/// Writes `state` to the state file at `path`, making its folder: to a
/// file beside it first, then renamed over it, so a reader finds the old
/// document or the new one, never part of one.
///
/// # Errors
///
/// The folder or the file cannot be written.
pub fn save(path: &Path, state: &State) -> io::Result<()> {
    let text = state
        .to_json()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the state is not JSON"))?;
    save_text(path, &text)
}

/// [`save`] for a state the host made JSON itself (once, to tell whether
/// it changed): `text` written as [`save`] writes.
///
/// # Errors
///
/// The folder or the file cannot be written.
pub fn save_text(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        #[expect(
            clippy::disallowed_methods,
            reason = "ctm takes no kernel; imux gives it a folder made private (paths::state_dir)"
        )]
        fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let part = path.with_file_name(name);
    let written = write_part(&part, text).and_then(|()| fs::rename(&part, path));
    if written.is_err() {
        // A disk that filled, or a rename refused: no half-written file
        // left beside the state.
        let _ = fs::remove_file(&part);
    }
    written
}

/// `text` written to `part`, private and whole on the disk.
fn write_part(part: &Path, text: &str) -> io::Result<()> {
    // Private (a layout holds panes' environments, folders and command
    // lines), whole on the disk before it takes the name.
    #[expect(
        clippy::disallowed_methods,
        reason = "ctm takes no kernel: the layout made private here, as dirs::private_file makes one"
    )]
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    #[expect(
        clippy::disallowed_methods,
        reason = "ctm takes no kernel: 0600, the mode dirs::private_file picks"
    )]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(part)?;
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    io::Write::write_all(&mut file, text.as_bytes())?;
    file.sync_all()
}
