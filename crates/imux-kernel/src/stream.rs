//! A session's pane streams, as a service reaches them: through
//! `imux stream`. The one way to read a pane's stream, write to one,
//! open a pane's gate, and wait until a pane's readers listen, so that a
//! pane opened at its gate loses nothing of what its program writes.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::client::Session;

/// Said by `imux stream` when a pane's program ended with input it was
/// sent still to be read.
pub const UNTAKEN: &str = "the pane did not take all of it";

/// Said by `imux stream --say-open` on stderr once the stream is open:
/// what the pane writes from then on is read.
pub const OPEN: &str = "open";

/// A stream being read ([`Streams::read`]).
#[derive(Debug)]
pub struct Read {
    /// `imux stream`, reading it.
    pub child: Child,
    /// What it reads.
    pub out: ChildStdout,
    said: ChildStderr,
}

impl Read {
    /// Waits until the stream is open: from then on nothing the pane
    /// writes is missed, so what is taken of its screen after this and
    /// what is read leave no gap. False when it never opened.
    pub fn wait_open(&mut self) -> bool {
        let mut said = [0; OPEN.len()];
        std::io::Read::read_exact(&mut self.said, &mut said).is_ok() && said == *OPEN.as_bytes()
    }
}

/// The streams of a session's panes: the `imux` program and the session
/// (none: the one `imux` finds).
#[derive(Debug, Clone)]
pub struct Streams {
    imux: PathBuf,
    target: Option<String>,
    id: Option<String>,
}

impl Streams {
    /// The streams of session `target`, reached with program `imux`.
    #[must_use]
    pub fn new(imux: &Path, target: Option<&str>) -> Self {
        Self {
            imux: imux.to_path_buf(),
            target: target.map(str::to_owned),
            id: None,
        }
    }

    /// The session found by its id, `id`, which a rename never changes, and
    /// by its name only where it did not say where it is.
    #[must_use]
    pub fn of_id(mut self, id: Option<String>) -> Self {
        self.id = id;
        self
    }

    /// The `imux` program they are reached with.
    #[must_use]
    pub fn imux(&self) -> &Path {
        &self.imux
    }

    /// `imux stream` on pane `pane`'s stream `name`: reading it, or
    /// writing to it when `send`.
    #[must_use]
    pub fn command(&self, pane: u32, name: &str, send: bool) -> Command {
        let mut command = Command::new(&self.imux);
        command.arg("stream");
        if send {
            command.arg("--send");
        }
        if let Some(target) = &self.target {
            command.arg(format!("--target={target}"));
        }
        if let Some(id) = &self.id {
            command.arg(format!("--session-id={id}"));
        }
        command.args(["-p", &pane.to_string(), name]);
        command
    }

    /// Reads pane `pane`'s stream `name`, open a moment after this
    /// ([`Read::wait_open`]).
    pub fn read(&self, pane: u32, name: &str) -> Result<Read, String> {
        let mut child = self
            .command(pane, name, false)
            .arg("--say-open")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("pane {pane}'s {name}: {}: {err}", self.imux.display()))?;
        let out = child
            .stdout
            .take()
            .ok_or_else(|| format!("pane {pane}'s {name}: no output"))?;
        let said = child
            .stderr
            .take()
            .ok_or_else(|| format!("pane {pane}'s {name}: no errors"))?;
        Ok(Read { child, out, said })
    }

    /// Writes `bytes` to pane `pane`'s stream `name`, and waits for it to
    /// be taken.
    pub fn send(&self, pane: u32, name: &str, bytes: &[u8]) -> Result<(), String> {
        let mut child = self
            .command(pane, name, true)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|err| format!("pane {pane}'s {name}: {}: {err}", self.imux.display()))?;
        let written = child
            .stdin
            .take()
            .ok_or_else(|| format!("pane {pane}'s {name}: no input"))
            .and_then(|mut stdin| {
                stdin
                    .write_all(bytes)
                    .map_err(|err| format!("pane {pane}'s {name}: {err}"))
            });
        let status = child
            .wait()
            .map_err(|err| format!("pane {pane}'s {name}: {err}"));
        written?;
        match status? {
            status if status.success() => Ok(()),
            status => Err(format!("pane {pane}'s {name}: {status}")),
        }
    }

    /// Lets pane `pane`'s program, waiting at its gate, start.
    pub fn open_gate(&self, pane: u32) -> Result<(), String> {
        self.send(pane, "gate", b"go\n")
    }

    /// Waits, `within` at most, until every stream in `wanted` of pane
    /// `pane` has a reader (its gate among them, for a pane opened at
    /// one), as `session` sees them.
    pub fn wait_for(
        session: &mut Session,
        pane: u32,
        wanted: &[&str],
        within: Duration,
    ) -> Result<(), String> {
        let since = Instant::now();
        loop {
            let open = session.call("pane.streams", json!({ "pane": pane }))?;
            let reading: Vec<&str> = open["open"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|stream| stream["stream"].as_str())
                .collect();
            if wanted.iter().all(|stream| reading.contains(stream)) {
                return Ok(());
            }
            if since.elapsed() > within {
                return Err(format!("pane {pane}'s streams were not connected in time"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
