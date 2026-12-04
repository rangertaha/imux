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

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{FromKernel, ToKernel};

/// How long a call may take before it is given up.
pub const CALL: Duration = Duration::from_secs(15);

/// The imux program: the one named, else `$IMUX_BIN`, else beside this
/// program, else `imux` on the path.
#[must_use]
pub fn imux_program(named: Option<PathBuf>) -> PathBuf {
    named
        .or_else(|| std::env::var_os("IMUX_BIN").map(PathBuf::from))
        .or_else(|| {
            let here = std::env::current_exe().ok()?;
            let beside = here.with_file_name(format!("imux{}", std::env::consts::EXE_SUFFIX));
            beside.is_file().then_some(beside)
        })
        .unwrap_or_else(|| PathBuf::from("imux"))
}

/// A session, as one of its kernel's services.
pub struct Session {
    child: Child,
    input: ChildStdin,
    messages: mpsc::Receiver<FromKernel>,
    next: u64,
    /// Messages heard while waiting for a reply, to hand out after.
    held: Vec<FromKernel>,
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
        let mut command = Command::new(imux);
        command.arg("service").arg(name);
        if let Some(target) = target {
            command.args(["-t", target]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|err| format!("{}: {err}", imux.display()))?;
        let input = child.stdin.take().ok_or("no way to the session")?;
        let output = child.stdout.take().ok_or("no way from the session")?;
        let (tx, messages) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Ok(Some(message)) = crate::wire::read_from_kernel(&mut reader) {
                if tx.send(message).is_err() {
                    break;
                }
            }
        });
        let (role, session_name) = match messages.recv_timeout(CALL) {
            Ok(FromKernel::Welcome { role, session, .. }) => (role, session),
            Ok(other) => return Err(format!("the session said {other:?} first")),
            Err(_) => return Err("the session did not answer: is it running? (imux ls)".to_owned()),
        };
        let mut session = Self {
            child,
            input,
            messages,
            next: 0,
            held: Vec::new(),
            role,
            name: session_name,
        };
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

    /// Sends `message` to the kernel.
    pub fn send(&mut self, message: &ToKernel) -> Result<(), String> {
        crate::wire::write(&mut self.input, message).map_err(|err| format!("the session: {err}"))
    }

    /// Calls `method` and waits for its answer (at most [`CALL`]).
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_as(method, params, None)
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
        self.next += 1;
        let id = self.next;
        self.send(&ToKernel::Call {
            id,
            method: method.to_owned(),
            params,
            role,
        })?;
        let since = Instant::now();
        while let Some(left) = CALL.checked_sub(since.elapsed()) {
            match self.messages.recv_timeout(left) {
                Ok(FromKernel::Reply {
                    id: answered,
                    result,
                }) if answered == id => {
                    return result.map_err(|err| format!("{method}: {err}"));
                }
                Ok(FromKernel::Refused { message }) => return Err(format!("{method}: {message}")),
                Ok(other) => self.held.push(other),
                Err(_) => break,
            }
        }
        Err(format!("{method}: the session did not answer"))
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
        if !self.held.is_empty() {
            return Some(self.held.remove(0));
        }
        self.messages.recv_timeout(wait).ok()
    }

    /// The next event, waiting at most `wait`; other messages are kept.
    pub fn event(&mut self, wait: Duration) -> Option<(String, Value)> {
        if let Some(at) = self
            .held
            .iter()
            .position(|held| matches!(held, FromKernel::Event { .. }))
            && let FromKernel::Event { topic, data } = self.held.remove(at)
        {
            return Some((topic, data));
        }
        let since = Instant::now();
        while let Some(left) = wait.checked_sub(since.elapsed()) {
            match self.messages.recv_timeout(left) {
                Ok(FromKernel::Event { topic, data }) => return Some((topic, data)),
                Ok(other) => self.held.push(other),
                Err(_) => return None,
            }
        }
        None
    }

    /// Whether the session went: its connection ended.
    pub fn gone(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
