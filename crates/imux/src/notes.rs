//! Notes: text the person writes in their editor, kept. Each note is a
//! file of its own (`$XDG_DATA_HOME/imux/notes/<id>.md`, theirs alone),
//! the editor's to write; its first line is its title. The session looks
//! at the folder each second, and a note saved (or taken away) since is
//! published (`note.saved`, `note.deleted`) for imux store, which keeps
//! them for full text search (`store.notes`). `:notes` finds them, the
//! titles in a list and the one on beside it; Enter opens it again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use i3tui_tiles::{Choice, ChooserSource, Outcome};
use serde::Serialize;

/// A note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Note {
    /// Its name: the file's, digits only (when it was made, in ms).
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
        .map_or_else(|| "untitled".to_owned(), str::to_owned)
}

/// Whether `id` names a note: digits only, never a path.
fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The notes' folder, and what of it was told.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    /// The folder; none: the default one.
    dir: Option<PathBuf>,
    /// Each note's time as last told.
    told: HashMap<String, SystemTime>,
    /// The editor's pane each note was opened in: opened again, it is
    /// gone to, not a second editor on the file.
    pub(crate) editors: HashMap<String, i3tui_tiles::PaneId>,
}

impl Notes {
    /// The notes in folder `dir`.
    #[cfg(test)]
    pub(crate) fn at(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            told: HashMap::new(),
            editors: HashMap::new(),
        }
    }

    /// The folder, made the person's alone when it is not there.
    pub(crate) fn dir(&self) -> Result<PathBuf, String> {
        let dir = match &self.dir {
            Some(dir) => dir.clone(),
            None => imux_kernel::dirs::data_home()
                .ok_or("no data folder for notes: set XDG_DATA_HOME or HOME")?
                .join("imux")
                .join("notes"),
        };
        imux_kernel::dirs::private_dir(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        Ok(dir)
    }

    /// Note `id`'s file.
    pub(crate) fn path(&self, id: &str) -> Result<PathBuf, String> {
        if !valid(id) {
            return Err(format!("no note {id}"));
        }
        Ok(self.dir()?.join(format!("{id}.md")))
    }

    /// A new note, its first line `title` when given: its name.
    /// The name is claimed by making its file new (refused when one is
    /// there), never by looking first: two sessions making notes at once
    /// never get the same name, the second write in place of the first.
    pub(crate) fn create(&self, title: &str) -> Result<String, String> {
        let dir = self.dir()?;
        let text = if title.trim().is_empty() {
            String::new()
        } else {
            format!("{}\n\n", title.trim())
        };
        let mut id = millis(SystemTime::now());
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
        imux_kernel::dirs::write_whole(&path, text.as_bytes())
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Note `id` taken away.
    pub(crate) fn delete(&self, id: &str) -> Result<(), String> {
        let path = self.path(id)?;
        std::fs::remove_file(&path).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => format!("no note {id}"),
            _ => format!("note {id}: {err}"),
        })
    }

    /// Note `id`, as it is now; "no note" only when it is not there, any
    /// other failure said as it is. A note not in UTF-8 (written by
    /// another editor) is read as near as it can be, never left out.
    pub(crate) fn read(&self, id: &str) -> Result<Note, String> {
        let path = self.path(id)?;
        let told = |err: std::io::Error| match err.kind() {
            std::io::ErrorKind::NotFound => format!("no note {id}"),
            _ => format!("note {id}: {err}"),
        };
        let bytes = imux_kernel::dirs::read_private(&path).map_err(told)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let at = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(told)?;
        Ok(Note {
            id: id.to_owned(),
            title: title_of(&text),
            text,
            at_ms: millis(at),
        })
    }

    /// Every note's name and when it was saved.
    fn times(&self) -> Vec<(String, SystemTime)> {
        let Ok(dir) = self.dir() else {
            return Vec::new();
        };
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        read.filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = name.strip_suffix(".md")?.to_owned();
                let at = entry.metadata().and_then(|m| m.modified()).ok()?;
                valid(&id).then_some((id, at))
            })
            .collect()
    }

    /// Every note, the newest saved first.
    pub(crate) fn all(&self) -> Vec<Note> {
        let mut notes: Vec<Note> = self
            .times()
            .into_iter()
            .filter_map(|(id, _)| self.read(&id).ok())
            .collect();
        notes.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then(b.id.cmp(&a.id)));
        notes
    }

    /// The notes saved and taken away since last asked, kept as told: the
    /// folder read once, so a save that lands meanwhile is the next
    /// change, never lost between two readings, and a note that cannot
    /// be read now is tried again the next time.
    pub(crate) fn changes(&mut self) -> (Vec<Note>, Vec<String>) {
        // A folder that cannot be read now (gone, swapped for a link) is
        // no news: never every note taken away.
        if self.all_ids().is_none() {
            return (Vec::new(), Vec::new());
        }
        let now = self.times();
        let mut saved = Vec::new();
        let mut told = std::collections::HashMap::new();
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
        let gone = self
            .told
            .keys()
            .filter(|id| !now.iter().any(|(now, _)| now == *id))
            .cloned()
            .collect();
        self.told = told;
        (saved, gone)
    }

    /// Every note's id, none when the folder cannot be read (never an
    /// empty list then, which would take every note away from a store).
    pub(crate) fn all_ids(&self) -> Option<Vec<String>> {
        std::fs::read_dir(self.dir().ok()?).ok()?;
        Some(self.times().into_iter().map(|(id, _)| id).collect())
    }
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
        assert_eq!(n.all().len(), 320, "none written over another");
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
        assert_eq!(n.all().len(), 1);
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
