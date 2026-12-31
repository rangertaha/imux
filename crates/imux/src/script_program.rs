//! A program a script started beside the session (`imux::spawn`,
//! `imux::run`): in no pane, its stdin, stdout and stderr pipes, in a
//! process group of its own, ended whole (asked with `SIGTERM`, stopped
//! [`GRACE`] later).
//!
//! Its output is read on threads of their own, a line at a time (at most
//! [`MOST_LINE`] bytes: the rest of a longer one is skipped), and handed
//! to the session's thread through a bounded queue: a program writing
//! faster than the session takes waits, its pipe full (reading stops),
//! never the session nor its memory. What is written to its stdin goes
//! through a thread too, a bounded queue before it ([`QUEUED`] bytes): a
//! program that does not read its stdin has what does not fit dropped and
//! counted, and the session never waits on it.
//!
//! The program is the leader of its group, and what it started may
//! outlive it holding its pipes (`sh -c 'daemon & echo started'`): ended
//! [`GRACE`] after its leader when it still holds them, and ended whole
//! by [`Process::end`] though its leader was waited for already.
//!
//! Started from the session's thread, as a child of the server: a server
//! killed outright (`kill -9`) leaves it running, its stdin closed (a
//! parent-death signal needs `pre_exec`, `unsafe`, which the workspace
//! forbids).
//!
//! A line of its stdout may be a request to imux ([`Said`], read by
//! [`said`]): progress shown, an action triggered, an event published, a
//! kernel method called, its answer written back to its stdin.

use std::io::Write as _;
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::time::{Duration, Instant};

use i3tui_data::waker::Waker;
use serde_json::Value;

/// The longest line read from a program: the rest of a longer one is
/// skipped.
pub(crate) const MOST_LINE: usize = 1 << 20;

/// The most of a program's output `imux::run` keeps for its callback.
pub(crate) const MOST_OUTPUT: usize = 1 << 20;

/// How long a program asked to end (`SIGTERM` to its group) has before
/// it is stopped.
pub(crate) const GRACE: Duration = Duration::from_secs(2);

/// The most lines of a program waiting for the session: its readers wait
/// while there are this many.
const WAITING: usize = 256;

/// The most writes waiting for a program's stdin: more are dropped.
const WRITES: usize = 256;

/// The most bytes waiting for a program's stdin: a write past it is
/// dropped (one alone is taken whole, however long).
pub(crate) const QUEUED: usize = 1 << 20;

/// What a program's readers hand the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Out {
    /// A line of its stdout, its line end taken off.
    Line(String),
    /// A line of its stderr.
    Error(String),
    /// One of its two streams ended.
    Ended,
}

/// How a program ended: its exit code, none for a signal (or ended by
/// imux).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ended(pub(crate) Option<i32>);

/// A program running beside the session.
pub(crate) struct Process {
    /// What runs.
    pub(crate) command: Vec<String>,
    /// Its process, the leader of its group.
    pub(crate) pid: u32,
    /// The process, until it is waited for or ended.
    child: Option<Child>,
    /// Its stdin's queue, until closed.
    stdin: Option<SyncSender<Vec<u8>>>,
    /// The bytes in its stdin's queue, not written yet.
    queued: Arc<AtomicUsize>,
    /// Since when it should be gone: its leader ended, or it was asked to
    /// end. Pipes still open long after are held by what is not its own.
    gone_since: Option<Instant>,
    /// Whether its group was asked to end (by [`Process::end`], or its
    /// leader gone and its pipes held [`GRACE`] after).
    ending: bool,
    /// Its lines, as its readers read them.
    from: Receiver<Out>,
    /// Its streams still open (stdout, stderr).
    open: u8,
    /// How it ended, once it has.
    status: Option<Ended>,
    /// Lines read from it, stdout and stderr.
    pub(crate) lines_in: u64,
    /// Writes to its stdin.
    pub(crate) lines_out: u64,
    /// Writes dropped: its stdin was full, or closed.
    pub(crate) dropped: u64,
}

impl Process {
    /// Starts `command` in `cwd`, `env` added to the session's
    /// environment; `waker` wakes the session's loop as lines come.
    pub(crate) fn start(
        command: &[String],
        cwd: &Path,
        env: &[(String, String)],
        waker: Option<Waker>,
    ) -> Result<Self, String> {
        let (program, args) = command
            .split_first()
            .ok_or("a program to run: command is empty")?;
        let mut run = imux_kernel::process::command(program);
        run.args(args)
            .current_dir(cwd)
            .envs(env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        imux_kernel::process::own_group(&mut run);
        let mut child = run
            .spawn()
            .map_err(|err| format!("{program}: {err} (in {})", cwd.display()))?;
        let (to, from) = mpsc::sync_channel(WAITING);
        let queued = Arc::new(AtomicUsize::new(0));
        let connect = || {
            if let Some(stdout) = child.stdout.take() {
                read_lines(stdout, to.clone(), false, waker.clone())?;
            } else {
                let _ = to.try_send(Out::Ended);
            }
            if let Some(stderr) = child.stderr.take() {
                read_lines(stderr, to, true, waker)?;
            } else {
                let _ = to.try_send(Out::Ended);
            }
            let stdin = child.stdin.take();
            stdin
                .map(|stdin| write_lines(stdin, Arc::clone(&queued)))
                .transpose()
        };
        let stdin = match connect() {
            Ok(stdin) => stdin,
            Err(why) => {
                let _ = imux_kernel::process::stop_group(&mut child);
                return Err(format!("{program}: {why}"));
            }
        };
        Ok(Self {
            command: command.to_vec(),
            pid: child.id(),
            child: Some(child),
            stdin,
            queued,
            gone_since: None,
            ending: false,
            from,
            open: 2,
            status: None,
            lines_in: 0,
            lines_out: 0,
            dropped: 0,
        })
    }

    /// Writes `bytes` to its stdin, never waiting: false when they were
    /// dropped (its stdin full, past [`QUEUED`] bytes waiting, closed, or
    /// the program gone).
    pub(crate) fn write(&mut self, bytes: Vec<u8>) -> bool {
        let len = bytes.len();
        let held = self.queued.load(Ordering::Acquire);
        let sent = match &self.stdin {
            Some(stdin) if held == 0 || held.saturating_add(len) <= QUEUED => {
                self.queued.fetch_add(len, Ordering::AcqRel);
                match stdin.try_send(bytes) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                        self.queued.fetch_sub(len, Ordering::AcqRel);
                        false
                    }
                }
            }
            _ => false,
        };
        if sent {
            self.lines_out += 1;
        } else {
            self.dropped += 1;
        }
        sent
    }

    /// Closes its stdin, once what was written before is written: it
    /// reads the end.
    pub(crate) fn close(&mut self) {
        self.stdin = None;
    }

    /// The lines read since, `most` at most: the rest wait for the next
    /// take (its readers waiting meanwhile). Whether more wait.
    pub(crate) fn take(&mut self, most: usize) -> (Vec<Out>, bool) {
        let mut taken = Vec::new();
        while taken.len() < most {
            match self.from.try_recv() {
                Ok(Out::Ended) => self.open = self.open.saturating_sub(1),
                Ok(out) => {
                    self.lines_in += 1;
                    taken.push(out);
                }
                Err(TryRecvError::Empty) => return (taken, false),
                Err(TryRecvError::Disconnected) => {
                    self.open = 0;
                    return (taken, false);
                }
            }
        }
        (taken, true)
    }

    /// How it ended, once it has and its output is all read. Its leader
    /// ended and its pipes held [`GRACE`] after: its group is ended; held
    /// three graces after (by what left its group): no more is read.
    pub(crate) fn ended(&mut self) -> Option<Ended> {
        if self.status.is_none() {
            match &mut self.child {
                Some(child) => {
                    if let Ok(Some(status)) = child.try_wait() {
                        self.status = Some(Ended(status.code()));
                        self.child = None;
                        self.gone_since.get_or_insert_with(Instant::now);
                    }
                }
                None => self.status = Some(Ended(None)),
            }
        }
        if self.status.is_some()
            && self.open > 0
            && let Some(since) = self.gone_since
        {
            let held = since.elapsed();
            if held >= GRACE && !self.ending {
                // Detached: it ends within a grace, the pipes closing then.
                let _ = self.end();
            } else if held >= GRACE * 3 {
                self.open = 0;
            }
        }
        self.status.filter(|_| self.open == 0)
    }

    /// Ends it and what it started (its group): asked to end, stopped
    /// [`GRACE`] later, on a thread of its own, given back to wait for;
    /// its group too when its leader ended already. None when nothing of
    /// it runs, or it is ending already.
    pub(crate) fn end(&mut self) -> Option<std::thread::JoinHandle<()>> {
        self.stdin = None;
        if self.ending {
            return None;
        }
        if let Some(child) = self.child.take() {
            self.ending = true;
            self.gone_since.get_or_insert_with(Instant::now);
            let group = self.pid;
            let ending = imux_kernel::process::thread(move || {
                let _ = imux_kernel::process::end_group(child, GRACE);
            });
            return Self::ending(group, ending);
        }
        // Its leader waited for: what it started may run on, its group.
        if !imux_kernel::process::group_runs(self.pid) {
            return None;
        }
        self.ending = true;
        let group = self.pid;
        let ending = imux_kernel::process::thread(move || {
            let _ = imux_kernel::process::end_group_of(group, GRACE);
        });
        Self::ending(group, ending)
    }

    /// The thread `ending` `group`; with none to be had, it is stopped at
    /// once.
    fn ending(
        group: u32,
        ending: Result<std::thread::JoinHandle<()>, String>,
    ) -> Option<std::thread::JoinHandle<()>> {
        if ending.is_err() {
            let _ = imux_kernel::process::end_group_of(group, std::time::Duration::ZERO);
        }
        ending.ok()
    }
}

impl Drop for Process {
    /// One not ended by [`Process::end`] (a test's, a thread unwinding)
    /// is stopped at once, its group with it: never left running.
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = imux_kernel::process::stop_group(&mut child);
        }
    }
}

/// Reads `pipe` a line at a time into `to`, on a thread of its own:
/// waiting while the session has [`WAITING`] lines to take.
fn read_lines(
    pipe: impl std::io::Read + Send + 'static,
    to: SyncSender<Out>,
    error: bool,
    waker: Option<Waker>,
) -> Result<(), String> {
    imux_kernel::process::thread(move || {
        let mut reader = std::io::BufReader::new(pipe);
        let mut line = Vec::new();
        // The rest of a line cut at its most, skipped.
        let mut skipping = false;
        let wake = || {
            if let Some(waker) = &waker {
                waker.wake();
            }
        };
        while let Ok(Some(whole)) = imux_kernel::read::line(&mut reader, &mut line, MOST_LINE) {
            if skipping {
                skipping = !whole;
                continue;
            }
            skipping = !whole;
            let text = String::from_utf8_lossy(&line);
            let text = text
                .strip_suffix('\n')
                .map_or(&*text, |text| text.strip_suffix('\r').unwrap_or(text))
                .to_owned();
            let out = if error {
                Out::Error(text)
            } else {
                Out::Line(text)
            };
            if to.send(out).is_err() {
                return;
            }
            wake();
        }
        let _ = to.send(Out::Ended);
        wake();
    })
    .map(drop)
}

/// Writes what comes to `stdin`, on a thread of its own, until the queue
/// is closed or the program stops reading for good: `queued` less each
/// write's bytes once written.
fn write_lines(
    mut stdin: ChildStdin,
    queued: Arc<AtomicUsize>,
) -> Result<SyncSender<Vec<u8>>, String> {
    let (to, from) = mpsc::sync_channel::<Vec<u8>>(WRITES);
    imux_kernel::process::thread(move || {
        for bytes in from {
            let written = stdin.write_all(&bytes).and_then(|()| stdin.flush());
            queued.fetch_sub(bytes.len(), Ordering::AcqRel);
            if written.is_err() {
                return;
            }
        }
    })?;
    Ok(to)
}

/// How a program's stdout is read (`parse` in `imux::spawn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Parse {
    /// A line that is a JSON object asking something of imux is a
    /// request; any other is text.
    #[default]
    Auto,
    /// Requests as with `Auto`; any other line is its JSON value (text
    /// when it is none).
    Json,
    /// Every line is text: no requests.
    Lines,
}

impl Parse {
    /// The mode named `name`.
    pub(crate) fn named(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::Auto),
            "json" => Ok(Self::Json),
            "lines" => Ok(Self::Lines),
            _ => Err(format!("parse: {name:?}: auto, json or lines")),
        }
    }
}

/// What a line of a program's stdout says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Said {
    /// `{"progress": 40, "text"?, "name"?}`: its progress (none: busy,
    /// `"progress": null`); `{"progress": "done", "name"?}`: done.
    Progress {
        /// The task: the program's own when none.
        name: Option<String>,
        /// How far, 0 to 100; none: busy, no measure.
        value: Option<f64>,
        /// What it is doing.
        text: Option<String>,
        /// It is done: its row goes.
        done: bool,
    },
    /// `{"trigger": "deployed", "params"?: {…}}`: an action triggered.
    Trigger {
        /// The action.
        name: String,
        /// Its parameters.
        params: Value,
    },
    /// `{"publish": "topic", "data"?: …}`: an event published.
    Publish {
        /// The topic.
        topic: String,
        /// What it says.
        data: Value,
    },
    /// `{"call": "method", "params"?: {…}, "id"?: n}`: a kernel method
    /// called; its answer written back with the `id`, when it has one.
    Call {
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
        /// The program's number for it: no answer is written without
        /// (nor with `null`).
        id: Option<CallId>,
    },
    /// Any other line, as JSON (`parse: "json"`).
    Value(Value),
    /// Any other line, as text.
    Text(String),
}

/// A program's id for its call, the JSON it was written as: answered
/// exactly so (a number past 64 bits too, which a parsed value would
/// round).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CallId(String);

impl CallId {
    /// The `id` of the JSON object `line`, as written; none when it has
    /// none, or `null`.
    fn of(line: &str) -> Option<Self> {
        #[derive(serde::Deserialize)]
        struct Id<'a> {
            #[serde(borrow)]
            id: Option<&'a serde_json::value::RawValue>,
        }
        let id: Id<'_> = serde_json::from_str(line).ok()?;
        id.id.map(|raw| Self(raw.get().to_owned()))
    }
}

/// What `line` says, read as `parse` says: a request when it is one,
/// else its value or its text; a request of the wrong shape is an error.
pub(crate) fn said(parse: Parse, line: &str) -> Result<Said, String> {
    if parse == Parse::Lines {
        return Ok(Said::Text(line.to_owned()));
    }
    let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
        return Ok(Said::Text(line.to_owned()));
    };
    if let Some(object) = value.as_object() {
        let text = |key: &str| match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(format!("{key:?}: a string")),
        };
        let params = |key: &str| match object.get(key) {
            None | Some(Value::Null) => Ok(serde_json::json!({})),
            Some(params @ Value::Object(_)) => Ok(params.clone()),
            Some(_) => Err(format!("{key:?}: an object")),
        };
        if let Some(progress) = object.get("progress") {
            let (value, done) = match progress {
                Value::Null => (None, false),
                Value::String(word) if word == "done" => (None, true),
                Value::Number(n) => (n.as_f64().map(|n| n.clamp(0.0, 100.0)), false),
                _ => return Err("\"progress\": 0 to 100, null (busy) or \"done\"".to_owned()),
            };
            return Ok(Said::Progress {
                name: text("name")?,
                value,
                text: text("text")?,
                done,
            });
        }
        if object.contains_key("trigger") {
            return Ok(Said::Trigger {
                name: text("trigger")?.ok_or("\"trigger\": an action's name")?,
                params: params("params")?,
            });
        }
        if object.contains_key("publish") {
            return Ok(Said::Publish {
                topic: text("publish")?.ok_or("\"publish\": a topic")?,
                data: object.get("data").cloned().unwrap_or(Value::Null),
            });
        }
        if object.contains_key("call") {
            return Ok(Said::Call {
                method: text("call")?.ok_or("\"call\": a method")?,
                params: params("params")?,
                id: CallId::of(line.trim()),
            });
        }
    }
    Ok(match parse {
        Parse::Json => Said::Value(value),
        Parse::Auto | Parse::Lines => Said::Text(line.to_owned()),
    })
}

/// The line written back to a program for its call `id`: its answer, or
/// why it failed.
pub(crate) fn reply(id: &CallId, result: &Result<Value, String>) -> String {
    let (key, value) = match result {
        Ok(result) => ("result", result.clone()),
        Err(why) => ("error", Value::String(why.clone())),
    };
    format!("{{\"id\":{},\"{key}\":{value}}}\n", id.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_asking_something_is_a_request_any_other_its_text() {
        let auto = |line: &str| said(Parse::Auto, line);
        assert_eq!(
            auto(r#"{"progress": 40, "text": "copying"}"#),
            Ok(Said::Progress {
                name: None,
                value: Some(40.0),
                text: Some("copying".to_owned()),
                done: false
            })
        );
        assert_eq!(
            auto(r#"{"progress": 250, "name": "copy"}"#),
            Ok(Said::Progress {
                name: Some("copy".to_owned()),
                value: Some(100.0),
                text: None,
                done: false
            }),
            "held to 100"
        );
        assert!(matches!(
            auto(r#"{"progress": null}"#),
            Ok(Said::Progress {
                value: None,
                done: false,
                ..
            })
        ));
        assert!(matches!(
            auto(r#"{"progress": "done"}"#),
            Ok(Said::Progress { done: true, .. })
        ));
        assert!(auto(r#"{"progress": "half"}"#).is_err());
        assert_eq!(
            auto(r#"{"trigger": "deployed", "params": {"env": "prod"}}"#),
            Ok(Said::Trigger {
                name: "deployed".to_owned(),
                params: json!({ "env": "prod" })
            })
        );
        assert_eq!(
            auto(r#"{"trigger": "deployed"}"#),
            Ok(Said::Trigger {
                name: "deployed".to_owned(),
                params: json!({})
            }),
            "no parameters: an empty object"
        );
        assert!(auto(r#"{"trigger": 3}"#).is_err());
        assert!(auto(r#"{"trigger": "x", "params": [1]}"#).is_err());
        assert_eq!(
            auto(r#"{"publish": "build.done", "data": [1, 2]}"#),
            Ok(Said::Publish {
                topic: "build.done".to_owned(),
                data: json!([1, 2])
            })
        );
        assert_eq!(
            auto(r#"{"call": "pane.list", "id": 7}"#),
            Ok(Said::Call {
                method: "pane.list".to_owned(),
                params: json!({}),
                id: Some(CallId("7".to_owned()))
            })
        );
        // Its id as written: past 64 bits too; null is none.
        let id = |line: &str| match said(Parse::Auto, line) {
            Ok(Said::Call { id, .. }) => id,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            id(r#"{"call": "a", "id": 123456789012345678901234567890}"#),
            Some(CallId("123456789012345678901234567890".to_owned()))
        );
        assert_eq!(id(r#"{"call": "a", "id": null}"#), None);
        assert_eq!(id(r#"{"call": "a"}"#), None);
        // Anything else: its text in auto, its value in json.
        assert_eq!(
            auto(r#"{"name": "x"}"#),
            Ok(Said::Text(r#"{"name": "x"}"#.to_owned()))
        );
        assert_eq!(auto("hello"), Ok(Said::Text("hello".to_owned())));
        assert_eq!(
            said(Parse::Json, r#"{"name": "x"}"#),
            Ok(Said::Value(json!({ "name": "x" })))
        );
        assert_eq!(
            said(Parse::Json, "not json"),
            Ok(Said::Text("not json".to_owned()))
        );
        // Lines: never a request.
        assert_eq!(
            said(Parse::Lines, r#"{"trigger": "x"}"#),
            Ok(Said::Text(r#"{"trigger": "x"}"#.to_owned()))
        );
        assert_eq!(
            Parse::named("csv").map(|_| ()),
            Err("parse: \"csv\": auto, json or lines".to_owned())
        );
    }

    #[test]
    fn a_reply_carries_the_programs_id() {
        assert_eq!(
            reply(&CallId("3".to_owned()), &Ok(json!({ "a": 1 }))),
            "{\"id\":3,\"result\":{\"a\":1}}\n"
        );
        assert_eq!(
            reply(&CallId("\"x\"".to_owned()), &Err("no \"y\"".to_owned())),
            "{\"id\":\"x\",\"error\":\"no \\\"y\\\"\"}\n"
        );
        assert_eq!(
            reply(
                &CallId("123456789012345678901234567890".to_owned()),
                &Ok(json!(1))
            ),
            "{\"id\":123456789012345678901234567890,\"result\":1}\n",
            "its id as it was written"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_s_lines_come_its_stdin_reaches_it_and_its_end_is_seen() {
        let command: Vec<String> = [
            "sh",
            "-c",
            "echo one; echo two >&2; read x; echo got $x; exit 3",
        ]
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sh starts");
        };
        assert!(process.write(b"hi\n".to_vec()));
        let mut lines = Vec::new();
        let since = std::time::Instant::now();
        let code = loop {
            lines.extend(process.take(10).0);
            if let Some(code) = process.ended() {
                break code;
            }
            assert!(since.elapsed() < Duration::from_secs(10), "{lines:?}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(code, Ended(Some(3)));
        assert!(lines.contains(&Out::Line("one".to_owned())), "{lines:?}");
        assert!(lines.contains(&Out::Error("two".to_owned())), "{lines:?}");
        assert!(lines.contains(&Out::Line("got hi".to_owned())), "{lines:?}");
        assert_eq!(process.lines_in, 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_line_past_its_most_is_cut_and_a_flood_waits() {
        let command: Vec<String> = [
            "sh",
            "-c",
            "head -c 1100000 /dev/zero | tr '\\0' a; echo; echo after; yes | head -n 5000",
        ]
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sh starts");
        };
        let mut lines = Vec::new();
        let since = std::time::Instant::now();
        loop {
            let (taken, _) = process.take(100);
            assert!(taken.len() <= 100);
            lines.extend(taken);
            if process.ended().is_some() {
                break;
            }
            assert!(since.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(5));
        }
        let Some(Out::Line(first)) = lines.first() else {
            panic!("a line: {:?}", lines.first());
        };
        assert_eq!(first.len(), MOST_LINE, "cut at its most");
        assert_eq!(
            lines.get(1),
            Some(&Out::Line("after".to_owned())),
            "the rest skipped"
        );
        assert_eq!(lines.len(), 5002, "none dropped: the readers waited");
    }

    #[cfg(unix)]
    #[test]
    fn a_program_ended_ends_with_its_group() {
        let command: Vec<String> = ["sh", "-c", "sleep 30 & wait"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sh starts");
        };
        let Some(ending) = process.end() else {
            panic!("it was running");
        };
        assert!(ending.join().is_ok());
        let since = std::time::Instant::now();
        while process.ended().is_none() {
            let _ = process.take(100);
            assert!(
                since.elapsed() < Duration::from_secs(5),
                "its pipes closed: its group ended"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!process.write(b"x".to_vec()), "its stdin is closed");
        assert_eq!(process.dropped, 1);
    }

    #[cfg(unix)]
    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// Takes its lines until it ended, `within` at most.
    #[cfg(unix)]
    fn until_ended(process: &mut Process, within: Duration) -> Ended {
        let since = std::time::Instant::now();
        loop {
            let _ = process.take(100);
            if let Some(ended) = process.ended() {
                return ended;
            }
            assert!(since.elapsed() < within, "never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_group_holding_its_pipes_after_its_leader_ended_is_still_ended() {
        let command = words(&["sh", "-c", "sleep 30 & echo started"]);
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sh starts");
        };
        std::thread::sleep(Duration::from_millis(300));
        let _ = process.take(10);
        assert!(process.ended().is_none(), "its sleep holds its pipes");
        let Some(ending) = process.end() else {
            panic!("its group still runs: it must be ended");
        };
        assert!(ending.join().is_ok());
        until_ended(&mut process, Duration::from_secs(5));
        assert!(process.end().is_none(), "nothing left to end");
    }

    #[cfg(unix)]
    #[test]
    fn a_group_holding_its_pipes_is_ended_a_grace_after_its_leader() {
        let command = words(&["sh", "-c", "sleep 30 & exit 5"]);
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sh starts");
        };
        let since = std::time::Instant::now();
        assert_eq!(
            until_ended(&mut process, GRACE * 3),
            Ended(Some(5)),
            "its leader's code"
        );
        assert!(since.elapsed() >= GRACE, "its grace given");
    }

    #[cfg(unix)]
    #[test]
    fn what_waits_for_a_stdin_not_read_is_bounded_in_bytes() {
        let command = words(&["sleep", "30"]);
        let Ok(mut process) = Process::start(&command, Path::new("/"), &[], None) else {
            panic!("sleep starts");
        };
        // One alone is taken however long; more past the most dropped.
        let sent = (0..20)
            .filter(|_| process.write(vec![b'x'; 4 << 20]))
            .count();
        assert_eq!(sent, 1, "the first alone");
        assert_eq!(process.dropped, 19);
        let small = (0..300).filter(|_| process.write(vec![b'x'; 1024])).count();
        assert_eq!(small, 0, "the queue is full in bytes");
    }
}
