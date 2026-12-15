//! One live `nu --mcp` for a nushell pane: lines evaluated in it one at
//! a time on a thread of their own, each line's value fetched back as
//! JSON (else as nushell's own table text), the context put in
//! `$env.CONTEXT` before a line when it changed.
//!
//! Each line is evaluated as it is, at the top level, so what it does
//! stays (`cd`, `let`, `$env`); its value is then read from nushell's
//! `$history` (the MCP server keeps each evaluation's value there),
//! encoded as base64 so nothing in it needs unescaping.

use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use base64::Engine as _;
use serde_json::{Value, json};

/// The biggest value taken back from nushell, as JSON: past it the
/// line's value is said to be too big.
const BIGGEST_VALUE: usize = 16 << 20;

/// The longest line of nushell's answers read: a value's base64 in
/// its JSON, with room.
const LONGEST_ANSWER: usize = 64 << 20;

/// A line for nushell, and the context it runs with.
#[derive(Debug)]
pub(crate) struct Job {
    /// The block it is for.
    pub(crate) block: u64,
    /// What was typed.
    pub(crate) line: String,
    /// The context `$env.CONTEXT` holds for it, when one came.
    pub(crate) context: Option<Value>,
    /// How wide nushell's own table text may be, when the value is not
    /// JSON (a closure).
    pub(crate) width: u16,
}

/// What a line came to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Done {
    /// Its value, as JSON.
    Value(Value),
    /// Its value as nushell shows it (it is not JSON).
    Text(String),
    /// Why it failed.
    Failed(String),
}

/// A line done: its block, what it came to, where nushell was after it,
/// and how long it took.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Finished {
    pub(crate) block: u64,
    pub(crate) done: Done,
    pub(crate) cwd: Option<String>,
    pub(crate) took_ms: u64,
}

/// The engine as the pane holds it: jobs sent, the running `nu` killed
/// to interrupt one.
pub(crate) struct Engine {
    jobs: Sender<Job>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Engine {
    /// An engine in `cwd`, its `nu` started on its thread; `finished`
    /// is called with each line done, from that thread.
    pub(crate) fn start(
        cwd: Option<PathBuf>,
        finished: impl Fn(Finished) + Send + 'static,
    ) -> Self {
        let (jobs, taken) = channel();
        let child = Arc::new(Mutex::new(None));
        let held = Arc::clone(&child);
        let _ = std::thread::Builder::new()
            .name("imux-nu".to_owned())
            .spawn(move || work(cwd, &taken, &held, &finished));
        Self { jobs, child }
    }

    /// `job` to run after those sent before.
    pub(crate) fn send(&self, job: Job) -> Result<(), String> {
        self.jobs
            .send(job)
            .map_err(|_| "nushell's thread is gone".to_owned())
    }

    /// The line running stopped: its `nu` killed (a new one starts for
    /// the next line, its variables gone).
    pub(crate) fn interrupt(&self) {
        if let Some(child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let _ = child.kill();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Its thread ends with the channel; its `nu` with it.
        self.interrupt();
    }
}

/// A running `nu --mcp`, spoken to.
struct Nu {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
    /// The context `$env.CONTEXT` holds.
    context: Option<Value>,
}

/// The engine's thread: each job run in turn, `nu` started (again) when
/// there is none.
fn work(
    cwd: Option<PathBuf>,
    jobs: &Receiver<Job>,
    child: &Mutex<Option<Child>>,
    finished: &dyn Fn(Finished),
) {
    let mut nu: Option<Nu> = None;
    let mut cwd = cwd;
    for job in jobs {
        let started = Instant::now();
        let block = job.block;
        let done = |done: Done, cwd: Option<String>| {
            finished(Finished {
                block,
                done,
                cwd,
                took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            });
        };
        if nu.is_none() {
            match spawn(cwd.as_ref(), child) {
                Ok(started) => nu = Some(started),
                Err(why) => {
                    done(Done::Failed(why), None);
                    continue;
                }
            }
        }
        let Some(running) = nu.as_mut() else {
            continue;
        };
        match run(running, &job) {
            Ok((value, at)) => {
                if let Some(at) = &at {
                    cwd = Some(PathBuf::from(at));
                }
                done(value, at);
            }
            Err(Gone(why)) => {
                // Killed (interrupted) or ended: the next line starts one.
                nu = None;
                if let Some(mut child) = child.lock().unwrap_or_else(PoisonError::into_inner).take()
                {
                    let _ = child.wait();
                }
                done(Done::Failed(why), None);
            }
        }
    }
    if let Some(mut child) = child.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `nu` gone: why.
struct Gone(String);

/// `nu --mcp` started in `cwd` and greeted; its child kept in `child`.
fn spawn(cwd: Option<&PathBuf>, child: &Mutex<Option<Child>>) -> Result<Nu, String> {
    let mut command = imux_kernel::process::command("nu");
    command
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd.filter(|cwd| cwd.is_dir()) {
        command.current_dir(cwd);
    }
    let mut started = command
        .spawn()
        .map_err(|err| format!("nu --mcp did not start ({err}): is nushell installed?"))?;
    let (Some(stdin), Some(stdout)) = (started.stdin.take(), started.stdout.take()) else {
        let _ = started.kill();
        return Err("nu --mcp has no pipes".to_owned());
    };
    *child.lock().unwrap_or_else(PoisonError::into_inner) = Some(started);
    let mut nu = Nu {
        stdin,
        stdout: BufReader::new(stdout),
        next: 0,
        context: None,
    };
    nu.call(
        "initialize",
        &json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "imux", "version": env!("CARGO_PKG_VERSION") },
        }),
    )
    .map_err(|Gone(why)| why)?;
    nu.notify("notifications/initialized")
        .map_err(|Gone(why)| why)?;
    Ok(nu)
}

impl Nu {
    /// A request, and its answer's `result`.
    fn call(&mut self, method: &str, params: &Value) -> Result<Value, Gone> {
        self.next += 1;
        let id = self.next;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.write(&request)?;
        let mut line = Vec::new();
        loop {
            match imux_kernel::read::line(&mut self.stdout, &mut line, LONGEST_ANSWER) {
                Ok(Some(true)) => {}
                // Cut: its answer too big to take; the rest of it, read
                // as lines of their own, passes by as nothing JSON.
                Ok(Some(false)) => {
                    return Ok(json!({ "isError": true, "content": [{
                        "type": "text",
                        "text": format!("its answer is more than {} MiB", LONGEST_ANSWER >> 20),
                    }] }));
                }
                Ok(None) | Err(_) => {
                    return Err(Gone("nushell ended (interrupted?)".to_owned()));
                }
            }
            // Anything else it says (a log, a notification) passes by.
            let Ok(answer) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if answer["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = answer.get("error") {
                let said = error["message"].as_str().unwrap_or("an error");
                return Ok(
                    json!({ "isError": true, "content": [{ "type": "text", "text": said }] }),
                );
            }
            return Ok(answer["result"].clone());
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), Gone> {
        self.write(&json!({ "jsonrpc": "2.0", "method": method }))
    }

    fn write(&mut self, message: &Value) -> Result<(), Gone> {
        let mut text = message.to_string();
        text.push('\n');
        self.stdin
            .write_all(text.as_bytes())
            .and_then(|()| self.stdin.flush())
            .map_err(|err| Gone(format!("nushell is gone: {err}")))
    }

    /// `source` evaluated: its record's text, or why it failed.
    fn evaluate(&mut self, source: &str) -> Result<Result<String, String>, Gone> {
        let result = self.call(
            "tools/call",
            &json!({ "name": "evaluate", "arguments": { "input": source } }),
        )?;
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(if result["isError"].as_bool() == Some(true) {
            Err(text)
        } else {
            Ok(text)
        })
    }
}

/// `job` run in `nu`: what it came to, and where nushell is after it.
fn run(nu: &mut Nu, job: &Job) -> Result<(Done, Option<String>), Gone> {
    if job.context.is_some() && job.context != nu.context {
        let context = job.context.clone().unwrap_or(Value::Null);
        let encoded = base64::engine::general_purpose::STANDARD.encode(context.to_string());
        let set = format!("$env.CONTEXT = ('{encoded}' | decode base64 | decode | from json)");
        if let Err(why) = nu.evaluate(&set)? {
            return Ok((
                Done::Failed(format!("$env.CONTEXT not set: {}", said(&why))),
                None,
            ));
        }
        nu.context.clone_from(&job.context);
    }
    let record = match nu.evaluate(&job.line)? {
        Ok(record) => record,
        Err(why) => return Ok((Done::Failed(said(&why)), None)),
    };
    let cwd = field(&record, "cwd");
    let Some(index) = field(&record, "history_index") else {
        // A note rather than a value (`print`, nothing to show).
        return Ok((Done::Value(Value::Null), cwd));
    };
    let json = format!("$history | get {index} | to json --raw | encode base64");
    let done = if let Ok(record) = nu.evaluate(&json)? {
        match decoded(&record) {
            Some(text) if text.len() > BIGGEST_VALUE => Done::Failed(format!(
                "its value is {} MiB, more than a pane shows",
                text.len() >> 20
            )),
            Some(text) => serde_json::from_str(&text).map_or(Done::Text(text), Done::Value),
            None => Done::Value(Value::Null),
        }
    } else {
        // Not JSON (a closure): as nushell draws it.
        let shown = format!(
            "$history | get {index} | table --expand --width {} | ansi strip | encode base64",
            job.width.max(20)
        );
        match nu.evaluate(&shown)? {
            Ok(record) => Done::Text(decoded(&record).unwrap_or_default()),
            Err(why) => Done::Failed(said(&why)),
        }
    };
    Ok((done, cwd))
}

/// A field of the NUON record nushell answers with, as text: `cwd`,
/// `history_index`. Its value runs to the next `,` or `}` outside
/// quotes.
pub(crate) fn field(record: &str, name: &str) -> Option<String> {
    let mut rest = record.trim().strip_prefix('{')?;
    loop {
        let (key, after) = rest.split_once(':')?;
        let (value, next) = nuon_value(after);
        if key.trim().trim_matches('"') == name {
            return Some(value);
        }
        rest = next.strip_prefix(',')?;
    }
}

/// A NUON value at the start of `text`, unquoted if it was a string, and
/// what follows it.
fn nuon_value(text: &str) -> (String, &str) {
    if let Some(quoted) = text.strip_prefix('"') {
        let mut value = String::new();
        let mut chars = quoted.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '\\' => {
                    if let Some((_, escaped)) = chars.next() {
                        value.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                    }
                }
                '"' => return (value, &quoted[at + 1..]),
                other => value.push(other),
            }
        }
        return (value, "");
    }
    // Brackets nest ([...], {...}); a bare word ends at , or }.
    let mut depth = 0usize;
    for (at, c) in text.char_indices() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' if depth > 0 => depth -= 1,
            ',' | '}' if depth == 0 => return (text[..at].to_owned(), &text[at..]),
            _ => {}
        }
    }
    (text.to_owned(), "")
}

/// The text an evaluation's base64 `output` holds.
pub(crate) fn decoded(record: &str) -> Option<String> {
    let output = field(record, "output")?;
    // The output is the NUON of a string: quoted once more.
    let encoded: String = output
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// What a failure says, from nushell's NUON error record: its `msg`, and
/// the first label's text when it has one; else the record as it is.
pub(crate) fn said(error: &str) -> String {
    match field(error, "msg") {
        Some(msg) => {
            let label = field(error, "labels")
                .and_then(|labels| label_text(&labels))
                .filter(|label| !label.is_empty() && *label != msg);
            match label {
                Some(label) => format!("{msg}: {label}"),
                None => msg,
            }
        }
        None => error.trim().to_owned(),
    }
}

/// The first label's text in a NUON table of labels
/// (`[[text,span,…];["the text",…]]`), when it has a `text` column.
fn label_text(labels: &str) -> Option<String> {
    let (columns, rows) = labels.strip_prefix("[[")?.split_once("];[")?;
    if columns.split(',').next()?.trim() != "text" {
        return None;
    }
    let (text, _) = nuon_value(rows);
    Some(text)
}
