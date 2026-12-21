//! What the finders are built from, kept while it is the same, and
//! made early when the person will likely open one: speculation's
//! second use ([`crate::speculate`]).
//!
//! `find` (`Space f p`) is built from every pane's output, each line
//! once, and the shells' history files: read whole each time it opened.
//! Each pane's lines are kept now by its text's key
//! ([`i3tui_tiles::Component::text_key`]: what it wrote and its size), the
//! history by its files' sizes and times. What changed since is read
//! again; the rest is taken as it was. When `find` is a likely next
//! action, the history is read on a thread of its own and the panes'
//! lines one pane a turn of the loop, so a key never waits for more
//! than one pane.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::SystemTime;

use crate::find::Entry;

/// The actions that open `find`.
pub(crate) const FIND_ACTIONS: [&str; 1] = ["host find"];

/// What `find` lists, kept: the history, each pane's lines.
#[derive(Default)]
pub(crate) struct Find {
    pub(crate) history: History,
    pub(crate) outputs: Outputs,
    /// Made early, and `find` not opened since.
    pub(crate) prefetched: bool,
}

/// A history file as it is: its size and when it changed.
type Stamp = (PathBuf, u64, Option<SystemTime>);

fn stamps() -> Vec<Stamp> {
    crate::find::history_files()
        .into_iter()
        .map(|file| {
            let meta = std::fs::metadata(&file).ok();
            let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
            let at = meta.and_then(|meta| meta.modified().ok());
            (file, len, at)
        })
        .collect()
}

/// The shells' history, as `find` lists it, kept while its files are
/// the same.
#[derive(Default)]
pub(crate) struct History {
    kept: Option<(Vec<Stamp>, Vec<Entry>)>,
    /// Being read on a thread of its own.
    coming: Option<mpsc::Receiver<(Vec<Stamp>, Vec<Entry>)>>,
}

impl History {
    /// What the thread read, once it has (waited for when `wait`: it is
    /// doing just what is needed, faster than starting again).
    fn arrived(&mut self, wait: bool) {
        let Some(coming) = &self.coming else {
            return;
        };
        let got = if wait {
            coming.recv().ok()
        } else {
            match coming.try_recv() {
                Ok(got) => Some(got),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => None,
            }
        };
        self.coming = None;
        if got.is_some() {
            self.kept = got;
        }
    }

    fn fresh(&self, now: &[Stamp]) -> bool {
        self.kept.as_ref().is_some_and(|(at, _)| at == now)
    }

    /// The entries, and whether they were kept (not read now).
    pub(crate) fn entries(&mut self) -> (Vec<Entry>, bool) {
        self.arrived(true);
        let now = stamps();
        if let Some((_, entries)) = self.kept.as_ref().filter(|_| self.fresh(&now)) {
            return (entries.clone(), true);
        }
        let entries = crate::find::history();
        self.kept = Some((now, entries.clone()));
        (entries, false)
    }

    /// Read on a thread of its own, unless kept as the files are or
    /// being read already. Whether it began.
    pub(crate) fn prefetch(&mut self) -> bool {
        self.arrived(false);
        if self.coming.is_some() || self.fresh(&stamps()) {
            return false;
        }
        let (send, receive) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("imux prefetch".to_owned())
            .spawn(move || {
                // The stamps first: a file changed while it is read reads
                // as changed at the next look.
                let at = stamps();
                let _ = send.send((at, crate::find::history()));
            });
        if spawned.is_ok() {
            self.coming = Some(receive);
        }
        spawned.is_ok()
    }
}

/// Each pane's output lines as `find` lists them, kept by its text's
/// key and title.
#[derive(Default)]
pub(crate) struct Outputs {
    kept: HashMap<u32, (u64, String, Vec<Entry>)>,
    /// Panes to make early, one a turn.
    queued: VecDeque<u32>,
}

impl Outputs {
    /// Pane `pane`'s lines, kept when its `key` and `title` are the same,
    /// else made from `text()`; and whether they were kept.
    pub(crate) fn lines(
        &mut self,
        pane: u32,
        key: Option<u64>,
        title: &str,
        text: impl FnOnce() -> Option<String>,
    ) -> (Vec<Entry>, bool) {
        if let Some(key) = key
            && let Some((kept, named, lines)) = self.kept.get(&pane)
            && *kept == key
            && named == title
        {
            return (lines.clone(), true);
        }
        let lines = text().map_or_else(Vec::new, |text| crate::find::output(pane, title, &text));
        match key {
            Some(key) => {
                self.kept
                    .insert(pane, (key, title.to_owned(), lines.clone()));
            }
            None => {
                self.kept.remove(&pane);
            }
        }
        (lines, false)
    }

    /// Whether pane `pane`'s lines are kept as `key` and `title` say.
    pub(crate) fn fresh(&self, pane: u32, key: Option<u64>, title: &str) -> bool {
        key.is_some_and(|key| {
            self.kept
                .get(&pane)
                .is_some_and(|(kept, named, _)| *kept == key && named == title)
        })
    }

    /// Only `panes` kept: the others have gone.
    pub(crate) fn keep_only(&mut self, panes: &[u32]) {
        self.kept.retain(|pane, _| panes.contains(pane));
        self.queued.retain(|pane| panes.contains(pane));
    }

    /// `panes` to make early, one a turn.
    pub(crate) fn queue(&mut self, panes: impl IntoIterator<Item = u32>) {
        for pane in panes {
            if !self.queued.contains(&pane) {
                self.queued.push_back(pane);
            }
        }
    }

    /// Whether panes wait to be made early.
    pub(crate) fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    /// The next pane to make early.
    pub(crate) fn next_queued(&mut self) -> Option<u32> {
        self.queued.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_s_lines_are_kept_while_its_key_and_title_are_the_same() {
        let mut outputs = Outputs::default();
        let mut reads = 0;
        let mut read = |text: &str| {
            reads += 1;
            Some(text.to_owned())
        };
        let (lines, kept) = outputs.lines(1, Some(7), "sh", || read("a\nb\na"));
        assert_eq!((lines.len(), kept), (2, false));
        let (lines, kept) = outputs.lines(1, Some(7), "sh", || read("never read"));
        assert_eq!((lines.len(), kept), (2, true));
        // It wrote: read again.
        let (lines, kept) = outputs.lines(1, Some(8), "sh", || read("a\nb\nc"));
        assert_eq!((lines.len(), kept), (3, false));
        // Renamed: its lines say its title, read again.
        assert!(!outputs.fresh(1, Some(8), "vim"));
        // No key: never kept.
        let (_, kept) = outputs.lines(2, None, "x", || read("z"));
        assert!(!kept);
        let (_, kept) = outputs.lines(2, None, "x", || read("z"));
        assert!(!kept);
        assert_eq!(reads, 4);
        outputs.keep_only(&[2]);
        assert!(!outputs.fresh(1, Some(8), "sh"));
    }

    #[test]
    fn panes_queued_once_each_in_order() {
        let mut outputs = Outputs::default();
        outputs.queue([3, 1, 3]);
        outputs.queue([1, 2]);
        let order: Vec<u32> = std::iter::from_fn(|| outputs.next_queued()).collect();
        assert_eq!(order, [3, 1, 2]);
    }
}
