//! A plan's pipes, connected: each source stream read by an `imux stream`
//! program, copied (filtered to the lines holding `match`, if set) to its
//! target: a task's input or channel (written by `imux stream --send`),
//! this program's stdout, or a file. Several pipes into one target share
//! its writer. When the last of them ends, the target waits for the
//! scheduler (see [`Plumbing::settle`]): a source tried again lets it go
//! unended, its next run's pipes ending it (joining the target while
//! another source still feeds it, so neither ends it alone); sources
//! whose runs are over end it (Ctrl+D, for a task's input given `eof`)
//! and close it. Whether
//! a source runs again is the scheduler's to say, never a reader's. A
//! target tried again after its sources' runs are over is given what
//! each pipe carried in them (kept up to 16 MiB a pipe; one that carried
//! more fails the run), then ended.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{End, Pipe, State};

/// Where a pipe writes, shared by the pipes into it.
struct Target {
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    /// Closed: told without waiting for a write under way.
    closed: AtomicBool,
    /// The pipes into it still running.
    feeding: AtomicUsize,
    /// It is a task's input: Ctrl+D ends it when a pipe into it says
    /// `eof`.
    input: bool,
    eof: std::sync::atomic::AtomicBool,
    /// Whether what was written to it last ended a line: a terminal's
    /// Ctrl+D ends its input only at a line's start (after a part of a
    /// line it gives that part, no end).
    at_line_start: std::sync::atomic::AtomicBool,
    /// The file it is, or this program's output: one that takes no more is
    /// said, and fails the run (a task may end its reading when it will).
    kept: Option<String>,
    /// What was piped into a file or printed and lost: why, a line each.
    lost: Arc<Mutex<Vec<String>>>,
    /// The runs feeding it: each source task and the pane of its run
    /// (a source tried again adds its next run, joining it).
    sources: Mutex<Vec<(String, u32)>>,
}

impl Target {
    /// Whether it is still written to (not closed).
    fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    fn write(&self, bytes: &[u8]) -> bool {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let wrote = match writer.as_mut() {
            Some(writer) => writer.write_all(bytes).and_then(|()| writer.flush()),
            None => return false,
        };
        if let (Err(err), Some(kept)) = (&wrote, &self.kept)
            && err.kind() != std::io::ErrorKind::BrokenPipe
        {
            let why = format!("{kept}: {err}: what was piped there is lost from there on");
            let mut lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
            if !lost.contains(&why) {
                lost.push(why);
            }
        }
        let wrote = wrote.is_ok();
        if wrote && let Some(last) = bytes.last() {
            self.at_line_start.store(*last == b'\n', Ordering::Release);
        }
        wrote
    }

    /// Closes it: ended first (Ctrl+D, a task's input given `eof`)
    /// when `end`.
    fn close(&self, end: bool) {
        if end && self.input && self.eof.load(Ordering::Acquire) {
            // After a part of a line, the first Ctrl+D gives that part and
            // the second ends the input; at a line's start one does.
            if self.at_line_start.load(Ordering::Acquire) {
                self.write(b"\x04");
            } else {
                self.write(b"\x04\x04");
            }
        }
        self.closed.store(true, Ordering::Release);
        self.writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }

    /// What the runs feeding it say of it, by `states`: none while one
    /// still runs; `Some(false)` when one is tried again (another run
    /// will feed and end it); `Some(true)` when all are over.
    fn verdict(&self, states: &BTreeMap<String, State>) -> Option<bool> {
        let mut end = true;
        let sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
        for (task, pane) in sources.iter() {
            match states.get(task) {
                Some(State::Running { pane: now, .. }) if now == pane => return None,
                Some(state) if !state.run_over() => end = false,
                _ => {}
            }
        }
        Some(end)
    }
}

/// The targets every pipe into which has ended, waiting for the
/// scheduler's word on their sources.
type Drained = Arc<Mutex<Vec<Arc<Target>>>>;

/// How long who waits for a pipe's other side waits at a time.
const TURN: std::time::Duration = std::time::Duration::from_millis(10);

/// The most of a pipe's output kept to give again.
const KEPT_MOST: usize = 16 * 1024 * 1024;

/// What a pipe carried in its source's last run, kept for a target tried
/// again: given it from the start, then ended, as the run gave and ended
/// it.
pub(crate) struct Carried {
    /// The pane of that run.
    run: u32,
    /// How much of it, from its start, is kept no more ([`KEPT_MOST`]).
    gone: usize,
    /// The rest.
    bytes: Vec<u8>,
    /// All of it was read.
    whole: bool,
    /// How far each [`Kept::give`] under way has given it.
    given: HashMap<u64, usize>,
}

impl Carried {
    /// Keeps `bytes`: false when there is no room till who is given it
    /// has taken more. With none given it, what is too long to give again
    /// goes.
    fn push(&mut self, bytes: &[u8]) -> bool {
        if self.bytes.len() + bytes.len() > KEPT_MOST {
            let end = self.gone + self.bytes.len();
            let taken = self.given.values().copied().min().unwrap_or(end) - self.gone;
            if taken < self.bytes.len() / 2 {
                return false;
            }
            self.bytes.drain(..taken);
            self.gone += taken;
        }
        self.bytes.extend_from_slice(bytes);
        true
    }
}

/// What every group's plumbing shares: each pipe's [`Carried`], by the
/// pipe (two pipes between the same ends, filtered apart, kept apart),
/// and the targets open, by their end and their task's pane.
#[derive(Default, Clone)]
pub(crate) struct Kept {
    carried: Arc<Mutex<HashMap<Pipe, Carried>>>,
    /// A target still open, joined by a source's run tried again: one
    /// target however many runs feed it, ended when every source's run
    /// is over, never by the run tried again while another still feeds
    /// it.
    open: Arc<Mutex<Open>>,
    /// What a pipe carried and was lost (the disk full, or too long to
    /// give a task tried again): the run did not go well.
    lost: Arc<Mutex<Vec<String>>>,
    /// The next [`Kept::give`]'s number.
    gives: Arc<AtomicU64>,
}

impl Kept {
    /// Writes into `sink` what `pipe` carried in its source's last run,
    /// from its start, and what it goes on to carry until that run is
    /// read whole. Its start gone ([`KEPT_MOST`]), none of it: lost.
    fn give(&self, pipe: &Pipe, sink: &Target) {
        let id = self.gives.fetch_add(1, Ordering::Relaxed);
        let run = {
            let mut carried = self.carried.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(carried) = carried.get_mut(pipe) else {
                return;
            };
            if carried.gone > 0 {
                self.lose(format!(
                    "{} carried more than {} MiB: {} tried again could not be given it",
                    pipe.from,
                    KEPT_MOST / 1024 / 1024,
                    pipe.to
                ));
                return;
            }
            carried.given.insert(id, 0);
            carried.run
        };
        let mut at = 0;
        loop {
            let mut next = None;
            // None once its source runs again: that run's pipe feeds it.
            self.of_run(pipe, run, |carried| {
                carried.given.insert(id, at);
                next = Some((carried.bytes[at - carried.gone..].to_vec(), carried.whole));
            });
            let Some((mut bytes, whole)) = next else {
                return;
            };
            // Another pipe feeds it too: whole lines, never one's spliced
            // into another's (but one too long to wait for the end of).
            if !whole && bytes.len() < KEPT_MOST / 2 && sink.feeding.load(Ordering::Acquire) > 1 {
                let line = bytes.iter().rposition(|byte| *byte == b'\n');
                bytes.truncate(line.map_or(0, |end| end + 1));
            }
            if bytes.is_empty() && !whole {
                std::thread::sleep(TURN);
                continue;
            }
            if !sink.write(&bytes) || whole {
                break;
            }
            at += bytes.len();
        }
        self.of_run(pipe, run, |carried| {
            carried.given.remove(&id);
        });
    }

    /// Keeps `bytes`, carried by `pipe` in run `run`, once there is room.
    fn keep(&self, pipe: &Pipe, run: u32, bytes: &[u8]) {
        let mut kept = false;
        while !kept {
            // Its source running again keeps this no more.
            kept = true;
            self.of_run(pipe, run, |carried| kept = carried.push(bytes));
            if !kept {
                std::thread::sleep(TURN);
            }
        }
    }

    /// Notes what was lost, and `why`: once each.
    fn lose(&self, why: String) {
        let mut lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
        if !lost.contains(&why) {
            lost.push(why);
        }
    }

    /// Whether what `pipe` carries in run `run` of its source is to be
    /// kept by who asks: not when it is already (its target tried again
    /// as the run goes on), so it is kept whole, and once.
    fn begin(&self, pipe: &Pipe, run: u32) -> bool {
        let mut carried = self.carried.lock().unwrap_or_else(PoisonError::into_inner);
        if carried.get(pipe).is_some_and(|carried| carried.run == run) {
            return false;
        }
        carried.insert(
            pipe.clone(),
            Carried {
                run,
                gone: 0,
                bytes: Vec::new(),
                whole: false,
                given: HashMap::new(),
            },
        );
        true
    }

    /// Whether what `pipe` carries in run `run` is read already.
    fn reads(&self, pipe: &Pipe, run: u32) -> bool {
        let carried = self.carried.lock().unwrap_or_else(PoisonError::into_inner);
        carried.get(pipe).is_some_and(|carried| carried.run == run)
    }

    /// Tells `told` what is kept of run `run` through `pipe`: nothing
    /// once its source runs again.
    fn of_run(&self, pipe: &Pipe, run: u32, told: impl FnOnce(&mut Carried)) {
        let mut carried = self.carried.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(carried) = carried.get_mut(pipe).filter(|carried| carried.run == run) {
            told(carried);
        }
    }

    /// What the pipes carried and was lost: why, if any.
    pub(crate) fn lost(&self) -> Option<String> {
        let lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
        (!lost.is_empty()).then(|| lost.join("; "))
    }
}

/// The targets open, by their end and their task's pane.
type Open = HashMap<(End, Option<u32>), std::sync::Weak<Target>>;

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
    pub(crate) fn settle(&self, states: &BTreeMap<String, State>) {
        self.drained
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|target| match target.verdict(states) {
                // Fed again since it drained (a run tried again joined
                // it): never closed under its pipes; the last of them to
                // end drains it again.
                _ if target.feeding.load(Ordering::Acquire) > 0 => false,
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
    pub(crate) fn finish(&mut self, wait: std::time::Duration, states: &BTreeMap<String, State>) {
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

    /// `imux stream` on pane `pane`'s stream `name`.
    fn stream(
        streams: &imux_kernel::stream::Streams,
        pane: u32,
        name: &str,
        send: bool,
    ) -> Command {
        let mut command = streams.command(pane, name, send);
        // Not in the terminal's group: a Ctrl+C there stops the tasks, and
        // these carry what they write as they end.
        imux_kernel::process::own_group(&mut command);
        command
    }

    /// Opens target `to` (the task's pane and stream in `end`, for a
    /// task's): its writer.
    fn open(
        &mut self,
        streams: &imux_kernel::stream::Streams,
        to: &End,
        end: Option<&(u32, String)>,
        lost: &Arc<Mutex<Vec<String>>>,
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
                let mut child = Self::stream(streams, *pane, stream, true)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|err| format!("{}: {err}", streams.imux().display()))?;
                let stdin = child.stdin.take().ok_or("no way into the pipe")?;
                if let Some(said) = child.stderr.take() {
                    imux_kernel::process::thread(move || {
                        // A task may end having read what it wanted: no error.
                        for line in std::io::BufRead::lines(BufReader::new(said))
                            .map_while(Result::ok)
                            .filter(|line| !line.contains(imux_kernel::stream::UNTAKEN))
                        {
                            imux_kernel::complain!("{line}");
                        }
                    })?;
                }
                self.children.push(child);
                (Box::new(stdin), stream == "input")
            }
            (End::Task { task, .. }, None) => return Err(format!("task {task} has no pane")),
        };
        Ok(Target {
            writer: Mutex::new(Some(writer)),
            closed: AtomicBool::new(false),
            feeding: AtomicUsize::new(0),
            input,
            eof: std::sync::atomic::AtomicBool::new(false),
            at_line_start: std::sync::atomic::AtomicBool::new(true),
            kept: match to {
                End::File(path) => Some(path.clone()),
                End::Print => Some("the output".to_owned()),
                End::Task { .. } => None,
            },
            lost: Arc::clone(lost),
            sources: Mutex::new(Vec::new()),
        })
    }

    /// Target `to` (its task's pane and stream in `end`) as open still,
    /// another source feeding it (joined), or opened anew.
    fn joined(
        &mut self,
        streams: &imux_kernel::stream::Streams,
        to: &End,
        end: Option<&(u32, String)>,
        kept: &Kept,
    ) -> Result<Arc<Target>, String> {
        let key = (to.clone(), end.map(|(pane, _)| *pane));
        let mut open = kept.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|_, sink| sink.strong_count() > 0);
        if let Some(sink) = open
            .get(&key)
            .and_then(std::sync::Weak::upgrade)
            .filter(|sink| sink.is_open())
        {
            return Ok(sink);
        }
        let sink = Arc::new(self.open(streams, to, end, &kept.lost)?);
        open.insert(key, Arc::downgrade(&sink));
        Ok(sink)
    }

    /// Gives `sink` what `pipe` carried in its source's last run
    /// ([`Kept::give`]), on a thread of its own as any pipe is copied: the
    /// task reads nothing till its gate opens, and more than its input
    /// holds would wait for that. Counted already in what feeds it.
    fn give(&mut self, pipe: Pipe, sink: Arc<Target>, kept: &Kept) -> Result<(), String> {
        let drained = Arc::clone(&self.drained);
        let kept = kept.clone();
        self.copies.push(imux_kernel::process::thread(move || {
            kept.give(&pipe, &sink);
            fed(sink, &drained);
        })?);
        Ok(())
    }

    /// Connects `pipes`, their tasks in `panes`: readers on every source,
    /// writers on every target. A pipe whose task has no pane is left out.
    /// A pipe whose source's runs are over by `states`
    /// ([`State::run_over`], as [`Target`]'s verdict reads them) feeds a
    /// task tried again from what it carried then (`kept`), and ends it.
    pub(crate) fn connect(
        &mut self,
        streams: &imux_kernel::stream::Streams,
        pipes: &[Pipe],
        panes: &HashMap<String, u32>,
        states: &BTreeMap<String, State>,
        kept: &Kept,
    ) -> Result<(), String> {
        let mut targets: HashMap<End, Arc<Target>> = HashMap::new();
        let mut plumbed = Vec::new();
        let mut given = Vec::new();
        for pipe in pipes {
            let End::Task { task, stream } = &pipe.from else {
                continue;
            };
            let source = panes.get(task).copied();
            // Its source's run over, into a task tried again: given what
            // it carried. Over and into anything else: nothing to do.
            let over = states.get(task).is_some_and(State::run_over);
            if source.is_none() && !(over && matches!(pipe.to, End::Task { .. })) {
                continue;
            }
            let target_end = match &pipe.to {
                End::Task { task, stream } => match panes.get(task) {
                    Some(&pane) => Some((pane, stream.clone())),
                    None => continue,
                },
                _ => None,
            };
            if !targets.contains_key(&pipe.to) {
                let sink = self.joined(streams, &pipe.to, target_end.as_ref(), kept)?;
                targets.insert(pipe.to.clone(), sink);
            }
            if let Some(sink) = targets.get(&pipe.to) {
                if pipe.eof {
                    sink.eof.store(true, Ordering::Release);
                }
                sink.feeding.fetch_add(1, Ordering::AcqRel);
                if let Some(source) = source {
                    sink.sources
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((task.clone(), source));
                    plumbed.push((source, stream.clone(), pipe.clone()));
                } else {
                    given.push((pipe.clone(), Arc::clone(sink)));
                }
            }
        }
        for (pipe, sink) in given {
            self.give(pipe, sink, kept)?;
        }
        // The pipes kept for so far: a second block the same as one
        // before it carries as the first does, kept once (given again by
        // each, as each carried it).
        let mut keeping = std::collections::HashSet::new();
        for (source, stream, pipe) in plumbed {
            // Its run goes on, and was read from its start for the target's
            // try before: an input that is to end is given it all, never
            // the rest alone as if that were the whole.
            if matches!(pipe.to, End::Task { .. })
                && !keeping.contains(&pipe)
                && kept.reads(&pipe, source)
                && let Some(sink) = targets.get(&pipe.to)
                && sink.eof.load(Ordering::Acquire)
            {
                self.give(pipe, Arc::clone(sink), kept)?;
                continue;
            }
            // A run afresh: what it carries kept anew, for a task tried
            // again (a pipe printed or into a file is given to none).
            let key = pipe.clone();
            let keeps = matches!(pipe.to, End::Task { .. })
                && keeping.insert(key.clone())
                && kept.begin(&key, source);
            let kept = kept.clone();
            let Some(sink) = targets.get(&pipe.to).map(Arc::clone) else {
                continue;
            };
            let drained = Arc::clone(&self.drained);
            // All of it, its task held back while who takes it is behind, as
            // a shell's pipe does (a channel's writers never wait).
            let all = match stream.as_str() {
                "output" | "stdout" | "stderr" => format!("{stream}:wait"),
                _ => stream,
            };
            let mut reader = Self::stream(streams, source, &all, false)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|err| format!("{}: {err}", streams.imux().display()))?;
            let out = reader.stdout.take().ok_or("no way out of the pipe")?;
            self.children.push(reader);
            let filter = pipe.filter.clone();
            self.copies.push(imux_kernel::process::thread(move || {
                // Read on past a target gone (it failed, reading no more):
                // what it is given when it is tried again.
                copy(out, &sink, filter.as_deref(), |bytes| {
                    if keeps {
                        kept.keep(&key, source, bytes);
                    }
                    keeps
                });
                if keeps {
                    kept.of_run(&key, source, |carried| carried.whole = true);
                }
                fed(sink, &drained);
            })?);
        }
        Ok(())
    }
}

/// A pipe into `sink` has ended; the last of them: the scheduler says
/// how it does.
fn fed(sink: Arc<Target>, drained: &Drained) {
    if sink.feeding.fetch_sub(1, Ordering::AcqRel) == 1 {
        drained
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sink);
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

/// Copies `from` to `to`, only lines holding `filter` when set, each
/// piece told to `carried`: whether to read on once `to` takes no more.
fn copy(
    from: impl Read,
    to: &Target,
    filter: Option<&str>,
    mut carried: impl FnMut(&[u8]) -> bool,
) {
    let mut taken = true;
    let mut pass = |bytes: &[u8]| {
        taken = taken && to.write(bytes);
        carried(bytes) || taken
    };
    // Whole lines when filtered, or when another pipe feeds the same
    // target too: chunks cut where a read stopped would splice one
    // pipe's line into the middle of another's.
    let shared = to.feeding.load(Ordering::Acquire) > 1;
    if filter.is_some() || shared {
        let mut lines = BufReader::new(from);
        let mut line = Vec::new();
        let mut matcher = filter.map(Matcher::new);
        loop {
            // A line past its most is decided by its first piece: never all of
            // a line with no end held.
            match imux_kernel::read::line(&mut lines, &mut line, imux_kernel::read::MOST_LINE) {
                Ok(None) | Err(_) => break,
                Ok(Some(ended)) => {
                    if matcher
                        .as_mut()
                        .is_none_or(|matcher| matcher.pass(&line, ended))
                        && !pass(&line)
                    {
                        break;
                    }
                }
            }
        }
    } else {
        let mut from = from;
        if let Err(err) = imux_kernel::read::each_chunk(&mut from, 16 * 1024, pass) {
            imux_kernel::complain!("imux dag: a pipe's reading: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Matcher;
    #[cfg(unix)]
    use super::{Kept, Plumbing};
    use crate::{Ended, Plan, Scheduler};
    #[cfg(unix)]
    use std::collections::HashMap;

    #[test]
    fn a_retried_consumer_of_a_failed_producer_gets_its_eof() {
        let Ok(plan) = Plan::load(
            "[settings]\non_failure = \"continue\"\n\
             [task.produce]\nrun = \"false\"\n\
             [task.consume]\nrun = \"grep x\"\nretry = 1\n\
             [[pipe]]\nfrom = \"produce.stdout\"\nto = \"consume.input\"\neof = true\n",
        ) else {
            panic!("the plan reads");
        };
        let mut run = Scheduler::new(plan.clone());
        assert_eq!(run.ready().concat(), ["consume", "produce"]);
        run.started("consume", 2);
        run.started("produce", 1);
        // produce fails for good: its run is over, and its pipe ends
        // consume's input.
        assert!(matches!(
            run.ended(1, Some(1), false),
            Some((_, Ended::Failed(_)))
        ));
        // grep, given no x, exits 1: tried again, alone.
        assert_eq!(
            run.ended(2, Some(1), false),
            Some(("consume".to_owned(), Ended::Retry(2)))
        );
        assert_eq!(run.ready().concat(), ["consume"]);

        // The group [consume] connected again, in pane 3, as the runner
        // connects it: an imux (a shell script, so on Unix) whose `stream
        // --send` keeps what it is sent.
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("imux-dag-retried-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let imux = dir.join("imux");
            let script = format!(
                "#!/bin/sh\n# imux stream [--send] -p PANE NAME\n\
                 if [ \"$2\" = --send ]; then cat > {}/send-$4-$5; else sleep 0.2; fi\n",
                dir.display()
            );
            assert!(std::fs::write(&imux, script).is_ok());
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::Permissions::from_mode(0o755);
                assert!(std::fs::set_permissions(&imux, mode).is_ok());
            }
            let ends: HashMap<String, u32> = [("consume".to_owned(), 3)].into();
            let states = run.states().clone();
            let kept = Kept::default();
            let mut plumbing = Plumbing::default();
            let connected = plumbing.connect(
                &imux_kernel::stream::Streams::new(&imux, None),
                &plan.pipes,
                &ends,
                &states,
                &kept,
            );
            assert_eq!(connected, Ok(()));
            plumbing.settle(&states);
            plumbing.finish(std::time::Duration::from_secs(2), &states);
            drop(plumbing);
            let sent = std::fs::read(dir.join("send-3-input")).unwrap_or_default();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(
                sent.contains(&0x04),
                "consume's second run: its input never ended (no Ctrl+D), so `grep x` waits for ever"
            );
        }
    }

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
