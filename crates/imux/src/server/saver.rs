//! The saved layout's file, written on a thread of its own: a write and
//! its `fsync` never hold the session's loop, which hands the text over
//! and goes on. Only the newest text waiting is written, each the whole
//! file. How each write went is heard back at the session's next save
//! ([`LayoutSaver::heard`]).
//!
//! The layout is serialised only when something may have changed it
//! since ([`LayoutSaver::touch`]), and written only when the text is not
//! the one written last.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

/// What the session and the writer share.
#[derive(Default)]
struct Slot {
    /// The write waiting, newest only: where, and the whole text.
    next: Option<(PathBuf, String)>,
    /// Whether the writer is writing one now.
    writing: bool,
    /// Whether the session still hands writes over: closed, the writer
    /// ends once nothing waits.
    closed: bool,
    /// How the writes done since the session last heard went, in turn.
    told: Vec<Result<(), String>>,
}

#[derive(Default)]
struct Shared {
    slot: Mutex<Slot>,
    /// Rung when a write is handed over, when one is done, and when the
    /// session closes.
    rung: Condvar,
}

impl Shared {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `text` written to the layout's file at `path`, whole: why not, when it
/// could not be.
fn write(path: &Path, text: &str) -> Result<(), String> {
    crate::layouts::save(path, text)
}

/// The writer's loop: the newest write waiting, each in turn, until the
/// session closes and nothing waits.
fn writer(shared: &Shared) {
    let mut slot = shared.slot();
    loop {
        let Some((path, text)) = slot.next.take() else {
            if slot.closed {
                return;
            }
            slot = shared
                .rung
                .wait(slot)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        slot.writing = true;
        drop(slot);
        let done = write(&path, &text);
        slot = shared.slot();
        slot.writing = false;
        slot.told.push(done);
        shared.rung.notify_all();
    }
}

/// The session's saved layout, kept by a writer thread of its own.
pub(super) struct LayoutSaver {
    shared: Arc<Shared>,
    /// The writer; none when no thread could be had, the writes then
    /// done on the session's own.
    thread: Option<JoinHandle<()>>,
    /// Where it is to be saved since a rename that could not move it.
    pub(super) unmoved: Option<PathBuf>,
    /// Whether something may have changed the layout since it was last
    /// serialised.
    changed: bool,
    /// The text last handed over: the same is not written again.
    last: String,
    /// Why the last write failed: told once until one works.
    failed: Option<String>,
}

impl LayoutSaver {
    pub(super) fn new() -> Self {
        let shared = Arc::<Shared>::default();
        let writes = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("imux-save".to_owned())
            .spawn(move || writer(&writes))
            .ok();
        Self {
            shared,
            thread,
            unmoved: None,
            changed: true,
            last: String::new(),
            failed: None,
        }
    }

    /// Something may have changed the layout: the next save serialises
    /// it.
    pub(super) fn touch(&mut self) {
        self.changed = true;
    }

    /// Whether the layout may have changed since this was last asked:
    /// whether a save is worth serialising it.
    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Forgotten what was written: the next save writes, whatever it
    /// holds.
    pub(super) fn forget(&mut self) {
        self.last.clear();
        self.changed = true;
    }

    /// Hands `text` over to be written to `path`, when it is not what was
    /// written last; never waits for it.
    pub(super) fn save(&mut self, path: &Path, text: String) {
        if text == self.last {
            return;
        }
        self.last.clone_from(&text);
        if self.thread.is_none() {
            let done = write(path, &text);
            self.shared.slot().told.push(done);
            return;
        }
        self.shared.slot().next = Some((path.to_owned(), text));
        self.shared.rung.notify_all();
    }

    /// Writes `text` to `path` and waits until it is on the disk, after
    /// anything handed over before: how it went.
    pub(super) fn save_now(&mut self, path: &Path, text: String) -> Result<(), String> {
        self.last.clear();
        self.save(path, text);
        self.settle();
        self.shared.slot().told.last().cloned().unwrap_or(Ok(()))
    }

    /// Waits until nothing handed over is left to write: a file moved or
    /// taken away after is never written again by a write begun before.
    pub(super) fn settle(&self) {
        let mut slot = self.shared.slot();
        while self.thread.is_some() && (slot.next.is_some() || slot.writing) {
            slot = self
                .shared
                .rung
                .wait(slot)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// How the writes went since last heard: why the last failed, when it
    /// is a reason not told yet. A failed write is tried again at the
    /// next save, whether or not anything changed.
    pub(super) fn heard(&mut self) -> Option<String> {
        let told = std::mem::take(&mut self.shared.slot().told);
        let mut tell = None;
        for done in told {
            match done {
                Ok(()) => self.failed = None,
                Err(why) => {
                    self.forget();
                    tell = self.failed(why);
                }
            }
        }
        tell
    }

    /// `why` the layout could not be saved: itself when it is not the
    /// reason told last.
    pub(super) fn failed(&mut self, why: String) -> Option<String> {
        if self.failed.as_ref() == Some(&why) {
            return None;
        }
        self.failed = Some(why.clone());
        Some(why)
    }
}

impl Drop for LayoutSaver {
    /// What was handed over is written before the session lets go.
    fn drop(&mut self) {
        self.shared.slot().closed = true;
        self.shared.rung.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LayoutSaver;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-saver-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn a_layout_handed_over_is_written_off_the_session_s_thread_newest_last() {
        let dir = folder("written");
        let path = dir.join("s.json");
        let mut saver = LayoutSaver::new();
        assert!(saver.take_changed(), "the first save serialises");
        assert!(!saver.take_changed(), "nothing changed since");
        saver.touch();
        assert!(saver.take_changed());
        for n in 0..20 {
            saver.save(&path, format!("{{\"n\": {n}}}"));
        }
        saver.settle();
        assert_eq!(
            std::fs::read_to_string(&path).ok().as_deref(),
            Some("{\"n\": 19}")
        );
        assert_eq!(saver.heard(), None, "every write worked");
        // The same text is not written again.
        let _ = std::fs::remove_file(&path);
        saver.save(&path, "{\"n\": 19}".to_owned());
        saver.settle();
        assert!(!path.exists());
        drop(saver);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_that_fails_is_told_once_and_tried_again() {
        let dir = folder("fails");
        // Its folder a file: never written.
        let blocked = dir.join("file");
        let _ = std::fs::write(&blocked, "");
        let path = blocked.join("s.json");
        let mut saver = LayoutSaver::new();
        let _ = saver.take_changed();
        saver.save(&path, "{}".to_owned());
        saver.settle();
        let why = saver.heard();
        assert!(
            why.as_deref().is_some_and(|why| why.contains("s.json")),
            "{why:?}"
        );
        assert!(saver.take_changed(), "tried again at the next save");
        saver.save(&path, "{}".to_owned());
        saver.settle();
        assert_eq!(saver.heard(), None, "the same reason is told once");
        let now = saver.save_now(&path, "{}".to_owned());
        assert!(now.is_err(), "waited for: {now:?}");
        let fine = dir.join("s.json");
        assert_eq!(saver.save_now(&fine, "{}".to_owned()), Ok(()));
        assert_eq!(saver.heard(), None);
        drop(saver);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
