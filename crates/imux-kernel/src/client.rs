//! A Rust extension's way into a session: a service of its kernel, joined
//! through `imux service` (which does the socket's framing and sends the
//! extension's token), its messages a JSON object a line.
//!
//! ```no_run
//! use imux_kernel::client::Session;
//!
//! let mut session = Session::join(&imux_kernel::client::imux_program(None), None, "mine", &["pane.*"])?;
//! let panes = session.call("pane.list", serde_json::json!({}))?;
//! while let Some((topic, data)) = session.event(std::time::Duration::from_secs(1)) {
//!     println!("{topic}: {data}");
//! }
//! # Ok::<(), String>(())
//! ```

use std::collections::VecDeque;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{FromKernel, ToKernel};

/// How long a call may take before it is given up.
pub const CALL: Duration = Duration::from_secs(15);

/// Whether a call's failure (`store.*`) says no store runs, or none
/// answers for that: what is kept in the store is read from its files
/// then. Any other failure (one that timed out, the database's) is not
/// that, and is said as it is.
#[must_use]
pub fn store_absent(err: &str) -> bool {
    err.contains("no store extension is running") || err.contains("no method store.")
}

/// Whether a call's failure says only that no answer came, in time or
/// before the service went: what was asked may be done, or be done yet.
#[must_use]
pub fn unanswered(err: &str) -> bool {
    err.contains(UNANSWERED)
        || (err.contains("service ") && (err.ends_with(" went") || err.contains(" went (")))
}

const UNANSWERED: &str = "the session did not answer";

/// The imux program: the one named, else `$IMUX_BIN`, else beside this
/// program, else `imux` on the path.
#[must_use]
pub fn imux_program(named: Option<PathBuf>) -> PathBuf {
    named
        .or_else(|| std::env::var_os("IMUX_BIN").map(PathBuf::from))
        .or_else(|| {
            let here = crate::process::program_path().ok()?;
            let beside = here.with_file_name(format!("imux{}", std::env::consts::EXE_SUFFIX));
            beside.is_file().then_some(beside)
        })
        .unwrap_or_else(|| PathBuf::from("imux"))
}

/// A session, as one of its kernel's services.
pub struct Session {
    child: Child,
    /// The way to the session; taken (closed) when the session is let go.
    input: Option<ChildStdin>,
    messages: mpsc::Receiver<FromKernel>,
    next: u64,
    /// Messages heard while waiting for a reply, to hand out after: at
    /// most [`crate::BACKLOG`] of them, the oldest event let go past it.
    held: VecDeque<FromKernel>,
    /// How many events were let go, held past [`crate::BACKLOG`].
    pub dropped: u64,
    /// The role the kernel gave this service.
    pub role: crate::Role,
    /// The session's name.
    pub name: String,
}

impl Session {
    /// Joins session `target` (the one this runs in, or `0`, when none)
    /// as service `name`, subscribed to `topics`.
    pub fn join(
        imux: &Path,
        target: Option<&str>,
        name: &str,
        topics: &[&str],
    ) -> Result<Self, String> {
        Self::joined(Command::new(imux), imux, target, name, topics)
    }

    /// [`Self::join`], for a program run at a terminal that ends in its
    /// own time when told to (Ctrl+C): the terminal's signals never
    /// reach its link to the session, which would end first.
    pub fn join_apart(
        imux: &Path,
        target: Option<&str>,
        name: &str,
        topics: &[&str],
    ) -> Result<Self, String> {
        let mut command = Command::new(imux);
        crate::process::own_group(&mut command);
        Self::joined(command, imux, target, name, topics)
    }

    fn joined(
        mut command: Command,
        imux: &Path,
        target: Option<&str>,
        name: &str,
        topics: &[&str],
    ) -> Result<Self, String> {
        command.arg("service").arg(name);
        if let Some(target) = target {
            command.arg(format!("--target={target}"));
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|err| format!("{}: {err}", imux.display()))?;
        // Owned by the session from here: every way out below, early or
        // not, goes by its Drop, which stops and waits on the child.
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("no way to the session".to_owned());
        };
        // Bounded as the session's end is: a service that does not read
        // fills it, and the session, finding its own end full, lets go.
        let (tx, messages) = mpsc::sync_channel(crate::BACKLOG);
        let mut session = Self {
            child,
            input: Some(input),
            messages,
            next: 0,
            held: VecDeque::new(),
            dropped: 0,
            role: crate::Role::default(),
            name: String::new(),
        };
        crate::process::thread(move || {
            let mut reader = BufReader::new(output);
            // Read to the relay's end, what no one takes any more dropped:
            // a relay whose output were closed early could end before it
            // has written the session what it still holds (a run's end).
            let mut taken = true;
            while let Ok(Some(message)) = crate::wire::read_from_kernel(&mut reader) {
                taken = taken && tx.send(message).is_ok();
            }
        })?;
        match session.messages.recv_timeout(CALL) {
            Ok(FromKernel::Welcome {
                role,
                session: name,
                ..
            }) => {
                session.role = role;
                session.name = name;
            }
            // Not let in (its name switched off): why, in the session's words.
            Ok(FromKernel::Refused { message, .. }) => return Err(message),
            Ok(other) => return Err(format!("the session said {other:?} first")),
            Err(_) => return Err("the session did not answer: is it running? (imux ls)".to_owned()),
        }
        session.send(&ToKernel::Hello {
            name: name.to_owned(),
            protocol: crate::PROTOCOL,
            capabilities: Vec::new(),
        })?;
        if !topics.is_empty() {
            session.send(&ToKernel::Subscribe {
                topics: topics.iter().map(|&topic| topic.to_owned()).collect(),
            })?;
        }
        Ok(session)
    }

    /// Sends `message` to the kernel. An answer too long for one message
    /// is an error to its caller, which waits on it.
    pub fn send(&mut self, message: &ToKernel) -> Result<(), String> {
        let input = self.input.as_mut().ok_or("the session: let go")?;
        match (crate::wire::write(input, message), message) {
            (Err(err), ToKernel::Reply { id, .. })
                if err.kind() == std::io::ErrorKind::FileTooLarge =>
            {
                let result = Err(format!("the answer is too long: {err}"));
                crate::wire::write(input, &ToKernel::Reply { id: *id, result })
            }
            (wrote, _) => wrote,
        }
        .map_err(|err| format!("the session: {err}"))
    }

    /// Calls `method` and waits for its answer (at most [`CALL`]).
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_as(method, params, None)
    }

    /// Sends a call of `method` (at most role `role`) and returns its id
    /// without waiting: its [`FromKernel::Reply`] comes by [`Self::next`]
    /// with that id, so a service answering many callers is never held up
    /// by one slow method.
    pub fn call_later(
        &mut self,
        method: &str,
        params: Value,
        role: Option<crate::Role>,
    ) -> Result<u64, String> {
        self.next += 1;
        let id = self.next;
        self.send(&ToKernel::Call {
            id,
            method: method.to_owned(),
            params,
            role,
        })?;
        Ok(id)
    }

    /// Calls `method` with at most role `role` (the kernel takes the
    /// lower of it and this service's): for a service acting for someone
    /// who may do less.
    pub fn call_as(
        &mut self,
        method: &str,
        params: Value,
        role: Option<crate::Role>,
    ) -> Result<Value, String> {
        let id = self.call_later(method, params, role)?;
        let since = Instant::now();
        while let Some(left) = CALL.checked_sub(since.elapsed()) {
            match self.messages.recv_timeout(left) {
                Ok(FromKernel::Reply {
                    id: answered,
                    result,
                }) if answered == id => {
                    return result.map_err(|err| format!("{method}: {err}"));
                }
                Ok(other) => self.hold(other),
                Err(_) => break,
            }
        }
        Err(format!("{method}: {UNANSWERED}"))
    }

    /// The session's name now, asked of it: a rename may not have been heard
    /// of yet (it comes as an event). None from a build that does not say.
    pub fn name_now(&mut self) -> Option<String> {
        let metrics = self.call("session.metrics", Value::Null).ok()?;
        metrics["session"]
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    }

    /// Publishes event `topic`.
    pub fn publish(&mut self, topic: &str, data: Value) -> Result<(), String> {
        self.send(&ToKernel::Publish {
            topic: topic.to_owned(),
            data,
        })
    }

    /// The next message (an event, a call brought to it), waiting at most
    /// `wait`.
    pub fn next(&mut self, wait: Duration) -> Option<FromKernel> {
        if let Some(held) = self.held.pop_front() {
            return Some(held);
        }
        self.messages.recv_timeout(wait).ok()
    }

    /// The next event, waiting at most `wait`; other messages are kept.
    pub fn event(&mut self, wait: Duration) -> Option<(String, Value)> {
        if let Some(at) = self
            .held
            .iter()
            .position(|held| matches!(held, FromKernel::Event { .. }))
            && let Some(FromKernel::Event { topic, data }) = self.held.remove(at)
        {
            return Some((topic, data));
        }
        let since = Instant::now();
        while let Some(left) = wait.checked_sub(since.elapsed()) {
            match self.messages.recv_timeout(left) {
                Ok(FromKernel::Event { topic, data }) => return Some((topic, data)),
                Ok(other) => self.hold(other),
                Err(_) => return None,
            }
        }
        None
    }

    /// Keeps `message` to hand out later: past [`crate::BACKLOG`], the
    /// oldest event is let go (and counted) for it; a call brought to
    /// this service never is, since it waits on an answer.
    fn hold(&mut self, message: FromKernel) {
        if self.held.len() >= crate::BACKLOG
            && let Some(at) = self
                .held
                .iter()
                .position(|held| matches!(held, FromKernel::Event { .. }))
        {
            self.held.remove(at);
            self.dropped += 1;
        }
        self.held.push_back(message);
    }

    /// Whether the session went: its connection ended.
    pub fn gone(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }
}

/// How long a service let go waits for what it sent last to reach the
/// session, before its relay is stopped.
const CLOSE: Duration = Duration::from_secs(2);

impl Drop for Session {
    /// Lets the session go as a pipe ends: its way in closed, so the relay
    /// (`imux service`) writes what it still holds and ends; stopped only
    /// past [`CLOSE`]. A service's last messages (a run's end) are never
    /// lost with it.
    fn drop(&mut self) {
        drop(self.input.take());
        // Nothing more is read: the reader, blocked on a full queue, lets
        // go of the relay's output, so the relay never blocks writing it.
        let (_, nothing) = mpsc::sync_channel(0);
        drop(std::mem::replace(&mut self.messages, nothing));
        let until = Instant::now() + CLOSE;
        while Instant::now() < until {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
