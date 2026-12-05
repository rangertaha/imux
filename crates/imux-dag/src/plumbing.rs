//! A plan's pipes, connected: each source stream read by an `imux stream`
//! program, copied (filtered to the lines holding `match`, if set) to its
//! target: a task's input or channel (written by `imux stream --send`),
//! this program's stdout, or a file. Several pipes into one target share
//! its writer. When the last of them ends, the target waits for the
//! scheduler (see [`Plumbing::settle`]): a source tried again lets it go
//! unended, its next run's pipes ending it; sources whose runs are over
//! end it (Ctrl+D, for a task's input given `eof`) and close it. Whether
//! a source runs again is the scheduler's to say, never a reader's.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use imux_dag::{End, Pipe, State};

/// Where a pipe writes, shared by the pipes into it.
struct Target {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    /// The pipes into it still running.
    feeding: AtomicUsize,
    /// It is a task's input: Ctrl+D ends it when a pipe into it says
    /// `eof`.
    input: bool,
    eof: std::sync::atomic::AtomicBool,
    /// The runs feeding it: each source task and the pane of its run.
    sources: Vec<(String, u32)>,
}

impl Target {
    fn write(&self, bytes: &[u8]) -> bool {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        match writer.as_mut() {
            Some(writer) => writer
                .write_all(bytes)
                .and_then(|()| writer.flush())
                .is_ok(),
            None => false,
        }
    }

    /// Closes it: ended first (Ctrl+D, a task's input given `eof`)
    /// when `end`.
    fn close(&self, end: bool) {
        if end && self.input && self.eof.load(Ordering::Acquire) {
            self.write(b"\x04");
        }
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// What the runs feeding it say of it, by `states`: none while one
    /// still runs; `Some(false)` when one is tried again (another run
    /// will feed and end it); `Some(true)` when all are over.
    fn verdict(&self, states: &std::collections::BTreeMap<String, State>) -> Option<bool> {
        let mut end = true;
        for (task, pane) in &self.sources {
            match states.get(task) {
                Some(State::Running { pane: now, .. }) if now == pane => return None,
                Some(State::Running { .. } | State::Retrying { .. }) => end = false,
                _ => {}
            }
        }
        Some(end)
    }
}

/// The targets every pipe into which has ended, waiting for the
/// scheduler's word on their sources.
type Drained = Arc<Mutex<Vec<Arc<Target>>>>;

/// The programs and threads carrying a group's pipes.
#[derive(Default)]
pub(crate) struct Plumbing {
    children: Vec<Child>,
    /// The threads copying, one a pipe.
    copies: Vec<std::thread::JoinHandle<()>>,
    drained: Drained,
}

impl Drop for Plumbing {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Plumbing {
    /// Closes the targets drained whose sources' runs `states` says are
    /// over (ended) or tried again (let go unended); the rest wait.
    pub(crate) fn settle(&self, states: &std::collections::BTreeMap<String, State>) {
        self.drained
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|target| match target.verdict(states) {
                Some(end) => {
                    target.close(end);
                    false
                }
                None => true,
            });
    }

    /// Waits for what the pipes carry to arrive (their sources end with
    /// their tasks), at most `wait`, the targets settled by `states`
    /// (every task's run over); then lets the writers finish.
    pub(crate) fn finish(
        &mut self,
        wait: std::time::Duration,
        states: &std::collections::BTreeMap<String, State>,
    ) {
        let since = std::time::Instant::now();
        for copy in std::mem::take(&mut self.copies) {
            while !copy.is_finished() && since.elapsed() < wait {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if copy.is_finished() {
                let _ = copy.join();
            }
        }
        self.settle(states);
        for child in &mut self.children {
            while since.elapsed() < wait {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    /// `imux stream` on `target`'s pane `pane`, stream `name`.
    fn stream(imux: &Path, target: Option<&str>, pane: u32, name: &str, send: bool) -> Command {
        imux_kernel::stream::Streams::new(imux, target).command(pane, name, send)
    }

    /// Opens target `to` (the task's pane and stream in `end`, for a
    /// task's): its writer.
    fn open(
        &mut self,
        imux: &Path,
        target: Option<&str>,
        to: &End,
        end: Option<&(u32, String)>,
    ) -> Result<Target, String> {
        let (writer, input): (Box<dyn Write + Send>, bool) = match (to, end) {
            (End::Print, _) => (Box::new(std::io::stdout()), false),
            (End::File(path), _) => (
                Box::new(
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "a file the plan names, the person's, its mode theirs: not private"
                    )]
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(PathBuf::from(path))
                        .map_err(|err| format!("{path}: {err}"))?,
                ),
                false,
            ),
            (End::Task { .. }, Some((pane, stream))) => {
                let mut child = Self::stream(imux, target, *pane, stream, true)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()
                    .map_err(|err| format!("{}: {err}", imux.display()))?;
                let stdin = child.stdin.take().ok_or("no way into the pipe")?;
                self.children.push(child);
                (Box::new(stdin), stream == "input")
            }
            (End::Task { task, .. }, None) => return Err(format!("task {task} has no pane")),
        };
        Ok(Target {
            writer: Mutex::new(Some(writer)),
            feeding: AtomicUsize::new(0),
            input,
            eof: std::sync::atomic::AtomicBool::new(false),
            sources: Vec::new(),
        })
    }

    /// Connects `pipes`, their tasks in `panes`: readers on every source,
    /// writers on every target. A pipe whose task has no pane is left out.
    pub(crate) fn connect(
        &mut self,
        imux: &Path,
        target: Option<&str>,
        pipes: &[Pipe],
        panes: &HashMap<String, u32>,
    ) -> Result<(), String> {
        let mut targets: HashMap<End, Target> = HashMap::new();
        let mut plumbed = Vec::new();
        for pipe in pipes {
            let End::Task { task, stream } = &pipe.from else {
                continue;
            };
            let Some(&source) = panes.get(task) else {
                continue;
            };
            let target_end = match &pipe.to {
                End::Task { task, stream } => match panes.get(task) {
                    Some(&pane) => Some((pane, stream.clone())),
                    None => continue,
                },
                _ => None,
            };
            if !targets.contains_key(&pipe.to) {
                let opened = self.open(imux, target, &pipe.to, target_end.as_ref())?;
                targets.insert(pipe.to.clone(), opened);
            }
            if let Some(sink) = targets.get_mut(&pipe.to) {
                sink.feeding.fetch_add(1, Ordering::AcqRel);
                if pipe.eof {
                    sink.eof.store(true, Ordering::Release);
                }
                sink.sources.push((task.clone(), source));
            }
            plumbed.push((source, stream.clone(), pipe.clone()));
        }
        let targets: HashMap<End, Arc<Target>> = targets
            .into_iter()
            .map(|(end, sink)| (end, Arc::new(sink)))
            .collect();
        for (source, stream, pipe) in plumbed {
            let Some(sink) = targets.get(&pipe.to).map(Arc::clone) else {
                continue;
            };
            let drained = Arc::clone(&self.drained);
            let mut reader = Self::stream(imux, target, source, &stream, false)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|err| format!("{}: {err}", imux.display()))?;
            let out = reader.stdout.take().ok_or("no way out of the pipe")?;
            self.children.push(reader);
            let filter = pipe.filter.clone();
            self.copies.push(std::thread::spawn(move || {
                copy(out, &sink, filter.as_deref());
                // The last pipe into it ended: the scheduler says how.
                if sink.feeding.fetch_sub(1, Ordering::AcqRel) == 1 {
                    drained
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(sink);
                }
            }));
        }
        Ok(())
    }
}

/// Which of a pipe's lines to pass: those holding a filter, each whole
/// or not at all. A line too long to hold is read in pieces and decided
/// by its first (its first [`imux_kernel::read::MOST_LINE`] bytes): then
/// passed or dropped whole, its rest with it, never a fragment.
struct Matcher<'a> {
    filter: &'a [u8],
    /// The decision for the line under way, made on its first piece.
    passing: Option<bool>,
}

impl<'a> Matcher<'a> {
    const fn new(filter: &'a str) -> Self {
        Self {
            filter: filter.as_bytes(),
            passing: None,
        }
    }

    /// Whether to write `piece`, a whole line (`ended`) or its piece.
    fn pass(&mut self, piece: &[u8], ended: bool) -> bool {
        let filter = self.filter;
        let passing = *self.passing.get_or_insert_with(|| {
            filter.is_empty() || piece.windows(filter.len()).any(|window| window == filter)
        });
        if ended {
            self.passing = None;
        }
        passing
    }
}

/// Copies `from` to `to`, only lines holding `filter` when set.
fn copy(from: impl Read, to: &Target, filter: Option<&str>) {
    if let Some(filter) = filter {
        let mut lines = BufReader::new(from);
        let mut line = Vec::new();
        let mut matcher = Matcher::new(filter);
        loop {
            // A line past its most is decided by its first piece: never all of
            // a line with no end held.
            match imux_kernel::read::line(&mut lines, &mut line, imux_kernel::read::MOST_LINE) {
                Ok(None) | Err(_) => break,
                Ok(Some(ended)) => {
                    if matcher.pass(&line, ended) && !to.write(&line) {
                        break;
                    }
                }
            }
        }
    } else {
        let mut from = from;
        if let Err(err) =
            imux_kernel::read::each_chunk(&mut from, 16 * 1024, |chunk| to.write(chunk))
        {
            eprintln!("imux-dag: a pipe's reading: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Matcher;

    #[test]
    fn a_line_in_pieces_is_decided_by_its_first_and_passed_or_dropped_whole() {
        let mut matcher = Matcher::new("77");
        assert!(matcher.pass(b"a77", false), "its first piece holds it");
        assert!(matcher.pass(b"b", false), "its rest passes with it");
        assert!(matcher.pass(b"c\n", true));
        assert!(!matcher.pass(b"x7", false), "decided on its first piece");
        assert!(!matcher.pass(b"7\n", true), "dropped whole, no fragment");
        assert!(matcher.pass(b"77\n", true), "a new line, afresh");
    }
}
