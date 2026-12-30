//! Each terminal's named streams, for programs outside to connect to:
//!
//! * `output`: what the program writes, as it writes it (read);
//! * `input`: bytes for the program, as if typed (write);
//! * `events`: what happens to the pane, a JSON object a line (`title`,
//!   `bell`, `exit`) (read);
//! * any other name: a channel of the pane's own, which every program
//!   connected to it reads and writes, each reading what the others
//!   wrote.
//!
//! A connection names its stream once, then carries raw bytes each way
//! (see [`crate::proto::Request::Stream`]).

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};

pub(crate) mod senders;

/// The streams every terminal has.
pub(crate) const OUTPUT: &str = "output";
pub(crate) const INPUT: &str = "input";
pub(crate) const EVENTS: &str = "events";
/// The channel a gated pane's program waits on (`imux task-wrap`): it
/// starts at the first byte written there, or the channel's end.
pub(crate) const GATE: &str = "gate";

/// Whether stream `name` is written by the pane alone: its reader sends
/// nothing and never closes its side while it reads, so its connection
/// ending is its reader gone. A reader's [`WAIT`] said or not.
pub(crate) fn read_only(name: &str) -> bool {
    matches!(
        name.strip_suffix(WAIT).unwrap_or(name),
        OUTPUT | EVENTS | "stdout" | "stderr"
    )
}

/// Said after a stream the pane writes (`output:wait`), what its reader
/// asks: all of it, the pane held back while the reader is behind (as
/// a pipe holds back its writer), never a chunk missed. `imux mesh run`
/// reads its command's output so. Without it a reader too far behind
/// misses chunks, and is told so: `{"event":"missed","stream","bytes"}`
/// on the pane's `events` (in its own queue, for a reader of `events`)
/// once it has room again. Never a channel's: its name is its own. Nor
/// `events`' (`events:wait` is read as `events`): the session's loop
/// writes those (a feed pane's keys, mouse and size), and it never waits
/// for a reader.
pub(crate) const WAIT: &str = ":wait";

/// The stream a reader of `name` reads, and whether it waits ([`WAIT`]).
fn reading_as(name: &str) -> (&str, bool) {
    match name.strip_suffix(WAIT) {
        Some(EVENTS) => (EVENTS, false),
        Some(base) if read_only(base) => (base, true),
        _ => (name, false),
    }
}

/// How many chunks a reader may fall behind before it misses some (or,
/// one that waits, holds its pane back).
const BACKLOG: usize = 4096;

/// Where a program's input goes.
pub(crate) type Writer = Arc<Mutex<Box<dyn Input>>>;

/// A terminal's input: written by the session (typing) and by each
/// connection to its `input` or `feed` stream, one chunk at a time.
pub(crate) trait Input: Write + Send {
    /// All of `bytes`, from stream connection `from`. A pane that reads
    /// its input as lines (a table, a chart) keeps what each connection
    /// sent of a line not yet ended apart: two sources writing at once
    /// never splice each other's lines.
    fn write_from(&mut self, from: u64, bytes: &[u8]) -> std::io::Result<()> {
        let _ = from;
        self.write_all(bytes)?;
        self.flush()
    }

    /// Stream connection `from` ended: what it left of a line goes.
    fn ended(&mut self, from: u64) {
        let _ = from;
    }

    /// What tells how much of what was written its program is still to be
    /// given; none for a pane that reads its input itself, at once.
    fn left(&self) -> Option<Left> {
        None
    }
}

/// How much of a [`Queued`] input is still to be given to its program,
/// told after the terminal is gone too (its input not kept open by it).
pub(crate) struct Left {
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    gone: Arc<AtomicBool>,
}

impl Left {
    /// None once the program takes no more, what was left lost.
    fn now(&self) -> Option<usize> {
        let waiting = self.waiting.load(Ordering::Acquire);
        (!self.gone.load(Ordering::Acquire)).then_some(waiting)
    }
}

impl Input for Queued {
    fn left(&self) -> Option<Left> {
        Some(Left {
            waiting: Arc::clone(&self.waiting),
            gone: Arc::clone(&self.gone),
        })
    }
}
impl Input for Vec<u8> {}
impl Input for std::io::Sink {}

/// How long a stream connection waits for room for one write of input
/// before the program is taken for one not reading it: the connection
/// closed, the rest not written.
const STALLED: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the end of a writer's input waits for a program that takes
/// none of it before it is left to be read later.
const SETTLED: std::time::Duration = std::time::Duration::from_secs(5);

/// The most input queued for a program that is not reading it.
const QUEUED_MOST: usize = 4 * 1024 * 1024;

/// A program's input, written by a thread of its own: a program that
/// stops reading its terminal (a raw-mode TUI busy elsewhere) fills its
/// queue, never the session's loop. Past [`QUEUED_MOST`] waiting, more
/// is refused (`WouldBlock`), not waited for: the bound is on what
/// waits, so one write larger than it into an empty queue is taken.
pub(crate) struct Queued {
    send: std::sync::mpsc::Sender<Vec<u8>>,
    waiting: Arc<std::sync::atomic::AtomicUsize>,
    /// A write to the program failed: it is gone, and every write after
    /// is refused, so `pane send` and a script's typing say so rather
    /// than reporting what was never read as typed.
    gone: Arc<AtomicBool>,
}

impl Queued {
    /// Input to `out`, through a thread named `name`.
    pub(crate) fn new(mut out: Box<dyn Write + Send>, name: String) -> Self {
        let (send, take) = std::sync::mpsc::channel::<Vec<u8>>();
        let waiting = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gone = Arc::new(AtomicBool::new(false));
        let left = Arc::clone(&waiting);
        let ended = Arc::clone(&gone);
        let _ = std::thread::Builder::new().name(name).spawn(move || {
            // Once a write fails the program is gone: the rest is dropped.
            for bytes in &take {
                if !ended.load(Ordering::Acquire)
                    && out.write_all(&bytes).and_then(|()| out.flush()).is_err()
                {
                    ended.store(true, Ordering::Release);
                }
                // After `ended`: what was dropped is never taken for given.
                left.fetch_sub(bytes.len(), std::sync::atomic::Ordering::Release);
            }
        });
        Self {
            send,
            waiting,
            gone,
        }
    }
}

impl Write for Queued {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.gone.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the program's input is closed",
            ));
        }
        let ordering = std::sync::atomic::Ordering::Relaxed;
        let waiting = self.waiting.load(ordering);
        if waiting > 0 && waiting + bytes.len() > QUEUED_MOST {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "the program is not reading its input",
            ));
        }
        self.waiting.fetch_add(bytes.len(), ordering);
        self.send.send(bytes.to_vec()).map_err(|_| {
            self.waiting.fetch_sub(bytes.len(), ordering);
            std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the program's input is closed",
            )
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// What an ended stream says to a reader joining late, if anything.
type LastWords = Option<Arc<[u8]>>;

/// One reader of a stream.
struct Reader {
    /// Its connection.
    conn: u64,
    tx: mpsc::SyncSender<Arc<[u8]>>,
    /// The stream's last words, put here, never in the queue (which
    /// drops what a slow reader has no room for): read after the queue
    /// ends.
    last: Arc<OnceLock<Arc<[u8]>>>,
    /// Whether it waits for room rather than missing chunks ([`WAIT`]).
    wait: bool,
    /// The bytes it missed, not told yet.
    missed: usize,
    /// Whether it is still a reader: false once let go (however: its
    /// connection gone, its stream ended, its terminal gone), so a
    /// publisher waiting for its room stops waiting.
    live: Arc<AtomicBool>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
    }
}

/// The event telling a reader it missed `bytes` of stream `name`.
fn missed_event(name: &str, bytes: usize) -> serde_json::Value {
    serde_json::json!({ "event": "missed", "stream": name, "bytes": bytes })
}

/// `chunk` sent to a reader that waits ([`WAIT`]), waiting for its room
/// while it is `live`: the publisher (the pane's reader) held back, as
/// a pipe holds back its writer, no lock held meanwhile.
fn send_waiting(tx: &mpsc::SyncSender<Arc<[u8]>>, live: &AtomicBool, chunk: Arc<[u8]>) {
    let mut chunk = chunk;
    let mut pause = std::time::Duration::from_millis(1);
    loop {
        match tx.try_send(chunk) {
            Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => return,
            Err(mpsc::TrySendError::Full(back)) => {
                if !live.load(Ordering::Acquire) {
                    return;
                }
                chunk = back;
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// What a reader of a stream is sent: its chunks as they come (some
/// missed by a reader too far behind), then the stream's last words
/// (the exit event), never missed, then the end.
pub(crate) struct Feed {
    rx: mpsc::Receiver<Arc<[u8]>>,
    last: Arc<OnceLock<Arc<[u8]>>>,
    told: bool,
}

impl Feed {
    /// The next chunk, waiting for it: none once the stream ended.
    pub(crate) fn recv(&mut self) -> Option<Arc<[u8]>> {
        match self.rx.recv() {
            Ok(chunk) => Some(chunk),
            Err(_) if !self.told => {
                self.told = true;
                self.last.get().cloned()
            }
            Err(_) => None,
        }
    }

    /// The next chunk if one is waiting.
    #[cfg(test)]
    fn try_recv(&self) -> Option<Arc<[u8]>> {
        self.rx.try_recv().ok()
    }
}

impl Iterator for Feed {
    type Item = Arc<[u8]>;

    fn next(&mut self) -> Option<Arc<[u8]>> {
        self.recv()
    }
}

/// A reader of a terminal's stream, subscribed ([`Hub::subscribe`]):
/// dropped, it is let go, its [`Feed`] ended, whatever the pane does.
pub(crate) struct Reading<'a> {
    hub: &'a Hub,
    term: u64,
    name: String,
    conn: u64,
}

impl Reading<'_> {
    /// Its connection.
    pub(crate) const fn conn(&self) -> u64 {
        self.conn
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.hub.unsubscribe(self.term, &self.name, self.conn);
    }
}

/// The session's streams: who reads each, and where each terminal's
/// input goes.
#[derive(Default)]
pub(crate) struct Hub {
    /// Whether anyone reads any stream: output pours past unlooked at
    /// while no one does.
    any: AtomicBool,
    /// Each terminal's streams' readers, by the terminal, then the
    /// stream's name: a chunk published finds its readers by a borrowed
    /// name, nothing allocated.
    readers: Mutex<HashMap<u64, HashMap<String, Vec<Reader>>>>,
    inputs: Mutex<HashMap<u64, Writer>>,
    /// The terminals held open though their program ended: nothing reads
    /// what they are sent.
    unread: Mutex<std::collections::HashSet<u64>>,
    /// The writers still connected to each terminal's split streams
    /// (`stdout`, `stderr`, the wrapper's): a terminal gone leaves those
    /// streams' readers until the last writer ends, so what it sent
    /// before its program ended is heard. Locked after `readers`.
    writing: Mutex<HashMap<(u64, String), usize>>,
    /// The streams ended while their terminal stays (a held pane's
    /// program gone: its `output`, its `events` after `exit`), with the
    /// last words a reader joining late is sent (the exit event) before
    /// it sees the end: an end is a stream's state, kept, never inferred
    /// from the terminal being gone. Locked after `writing`.
    ended: Mutex<HashMap<(u64, String), LastWords>>,
    next: AtomicU64,
    /// Who writes each terminal's `feed` ([`senders`]), by the
    /// connection: a table's menu lists them. Locked alone.
    senders: Mutex<HashMap<u64, Senders>>,
    /// Counted up as a sender comes or goes: a pane listing them looks
    /// again only when it moved.
    senders_moved: AtomicU64,
}

/// A terminal's senders, each by its connection.
type Senders = Vec<(u64, Arc<senders::Sender>)>;

/// A writer of a terminal's `feed`, connected ([`Hub::sending`]): listed
/// while it is, gone when dropped.
pub(crate) struct Sending<'a> {
    hub: &'a Hub,
    term: u64,
    conn: u64,
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        let mut senders = self
            .hub
            .senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = senders.get_mut(&self.term) {
            list.retain(|(conn, _)| *conn != self.conn);
            if list.is_empty() {
                senders.remove(&self.term);
            }
        }
        self.hub.senders_moved.fetch_add(1, Ordering::Release);
    }
}

/// A stream connection that may write a terminal's input, connected
/// ([`Hub::inputting`]): its unended line dropped when it is.
pub(crate) struct Inputting<'a> {
    hub: &'a Hub,
    term: u64,
    /// The number its writes are known by ([`Hub::input_waiting`],
    /// [`Hub::publish`]).
    pub(crate) id: u64,
}

impl Drop for Inputting<'_> {
    fn drop(&mut self) {
        self.hub.input_ended(self.term, self.id);
    }
}

/// A writer of a terminal's split stream, connected ([`Hub::writer`]):
/// the stream outlives its terminal while one is; the last one dropped
/// ends it, its terminal there or gone (the one place a split stream
/// ends).
pub(crate) struct Writing<'a> {
    hub: &'a Hub,
    term: u64,
    name: String,
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        // The one lock order: inputs, readers, writing.
        let inputs = self
            .hub
            .inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut readers = self
            .hub
            .readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut writing = self
            .hub
            .writing
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (self.term, self.name.clone());
        let left = writing.get_mut(&key).map_or(0, |count| {
            *count = count.saturating_sub(1);
            *count
        });
        if left > 0 {
            return;
        }
        writing.remove(&key);
        self.hub
            .end_locked(&inputs, &mut readers, self.term, &self.name, None);
    }
}

impl Hub {
    /// Terminal `term`'s input is written to `writer`.
    pub(crate) fn add_terminal(&self, term: u64, writer: Writer) {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(term, writer);
    }

    /// Terminal `term` is gone: its streams end, every reader let go.
    /// A split stream still written to (its writer connected) stays,
    /// its readers with it, until that writer ends ([`Writing`]).
    pub(crate) fn remove_terminal(&self, term: u64) {
        // Its input and its readers taken in one step, under the locks
        // in the one order (inputs, readers, writing): a reader joins a
        // terminal that is there, or one already ended, never one half
        // gone that nothing will end again.
        let mut inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        inputs.remove(&term);
        self.unread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&term);
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        let writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        self.ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(of, _), _| *of != term);
        if let Some(names) = readers.get_mut(&term) {
            names.retain(|name, _| writing.contains_key(&(term, name.clone())));
            if names.is_empty() {
                readers.remove(&term);
            }
        }
        self.any.store(!readers.is_empty(), Ordering::Relaxed);
    }

    /// A writer of terminal `term`'s split stream `name` connects: none
    /// when the terminal is gone. Taken before the writer is answered,
    /// so a program's end can never come between its writer's last bytes
    /// and their readers.
    pub(crate) fn writer(&self, term: u64, name: &str) -> Option<Writing<'_>> {
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        if !inputs.contains_key(&term) {
            return None;
        }
        let mut writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        // An end is for good: a stream ended takes no writer again (what
        // it sent would reach no reader, and a reader joining sees the
        // end).
        if self
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&(term, name.to_owned()))
        {
            return None;
        }
        *writing.entry((term, name.to_owned())).or_insert(0) += 1;
        drop(writing);
        Some(Writing {
            hub: self,
            term,
            name: name.to_owned(),
        })
    }

    /// Ends terminal `term`'s stream `name` for its readers: their
    /// connections close, as at the end of a file.
    pub(crate) fn close(&self, term: u64, name: &str) {
        self.end(term, name, None);
    }

    /// Ends terminal `term`'s stream `name`: `last` (its last words: the
    /// exit event) sent to its readers, who are then let go, and the end
    /// kept while the terminal stays, so a reader joining later is sent
    /// `last` and sees the end at once, never left waiting.
    pub(crate) fn end(&self, term: u64, name: &str, last: Option<&[u8]>) {
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        self.end_locked(&inputs, &mut readers, term, name, last);
    }

    /// [`Hub::end`], `inputs` and `readers` locked by the caller.
    fn end_locked(
        &self,
        inputs: &HashMap<u64, Writer>,
        readers: &mut HashMap<u64, HashMap<String, Vec<Reader>>>,
        term: u64,
        name: &str,
        last: Option<&[u8]>,
    ) {
        let last: Option<Arc<[u8]>> = last.map(Arc::from);
        if let Some(names) = readers.get_mut(&term) {
            if let (Some(list), Some(last)) = (names.get(name), &last) {
                for reader in list {
                    let _ = reader.last.set(Arc::clone(last));
                }
            }
            names.remove(name);
            if names.is_empty() {
                readers.remove(&term);
            }
        }
        if inputs.contains_key(&term) {
            // Ended once: a later end keeps the first one's last words.
            self.ended
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry((term, name.to_owned()))
                .or_insert(last);
        }
        self.any.store(!readers.is_empty(), Ordering::Relaxed);
    }

    /// Whether terminal `term` is here.
    pub(crate) fn has(&self, term: u64) -> bool {
        self.inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&term)
    }

    /// A new reader of terminal `term`'s stream `name`: the reader, let
    /// go when dropped, and what it is sent.
    /// A terminal gone (closed since its reader found it) gives one that
    /// has ended already: its reader sees the end at once.
    /// A name with [`WAIT`] after a stream the pane writes is a reader of
    /// that stream that waits for room, never missing a chunk.
    pub(crate) fn subscribe(&self, term: u64, name: &str) -> (Reading<'_>, Feed) {
        let (name, wait) = reading_as(name);
        let conn = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = mpsc::sync_channel(BACKLOG);
        let last = Arc::new(OnceLock::new());
        let reading = Reading {
            hub: self,
            term,
            name: name.to_owned(),
            conn,
        };
        let feed = Feed {
            rx,
            last: Arc::clone(&last),
            told: false,
        };
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        if !inputs.contains_key(&term) {
            return (reading, feed);
        }
        // Ended while its terminal stays: its last words, then the end.
        if let Some(words) = self
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(term, name.to_owned()))
        {
            if let Some(words) = words {
                let _ = last.set(Arc::clone(words));
            }
            return (reading, feed);
        }
        self.readers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(term)
            .or_default()
            .entry(name.to_owned())
            .or_default()
            .push(Reader {
                conn,
                tx,
                last,
                wait,
                missed: 0,
                live: Arc::new(AtomicBool::new(true)),
            });
        self.any.store(true, Ordering::Relaxed);
        drop(inputs);
        (reading, feed)
    }

    /// Reader `conn` of terminal `term`'s stream `name` is gone.
    fn unsubscribe(&self, term: u64, name: &str, conn: u64) {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(names) = readers.get_mut(&term) {
            if let Some(list) = names.get_mut(name) {
                list.retain(|reader| reader.conn != conn);
                if list.is_empty() {
                    names.remove(name);
                }
            }
            if names.is_empty() {
                readers.remove(&term);
            }
        }
        self.any.store(!readers.is_empty(), Ordering::Relaxed);
    }

    /// Sends `bytes` to every reader of terminal `term`'s stream `name`
    /// but connection `from`. A reader too far behind misses them, and is
    /// told so once it has room again (`missed`, [`WAIT`]); one that waits
    /// holds this publisher back until it has room; one gone is dropped.
    ///
    /// A gate opens once, for good: written, it ends with what was written
    /// as its last words, so a reader joining after (the wrapper, slow to
    /// start) is let through at once, never kept waiting by a write that
    /// came before it ([`GATE`]).
    pub(crate) fn publish(&self, term: u64, name: &str, bytes: &[u8], from: Option<u64>) {
        if name == GATE && !bytes.is_empty() {
            self.end(term, GATE, Some(bytes));
            return;
        }
        if !self.any.load(Ordering::Relaxed) || bytes.is_empty() {
            return;
        }
        let chunk: Arc<[u8]> = Arc::from(bytes);
        // Those that wait for room, and the misses to tell: done after
        // the lock is let go, so a reader behind never holds up the rest.
        let mut waiting = Vec::new();
        let mut told = Vec::new();
        {
            let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(list) = readers.get_mut(&term).and_then(|names| names.get_mut(name)) else {
                return;
            };
            list.retain_mut(|reader| {
                if Some(reader.conn) == from {
                    return true;
                }
                // A reader of `events` is told in its own queue, first.
                if reader.missed > 0 && name == EVENTS {
                    let mut line = missed_event(EVENTS, reader.missed).to_string();
                    line.push('\n');
                    match reader.tx.try_send(Arc::from(line.as_bytes())) {
                        Ok(()) => reader.missed = 0,
                        Err(mpsc::TrySendError::Full(_)) => {
                            reader.missed += chunk.len();
                            return true;
                        }
                        Err(mpsc::TrySendError::Disconnected(_)) => return false,
                    }
                }
                match reader.tx.try_send(Arc::clone(&chunk)) {
                    Ok(()) => {
                        if reader.missed > 0 {
                            told.push(std::mem::take(&mut reader.missed));
                        }
                        true
                    }
                    Err(mpsc::TrySendError::Full(_)) if reader.wait => {
                        waiting.push((reader.tx.clone(), Arc::clone(&reader.live)));
                        true
                    }
                    Err(mpsc::TrySendError::Full(_)) => {
                        reader.missed += chunk.len();
                        true
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => false,
                }
            });
        }
        for (tx, live) in waiting {
            send_waiting(&tx, &live, Arc::clone(&chunk));
        }
        for bytes in told {
            self.event(term, &missed_event(name, bytes));
        }
    }

    /// Ends terminal `term`'s `events` with `event` (a JSON object, the
    /// exit), which a reader joining later is sent too.
    pub(crate) fn last_event(&self, term: u64, event: &serde_json::Value) {
        let mut line = event.to_string();
        line.push('\n');
        self.end(term, EVENTS, Some(line.as_bytes()));
    }

    /// Sends event `event` (a JSON object) to terminal `term`'s `events`.
    pub(crate) fn event(&self, term: u64, event: &serde_json::Value) {
        if !self.any.load(Ordering::Relaxed) {
            return;
        }
        let mut line = event.to_string();
        line.push('\n');
        self.publish(term, EVENTS, line.as_bytes(), None);
    }

    /// What tells how much of terminal `term`'s input is left to be given
    /// ([`Self::input_taken`]).
    pub(crate) fn input_left(&self, term: u64) -> Option<Left> {
        let inputs = self.inputs.lock().unwrap_or_else(PoisonError::into_inner);
        let writer = Arc::clone(inputs.get(&term)?);
        drop(inputs);
        let writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
        writer.left()
    }

    /// Waits for terminal `term`'s program to be given all that is queued
    /// for it, as `left` tells: false when it ended first, the rest lost.
    /// One that reads none for [`SETTLED`] still has it to read.
    pub(crate) fn input_taken(&self, term: u64, left: &Left) -> bool {
        let mut last = usize::MAX;
        let mut since = std::time::Instant::now();
        loop {
            match left.now() {
                None => return false,
                Some(0) => return true,
                // A terminal closed says nothing to a write under way.
                Some(_) if !self.has(term) => return false,
                Some(left) if left < last => {
                    last = left;
                    since = std::time::Instant::now();
                }
                Some(_) if since.elapsed() >= SETTLED => return true,
                Some(_) => {}
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Terminal `term`'s program ended: what it is sent from here on is
    /// not taken, though its pane is held open.
    pub(crate) fn program_ended(&self, term: u64) {
        if self.has(term) {
            self.unread
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(term);
        }
    }

    /// Writes `bytes` to terminal `term`'s program, as typed (false when
    /// it is gone or its input closed), waiting while its queue is full
    /// rather than refused: a stream connection's (`imux stream -p N
    /// input`, a dag pipe), on a thread of its own, so a writer quicker
    /// than the program is held back, the socket pushing back on it,
    /// never cut off with the rest lost. The session's loop never waits.
    /// A program that takes nothing for [`STALLED`] is not reading: the
    /// write is refused, and its connection let go (its client gone or
    /// not, never a thread kept for ever). `from` is the connection's
    /// number ([`Self::connection`]).
    pub(crate) fn input_waiting(&self, term: u64, from: u64, bytes: &[u8]) -> bool {
        let since = std::time::Instant::now();
        loop {
            let unread = self.unread.lock().unwrap_or_else(PoisonError::into_inner);
            if unread.contains(&term) {
                return false;
            }
            drop(unread);
            let writer = self
                .inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&term)
                .cloned();
            let Some(writer) = writer else {
                return false;
            };
            let written = {
                let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
                writer.write_from(from, bytes)
            };
            match written {
                Ok(()) => return true,
                // Full: the lock let go while it waits, so typing and the
                // session's own writes go on meanwhile.
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        && since.elapsed() < STALLED =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => return false,
            }
        }
    }

    /// A stream connection to terminal `term`, known by its `reading`'s
    /// number if it reads (what it publishes is not echoed to it), else
    /// one of its own: when what this gives is dropped, what it wrote to
    /// the terminal's input of a line not yet ended goes.
    pub(crate) fn inputting(&self, term: u64, reading: Option<&Reading<'_>>) -> Inputting<'_> {
        Inputting {
            hub: self,
            term,
            id: reading.map_or_else(|| self.connection(), Reading::conn),
        }
    }

    /// Stream connection `from`, which wrote terminal `term`'s input,
    /// ended: what it left of a line not yet ended is dropped, never
    /// joined to another connection's next line.
    pub(crate) fn input_ended(&self, term: u64, from: u64) {
        let writer = self
            .inputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&term)
            .cloned();
        if let Some(writer) = writer {
            writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ended(from);
        }
    }

    /// A number for a stream connection, none other's (never 0: the
    /// session's own writes).
    pub(crate) fn connection(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// `sender` writes terminal `term`'s `feed` while what this gives is
    /// held.
    pub(crate) fn sending(&self, term: u64, sender: senders::Sender) -> Sending<'_> {
        let conn = self.next.fetch_add(1, Ordering::Relaxed);
        self.senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(term)
            .or_default()
            .push((conn, Arc::new(sender)));
        self.senders_moved.fetch_add(1, Ordering::Release);
        Sending {
            hub: self,
            term,
            conn,
        }
    }

    /// How often a sender came or went: a pane listing them looks again
    /// ([`Self::senders`]) only when this moved.
    pub(crate) fn senders_moved(&self) -> u64 {
        self.senders_moved.load(Ordering::Acquire)
    }

    /// Who writes terminal `term`'s `feed`, the first connected first.
    pub(crate) fn senders(&self, term: u64) -> Vec<Arc<senders::Sender>> {
        self.senders
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&term)
            .map(|list| list.iter().map(|(_, sender)| Arc::clone(sender)).collect())
            .unwrap_or_default()
    }

    /// Terminal `term`'s streams with readers, and how many each has.
    pub(crate) fn names(&self, term: u64) -> Vec<(String, usize)> {
        let readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        let mut names: Vec<(String, usize)> = readers
            .get(&term)
            .into_iter()
            .flatten()
            .map(|(name, list)| (name.clone(), list.len()))
            .collect();
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_connection_waits_for_a_slow_program_and_loses_nothing() {
        /// A program reading its input slowly.
        struct Slow(Arc<std::sync::atomic::AtomicUsize>);
        impl Write for Slow {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                std::thread::sleep(std::time::Duration::from_millis(2));
                self.0
                    .fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let got = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hub = Hub::default();
        let queued = Queued::new(Box::new(Slow(Arc::clone(&got))), "slow".to_owned());
        hub.add_terminal(7, Arc::new(Mutex::new(Box::new(queued))));
        // More than the queue holds, sent faster than it is read.
        let chunk = vec![b'x'; 16 * 1024];
        let total = 6 * 1024 * 1024 / chunk.len();
        for n in 0..total {
            assert!(
                hub.input_waiting(7, 1, &chunk),
                "chunk {n} of {total} refused"
            );
        }
        let since = std::time::Instant::now();
        while got.load(std::sync::atomic::Ordering::Relaxed) < total * chunk.len() {
            assert!(
                since.elapsed() < std::time::Duration::from_secs(30),
                "all read"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn each_connection_s_input_is_told_by_its_number_and_its_end() {
        /// Who wrote what (nothing: ended), in turn.
        type Told = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;
        /// A pane that hears who wrote and who ended.
        #[derive(Default)]
        struct Heard(Told);
        impl Write for Heard {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Input for Heard {
            fn write_from(&mut self, from: u64, bytes: &[u8]) -> std::io::Result<()> {
                self.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((from, bytes.to_vec()));
                Ok(())
            }
            fn ended(&mut self, from: u64) {
                self.0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((from, Vec::new()));
            }
        }
        let heard = Heard::default();
        let told = Arc::clone(&heard.0);
        let hub = Hub::default();
        hub.add_terminal(4, Arc::new(Mutex::new(Box::new(heard))));
        let (one, two) = (hub.connection(), hub.connection());
        assert!(one != two && one != 0 && two != 0, "{one} {two}");
        assert!(hub.input_waiting(4, one, b"{\"a\":"));
        assert!(hub.input_waiting(4, two, b"{}\n"));
        hub.input_ended(4, one);
        assert_eq!(
            *told.lock().unwrap_or_else(PoisonError::into_inner),
            vec![
                (one, b"{\"a\":".to_vec()),
                (two, b"{}\n".to_vec()),
                (one, Vec::new())
            ]
        );
    }

    #[test]
    fn a_gate_opened_before_its_reader_joins_lets_it_through() {
        let hub = Hub::default();
        hub.add_terminal(9, Arc::new(Mutex::new(Box::new(Vec::new()))));
        // A reader of another stream, as imux mesh run waits for.
        let (_out, _out_feed) = hub.subscribe(9, OUTPUT);
        hub.publish(9, GATE, b"go", None);
        // The wrapper, slow to start, joins after.
        let (_wrapper, mut gate) = hub.subscribe(9, GATE);
        assert_eq!(gate.recv().as_deref(), Some(&b"go"[..]), "let through");
        assert!(gate.recv().is_none(), "open for good");
    }

    #[test]
    fn input_to_a_program_not_reading_is_queued_then_refused_never_waited_for() {
        /// A program that never reads: every write blocks.
        struct Stuck(std::sync::mpsc::Receiver<()>);
        impl Write for Stuck {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (unstick, stuck) = std::sync::mpsc::channel();
        let mut queued = Queued::new(Box::new(Stuck(stuck)), "test input".to_owned());
        let since = std::time::Instant::now();
        let chunk = vec![b'x'; 64 * 1024];
        let mut taken = 0;
        while queued.write_all(&chunk).is_ok() {
            taken += chunk.len();
        }
        assert!(
            since.elapsed() < std::time::Duration::from_secs(2),
            "never blocked"
        );
        assert!(
            taken >= QUEUED_MOST - chunk.len() && taken <= QUEUED_MOST,
            "{taken}"
        );
        drop(unstick);
        // The bound is on what waits: one write past it into an empty
        // queue is taken (a large paste), the next refused while it waits.
        let (unstick, stuck) = std::sync::mpsc::channel();
        let mut queued = Queued::new(Box::new(Stuck(stuck)), "test input".to_owned());
        assert!(queued.write_all(&vec![b'x'; QUEUED_MOST + 1]).is_ok());
        assert!(queued.write_all(b"more").is_err());
        drop(unstick);
    }

    /// Once a write to the program fails (it is gone), the writes after
    /// are refused, not reported as typed.
    #[test]
    fn input_to_a_program_gone_is_refused_once_a_write_failed() {
        /// A program gone: every write fails.
        struct Gone;
        impl Write for Gone {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut queued = Queued::new(Box::new(Gone), "test input".to_owned());
        // The first is queued before its thread finds the program gone.
        assert!(queued.write_all(b"first").is_ok());
        let since = std::time::Instant::now();
        let mut refused = false;
        while !refused && since.elapsed() < std::time::Duration::from_secs(5) {
            refused = queued.write_all(b"more").is_err();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(refused, "said gone");
    }

    #[test]
    fn a_channel_reaches_every_reader_but_the_writer() {
        let hub = Hub::default();
        for term in [1, 2] {
            hub.add_terminal(term, Arc::new(Mutex::new(Box::new(Vec::new()))));
        }
        let (a, from_a) = hub.subscribe(1, "chat");
        let (_b, from_b) = hub.subscribe(1, "chat");
        let (_other, other) = hub.subscribe(2, "chat");
        hub.publish(1, "chat", b"hi", Some(a.conn()));
        assert_eq!(from_b.try_recv().as_deref(), Some(&b"hi"[..]));
        assert!(from_a.try_recv().is_none(), "not back to who wrote it");
        assert!(other.try_recv().is_none(), "another pane's channel");
        assert_eq!(hub.names(1), [("chat".to_owned(), 2)]);
        drop(a);
        assert_eq!(hub.names(1), [("chat".to_owned(), 1)]);
    }

    #[test]
    fn a_terminal_gone_ends_its_streams() {
        let hub = Hub::default();
        let sink: Writer = Arc::new(Mutex::new(Box::new(Vec::new())));
        hub.add_terminal(3, sink);
        assert!(hub.input_waiting(3, 1, b"ls\r"));
        let (_r_rx, mut rx) = hub.subscribe(3, OUTPUT);
        hub.remove_terminal(3);
        assert!(rx.recv().is_none(), "the reader is let go");
        assert!(!hub.input_waiting(3, 1, b"ls\r"));
        assert!(!hub.has(3));
        // A reader that found it before it went, joining after: ended
        // at once, not left waiting for ever.
        let (_r_late, mut late) = hub.subscribe(3, OUTPUT);
        assert!(late.recv().is_none());
        assert_eq!(hub.names(3), []);
    }

    #[test]
    fn a_split_stream_still_written_outlives_its_terminal_till_its_writer_ends() {
        // The wrapper's stdout: what it sent before its program ended,
        // read by the server after the pane went, still reaches readers.
        let hub = Hub::default();
        let sink: Writer = Arc::new(Mutex::new(Box::new(Vec::new())));
        hub.add_terminal(3, sink);
        let (_r_stdout, mut stdout) = hub.subscribe(3, "stdout");
        let (_r_output, mut output) = hub.subscribe(3, OUTPUT);
        let writing = hub.writer(3, "stdout");
        assert!(writing.is_some());
        hub.remove_terminal(3);
        assert!(output.recv().is_none(), "the rest end with it");
        hub.publish(3, "stdout", b"line-first\n", None);
        assert_eq!(stdout.recv().as_deref(), Some(&b"line-first\n"[..]));
        drop(writing);
        assert!(stdout.recv().is_none(), "its writer gone, it ends");
        assert!(
            hub.writer(3, "stdout").is_none(),
            "none joins a terminal gone"
        );
    }

    #[test]
    fn a_reader_joining_a_held_pane_after_its_exit_hears_it_and_the_end() {
        let hub = Hub::default();
        let sink: Writer = Arc::new(Mutex::new(Box::new(Vec::new())));
        hub.add_terminal(3, sink);
        let (_r_early, mut early) = hub.subscribe(3, EVENTS);
        hub.any.store(true, Ordering::Relaxed);
        hub.last_event(3, &serde_json::json!({ "event": "exit", "code": 0 }));
        hub.close(3, OUTPUT);
        let exit = b"{\"event\":\"exit\",\"code\":0}\n";
        assert_eq!(early.recv().as_deref(), Some(&exit[..]));
        assert!(early.recv().is_none(), "then the end");
        // The pane is held: still there, its streams ended.
        assert!(hub.has(3));
        let (_r_late, mut late) = hub.subscribe(3, EVENTS);
        assert_eq!(late.recv().as_deref(), Some(&exit[..]), "told late");
        assert!(late.recv().is_none());
        let (_r_output, mut output) = hub.subscribe(3, OUTPUT);
        assert!(output.recv().is_none(), "its output ended, not waited on");
    }

    #[test]
    fn the_exit_reaches_a_reader_too_far_behind_and_a_reader_let_go_ends() {
        let hub = Hub::default();
        let sink: Writer = Arc::new(Mutex::new(Box::new(Vec::new())));
        hub.add_terminal(3, sink);
        let (_slow, slow) = hub.subscribe(3, EVENTS);
        for _ in 0..=BACKLOG {
            hub.event(3, &serde_json::json!({ "event": "title" }));
        }
        hub.last_event(3, &serde_json::json!({ "event": "exit", "code": 0 }));
        let heard: Vec<Arc<[u8]>> = slow.collect();
        assert_eq!(heard.len(), BACKLOG + 1, "the queue full, then the exit");
        assert_eq!(
            heard.last().map(|line| &line[..]),
            Some(&b"{\"event\":\"exit\",\"code\":0}\n"[..])
        );
        // A reader dropped: its feed ends, the pane quiet and still there.
        let (reading, mut chat) = hub.subscribe(3, "chat");
        drop(reading);
        assert!(chat.recv().is_none());
        assert!(hub.has(3));
    }

    #[test]
    fn a_reader_that_waits_gets_every_chunk_and_holds_its_pane_back() {
        let hub = Arc::new(Hub::default());
        hub.add_terminal(5, Arc::new(Mutex::new(Box::new(Vec::new()))));
        assert!(read_only("output:wait") && !read_only("chat:wait"));
        let total = BACKLOG * 3;
        let reader = {
            let hub = Arc::clone(&hub);
            std::thread::spawn(move || {
                let (_reading, feed) = hub.subscribe(5, "output:wait");
                // Slow at first: the publisher waits, nothing is missed.
                std::thread::sleep(std::time::Duration::from_millis(300));
                feed.take(total).count()
            })
        };
        while hub.names(5).is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(hub.names(5), [(OUTPUT.to_owned(), 1)], "read as output");
        let (_events, events) = hub.subscribe(5, EVENTS);
        for _ in 0..total {
            hub.publish(5, OUTPUT, b"x", None);
        }
        assert_eq!(reader.join().ok(), Some(total), "every chunk");
        assert!(events.try_recv().is_none(), "none missed, none told");
    }

    #[test]
    fn a_reader_of_events_waiting_never_holds_the_session_back() {
        let hub = Hub::default();
        hub.add_terminal(7, Arc::new(Mutex::new(Box::new(Vec::new()))));
        let (_stalled, _never_read) = hub.subscribe(7, "events:wait");
        assert_eq!(hub.names(7), [(EVENTS.to_owned(), 1)], "read as events");
        // Past its backlog, never read: each event comes back at once.
        for _ in 0..BACKLOG + 10 {
            hub.event(7, &serde_json::json!({ "event": "key" }));
        }
    }

    #[test]
    fn a_reader_too_far_behind_is_told_what_it_missed() {
        let hub = Hub::default();
        hub.add_terminal(6, Arc::new(Mutex::new(Box::new(Vec::new()))));
        let (_slow, slow) = hub.subscribe(6, OUTPUT);
        let (_events, events) = hub.subscribe(6, EVENTS);
        for _ in 0..BACKLOG + 3 {
            hub.publish(6, OUTPUT, b"ab", None);
        }
        assert!(events.try_recv().is_none(), "told once it has room");
        assert_eq!(slow.try_recv().as_deref(), Some(&b"ab"[..]));
        hub.publish(6, OUTPUT, b"ab", None);
        let told = events.try_recv().map(|line| line.to_vec());
        let told: serde_json::Value =
            serde_json::from_slice(&told.unwrap_or_default()).unwrap_or(serde_json::Value::Null);
        assert_eq!(told, missed_event(OUTPUT, 6));
        // A reader of events is told in its own queue.
        let (_late, late) = hub.subscribe(6, EVENTS);
        for _ in 0..=BACKLOG {
            hub.event(6, &serde_json::json!({ "event": "title" }));
        }
        // Room for two: the word of what it missed, then the bell.
        let _ = (late.try_recv(), late.try_recv());
        hub.event(6, &serde_json::json!({ "event": "bell" }));
        let lines: Vec<Arc<[u8]>> = std::iter::from_fn(|| late.try_recv()).collect();
        let tail: Vec<String> = lines[lines.len() - 2..]
            .iter()
            .map(|line| String::from_utf8_lossy(line).into_owned())
            .collect();
        assert!(
            tail[0].contains("\"missed\"") && tail[0].contains("\"events\""),
            "{tail:?}"
        );
        assert!(tail[1].contains("bell"), "{tail:?}");
    }

    #[test]
    fn a_split_stream_ends_with_its_writer_its_terminal_still_there() {
        let hub = Hub::default();
        let sink: Writer = Arc::new(Mutex::new(Box::new(Vec::new())));
        hub.add_terminal(3, sink);
        let (_early, mut early) = hub.subscribe(3, "stdout");
        drop(hub.writer(3, "stdout"));
        assert!(early.recv().is_none(), "ended with its writer");
        let (_late, mut late) = hub.subscribe(3, "stdout");
        assert!(late.recv().is_none(), "a reader joining late too");
        assert!(hub.writer(3, "stdout").is_none(), "ended for good");
    }
}
