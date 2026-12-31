//! Notes: text the person writes in their editor, kept. Each has a name
//! of digits; its first line is its title. The session looks for changes
//! each second, and a note saved (or taken away) since is published
//! (`note.saved`, `note.deleted`) for imux store, which keeps them for
//! full text search (`store.notes`). `:notes` finds them, the titles in a
//! list and the one on beside it; Enter opens it again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "store")]
use std::time::Duration;
use std::time::SystemTime;

use i3tui_tiles::{Choice, ChooserSource, Outcome};
use serde::Serialize;

use crate::kept::State;

/// A note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Note {
    /// Its name, digits only (when it was made, in ms).
    pub(crate) id: String,
    /// Its first line.
    pub(crate) title: String,
    /// All of it.
    pub(crate) text: String,
    /// When it was last saved, in milliseconds since 1970.
    pub(crate) at_ms: u64,
}

/// A note's title: its first line holding anything, a Markdown heading's
/// `#`s taken off; `untitled` when it is empty.
pub(crate) fn title_of(text: &str) -> String {
    text.lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .map_or_else(
            || "untitled".to_owned(),
            |line| line.chars().take(TITLE_MOST).collect(),
        )
}

/// The most characters of a title: a note of one long line is not told
/// whole wherever notes are listed.
const TITLE_MOST: usize = 200;

/// Whether `id` names a note: digits only, never a path.
fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// The notes, and what of them was told.
///
/// They are kept in imux's database ([`crate::kept`]), and in the notes'
/// folder where there is none; a file in that folder is moved into the
/// database as it is found. An editor is given a file to write: the
/// note's own, or, from the database, a copy in the sockets' folder (in
/// memory on most systems), each save of which is kept.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    /// The notes' folder and the state folder, when not the person's (a
    /// test's).
    at: Option<(PathBuf, PathBuf)>,
    /// What went wrong with a note, by its name, as last logged: looked
    /// for each second, it is said once.
    #[cfg(feature = "store")]
    logged: std::cell::RefCell<HashMap<String, String>>,
    /// The time each editor's copy had when it was last written or taken
    /// in, and the note's then: one of another time was edited since,
    /// whatever the clock says.
    #[cfg(feature = "store")]
    desked: std::cell::RefCell<HashMap<String, (u64, u64)>>,
    /// Each note's time as last told.
    told: HashMap<String, u64>,
    /// The editor's pane each note was opened in: opened again, it is
    /// gone to, not a second editor on the file.
    pub(crate) editors: HashMap<String, i3tui_tiles::PaneId>,
}

/// The database's name for notes.
#[cfg(feature = "store")]
const KIND: &str = "note";

impl Notes {
    /// The notes in folder `dir`, files all.
    #[cfg(test)]
    pub(crate) fn at(dir: PathBuf) -> Self {
        let state = dir.with_extension("state");
        Self {
            at: Some((dir, state)),
            ..Self::default()
        }
    }

    /// The folder, made the person's alone when it is not there.
    pub(crate) fn dir(&self) -> Result<PathBuf, String> {
        let dir = match &self.at {
            Some((dir, _)) => dir.clone(),
            None => imux_kernel::dirs::data_home()
                .ok_or("no data folder for notes: set XDG_DATA_HOME or HOME")?
                .join("imux")
                .join("notes"),
        };
        imux_kernel::dirs::private_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        Ok(dir)
    }

    /// The database they are in; none where they are files.
    fn state(&self) -> Result<Option<Arc<State>>, String> {
        let folder = match &self.at {
            Some((_, state)) => state.clone(),
            // A unit test's never the person's.
            None if cfg!(test) => return Ok(None),
            None => crate::paths::state_dir().map_err(|err| err.to_string())?,
        };
        crate::kept::state(&folder).map_err(|why| format!("notes: {why}"))
    }

    /// The folder of the copies editors write.
    #[cfg(feature = "store")]
    fn desk(&self) -> Result<PathBuf, String> {
        let dir = match &self.at {
            Some((_, state)) => state.join("run"),
            None => crate::paths::socket_dir().map_err(|err| err.to_string())?,
        }
        .join("notes");
        imux_kernel::dirs::private_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        Ok(dir)
    }

    /// Note `id`'s file in the notes' folder.
    fn path(&self, id: &str) -> Result<PathBuf, String> {
        if !valid(id) {
            return Err(format!("no note {id}"));
        }
        Ok(self.dir()?.join(format!("{id}.md")))
    }

    /// The file an editor is given to write note `id`.
    pub(crate) fn for_editor(&self, id: &str) -> Result<PathBuf, String> {
        let path = self.path(id)?;
        match self.state()? {
            None => Ok(path),
            Some(state) => self.copy_out(&state, id),
        }
    }

    /// The editors closed among those of `open` panes: what they wrote is
    /// kept, and their copies go.
    pub(crate) fn editors_open(&mut self, open: &[i3tui_tiles::PaneId]) {
        let closed: Vec<String> = self
            .editors
            .iter()
            .filter(|(_, pane)| !open.contains(pane))
            .map(|(id, _)| id.clone())
            .collect();
        for id in closed {
            self.editors.remove(&id);
            if let Ok(Some(state)) = self.state() {
                self.put_away(&state, &id);
            }
        }
    }

    /// A new note, its first line `title` when given: its name.
    /// The name is claimed by making its file new (refused when one is
    /// there), never by looking first: two sessions making notes at once
    /// never get the same name, the second write in place of the first.
    pub(crate) fn create(&self, title: &str) -> Result<String, String> {
        let text = if title.trim().is_empty() {
            String::new()
        } else {
            format!("{}\n\n", title.trim())
        };
        let now = crate::kept::millis(SystemTime::now());
        if let Some(state) = self.state()? {
            return new_in(&state, &text, now);
        }
        let dir = self.dir()?;
        let mut id = now;
        loop {
            let path = dir.join(format!("{id}.md"));
            match imux_kernel::dirs::private_file(&path, imux_kernel::dirs::Private::New) {
                Ok(mut file) => {
                    let written = std::io::Write::write_all(&mut file, text.as_bytes())
                        .and_then(|()| file.sync_all());
                    return match written {
                        Ok(()) => Ok(id.to_string()),
                        Err(err) => {
                            let _ = std::fs::remove_file(&path);
                            Err(format!("{}: {err}", path.display()))
                        }
                    };
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    id = id
                        .checked_add(1)
                        .ok_or_else(|| format!("{}: no note name left", dir.display()))?;
                }
                Err(err) => return Err(format!("{}: {err}", path.display())),
            }
        }
    }

    /// Note `id` written whole (made when new): its owner's alone.
    pub(crate) fn write(&self, id: &str, text: &str) -> Result<(), String> {
        let path = self.path(id)?;
        if let Some(state) = self.state()? {
            return write_in(&state, id, text);
        }
        imux_kernel::dirs::write_whole(&path, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Note `id` taken away.
    pub(crate) fn delete(&self, id: &str) -> Result<(), String> {
        let path = self.path(id)?;
        if let Some(state) = self.state()? {
            return self.delete_in(&state, id);
        }
        std::fs::remove_file(&path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => format!("no note {id}"),
            _ => format!("note {id}: {err}"),
        })
    }

    /// Note `id`, as it is now; "no note" only when it is not there, any
    /// other failure said as it is.
    pub(crate) fn read(&self, id: &str) -> Result<Note, String> {
        let path = self.path(id)?;
        match self.state()? {
            Some(state) => read_in(&state, id),
            None => read_file(&path, id),
        }
    }

    /// Every note's name and when it was saved; none when that cannot be
    /// read.
    fn times(&self) -> Option<Vec<(String, u64)>> {
        let files = files_in(&self.dir().ok()?)?;
        match self.state().ok()? {
            None => Some(files),
            Some(state) => self.times_in(&state, &files),
        }
    }

    /// Every note, the newest saved first.
    pub(crate) fn all(&self) -> Result<Vec<Note>, String> {
        // Why, when it is the database that cannot be read.
        self.state()?;
        let mut notes: Vec<Note> = self
            .times()
            .ok_or("the notes could not be read")?
            .into_iter()
            .filter_map(|(id, _)| self.read(&id).ok())
            .collect();
        notes.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then(b.id.cmp(&a.id)));
        Ok(notes)
    }

    /// The notes saved and taken away since last asked, kept as told: the
    /// times read once, so a save that lands meanwhile is the next
    /// change, never lost between two readings, and a note that cannot
    /// be read now is tried again the next time.
    pub(crate) fn changes(&mut self) -> (Vec<Note>, Vec<String>) {
        // Notes that cannot be read now (the folder gone or swapped for a
        // link, the keychain locked) are no news: never every one taken
        // away.
        let Some(now) = self.times() else {
            return (Vec::new(), Vec::new());
        };
        let mut saved = Vec::new();
        let mut told = HashMap::new();
        for (id, at) in &now {
            if self.told.get(id) == Some(at) {
                told.insert(id.clone(), *at);
            } else if let Ok(note) = self.read(id) {
                told.insert(id.clone(), *at);
                saved.push(note);
            } else if let Some(was) = self.told.get(id) {
                // Told before, unreadable now: still told as it was, so
                // its save is tried again and its taking away is told.
                told.insert(id.clone(), *was);
            }
        }
        // By a set: this runs each second, however many notes there are.
        let here: std::collections::HashSet<&str> = now.iter().map(|(id, _)| id.as_str()).collect();
        let gone = self
            .told
            .keys()
            .filter(|id| !here.contains(id.as_str()))
            .cloned()
            .collect();
        self.told = told;
        (saved, gone)
    }

    /// Every note's id, none when they cannot be read (never an empty
    /// list then, which would take every note away from a store).
    pub(crate) fn all_ids(&self) -> Option<Vec<String>> {
        Some(self.times()?.into_iter().map(|(id, _)| id).collect())
    }

    /// Every note written to a file of its own, `ID.md`, in folder `to`:
    /// how many. One there already with other text is an error, never
    /// written over.
    pub(crate) fn export(&self, to: &Path) -> Result<usize, String> {
        use std::io::Write as _;
        let notes = self.all()?;
        let every = self.all_ids().ok_or("the notes could not be read")?;
        imux_kernel::dirs::their_dir(to).map_err(|err| format!("{}: {err}", to.display()))?;
        for note in &notes {
            let path = to.join(format!("{}.md", note.id));
            let told = |err: std::io::Error| format!("{}: {err}", path.display());
            match imux_kernel::dirs::new_theirs(&path) {
                Ok(mut file) => file.write_all(note.text.as_bytes()).map_err(|err| {
                    // A part of it would stop the next export here.
                    let _ = std::fs::remove_file(&path);
                    told(err)
                })?,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if std::fs::read(&path).map_err(told)? != note.text.as_bytes() {
                        return Err(format!("{}: there already, and different", path.display()));
                    }
                }
                Err(err) => return Err(told(err)),
            }
        }
        let unread: Vec<String> = every
            .into_iter()
            .filter(|id| !notes.iter().any(|note| note.id == *id))
            .filter_map(|id| self.read(&id).err())
            .collect();
        if unread.is_empty() {
            Ok(notes.len())
        } else {
            let why = unread.join("; ");
            Err(format!("{} written, but not all: {why}", notes.len()))
        }
    }
}

fn note(id: &str, text: String, at_ms: u64) -> Note {
    Note {
        id: id.to_owned(),
        title: title_of(&text),
        text,
        at_ms,
    }
}

/// The note in file `path`. One not in UTF-8 (written by another editor)
/// is read as near as it can be, never left out.
fn read_file(path: &Path, id: &str) -> Result<Note, String> {
    let told = |err: std::io::Error| match err.kind() {
        std::io::ErrorKind::NotFound => format!("no note {id}"),
        _ => format!("note {id}: {err}"),
    };
    let bytes = imux_kernel::dirs::read_private(path).map_err(told)?;
    let at = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(told)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(note(id, text, crate::kept::millis(at)))
}

/// The notes that are files in `dir`, and when each was written; none
/// when it cannot be read.
fn files_in(dir: &Path) -> Option<Vec<(String, u64)>> {
    let files = std::fs::read_dir(dir).ok()?;
    Some(
        files
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".md")?.to_owned();
                let at = entry.metadata().and_then(|m| m.modified()).ok()?;
                valid(&id).then(|| (id, crate::kept::millis(at)))
            })
            .collect(),
    )
}

/// The notes in the database.
#[cfg(feature = "store")]
impl Notes {
    /// Every note's time, the files `there` in the notes' folder and what
    /// editors wrote since moved in first.
    fn times_in(&self, state: &State, there: &[(String, u64)]) -> Option<Vec<(String, u64)>> {
        for (id, at) in there {
            if let Err(why) = self.move_in(state, id, *at) {
                self.log(id, format!("it stays a file: {why}"));
            }
        }
        let desk = self.desk().ok()?;
        for (id, at) in files_in(&desk).unwrap_or_default() {
            if let Err(why) = self.take_in(state, &desk, &id, at) {
                self.log(&id, why);
            }
        }
        state.names(KIND).ok()
    }

    fn log(&self, id: &str, why: String) {
        let mut logged = self.logged.borrow_mut();
        if logged.get(id) != Some(&why) {
            imux_kernel::complain!("imux: note {id}: {why}");
            logged.insert(id.to_owned(), why);
        }
    }

    /// The file of note `id`, written at `at`, kept in the database, read
    /// back the same, then set aside. One the database has a later text
    /// of is only set aside.
    fn move_in(&self, state: &State, id: &str, at: u64) -> Result<(), String> {
        let path = self.path(id)?;
        let file = read_file(&path, id)?;
        let newer = state.get(KIND, id)?.is_some_and(|kept| kept.at_ms > at);
        if !newer {
            state.put(KIND, id, &file.text, at)?;
            if state
                .get(KIND, id)?
                .is_none_or(|kept| kept.text != file.text)
            {
                return Err("the database did not give it back as it was".to_owned());
            }
        }
        crate::kept::set_aside(&path).map_err(|err| err.to_string())
    }

    /// Note `id` as a file for an editor, unless one is written already.
    fn copy_out(&self, state: &State, id: &str) -> Result<PathBuf, String> {
        let kept = state
            .get(KIND, id)?
            .ok_or_else(|| format!("no note {id}"))?;
        let desk = self.desk()?;
        let path = desk.join(format!("{id}.md"));
        // Another session's editor may have it open: what it wrote is
        // taken in, and the file left to it.
        if let Some((_, at)) = files_in(&desk)
            .unwrap_or_default()
            .into_iter()
            .find(|(there, _)| there == id)
        {
            self.take_in(state, &desk, id, at)?;
            if let (Ok(file), Ok(Some(now))) = (read_file(&path, id), state.get(KIND, id))
                && now.text == file.text
            {
                let times = (at, now.at_ms);
                self.desked.borrow_mut().insert(id.to_owned(), times);
                return Ok(path);
            }
        }
        // Dated ahead of the clock (a file from another machine), what an
        // editor saves would be older than it, and never taken in.
        let now = crate::kept::millis(SystemTime::now());
        let at_ms = kept.at_ms.min(now);
        if at_ms < kept.at_ms {
            state.put(KIND, id, &kept.text, at_ms)?;
        }
        let told = |err: std::io::Error| format!("{}: {err}", path.display());
        imux_kernel::dirs::write_whole(&path, kept.text.as_bytes()).map_err(told)?;
        // As old as the note: only an editor's save is newer.
        std::fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|file| {
                file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(at_ms))
            })
            .map_err(told)?;
        self.desked
            .borrow_mut()
            .insert(id.to_owned(), (at_ms, at_ms));
        Ok(path)
    }

    /// What an editor wrote of note `id` in `desk` at `at`, kept when it
    /// is later than what is, or was edited here since it was copied out
    /// and the note was not: another session's save is never undone.
    fn take_in(&self, state: &State, desk: &Path, id: &str, at: u64) -> Result<(), String> {
        let was = self.desked.borrow().get(id).copied();
        let kept = state.get(KIND, id)?;
        let kept_at = kept.as_ref().map(|kept| kept.at_ms);
        let edited = was.is_some_and(|(copy, note)| copy != at && kept_at == Some(note));
        if !edited && let Some(kept) = kept_at.filter(|kept| *kept >= at) {
            // The next edit of the copy is one, whatever its time.
            if was.is_some() {
                self.desked.borrow_mut().insert(id.to_owned(), (at, kept));
            }
            return Ok(());
        }
        let file = read_file(&desk.join(format!("{id}.md")), id)?;
        // Later than it was, always: a change is told by its time.
        let later = match &kept {
            Some(kept) if kept.text == file.text => at.max(kept.at_ms),
            Some(kept) => at.max(kept.at_ms + 1),
            None => at,
        };
        state.put(KIND, id, &file.text, later)?;
        if was.is_some() {
            self.desked.borrow_mut().insert(id.to_owned(), (at, later));
        }
        Ok(())
    }

    /// The copy of note `id` taken in, and gone once it is.
    fn put_away(&self, state: &State, id: &str) {
        let Ok(desk) = self.desk() else {
            return;
        };
        let path = desk.join(format!("{id}.md"));
        let Ok(file) = read_file(&path, id) else {
            return;
        };
        let taken = self.take_in(state, &desk, id, file.at_ms);
        let kept = taken.and_then(|()| state.get(KIND, id));
        match kept {
            Ok(Some(kept)) if kept.text == file.text => {
                self.desked.borrow_mut().remove(id);
                let _ = std::fs::remove_file(&path);
            }
            // Deleted meanwhile, or written since: left, to be taken in
            // the next time.
            Ok(_) => {}
            Err(why) => {
                imux_kernel::complain!("imux: note {id}: {why}: it is in {}", path.display());
            }
        }
    }

    fn delete_in(&self, state: &State, id: &str) -> Result<(), String> {
        // Its copy first, never taken in again.
        let _ = std::fs::remove_file(self.desk()?.join(format!("{id}.md")));
        if state.delete(KIND, id)? {
            Ok(())
        } else {
            Err(format!("no note {id}"))
        }
    }
}

#[cfg(feature = "store")]
fn write_in(state: &State, id: &str, text: &str) -> Result<(), String> {
    let was = state.get(KIND, id)?.map_or(0, |kept| kept.at_ms);
    // Later than it was, always: a change is told by its time.
    let now = crate::kept::millis(SystemTime::now()).max(was + 1);
    state.put(KIND, id, text, now)
}

#[cfg(feature = "store")]
fn read_in(state: &State, id: &str) -> Result<Note, String> {
    let kept = state
        .get(KIND, id)?
        .ok_or_else(|| format!("no note {id}"))?;
    Ok(note(id, kept.text, kept.at_ms))
}

/// A new note in the database, named by `now` or the first free after.
#[cfg(feature = "store")]
fn new_in(state: &State, text: &str, now: u64) -> Result<String, String> {
    (now..u64::MAX)
        .map(|id| id.to_string())
        .find_map(|id| match state.put_new(KIND, &id, text, now) {
            Ok(true) => Some(Ok(id)),
            Ok(false) => None,
            Err(why) => Some(Err(why)),
        })
        .unwrap_or_else(|| Err("no note name left".to_owned()))
}

/// A build without the store never has a [`State`] to do these with.
#[cfg(not(feature = "store"))]
#[expect(clippy::unused_self, reason = "as the store's")]
impl Notes {
    fn times_in(&self, state: &State, _: &[(String, u64)]) -> Option<Vec<(String, u64)>> {
        match *state {}
    }
    fn copy_out(&self, state: &State, _: &str) -> Result<PathBuf, String> {
        match *state {}
    }
    fn put_away(&self, state: &State, _: &str) {
        match *state {}
    }
    fn delete_in(&self, state: &State, _: &str) -> Result<(), String> {
        match *state {}
    }
}
#[cfg(not(feature = "store"))]
fn write_in(state: &State, _: &str, _: &str) -> Result<(), String> {
    match *state {}
}
#[cfg(not(feature = "store"))]
fn read_in(state: &State, _: &str) -> Result<Note, String> {
    match *state {}
}
#[cfg(not(feature = "store"))]
fn new_in(state: &State, _: &str, _: u64) -> Result<String, String> {
    match *state {}
}

/// The notes as `:notes` finds them: the titles in a list, the one on
/// beside it; Enter opens it, Alt+Enter makes one titled as typed.
pub(crate) struct Finder {
    notes: Vec<Note>,
    now_ms: u64,
}

impl Finder {
    pub(crate) const fn new(notes: Vec<Note>, now_ms: u64) -> Self {
        Self { notes, now_ms }
    }

    /// The notes holding `text`: those whose title matches it fuzzily
    /// first, best first, then those holding every word of it anywhere,
    /// the newest first.
    fn search(&self, text: &str) -> Vec<usize> {
        if text.trim().is_empty() {
            return (0..self.notes.len()).collect();
        }
        let query = i3tui_tiles::fuzzy::Query::new(text);
        let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
        let mut scored: Vec<(i64, usize)> = self
            .notes
            .iter()
            .enumerate()
            .filter_map(|(n, note)| {
                if let Some(score) = crate::find::score(&query, &note.title) {
                    return Some((score + 1000, n));
                }
                let lower = note.text.to_lowercase();
                words
                    .iter()
                    .all(|word| lower.contains(word.as_str()))
                    .then_some((0, n))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, n)| n).collect()
    }

    fn ago(&self, at_ms: u64) -> String {
        let secs = self.now_ms.saturating_sub(at_ms) / 1000;
        match secs {
            0..60 => format!("{secs}s"),
            60..3600 => format!("{}m", secs / 60),
            3600..86_400 => format!("{}h", secs / 3600),
            _ => format!("{}d", secs / 86_400),
        }
    }
}

impl ChooserSource for Finder {
    fn title(&self) -> String {
        "Notes".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<Choice> {
        self.search(text)
            .into_iter()
            .map(|n| {
                let note = &self.notes[n];
                Choice {
                    id: note.id.clone(),
                    label: note.title.clone(),
                    note: {
                        let lines = note.text.lines().count();
                        let word = if lines == 1 { "line" } else { "lines" };
                        format!("{lines} {word} · {}", self.ago(note.at_ms))
                    },
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip: String::new(),
                }
            })
            .collect()
    }

    fn total(&mut self) -> Option<usize> {
        Some(self.notes.len())
    }

    fn preview_title(&self) -> String {
        "Note".to_owned()
    }

    fn preview(&mut self, id: &str) -> Vec<String> {
        self.notes
            .iter()
            .find(|note| note.id == id)
            .map(|note| note.text.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn pick(&mut self, ids: Vec<String>) -> Outcome {
        ids.first().map_or(Outcome::Handled, |id| {
            Outcome::Host(format!("note open {id}"))
        })
    }

    fn can_create(&self) -> bool {
        true
    }

    fn create(&mut self, text: &str) -> Outcome {
        Outcome::Host(format!("note new {}", text.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(name: &str) -> (Notes, PathBuf) {
        let dir = std::env::temp_dir().join(format!("imux-notes-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Notes::at(dir.clone()), dir)
    }

    #[test]
    fn notes_made_at_once_by_two_sessions_each_get_a_name_of_their_own() {
        let (n, dir) = notes("race");
        let _ = n.dir();
        let made: Vec<String> = std::thread::scope(|scope| {
            let makers: Vec<_> = (0..8)
                .map(|maker| {
                    let n = Notes::at(dir.clone());
                    scope.spawn(move || {
                        (0..40)
                            .map(|i| n.create(&format!("note {maker} {i}")).unwrap_or_default())
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            makers
                .into_iter()
                .flat_map(|maker| maker.join().unwrap_or_default())
                .collect()
        });
        let names: std::collections::BTreeSet<&String> = made.iter().collect();
        assert_eq!(names.len(), 320, "each its own name");
        assert_eq!(
            n.all().unwrap_or_default().len(),
            320,
            "none written over another"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_first_line_is_the_title() {
        assert_eq!(title_of("\n# Groceries \nmilk"), "Groceries");
        assert_eq!(title_of("  \n"), "untitled");
        assert!(!valid("../x"));
        assert!(!valid(""));
    }

    #[test]
    fn a_note_not_in_utf8_is_read_and_listed_not_lost() -> Result<(), String> {
        let (n, dir) = notes("latin1");
        let id = n.create("x")?;
        let path = n.path(&id)?;
        std::fs::write(&path, b"Caf\xe9 list\nbeans\n").map_err(|err| err.to_string())?;
        let note = n.read(&id)?;
        assert!(note.text.contains("beans") && note.title.starts_with("Caf"));
        assert_eq!(n.all()?.len(), 1);
        assert_eq!(n.read("3999").err().as_deref(), Some("no note 3999"));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn a_note_made_saved_and_taken_away_is_told_once_each() {
        let (mut n, dir) = notes("told");
        let id = n.create("Ideas").unwrap_or_default();
        assert_eq!(n.read(&id).map(|note| note.title), Ok("Ideas".to_owned()));
        let (saved, gone) = n.changes();
        assert_eq!(saved.len(), 1);
        assert_eq!(gone, Vec::<String>::new());
        assert_eq!(n.changes(), (Vec::new(), Vec::new()), "nothing new");
        // Saved again, a second on: told again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(n.write(&id, "Better ideas\nmore"), Ok(()));
        let file = std::fs::File::options()
            .append(true)
            .open(dir.join(format!("{id}.md")));
        if let Ok(file) = file {
            let _ = file.set_modified(SystemTime::now() + std::time::Duration::from_secs(1));
        }
        let (saved, _) = n.changes();
        assert_eq!(
            saved.first().map(|note| note.title.as_str()),
            Some("Better ideas")
        );
        assert_eq!(n.delete(&id), Ok(()));
        assert_eq!(n.changes(), (Vec::new(), vec![id]));
        assert!(n.path("../../etc/passwd").is_err());
        // The folder unreadable (swapped for a file): no note taken away.
        let kept = n.create("Kept").unwrap_or_default();
        let _ = n.changes();
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::write(&dir, "not a folder");
        assert_eq!(
            n.changes(),
            (Vec::new(), Vec::new()),
            "{kept} not told gone"
        );
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn a_note_told_then_unreadable_is_told_gone_when_taken_away() {
        let (mut n, dir) = notes("unreadable");
        let id = n.create("Plans").unwrap_or_default();
        assert_eq!(n.changes().0.len(), 1);
        // Swapped for a link, a second on: read never (a note is its own
        // file), nothing told, nothing forgotten.
        let path = dir.join(format!("{id}.md"));
        let elsewhere = dir.join("elsewhere");
        let _ = std::fs::write(&elsewhere, "x");
        let _ = std::fs::remove_file(&path);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = std::os::unix::fs::symlink(&elsewhere, &path);
        assert!(n.read(&id).is_err());
        let (saved, gone) = n.changes();
        assert!(saved.is_empty() && gone.is_empty(), "{saved:?} {gone:?}");
        let _ = std::fs::remove_file(&path);
        assert_eq!(n.changes(), (Vec::new(), vec![id]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Notes in a database, its keychain a folder.
    #[cfg(feature = "store")]
    fn in_database(name: &str) -> Result<(Notes, PathBuf), String> {
        let (n, dir) = notes(name);
        let state = dir.with_extension("state");
        let _ = std::fs::remove_dir_all(&state);
        imux_kernel::dirs::private_dir(&state.join("keychain")).map_err(|err| err.to_string())?;
        Ok((n, dir))
    }

    #[cfg(feature = "store")]
    #[test]
    fn note_files_move_to_the_database_and_an_editor_writes_a_copy() -> Result<(), String> {
        let told = |err: std::io::Error| err.to_string();
        let (mut n, dir) = in_database("database")?;
        std::fs::write(n.path("1000")?, "Old\nfrom a file\n").map_err(told)?;
        let (saved, gone) = n.changes();
        assert_eq!((saved.len(), gone.len()), (1, 0));
        assert_eq!(n.read("1000")?.text, "Old\nfrom a file\n");
        assert!(!n.path("1000")?.exists());
        assert!(dir.join("1000.md.moved").exists(), "never deleted");

        let id = n.create("Ideas")?;
        assert!(!n.path(&id)?.exists(), "no file in the folder");
        let copy = n.for_editor(&id)?;
        assert_eq!(n.changes().0.len(), 1, "made, told once");
        assert_eq!(n.changes(), (Vec::new(), Vec::new()));
        // Saved in the editor, and closed.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&copy, "Better ideas\n").map_err(told)?;
        let (saved, _) = n.changes();
        assert_eq!(
            saved.first().map(|note| note.title.as_str()),
            Some("Better ideas")
        );
        assert_eq!(n.for_editor(&id)?, copy);
        // Saved with the clock set back meanwhile.
        std::fs::write(&copy, "Best ideas\n").map_err(told)?;
        std::fs::File::options()
            .append(true)
            .open(&copy)
            .and_then(|file| file.set_modified(SystemTime::now() - Duration::from_secs(3600)))
            .map_err(told)?;
        assert_eq!(n.changes().0.len(), 1);
        assert_eq!(n.read(&id)?.text, "Best ideas\n");
        assert_eq!(n.changes().0.len(), 0, "taken in once");
        // Another's later text is not undone by the copy, not edited since.
        n.write(&id, "Theirs\n")?;
        let _ = n.changes();
        assert_eq!(n.read(&id)?.text, "Theirs\n");
        // Nor by another session's look at a save taken in already.
        let other = Notes::at(dir.clone());
        assert_eq!(other.for_editor(&id)?, copy);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&copy, "Better ideas\n").map_err(told)?;
        let _ = n.changes();
        assert_eq!(n.read(&id)?.text, "Better ideas\n");
        std::thread::sleep(Duration::from_millis(20));
        n.write(&id, "Newer\n")?;
        let state = other.state()?.ok_or("no database")?;
        let _ = other.times_in(&state, &[]);
        assert_eq!(n.read(&id)?.text, "Newer\n");
        // Nor one lost after it, its note dated ahead of the clock.
        let newest = n.read(&id)?.at_ms;
        state.put(KIND, &id, "Ahead\n", newest + 600_000)?;
        let _ = n.times_in(&state, &[]);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&copy, "Better ideas\n").map_err(told)?;
        let _ = n.changes();
        assert_eq!(n.read(&id)?.text, "Better ideas\n");
        let pane = serde_json::from_str("7").map_err(|err| err.to_string())?;
        n.editors.insert(id.clone(), pane);
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&copy, "Best ideas\n").map_err(told)?;
        n.editors_open(&[]);
        assert!(!copy.exists(), "put away");
        assert_eq!(n.read(&id)?.text, "Best ideas\n");

        // Written by a program, while an editor has it.
        let copy = n.for_editor(&id)?;
        n.write(&id, "From an agent")?;
        assert_eq!(n.for_editor(&id)?, copy);
        assert_eq!(
            std::fs::read_to_string(&copy).map_err(told)?,
            "From an agent"
        );
        assert_eq!(n.all()?.len(), 2);

        let to = dir.join("out");
        assert_eq!(n.export(&to)?, 2);
        assert_eq!(n.export(&to)?, 2, "the same again is no error");
        n.write(&id, "Changed")?;
        assert!(n.export(&to).is_err(), "never written over");

        let _ = n.changes();
        n.delete(&id)?;
        assert!(n.delete(&id).is_err());
        assert_eq!(n.changes(), (Vec::new(), vec![id]));
        crate::kept::close();
        let _ = std::fs::remove_dir_all(dir.with_extension("state"));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(feature = "store")]
    #[test]
    fn a_locked_keychain_says_so_and_no_note_is_told_gone() -> Result<(), String> {
        let (mut n, dir) = in_database("locked")?;
        let state = dir.with_extension("state");
        std::fs::write(state.join("keychain/LOCKED"), "").map_err(|err| err.to_string())?;
        n.told.insert("1".to_owned(), 1);
        assert!(n.all().is_err() && n.create("x").is_err() && n.all_ids().is_none());
        assert_eq!(n.changes(), (Vec::new(), Vec::new()));
        let _ = std::fs::remove_dir_all(&state);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn the_finder_finds_titles_fuzzily_then_text_anywhere() {
        let note = |id: &str, text: &str, at_ms: u64| Note {
            id: id.to_owned(),
            title: title_of(text),
            text: text.to_owned(),
            at_ms,
        };
        let mut f = Finder::new(
            vec![
                note("3", "Deploy steps\nssh prod\nrestart nginx", 3000),
                note("2", "Groceries\nmilk", 2000),
                note("1", "nginx tuning\nworkers 4", 1000),
            ],
            10_000,
        );
        let labels = |f: &mut Finder, text: &str| -> Vec<String> {
            f.rows(text).into_iter().map(|row| row.label).collect()
        };
        assert_eq!(
            labels(&mut f, ""),
            ["Deploy steps", "Groceries", "nginx tuning"]
        );
        // The title first, then a note holding it in its text.
        assert_eq!(labels(&mut f, "nginx"), ["nginx tuning", "Deploy steps"]);
        assert_eq!(f.preview("2"), ["Groceries", "milk"]);
        assert!(
            matches!(f.pick(vec!["2".to_owned()]), Outcome::Host(line) if line == "note open 2")
        );
        // A title read as a word of the command still names a new note.
        assert!(
            matches!(f.create("open the door"), Outcome::Host(line) if line == "note new open the door")
        );
        assert!(matches!(f.create("Todo "), Outcome::Host(line) if line == "note new Todo"));
    }
}
