//! `imux mcp`: a Model Context Protocol server on stdin and stdout, for an
//! AI agent to drive imux as a person would. It starts and ends sessions,
//! lists their panes, reads what a pane shows, types and presses keys in
//! it, opens and closes panes, runs i3tui's command line, and waits for
//! output to appear or settle.
//!
//! Each message is a line of JSON-RPC 2.0. The server speaks to sessions
//! as any client does, over their sockets ([`client::control`]), so the
//! agent's sessions are the person's: `imux attach` shows what it does.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod context;
mod mesh;
#[cfg(test)]
mod reference;
mod shape;
mod shell;

pub(crate) use shell::claims_prefix;

use crate::client;
use crate::paths;
use crate::proto::Control;

/// The protocol revisions spoken, newest first: the client's is answered
/// when it is one of them, else the newest.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// How often a wait reads the pane again.
const POLL: Duration = Duration::from_millis(100);
/// The longest a wait may be asked to take.
const LONGEST: Duration = Duration::from_secs(300);

/// What a wait cancelled by the client says (never sent: a cancelled
/// request is not answered).
const CANCELLED: &str = "cancelled";

thread_local! {
    /// The request this thread answers, set when its client cancels it
    /// (`notifications/cancelled`): the waits stop.
    static CANCEL: std::cell::RefCell<Option<Arc<AtomicBool>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether the request this thread answers was cancelled.
fn cancelled() -> bool {
    CANCEL.with(|cancel| {
        cancel
            .borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
    })
}

/// What the server tells an agent about using it.
const INSTRUCTIONS: &str = "imux is a terminal multiplexer: sessions hold panes, each a \
terminal running a program (or a pane of imux's own: chat, a plugin's). The person can watch \
every session with `imux attach -t SESSION`.

Start with session_overview: one call gives the panes (what each runs, its folder, whether \
its shell runs a command, how the last ended, which failed), the notices not seen, the \
services and the agents. A pane is named by its number; leave it out for the focused one; \
leave session out when only one runs.

To run a shell command, use run_shell_command: it types the line, waits for the shell to say \
the command ended, and answers with its output and exit code (new_pane: true runs it in a \
pane of its own, where it does not disturb the person's). For an interactive program, use \
type_text and press_keys (Return, Tab, Escape, BackSpace, Up, Ctrl+c, Alt+x, F5), wait_for \
text or a quiet screen, and read_pane. Long answers are cut to their last lines: max_lines \
asks for more or fewer.

Everything else is a method: list_methods lists the session's own and every service's; \
call_method calls any of them. list_services, start_service and stop_service switch the \
services (mesh, store, fleet, dag, agents, search, the Rune plugins') in this session, each \
with what the kernel measured (messages, bytes, calls, latency).

The mesh joins sessions on other machines: mesh_status, mesh_join (a network's addresses, \
its private key, its CA's root and this node's chain: secrets are kept in files of their \
own, never repeated), mesh_leave, mesh_call (a method on a node), mesh_copy and mesh_transfers (files between nodes), mesh_forward (a port here reaching a service there), mesh_proxy (a SOCKS5 proxy into the mesh) and mesh_run (a command on \
a node: its output and exit code).

Sub-agents (the agents service): spawn_agent starts an agent CLI on a prompt in a pane and \
a git worktree of its own; list_agents says which work, wait for an answer (answer_agent), \
wait for a person (only they may answer), or are done; agent_result gives its output and \
diff. Performance (the store, with `:instrument on`): perf_graph, perf_hot, perf_compare.";

/// Starts a session detached: its name, its first command, where.
pub(crate) type Starter<'a> =
    &'a (dyn Fn(&str, &[String], Option<&Path>, bool) -> Result<Option<String>, String> + Sync);

/// A request's id as a key of those in flight.
fn key_of(id: &Value) -> String {
    id.to_string()
}

/// The most requests answered at once on threads of their own: one more
/// is refused as busy, rather than a thread asked of an OS that may have
/// none to give.
const MOST_IN_FLIGHT: usize = 32;

/// What a busy server says to a request it will not take now.
const BUSY: i64 = -32000;

/// What answers a message: its answer, none for a notification.
type Answerer<'a> = &'a (dyn Fn(&Value) -> Option<Value> + Sync);

/// The requests in flight, by id: each one's cancel flag.
type InFlight = std::sync::Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>;

/// Whether `message` may take long to answer (a tool's call, a resource
/// read: each may wait on a session): answered on a thread of its own.
fn slow(message: &Value) -> bool {
    matches!(
        message.get("method").and_then(Value::as_str),
        Some("tools/call" | "resources/read")
    )
}

/// A message of a line, as it is to be answered.
enum Job {
    /// Answered as it is.
    Answer(Value),
    /// A slow request, its id in flight under `key` with its cancel flag.
    Flagged(Value, String, Arc<AtomicBool>),
    /// Refused: this is its answer.
    Refused(Value),
}

/// Writes `message` to `out`, a line of its own.
fn say<W: Write>(out: &std::sync::Mutex<W>, message: &Value) -> io::Result<()> {
    let mut out = out
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    serde_json::to_writer(&mut *out, message)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// Writes a line's answers: a batch's together (none: nothing), a
/// message's alone.
fn say_all<W: Write>(
    out: &std::sync::Mutex<W>,
    batch: bool,
    answers: Vec<Value>,
) -> io::Result<()> {
    if batch {
        if answers.is_empty() {
            return Ok(());
        }
        return say(out, &Value::Array(answers));
    }
    answers
        .into_iter()
        .next()
        .map_or(Ok(()), |answer| say(out, &answer))
}

/// The message `line` holds: none for a blank line, or one not JSON
/// (said so).
fn parsed<W: Write>(line: &[u8], out: &std::sync::Mutex<W>) -> io::Result<Option<Value>> {
    // A line not UTF-8 is a message not understood, not the end.
    let line = String::from_utf8_lossy(line);
    if line.trim().is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<Value>(&line) {
        Ok(message) => Ok(Some(message)),
        Err(err) => {
            let said = failure(&Value::Null, -32700, &format!("not JSON: {err}"));
            say(out, &said).map(|()| None)
        }
    }
}

/// Whether `message` cancels a request (`notifications/cancelled`): its
/// flag, if it is in flight, set. Read of each member of a batch too
/// ([`uncancelled`]).
fn cancels(message: &Value, in_flight: &InFlight) -> bool {
    if message.get("method").and_then(Value::as_str) != Some("notifications/cancelled") {
        return false;
    }
    let asked = &message["params"]["requestId"];
    let flags = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(flag) = flags.get(&key_of(asked)) {
        flag.store(true, Ordering::Release);
    }
    // Sent as a request (with an id), it waits on an answer.
    message.get("id").is_none()
}

/// The members of a line (a batch's, or a lone message) left to answer:
/// each cancel among them done as it is read (a notification, never
/// answered), and a request of the same line that a cancel after it
/// names left out, as one cancelled before it began.
fn uncancelled(members: Vec<Value>, in_flight: &InFlight) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::with_capacity(members.len());
    for member in members {
        if cancels(&member, in_flight) {
            let asked = &member["params"]["requestId"];
            kept.retain(|earlier| {
                earlier.get("method").is_none()
                    || earlier
                        .get("id")
                        .is_none_or(|id| key_of(id) != key_of(asked))
            });
        } else {
            kept.push(member);
        }
    }
    kept
}

/// `members` as jobs: each slow request with an id put in flight, so a
/// cancel finds it; one whose id is in flight already refused.
fn register(members: Vec<Value>, in_flight: &InFlight) -> Vec<Job> {
    let mut flags = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    members
        .into_iter()
        .map(
            |message| match message.get("id").filter(|id| valid_id(id)) {
                Some(id) if slow(&message) => {
                    let key = key_of(id);
                    if flags.contains_key(&key) {
                        return Job::Refused(failure(
                            id,
                            -32600,
                            &format!(
                                "request {id} is still being answered: one id, one request at a time"
                            ),
                        ));
                    }
                    let flag = Arc::new(AtomicBool::new(false));
                    flags.insert(key.clone(), Arc::clone(&flag));
                    Job::Flagged(message, key, flag)
                }
                _ => Job::Answer(message),
            },
        )
        .collect()
}

/// `jobs` refused as `why` says (busy, no thread to be had): its slow
/// requests taken out of flight and answered so, the rest left to answer.
fn refuse(jobs: Vec<Job>, why: &str, in_flight: &InFlight) -> Vec<Job> {
    let mut flags = in_flight
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    jobs.into_iter()
        .map(|job| match job {
            Job::Flagged(message, key, _) => {
                flags.remove(&key);
                Job::Refused(failure(&message["id"], BUSY, why))
            }
            job => job,
        })
        .collect()
}

/// The answers to `jobs`: a slow request's with its cancel flag set for
/// its waits, its id out of flight once answered (only if still its own),
/// and no answer if it was cancelled.
fn finish(jobs: Vec<Job>, answering: Answerer<'_>, in_flight: &InFlight) -> Vec<Value> {
    jobs.into_iter()
        .filter_map(|job| match job {
            Job::Refused(answer) => Some(answer),
            Job::Answer(message) => answering(&message),
            Job::Flagged(message, key, flag) => {
                CANCEL.with(|cancel| *cancel.borrow_mut() = Some(Arc::clone(&flag)));
                let answer = answering(&message);
                CANCEL.with(|cancel| *cancel.borrow_mut() = None);
                let mut flags = in_flight
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if flags.get(&key).is_some_and(|kept| Arc::ptr_eq(kept, &flag)) {
                    flags.remove(&key);
                }
                drop(flags);
                answer.filter(|_| !flag.load(Ordering::Acquire))
            }
        })
        .collect()
}

/// Serves the protocol on stdin and stdout until stdin ends. A tool call
/// or a resource read is answered on a thread of its own (one may wait
/// minutes for a command), so pings, other calls and cancellations are
/// taken meanwhile; a cancelled call's waits stop, its command is
/// interrupted, and it is not answered. The rest are answered as they
/// come.
pub(crate) fn serve(dir: &Path, start: Starter<'_>) -> io::Result<()> {
    let answering = |message: &Value| answer(dir, start, message);
    serve_on(
        &mut io::stdin().lock(),
        &std::sync::Mutex::new(io::stdout()),
        &answering,
        MOST_IN_FLIGHT,
    )
}

/// Serves the protocol on `input` and `out`, `answering` each message, at
/// most `most` lines of slow requests at once (a batch with any is one):
/// one more is answered busy, each of its slow requests an error. A slow
/// request whose id is in flight already is refused (-32600): its cancel
/// would be lost, its id answered twice. A batch with a slow request in
/// it is answered on a thread as a single one is, so a batched wait
/// neither stops pings nor escapes its cancel.
fn serve_on<W: Write + Send>(
    input: &mut dyn io::BufRead,
    out: &std::sync::Mutex<W>,
    answering: Answerer<'_>,
    most: usize,
) -> io::Result<()> {
    let in_flight: InFlight = std::sync::Mutex::new(std::collections::HashMap::new());
    let running = AtomicUsize::new(0);
    let mut bytes = Vec::new();
    // A line longer than the most a message may be: said once, skipped to
    // its end.
    let mut skipping = false;
    std::thread::scope(|scope| -> io::Result<()> {
        while let Some(ended) =
            imux_kernel::read::line(input, &mut bytes, imux_kernel::read::MOST_LINE)?
        {
            if skipping || !ended {
                if !skipping {
                    say(
                        out,
                        &failure(
                            &Value::Null,
                            -32700,
                            "a message longer than the most a line may be",
                        ),
                    )?;
                }
                skipping = !ended;
                continue;
            }
            let Some(message) = parsed(&bytes, out)? else {
                continue;
            };
            let batch = message.is_array();
            let members = match message {
                Value::Array(members) => members,
                message => vec![message],
            };
            if members.is_empty() {
                say(out, &failure(&Value::Null, -32600, "an empty batch"))?;
                continue;
            }
            let members = uncancelled(members, &in_flight);
            if members.is_empty() {
                continue;
            }
            if !members.iter().any(slow) {
                let answers = members.iter().filter_map(answering).collect();
                say_all(out, batch, answers)?;
                continue;
            }
            let jobs = register(members, &in_flight);
            if running.fetch_add(1, Ordering::AcqRel) >= most {
                running.fetch_sub(1, Ordering::AcqRel);
                let why = format!(
                    "busy: {most} requests are being answered; ask again when one ends (or cancel one)"
                );
                let answers = finish(refuse(jobs, &why, &in_flight), answering, &in_flight);
                say_all(out, batch, answers)?;
                continue;
            }
            // Kept where the thread takes them, and taken back if no
            // thread is to be had.
            let kept = Arc::new(std::sync::Mutex::new(Some(jobs)));
            let (in_flight, running, given) = (&in_flight, &running, Arc::clone(&kept));
            let spawned = std::thread::Builder::new()
                .name("imux-mcp-call".to_owned())
                .spawn_scoped(scope, move || {
                    let jobs = given
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take()
                        .unwrap_or_default();
                    let answers = finish(jobs, answering, in_flight);
                    running.fetch_sub(1, Ordering::AcqRel);
                    let _ = say_all(out, batch, answers);
                });
            if let Err(err) = spawned {
                running.fetch_sub(1, Ordering::AcqRel);
                let jobs = kept
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                    .unwrap_or_default();
                let why = format!("busy: no thread to answer on ({err}); ask again soon");
                let answers = finish(refuse(jobs, &why, in_flight), answering, in_flight);
                say_all(out, batch, answers)?;
            }
        }
        Ok(())
    })
}

/// Whether `id` may be a request's id: a string, a number, or null.
fn valid_id(id: &Value) -> bool {
    matches!(id, Value::String(_) | Value::Number(_) | Value::Null)
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to `message`: none for a notification.
fn answer(dir: &Path, start: Starter<'_>, message: &Value) -> Option<Value> {
    if !message.is_object() {
        return Some(failure(&Value::Null, -32600, "a message is a JSON object"));
    }
    let id = message.get("id")?.clone();
    if !valid_id(&id) {
        return Some(failure(
            &Value::Null,
            -32600,
            "an id is a string or a number",
        ));
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // An answer to a request of ours, or no request at all.
        return (message.get("result").is_none() && message.get("error").is_none())
            .then(|| failure(&id, -32600, "a request has a method"));
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|known| **known == asked)
                .unwrap_or(&VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false },
                },
                "serverInfo": { "name": "imux", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            json!({ "tools": tools().into_iter().map(shape::annotated).collect::<Vec<_>>() })
        }
        "resources/list" => context::resources(dir),
        "resources/templates/list" => context::templates(),
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            match context::read(dir, uri) {
                Ok(read) => read,
                Err(why) => return Some(failure(&id, -32002, &why)),
            }
        }
        "tools/call" => {
            // A call the protocol itself gets wrong (no such tool, its
            // arguments no object) is a protocol error, not a tool's.
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if !tools().iter().any(|tool| tool["name"] == name) {
                return Some(failure(
                    &id,
                    -32602,
                    &format!("no tool {name:?}: tools/list lists them"),
                ));
            }
            let args = match params.get("arguments") {
                None => json!({}),
                Some(args) if args.is_object() => args.clone(),
                Some(_) => {
                    return Some(failure(
                        &id,
                        -32602,
                        "arguments: an object, each argument by its name",
                    ));
                }
            };
            match call(dir, start, name, &args) {
                // Their lists hold the newest first: the oldest cut.
                Ok(text) if matches!(name, "input_history" | "search_notes") => {
                    shape::result_newest_first(text, false)
                }
                Ok(text) => shape::result(text, false),
                // Cancelled: its command (if one ran) interrupted, and
                // nothing said (the client asked for no answer).
                Err(why) if why == CANCELLED => return None,
                Err(why) => shape::result(why, true),
            }
        }
        _ => return Some(failure(&id, -32601, &format!("no method {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

/// A tool's description, with its arguments' schema.
fn tool(name: &str, description: &str, properties: &Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
        },
    })
}

fn tools() -> Vec<Value> {
    let session = json!({
        "type": "string",
        "description": "The session's name; the only one running when left out",
    });
    let pane = json!({
        "type": "integer",
        "description": "The pane's number (list_panes); the focused pane when left out",
    });
    let command = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "The program and its arguments; the person's shell when left out",
    });
    let mut tools = vec![
        tool(
            "list_sessions",
            "The sessions running: their names, panes, attached clients",
            &json!({}),
            &[],
        ),
        tool(
            "start_session",
            "Starts a session in the background; the person can attach to it",
            &json!({
                "session": { "type": "string", "description": "Its name, as every tool's session; the first free number when left out" },
                "command": command,
                "cwd": { "type": "string", "description": "Where its first pane starts" },
                "fresh": { "type": "boolean", "description": "Start over a saved layout of that name rather than restore it (as imux new --fresh)" },
            }),
            &[],
        ),
        kill_tool(),
    ];
    tools.extend(pane_tools(&session, &pane, &command));
    tools.splice(0..0, method_tools(&session));
    tools.extend(mesh_tools(&session));
    tools.extend(port_tools(&session));
    tools.extend(agent_tools(&session));
    tools.extend(perf_tools(&session));
    tools.extend(action_tools(&session));
    tools.extend(fdc3_tools(&session));
    tools.push(tool(
        "search_notes",
        "The person's notes holding every word of text (all when left out), the newest saved first: each one's id, title (its first line) and when",
        &json!({ "session": session, "text": { "type": "string", "description": "Words each note holds" } }),
        &[],
    ));
    tools.push(tool(
        "read_note",
        "A note, whole",
        &json!({ "session": session, "id": { "type": "string", "description": "The note's id (search_notes)" } }),
        &["id"],
    ));
    tools.push(tool(
        "save_note",
        "Writes a note whole, a new one when no id is given: its first line is its title",
        &json!({
            "session": session,
            "text": { "type": "string", "description": "All of it" },
            "id": { "type": "string", "description": "The note to write over" },
        }),
        &["text"],
    ));
    tools.push(tool(
        "chat_send",
        "Says something in the operators' chat, as an agent: every person and agent sharing the chat over the mesh sees it; @name in it tells that person",
        &json!({
            "session": session,
            "text": { "type": "string", "description": "What to say" },
            "name": { "type": "string", "description": "The name to say it as (agent by default)" },
            "to": { "type": "string", "description": "The one person it is for, by name" },
        }),
        &["text"],
    ));
    tools.push(tool(
        "chat_read",
        "The operators' chat: its newest messages, the oldest of them first",
        &json!({ "session": session, "limit": { "type": "integer", "description": "How many at most (50)" } }),
        &[],
    ));
    tools.push(tool(
        "chat_who",
        "Who is in the operators' chat, with what each says they are (online, busy, away)",
        &json!({ "session": session }),
        &[],
    ));
    tools.push(tool(
        "input_history",
        "What the person typed and pasted into the session's terminals (passwords typed at a prompt too), the commands their shells ran with how each ended, and their snippets: the newest first, each text once",
        &json!({
            "session": session,
            "text": { "type": "string", "description": "Words each entry holds (case ignored); all when left out" },
            "kind": { "type": "string", "description": "Only these: line, paste, command or snippet" },
            "limit": { "type": "integer", "description": "How many at most (default 50)" },
        }),
        &[],
    ));
    tools
}

/// The tools an agent starts with (the overview), and those reaching
/// every method and service: listed first.
fn method_tools(session: &Value) -> Vec<Value> {
    let name = json!({ "type": "string", "description": "The service: mesh, store, fleet, dag, agents, search, or a Rune plugin's (list_services)" });
    vec![
        tool(
            "session_overview",
            "Start here: a session's panes (what each runs, its folder, whether its shell runs a command, how its last ended, which failed), its unseen notices, its services with their measurements, and its agents",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "list_methods",
            "Every method there is to call: the session's own (each with the role it needs, its parameters and what it answers) and each service's",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "call_method",
            "Calls a method, the session's or a service's (list_methods), as `imux call` does: its answer as JSON",
            &json!({
                "session": session,
                "method": { "type": "string", "description": "The method: pane.list, notice.list, store.events, a plugin's" },
                "params": { "type": "object", "description": "Its parameters (default {})" },
            }),
            &["method"],
        ),
        tool(
            "list_services",
            "The services: imux's own (mesh, store, fleet, dag, agents, search), other extensions and the Rune plugins': whether each is enabled, started and running, and what the kernel measured of it (messages and bytes each way, events, calls served, errors, latency)",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "start_service",
            "Starts a service in this session, until it ends (as Enter on its row in :services does)",
            &json!({ "session": session, "name": name }),
            &["name"],
        ),
        tool(
            "stop_service",
            "Stops a service in this session, until it ends (as Enter on its row in :services does)",
            &json!({ "session": session, "name": name }),
            &["name"],
        ),
    ]
}

/// The tools of the mesh.
fn mesh_tools(session: &Value) -> Vec<Value> {
    let node = json!({ "type": "string", "description": "The node: a peer's name in the mesh's configuration (mesh_status)" });
    let addrs =
        |what: &str| json!({ "type": "array", "items": { "type": "string" }, "description": what });
    vec![
        tool(
            "mesh_status",
            "This node of the mesh: its ID, where it listens, its peers (connected or not, their roles), and its configuration (secrets' files named, never their contents)",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "mesh_join",
            "Joins a mesh network: its nodes' addresses, its private key, its CA and this node's chain, its peers. The secrets given are written to files of their own (mode 0600) and named in the configuration; no answer repeats them. Needs the mesh running (start_service mesh) and an admin's session",
            &json!({
                "session": session,
                "bootstrap": addrs("Its nodes to find the rest by: multiaddrs (/ip4/10.0.0.1/tcp/4001/p2p/12D3KooW...)"),
                "relays": addrs("Relays, for a node behind NAT"),
                "listen": addrs("Where this node listens (default: as before, else port 4001: TCP with a private key, QUIC without)"),
                "mdns": { "type": "boolean", "description": "Find peers on the LAN too" },
                "pnet_key": { "type": "string", "description": "The network's private key, its swarm.key text (/key/swarm/psk/1.0.0/ ...): a secret" },
                "ca_root": { "type": "string", "description": "The CA's root key, as `imux mesh ca init` printed it" },
                "ca_most": { "type": "string", "description": "The most a CA-signed peer may be here: viewer (default), operator, admin, none" },
                "chain": { "type": "string", "description": "This node's certificate chain from that CA, its text (imux mesh ca sign node): a secret" },
                "peers": { "type": "object", "description": "Peers named outright, by name: {\"hub\": {\"id\": \"12D3KooW...\", \"role\": \"operator\", \"addr\": [\"/ip4/...\"]}}" },
            }),
            &[],
        ),
        tool(
            "mesh_leave",
            "Leaves the mesh network joined: its addresses, private key and CA taken out of the configuration, its secrets' files deleted; its peers too when asked. This node's key and where it listens stay",
            &json!({
                "session": session,
                "forget_peers": { "type": "boolean", "description": "Forget the peers named too (default false)" },
            }),
            &[],
        ),
        tool(
            "mesh_call",
            "Calls a method on another node of the mesh (pane.list, pane.read, a service's), as the role that node gives this one",
            &json!({
                "session": session,
                "node": node,
                "method": { "type": "string" },
                "params": { "type": "object" },
            }),
            &["node", "method"],
        ),
        tool(
            "mesh_run",
            "Runs a shell command on another node of the mesh, in a pane there that closes when it ends: its output, errors and exit code",
            &json!({
                "session": session,
                "node": node,
                "command": { "type": "string", "description": "The shell command line" },
                "timeout_ms": { "type": "integer", "description": "How long to wait at most (default 120000, at most 300000)" },
                "max_lines": { "type": "integer", "description": "The most lines of output answered, its last (default 200)" },
            }),
            &["node", "command"],
        ),
        tool(
            "mesh_copy",
            "Copies files or a folder to or from another node of the mesh, as `imux cp` does: one side NODE:PATH (a folder there shared under [files]), the other a path here from /. Only the chunks the receiving side lacks are sent; a file there with other content is refused unless force",
            &json!({
                "session": session,
                "from": { "type": "string", "description": "What to copy: a path here from /, or NODE:PATH" },
                "to": { "type": "string", "description": "Where to: a folder takes it inside, else it is the new name" },
                "force": { "type": "boolean", "description": "Replace a file there with other content" },
                "also": { "type": "array", "items": { "type": "string" }, "description": "Other nodes to take chunks from too, when pulling" },
                "timeout_ms": { "type": "integer", "description": "How long to wait at most (default 600000, at most 3600000)" },
            }),
            &["from", "to"],
        ),
        tool(
            "mesh_transfers",
            "The transfers of files peers have going on this node: each one's peer, get or put, path, and bytes done of the total",
            &json!({ "session": session }),
            &[],
        ),
    ]
}

/// The mesh's ports: a service reached through one here.
fn port_tools(session: &Value) -> Vec<Value> {
    vec![
        tool(
            "mesh_forward",
            "Makes a port here reach a TCP service on another node of the mesh, as `imux forward` does (ssh -L), or with reverse a port on the node reach a service here (ssh -R): it runs in a pane of its own for as long as that pane is open; close_pane stops it. The node forwards only to what it lists under [forward] allow, and listens only where [forward] listen says",
            &json!({
                "session": session,
                "to": { "type": "string", "description": "NODE:PORT (the node's own localhost), NODE:HOST:PORT (a service the node reaches), NODE:unix:PATH (a socket there), or udp: before the port or host for UDP" },
                "port": { "type": "integer", "description": "The port here (default: the service's)" },
                "bind": { "type": "string", "description": "The address to listen on here (default 127.0.0.1; not with reverse)" },
                "reverse": { "type": "boolean", "description": "The other way: the node listens on to's port, each connection reaching localhost:port here" },
            }),
            &["to"],
        ),
        tool(
            "mesh_proxy",
            "Starts a SOCKS5 proxy into the mesh here, as `imux mesh proxy` does: NODE.mesh:PORT through it is that port on the node's own localhost. Use it as socks5h://127.0.0.1:PORT, so names go to it and not to DNS. It runs in a pane of its own for as long as that pane is open; close_pane stops it. A node lets only what it lists under [forward] allow",
            &json!({
                "session": session,
                "port": { "type": "integer", "description": "The port here (default 1080)" },
                "via": { "type": "string", "description": "A node to send every other address through (without it they are refused)" },
            }),
            &[],
        ),
    ]
}

/// The scripts' actions (`imux::action`): listed, and one triggered.
fn action_tools(session: &Value) -> Vec<Value> {
    vec![
        tool(
            "list_actions",
            "The actions the session's Rune scripts registered (imux::action): each one's name, what it does, its parameters with their types (string, number, bool, any; a ? after one that may be left out) and the script that registered it",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "trigger_action",
            "Triggers one of the scripts' actions (list_actions) with its parameters: each required one given, of its type; the scripts listening run (it may start programs, deploy, anything a script does), and action.NAME is published with them",
            &json!({
                "session": session,
                "name": { "type": "string", "description": "The action's name" },
                "params": { "type": "object", "description": "Its parameters (default {})" },
            }),
            &["name"],
        ),
    ]
}

/// The tools for FDC3's channels and intents: its host methods, by the
/// same roles (a viewer lists, an operator broadcasts and raises).
fn fdc3_tools(session: &Value) -> Vec<Value> {
    let context = json!({ "type": "object", "description": "An FDC3 context: a JSON object with a `type`, as {\"type\": \"fdc3.instrument\", \"id\": {\"ticker\": \"AAPL\"}}" });
    vec![
        tool(
            "list_channels",
            "FDC3's user channels: each one's id, name, colour and description, the panes on it, and the type of the last context broadcast on it",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "broadcast_context",
            "Broadcasts an FDC3 context on a channel: kept as the channel's newest of its type and told to every pane on it, which may act on it (a chart showing the instrument)",
            &json!({
                "session": session,
                "context": context,
                "channel": { "type": "string", "description": "The channel, by its id or name (list_channels); the focused pane's when left out" },
            }),
            &["context"],
        ),
        tool(
            "raise_intent",
            "Raises an FDC3 intent (ViewChart, ViewNews...) with a context: told to the one pane or app that handles it, or the target named; when several do, the person picks one. Its handler's result comes later: intent_result with the id it answers",
            &json!({
                "session": session,
                "intent": { "type": "string", "description": "The intent's name" },
                "context": context,
                "target_pane": { "type": "integer", "description": "The handler pane, when several take it" },
                "target_app": { "type": "string", "description": "The handler app (a service or script), when several take it" },
            }),
            &["intent", "context"],
        ),
        tool(
            "intent_result",
            "A raised intent as it stands: its handler, and its result once the handler gave one (kept ten minutes)",
            &json!({
                "session": session,
                "id": { "type": "string", "description": "The id raise_intent answered" },
            }),
            &["id"],
        ),
    ]
}

/// The tools for the instrumentation the store keeps: its `perf.*`
/// methods.
fn perf_tools(session: &Value) -> Vec<Value> {
    let since =
        json!({ "type": "string", "description": "How far back: 90s, 10m, 2h, 1d (default 10m)" });
    let of = json!({ "type": "string", "description": "Only this session's spans (the store keeps every session's)" });
    vec![
        tool(
            "perf_graph",
            "The architecture's graph as instrumented: each node (imux.draw, i3tui.render, i3tui.pane, imux.term.parse...) with its calls and time (total, p50, p95, max, in microseconds), each parent-to-child edge with its calls and time",
            &json!({ "session": session, "since": since, "of": of }),
            &[],
        ),
        tool(
            "perf_hot",
            "The slowest spans: each with its node, what it was about, its path from its root, its time and when",
            &json!({ "session": session, "since": since, "of": of, "limit": { "type": "integer", "description": "How many (default 50)" } }),
            &[],
        ),
        tool(
            "perf_compare",
            "Each node's median time over the last window against the same window ending `before` ago, the most changed first (p50_ratio > 1: slower now)",
            &json!({
                "session": session,
                "of": of,
                "window": { "type": "string", "description": "How long each window is (default 10m)" },
                "before": { "type": "string", "description": "How long ago the earlier window ends (default 1h)" },
            }),
            &[],
        ),
    ]
}

/// What instrumentation tool `name` answers: the store's `perf.*`
/// method, `of` passed as its `session`.
fn perf_call(dir: &Path, name: &str, args: &Value) -> Result<String, String> {
    let method = format!("perf.{}", name.trim_start_matches("perf_"));
    // Said by the name given here, not the store's.
    imux_kernel::params::text(args, "of")?;
    let mut params = args.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("session");
        if let Some(of) = params.remove("of") {
            params.insert("session".to_owned(), of);
        }
    }
    let answer = control(dir, args, Control::Call { method, params })?;
    Ok(serde_json::to_string_pretty(&answer).unwrap_or_default())
}

/// The tools for sub-agents: the agents extension's `agent.*` methods.
fn agent_tools(session: &Value) -> Vec<Value> {
    let agent =
        json!({ "type": "string", "description": "The agent's name (spawn_agent, list_agents)" });
    vec![
        tool(
            "spawn_agent",
            "Starts an AI agent CLI on a prompt, in a pane and a git worktree of its own",
            &json!({
                "session": session,
                "prompt": { "type": "string", "description": "What the agent is to do" },
                "cli": { "type": "string", "description": "claude (default), codex, aider, gemini" },
                "command": { "type": "array", "items": { "type": "string" }, "description": "Another agent program; {prompt} is replaced, and without it the program is not given the prompt" },
                "waiting": { "type": "array", "items": { "type": "string" }, "description": "With command: text on its last lines when it waits for an answer" },
                "args": { "type": "array", "items": { "type": "string" }, "description": "More arguments for the CLI (a model, --max-turns)" },
                "cwd": { "type": "string", "description": "The repository or folder it works in" },
                "node": { "type": "string", "description": "A fleet node to run it on, over ssh (fleet.toml); here when left out" },
                "name": { "type": "string", "description": "Its name; made up when left out" },
                "worktree": { "type": "boolean", "description": "A git worktree of its own (default true; none on a node, where true is refused)" },
            }),
            &["prompt"],
        ),
        tool(
            "list_agents",
            "The agents: state (working, waiting, needs-person, done, failed), pane, worktree, time running",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "read_agent",
            "What an agent's pane shows, with its scrollback",
            &json!({ "session": session, "agent": agent, "scrollback": { "type": "integer" } }),
            &["agent"],
        ),
        tool(
            "answer_agent",
            "Types an answer to an agent waiting for one (not one waiting for a person)",
            &json!({
                "session": session,
                "agent": agent,
                "text": { "type": "string", "description": "The answer" },
                "enter": { "type": "boolean", "description": "Press Return after it (default true)" },
            }),
            &["agent", "text"],
        ),
        tool(
            "stop_agent",
            "Interrupts an agent (Ctrl+C)",
            &json!({ "session": session, "agent": agent }),
            &["agent"],
        ),
        tool(
            "agent_result",
            "An agent's state, its last output, and the changes in its worktree (status, stat, diff)",
            &json!({ "session": session, "agent": agent }),
            &["agent"],
        ),
        tool(
            "remove_agent",
            "Closes an agent's pane; its worktree kept, or deleted when asked",
            &json!({
                "session": session,
                "agent": agent,
                "delete_worktree": { "type": "boolean" },
            }),
            &["agent"],
        ),
    ]
}

/// The tools of a session's panes.
fn pane_tools(session: &Value, pane: &Value, command: &Value) -> Vec<Value> {
    let needed_pane = json!({ "type": "integer", "description": "The pane's number" });
    vec![
        tool(
            "list_panes",
            "A session's panes: number, workspace, title, kind, which has the focus",
            &json!({ "session": session }),
            &[],
        ),
        tool(
            "read_pane",
            "What a pane shows, as text, with scrollback before it when asked",
            &json!({
                "session": session,
                "pane": pane,
                "scrollback": { "type": "integer", "description": "Lines from before the screen to include (default 0)" },
                "max_lines": { "type": "integer", "description": "The most lines answered, its last (default 400)" },
            }),
            &[],
        ),
        tool(
            "run_shell_command",
            "Runs a shell command line in a terminal pane (typed, Return pressed), waits until its shell says it ended, and answers with its output, exit code and time. Prefer it to type_text + wait_for + read_pane for commands that end",
            &json!({
                "session": session,
                "pane": pane,
                "command": { "type": "string", "description": "One line: join commands with && or ;" },
                "new_pane": { "type": "boolean", "description": "Run it in a new pane of its own (default false): the person's panes left as they are" },
                "cwd": { "type": "string", "description": "With new_pane: where it starts" },
                "timeout_ms": { "type": "integer", "description": "How long to wait at most (default 120000): a command still running then is answered as not done" },
                "max_lines": { "type": "integer", "description": "The most lines of output answered, its last (default 200)" },
            }),
            &["command"],
        ),
        tool(
            "type_text",
            "Types text into a pane's program, as if pasted key by key",
            &json!({
                "session": session,
                "pane": pane,
                "text": { "type": "string", "description": "What to type; \\n is Return" },
                "enter": { "type": "boolean", "description": "Press Return after it" },
            }),
            &["text"],
        ),
        tool(
            "press_keys",
            "Presses keys in a pane's program, in turn: Return, Tab, Escape, BackSpace, Up, Down, PageUp, F1, Ctrl+c, Ctrl+d, Alt+b",
            &json!({
                "session": session,
                "pane": pane,
                "keys": { "type": "array", "items": { "type": "string" } },
            }),
            &["keys"],
        ),
        tool(
            "wait_for",
            "Waits until a pane shows some text, or, with none given, until its output settles; then answers with what it shows. In a hooked shell the command lines typed are not searched, only output; in other programs a line typed is text like any other: wait for text it does not hold (echo DO\"\"NE), or use run_shell_command",
            &json!({
                "session": session,
                "pane": pane,
                "text": { "type": "string", "description": "What to wait for; when left out, waits for the screen to stop changing" },
                "timeout_ms": { "type": "integer", "description": "How long to wait at most (default 10000)" },
                "quiet_ms": { "type": "integer", "description": "How long the screen must stay the same, waiting without text (default 500)" },
                "scrollback": { "type": "integer", "description": "Lines of scrollback to search and show too (default 0)" },
                "fresh": { "type": "boolean", "description": "Only text that appears after the wait starts counts, not what the pane shows already (a \"Finished\" left from the last build); default false" },
            }),
            &[],
        ),
        tool(
            "open_pane",
            "Opens a terminal pane beside the focused one; answers with its number",
            &json!({
                "session": session,
                "command": command,
                "cwd": { "type": "string", "description": "Where it starts" },
            }),
            &[],
        ),
        tool(
            "focus_pane",
            "Puts the focus on a pane, showing its workspace",
            &json!({ "session": session, "pane": needed_pane }),
            &["pane"],
        ),
        tool(
            "close_pane",
            "Closes a pane, ending its program",
            &json!({ "session": session, "pane": needed_pane }),
            &["pane"],
        ),
        tool(
            "run_command",
            "Runs a line of imux's command line, as $mod+: does: split h, split v, layout tabbed, workspace 2, move left, fullscreen toggle, kill",
            &json!({
                "session": session,
                "line": { "type": "string", "description": "The line, as the API's command takes it" },
            }),
            &["line"],
        ),
    ]
}

/// `kill_session`: its layout's fate said by its caller, never assumed.
fn kill_tool() -> Value {
    tool(
        "kill_session",
        "Ends a session and every program in it; its saved layout kept for start_session to bring back, or forgotten, as `layout` says",
        &json!({
            "session": { "type": "string", "description": "The session's name" },
            "layout": { "type": "string", "enum": ["keep", "forget"], "description": "keep: its layout saved, start_session brings it back (imux kill --keep); forget: deleted (imux kill)" },
        }),
        &["session", "layout"],
    )
}

/// What tool `name` answers for `args`: its text, or why it failed.
fn call(dir: &Path, start: Starter<'_>, name: &str, args: &Value) -> Result<String, String> {
    let text = |key: &str| imux_kernel::params::text(args, key);
    match name {
        "list_sessions" => Ok(serde_json::to_string_pretty(&sessions(dir)).unwrap_or_default()),
        "start_session" => {
            // `session` as in every other tool; `name` as it was first.
            let name = match text("session")?.or(text("name")?) {
                Some(name) => Some(crate::session_name(&name)?.to_owned()),
                None => None,
            };
            let cwd = text("cwd")?.map(PathBuf::from);
            let command = imux_kernel::params::words(args, "command")?;
            let fresh = imux_kernel::params::flag(args, "fresh")?;
            let (name, note) = crate::started(dir, name, |name| {
                start(name, &command, cwd.as_deref(), fresh)
            })?;
            let started = format!(
                "session {name} started; the person can watch with `imux attach -t {name}`"
            );
            Ok(match note {
                Some(note) => format!("{started} · {note}"),
                None => started,
            })
        }
        "kill_session" => {
            // As `imux kill`: its words, and back once the session has
            // ended, so start_session after it starts it afresh.
            let session = text("session")?.ok_or("which session?")?;
            let session = crate::session_name(&session)?;
            let layout = match text("layout")?.as_deref() {
                Some("keep") => crate::server::KillLayout::Keep,
                Some("forget") => crate::server::KillLayout::Forget,
                _ => return Err("layout: keep or forget its saved layout?".into()),
            };
            // Ends every pane: not while another agent's command runs in one.
            shell::no_claim(&paths::socket(dir, session))?;
            crate::kill(dir, session, layout)?;
            Ok(format!(
                "session {session} ended, its layout {}",
                match layout {
                    crate::server::KillLayout::Keep => "kept",
                    crate::server::KillLayout::Forget => "forgotten",
                }
            ))
        }
        _ if name.ends_with("_agent") || name == "list_agents" || name == "agent_result" => {
            agent_call(dir, name, args)
        }
        "perf_graph" | "perf_hot" | "perf_compare" => perf_call(dir, name, args),
        "session_overview" => context::overview(dir, args),
        "list_methods" => context::list_methods(dir, args),
        "call_method" => context::call_method(dir, args),
        "list_services" => context::list_services(dir, args),
        "start_service" => start_service(dir, args),
        "stop_service" => context::switch_service(dir, args, false),
        "run_shell_command" => shell::run(dir, args),
        "mesh_status" => mesh::status(dir, args),
        "mesh_join" => mesh::join(dir, args),
        "mesh_leave" => mesh::leave(dir, args),
        "mesh_call" => mesh::call(dir, args),
        "mesh_run" => mesh::run(dir, args),
        "mesh_copy" => mesh::copy(dir, args),
        "mesh_transfers" => mesh::transfers(dir, args),
        "mesh_forward" => mesh::forward(dir, args),
        "mesh_proxy" => mesh::proxy(dir, args),
        "input_history" | "search_notes" | "read_note" | "save_note" | "chat_send"
        | "chat_read" | "chat_who" | "list_actions" | "trigger_action" | "list_channels"
        | "broadcast_context" | "raise_intent" | "intent_result" => {
            let method = match name {
                "list_channels" => "fdc3.channels",
                "broadcast_context" => "fdc3.broadcast",
                "raise_intent" => "fdc3.raise",
                "intent_result" => "fdc3.raised",
                "list_actions" => "action.list",
                "trigger_action" => "action.trigger",
                "chat_send" => "chat.send",
                "chat_read" => "chat.read",
                "chat_who" => "chat.who",
                "search_notes" => "note.list",
                "read_note" => "note.read",
                "save_note" => "note.save",
                _ => "input.history",
            };
            let mut params = args.clone();
            if let Some(params) = params.as_object_mut() {
                params.remove("session");
                if name == "chat_send" && !params.contains_key("name") {
                    params.insert("name".to_owned(), json!("agent"));
                }
            }
            let mut asked = Control::Call {
                method: method.to_owned(),
                params,
            };
            // An action's steps may type into any pane: as a command line.
            shell::may_write(&socket(dir, args)?, &mut asked)?;
            let answer = control(dir, args, asked)?;
            Ok(serde_json::to_string_pretty(&answer).unwrap_or_default())
        }
        _ => pane_call(dir, name, args),
    }
}

/// What agent tool `name` answers: the agents extension's method.
fn agent_call(dir: &Path, name: &str, args: &Value) -> Result<String, String> {
    let method = match name {
        "spawn_agent" => "agent.spawn",
        "list_agents" => "agent.list",
        "read_agent" => "agent.read",
        "answer_agent" => "agent.answer",
        "stop_agent" => "agent.stop",
        "agent_result" => "agent.result",
        "remove_agent" => "agent.remove",
        _ => return Err(format!("no tool {name}")),
    };
    let mut params = args.clone();
    if let Some(params) = params.as_object_mut() {
        params.remove("session");
    }
    let mut asked = Control::Call {
        method: method.to_owned(),
        params,
    };
    // An agent answered, stopped or removed: its pane typed into or
    // closed, refused while another agent's command runs, as by name.
    shell::may_write(&socket(dir, args)?, &mut asked)?;
    let answer = control(dir, args, asked)?;
    Ok(serde_json::to_string_pretty(&answer).unwrap_or_default())
}

/// What tool `name`, one of a session's panes', answers for `args`.
fn pane_call(dir: &Path, name: &str, args: &Value) -> Result<String, String> {
    let pane = || crate::host::pane_number(args.get("pane"));
    let shown = |value: Value| serde_json::to_string_pretty(&value).unwrap_or_default();
    match name {
        "list_panes" => Ok(shown(control(dir, args, Control::Panes)?)),
        // Read as the API reads its methods (one parser, one set of
        // messages): a wrongly typed argument refused, never ignored.
        "read_pane" => {
            let answer = control(dir, args, crate::host::control_of("pane.read", args)?)?;
            Ok(screen(&answer, most_lines(args)?))
        }
        "type_text" => {
            let mut asked = crate::host::control_of("pane.type", args)?;
            if imux_kernel::params::flag(args, "enter")?
                && let Control::Type { text, .. } = &mut asked
            {
                text.push('\n');
            }
            shell::may_write(&socket(dir, args)?, &mut asked)?;
            let answer = control(dir, args, asked)?;
            Ok(format!("typed into pane {}", answer["pane"]))
        }
        "press_keys" => {
            let mut asked = crate::host::control_of("pane.keys", args)?;
            shell::may_write(&socket(dir, args)?, &mut asked)?;
            let answer = control(dir, args, asked)?;
            Ok(format!("pressed in pane {}", answer["pane"]))
        }
        "wait_for" => wait(dir, args, pane()?),
        "open_pane" => {
            let answer = control(dir, args, crate::host::control_of("pane.open", args)?)?;
            Ok(format!("opened pane {}", answer["pane"]))
        }
        "focus_pane" | "close_pane" => {
            // Read as every other pane tool's call is: one parser, one set
            // of messages.
            let (method, done) = if name == "focus_pane" {
                ("pane.focus", "has the focus")
            } else {
                ("pane.close", "closed")
            };
            let mut asked = crate::host::control_of(method, args)?;
            let pane = match &asked {
                Control::Focus { pane } | Control::Close { pane } => *pane,
                _ => 0,
            };
            // Closing a pane another agent's command runs in: refused.
            shell::may_write(&socket(dir, args)?, &mut asked)?;
            control(dir, args, asked)?;
            Ok(format!("pane {pane} {done}"))
        }
        "run_command" => {
            // `line` as the API names it; `command` as it was first.
            let mut asked = args.clone();
            if asked.get("line").is_none()
                && let Some(command) = args.get("command").cloned()
            {
                asked["line"] = command;
            }
            let mut asked = crate::host::control_of("command.run", &asked)?;
            shell::may_write(&socket(dir, args)?, &mut asked)?;
            let answer = control(dir, args, asked)?;
            Ok(answer["said"]
                .as_str()
                .map_or_else(|| "done".to_owned(), str::to_owned))
        }
        _ => Err(format!("no tool {name}")),
    }
}

fn saturate(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The text of a [`Control::Read`] answer, headed by its pane, cut to
/// its last `most` lines.
fn screen(answer: &Value, most: usize) -> String {
    format!(
        "pane {}:\n{}",
        answer["pane"],
        shape::lines(answer["text"].as_str().unwrap_or(""), most)
    )
}

/// The most lines a read answers: `max_lines`, else 400.
fn most_lines(args: &Value) -> Result<usize, String> {
    Ok(imux_kernel::params::count(args, "max_lines")?.map_or(400, saturate))
}

/// The running sessions, as an agent reads them.
fn sessions(dir: &Path) -> Vec<Value> {
    paths::sessions(dir)
        .into_iter()
        .filter_map(|name| {
            let info = client::info(&paths::socket(dir, &name)).ok()?;
            Some(json!({
                "name": info.name,
                "panes": info.panes,
                "clients": info.clients,
                "size": info.size,
            }))
        })
        .collect()
}
/// The socket of the session `args` names, or of the only one running.
fn socket(dir: &Path, args: &Value) -> Result<PathBuf, String> {
    if let Some(name) = imux_kernel::params::text(args, "session")? {
        return Ok(paths::socket(dir, crate::session_name(&name)?));
    }
    // One too busy to say what it is runs all the same: never left out,
    // or another would be taken for the only one.
    let live: Vec<String> = paths::sessions(dir)
        .into_iter()
        .filter(|name| crate::transport::answers(&paths::socket(dir, name)))
        .collect();
    match live.as_slice() {
        [only] => Ok(paths::socket(dir, only)),
        [] => Err("no session is running: start_session starts one".to_owned()),
        many => Err(format!("which session? {} are running", many.join(", "))),
    }
}

/// Asks the session `args` names to do `control`, waited for as long as
/// it may take ([`client::wait_for`]: a call, which the session may route
/// to a service that answers late, as long as the session waits on it and
/// a little more). A call is waited for where a cancel is seen
/// ([`cancellable`]): a client that cancels it has its slot back at once,
/// not when the service answers.
fn control(dir: &Path, args: &Value, control: Control) -> Result<Value, String> {
    let socket = socket(dir, args)?;
    if !matches!(control, Control::Call { .. }) {
        return client::control(&socket, control);
    }
    cancellable(move || client::control(&socket, control))?
}

/// The most waits given up on (their requests cancelled) still blocked
/// on threads of their own; past it, one more is waited on in place.
const MOST_ABANDONED: usize = 64;

/// The waits given up on still blocked.
static ABANDONED: AtomicUsize = AtomicUsize::new(0);

/// `work`'s result, done on a thread of its own and waited for in steps
/// of [`POLL`], so a cancel of the request this thread answers is seen
/// between them: then [`CANCELLED`], the work left to end by itself (it
/// is bounded: a socket's wait). With no thread to be had, or too many
/// left blocked already ([`MOST_ABANDONED`]), it is done in place.
fn cancellable<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    if ABANDONED.load(Ordering::Acquire) >= MOST_ABANDONED {
        return Ok(work());
    }
    let (send, done) = std::sync::mpsc::sync_channel(1);
    // Given back if no thread is to be had.
    let kept = Arc::new(std::sync::Mutex::new(Some(work)));
    let given = Arc::clone(&kept);
    let gone = Arc::new(AtomicBool::new(false));
    let left = Arc::clone(&gone);
    let spawned = std::thread::Builder::new()
        .name("imux-mcp-wait".to_owned())
        .spawn(move || {
            let work = given
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(work) = work {
                let _ = send.send(work());
            }
            // Given up on first: its count is this thread's to take back.
            if left.swap(true, Ordering::AcqRel) {
                ABANDONED.fetch_sub(1, Ordering::AcqRel);
            }
        });
    if spawned.is_err() {
        let work = kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        return work
            .map(|work| work())
            .ok_or_else(|| "no answer".to_owned());
    }
    loop {
        match done.recv_timeout(POLL) {
            Ok(result) => return Ok(result),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("the session gave no answer".to_owned());
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancelled() {
            // Counted before it is said left, so the thread's count down
            // never comes first; the thread ended already: taken back.
            ABANDONED.fetch_add(1, Ordering::AcqRel);
            if gone.swap(true, Ordering::AcqRel) {
                ABANDONED.fetch_sub(1, Ordering::AcqRel);
            }
            return Err(CANCELLED.to_owned());
        }
    }
}

/// The longest `start_service` waits for a service to provide its
/// methods.
const READY_WAIT: Duration = Duration::from_secs(5);

/// `start_service {name}`: started, then waited for (at most
/// [`READY_WAIT`]) until it provides its methods, so a call made right
/// after finds them; said whether it is ready, and its state.
fn start_service(dir: &Path, args: &Value) -> Result<String, String> {
    let said = context::switch_service(dir, args, true)?;
    let mut answer: Value = serde_json::from_str(&said).unwrap_or_else(|_| json!({ "said": said }));
    let name = imux_kernel::params::text(args, "name")?.unwrap_or_default();
    let socket = socket(dir, args)?;
    let since = Instant::now();
    loop {
        let Ok(report) = client::control(&socket, Control::Services) else {
            return Ok(answer.to_string());
        };
        let named = |list: &str| {
            report[list]
                .as_array()
                .and_then(|all| all.iter().find(|about| about["name"] == name.as_str()))
                .cloned()
        };
        // A plugin's service, not an extension: started where it runs,
        // nothing to wait for.
        let Some(extension) = named("extensions") else {
            return Ok(answer.to_string());
        };
        let methods =
            named("services").map_or(0, |about| about["methods"].as_array().map_or(0, Vec::len));
        let state = extension["state"].as_str().unwrap_or("").to_owned();
        let ready = methods > 0;
        let given_up = matches!(state.as_str(), "failing" | "stopped");
        if ready || given_up || since.elapsed() >= READY_WAIT {
            answer["state"] = json!(state);
            answer["ready"] = json!(ready);
            answer["methods"] = json!(methods);
            if !ready {
                answer["note"] = json!(format!(
                    "{name} provides no methods yet ({state}): list_services says when it does"
                ));
            }
            return Ok(answer.to_string());
        }
        if cancelled() {
            return Err(CANCELLED.to_owned());
        }
        std::thread::sleep(POLL);
    }
}

/// What `wait_for` looking for text in a terminal's rows has seen: on
/// its main screen, rows are counted from the first ever written, so
/// text is found where it is, not only counted. Rows of a command's
/// prompt and line (from its shell's marks) are left out: what an agent
/// typed is not what it waits for. The prompt shown counts only once it
/// is seen twice still a prompt: a line typed and entered there becomes
/// a command's line a moment later.
#[derive(Default)]
struct Rows {
    /// Fresh: the row the cursor was on as the wait began; only from it
    /// on is text new.
    from: Option<u64>,
    /// Fresh: the screen's top row as it began, and how many times the
    /// text was from there up to the cursor's row, outside the prompt
    /// shown and in it. None once looked in from there.
    above: Option<(u64, (usize, usize))>,
    /// The numbering the rows were counted in the last look.
    numbering: Value,
    /// The last time it had been erased the last look.
    erased: u64,
    /// Fresh: how many times the text was there already, outside the
    /// prompt shown and in it.
    before: Option<(usize, usize)>,
    /// The last look at the prompt shown: the shell's marks then, and
    /// how many times the text was in it.
    prompt: Option<(u64, usize)>,
}

impl Rows {
    /// Whether the wait is done, looking at pane `pane`'s rows; none when
    /// it shows no rows to count (not a terminal, the alternate screen).
    /// Fresh, the first look sets where new text begins whichever screen
    /// shows: the rows are the main screen's, its cursor's row where the
    /// wait began (text written as the alternate screen ends is new).
    fn look(
        &mut self,
        socket: &Path,
        pane: u32,
        wanted: &str,
        scrollback: usize,
        fresh: bool,
    ) -> Result<Option<bool>, String> {
        let panes = client::control(socket, Control::Panes)?;
        let Some(status) = panes.as_array().and_then(|panes| {
            panes
                .iter()
                .find(|row| row["pane"] == pane)
                .map(|row| row["status"].clone())
        }) else {
            return Ok(None);
        };
        let shell = &status["shell"];
        let (Some(cursor), Some(top)) = (shell["cursor_row"].as_u64(), shell["top_row"].as_u64())
        else {
            return Ok(None);
        };
        let alternate = shell["alternate"] == true;
        if alternate && !(fresh && self.from.is_none()) {
            return Ok(None);
        }
        let began = self.from.is_none();
        let first = if fresh {
            self.new_from(shell, cursor, top)
        } else {
            let kept = status["scrollback"].as_u64().unwrap_or(0);
            top.saturating_sub(kept.min(u64::try_from(scrollback).unwrap_or(u64::MAX)))
        };
        let pair = |rows: &Value| Some((rows[0].as_u64()?, rows[1].as_u64()?));
        let mut lines: Vec<(u64, u64)> = shell["recent"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|ended| pair(&ended["line_rows"]))
            .chain(pair(&shell["line_rows"]))
            // Lines typed long ago, still shown: far more than `recent`.
            .chain(
                shell["typed_rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(pair),
            )
            .collect();
        lines.sort_unstable();
        let (counted, prompt) = segments(first, &lines, shell["prompt_row"].as_u64());
        let count = |(from, to): (u64, u64)| -> Result<usize, String> {
            let read = client::control(
                socket,
                Control::ReadRows {
                    pane: Some(pane),
                    from,
                    to,
                    last_cols: None,
                },
            )?;
            Ok(times(read["text"].as_str().unwrap_or(""), wanted))
        };
        let all = |(counted, prompt): (Vec<Span>, Option<Span>)| -> Result<_, String> {
            let mut out = 0;
            for segment in counted {
                out += count(segment)?;
            }
            Ok((out, prompt.map(count).transpose()?.unwrap_or(0)))
        };
        let (out, shown) = all((counted, prompt))?;
        // Drawn above the cursor, which was back by the time it was seen.
        if fresh
            && !began
            && !alternate
            && let Some((from, (was_out, was_shown))) = self.above
        {
            let (whole, prompt) = all(segments(from, &lines, shell["prompt_row"].as_u64()))?;
            let (now, now_shown) = (whole.saturating_sub(out), prompt.saturating_sub(shown));
            if now > was_out {
                return Ok(Some(true));
            }
            self.above = Some((from, (now, was_shown.min(now_shown))));
        }
        if fresh && began && top < first {
            let (whole, prompt) = all(segments(top, &lines, shell["prompt_row"].as_u64()))?;
            let there = (whole.saturating_sub(out), prompt.saturating_sub(shown));
            self.above = Some((top, there));
        }
        if alternate {
            // Begun on the alternate screen: what the main screen's rows
            // hold from its cursor on now is not new.
            self.before = Some((out, shown));
            return Ok(None);
        }
        let marks = shell["marks"].as_u64().unwrap_or(0);
        Ok(Some(self.seen(out, shown, marks, fresh)))
    }

    /// Fresh: the row to look from, the cursor on row `cursor` and the
    /// screen's top row `top`, `shell` what the pane says of its screen.
    fn new_from(&mut self, shell: &Value, cursor: u64, top: u64) -> u64 {
        let numbering = &shell["numbering"];
        let erased = shell["erased"].as_array().map_or(&[][..], Vec::as_slice);
        let began = self.from.is_none();
        let from = self.from.get_or_insert(cursor);
        // A session of an older imux says no numbering: a cursor above is
        // all there is to go by.
        let anew =
            !began && (self.numbering != *numbering || (numbering.is_null() && cursor < *from));
        // The highest row erased from since the last look.
        let since = |one: &&Value| one[0].as_u64().is_some_and(|which| which > self.erased);
        let highest = erased.iter().find(since).filter(|_| !began);
        let again = highest.is_some();
        let row = highest
            .and_then(|one| one[1].as_u64())
            .filter(|row| *row <= *from);
        if anew {
            // The scrollback cleared: from the top.
            *from = top;
        } else if let Some(row) = row {
            // Erased from there on: all that is there now is new.
            *from = row;
        } else if cursor < *from
            && let Some((top, (out, shown))) = self.above.take()
        {
            // A program drawing over what it wrote: new text may be on any
            // of the screen's rows, what was there not counted as new.
            *from = top;
            if let Some(before) = &mut self.before {
                *before = (before.0 + out, before.1 + shown);
            }
        }
        if anew || row.is_some() {
            self.above = None;
        }
        if again
            && (anew || row.is_some())
            && let Some(before) = &mut self.before
        {
            before.0 = 0;
        }
        self.numbering = numbering.clone();
        self.erased = erased.last().and_then(|one| one[0].as_u64()).unwrap_or(0);
        *from
    }

    /// Whether text is found: `out` times outside the prompt shown,
    /// `shown` times in it, as the shell had written `marks` marks.
    fn seen(&mut self, out: usize, shown: usize, marks: u64, fresh: bool) -> bool {
        // In the prompt, only when it was there the last look too, with
        // no mark since (no command started from it).
        let still = self.prompt == Some((marks, shown));
        self.prompt = Some((marks, shown));
        if !fresh {
            return out > 0 || (shown > 0 && still);
        }
        let (was_out, was_shown) = *self.before.get_or_insert((out, shown));
        // A prompt shown on the row of a line not ended takes that line
        // with it: what it held was there.
        let taken = was_out.saturating_sub(out);
        let was_shown = was_shown + taken.min(shown.saturating_sub(was_shown));
        self.before = Some((was_out.min(out), was_shown.min(shown)));
        out > was_out || (shown > was_shown && still)
    }
}

/// How many times `wanted` is in `text`, a screen's, whose lines are read
/// without the blanks at their ends: a prompt waited for with the space
/// after it (`Password: `) is found at a line's end without it.
fn times(text: &str, wanted: &str) -> usize {
    let lines: Vec<&str> = wanted.split('\n').collect();
    let (last, above) = lines.split_last().unwrap_or((&wanted, &[]));
    let mut asked: String = above
        .iter()
        .flat_map(|line| [line.trim_end(), "\n"])
        .collect();
    asked.push_str(last);
    let ended = asked.trim_end_matches([' ', '\t']);
    let mut count = text.matches(asked.as_str()).count();
    if ended.len() < asked.len() && !ended.is_empty() && !ended.ends_with('\n') {
        count += text
            .match_indices(ended)
            .map(|(at, _)| &text[at + ended.len()..])
            .filter(|rest| rest.is_empty() || rest.starts_with('\n'))
            .count();
    }
    count
}

/// Rows of a pane, from up to (not with).
type Span = (u64, u64);

/// The rows from `first` on to look in: those outside `lines` (sorted
/// ranges, from up to not with) and above `prompt` (the row the prompt
/// shown begins on), and the prompt's own (to the end).
fn segments(first: u64, lines: &[Span], prompt: Option<u64>) -> (Vec<Span>, Option<Span>) {
    let end = prompt.map_or(u64::MAX, |prompt| prompt.max(first));
    let mut counted = Vec::new();
    let mut at = first;
    for &(from, to) in lines {
        if to <= at || from >= end {
            continue;
        }
        if from > at {
            counted.push((at, from));
        }
        at = at.max(to);
    }
    if at < end {
        counted.push((at, end));
    }
    (counted, prompt.map(|_| (end.max(at), u64::MAX)))
}

/// A session waited on: where its socket was, and its server's process,
/// which finds it again after a rename and is never another's that took
/// its name.
#[derive(Clone)]
struct At {
    first: PathBuf,
    /// 0 where it does not say (an older build).
    server: u32,
}

impl At {
    fn of(socket: &Path) -> Self {
        Self {
            first: socket.to_owned(),
            server: client::info(socket).map_or(0, |info| info.pid),
        }
    }

    /// What `ask`, which only reads, says of its socket: asked again
    /// when a rename came between.
    fn ask<T>(&self, ask: impl Fn(&Path) -> Result<T, String>) -> Result<T, String> {
        let socket = self.now();
        ask(&socket).or_else(|why| {
            let now = self.now();
            if now == socket { Err(why) } else { ask(&now) }
        })
    }

    /// Its socket now: where it was, when it is nowhere.
    fn now(&self) -> PathBuf {
        let is_it =
            |socket: &PathBuf| client::info(socket).is_ok_and(|info| info.pid == self.server);
        if self.server == 0 || is_it(&self.first) {
            return self.first.clone();
        }
        self.first
            .parent()
            .and_then(|dir| {
                let names = paths::sessions(dir).into_iter();
                names.map(|name| paths::socket(dir, &name)).find(is_it)
            })
            .unwrap_or_else(|| self.first.clone())
    }
}

/// Waits as `wait_for` asks, reading pane `pane`.
fn wait(dir: &Path, args: &Value, mut pane: Option<u32>) -> Result<String, String> {
    use imux_kernel::params;
    let ms = |key: &str, default: u64| {
        params::count(args, key).map(|ms| Duration::from_millis(ms.unwrap_or(default)))
    };
    let timeout = ms("timeout_ms", 10_000)?.min(LONGEST);
    let quiet = ms("quiet_ms", 500)?;
    let scrollback = params::count(args, "scrollback")?.map_or(0, saturate);
    let wanted = params::text(args, "text")?;
    let wanted = wanted.as_deref();
    if wanted == Some("") {
        return Err(
            "\"text\" to wait for is empty: leave it out to wait for a quiet screen".to_owned(),
        );
    }
    let fresh = params::flag(args, "fresh")?;
    let at = At::of(&socket(dir, args)?);
    let since = Instant::now();
    let mut last = String::new();
    let mut same_since = Instant::now();
    // Fresh, on a screen not counted in rows: how many times the text
    // was there already; lowered as old ones scroll away, so only one
    // more than that is new. None there while the screen is counted in
    // rows (the main screen): an alternate screen shown after it is all
    // new.
    let mut seen: Option<usize> = None;
    // On a terminal's main screen, its rows looked at instead.
    let mut rows = Rows::default();
    loop {
        let answer =
            at.ask(|socket| client::control(socket, Control::Read { pane, scrollback }))?;
        // No pane named: the one focused as the wait began, read to its
        // end wherever the focus goes.
        if pane.is_none() {
            pane = answer["pane"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok());
        }
        let text = answer["text"].as_str().unwrap_or("").to_owned();
        let looked = match (wanted, pane) {
            (Some(wanted), Some(pane)) => rows.look(&at.now(), pane, wanted, scrollback, fresh)?,
            _ => None,
        };
        let count = wanted.map_or(0, |wanted| times(&text, wanted));
        if looked.is_some() {
            seen = Some(0);
        }
        let done = if let Some(done) = looked {
            done
        } else if wanted.is_some() {
            if fresh {
                let before = *seen.get_or_insert(count);
                seen = Some(before.min(count));
                count > before
            } else {
                count > 0
            }
        } else {
            if text != last {
                same_since = Instant::now();
            }
            same_since.elapsed() >= quiet
        };
        if done {
            return Ok(screen(&answer, most_lines(args)?));
        }
        if since.elapsed() >= timeout {
            let what = wanted.map_or_else(
                || "the output to settle".to_owned(),
                |wanted| format!("{wanted:?}"),
            );
            return Err(format!(
                "waited {}ms for {what}; {}",
                timeout.as_millis(),
                screen(&answer, most_lines(args)?)
            ));
        }
        last = text;
        if cancelled() {
            return Err(CANCELLED.to_owned());
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(clippy::unnecessary_wraps, reason = "a Starter's signature")]
    fn nothing(_: &str, _: &[String], _: Option<&Path>, _: bool) -> Result<Option<String>, String> {
        Ok(None)
    }

    #[test]
    fn a_prompt_waited_for_with_its_space_is_found_at_a_line_s_end() {
        let screen = "$ login\nPassword:\n";
        assert_eq!(times(screen, "Password: "), 1);
        assert_eq!(times(screen, "login \nPassword: "), 1);
        assert_eq!(times("Password:x", "Password: "), 0);
        assert_eq!(times(">>> a\n>>>", ">>> "), 2);
    }

    /// A program moving its cursor up numbers no row anew: what was on
    /// the screen before is not new, what it writes there is.
    #[test]
    fn a_fresh_wait_looks_above_once_the_cursor_is_there() {
        let mut rows = Rows::default();
        let told =
            |numbering: u64, erased: Value| json!({"numbering": numbering, "erased": erased});
        let (one, two) = (told(1, json!([])), told(2, json!([])));
        assert_eq!(rows.new_from(&one, 9, 2), 9);
        rows.above = Some((2, (1, 0)));
        assert!(!rows.seen(0, 0, 4, true));
        assert_eq!(rows.new_from(&one, 7, 2), 2);
        assert!(!rows.seen(1, 0, 4, true), "there before");
        assert!(rows.seen(2, 0, 4, true));
        assert_eq!(rows.new_from(&two, 1, 0), 0, "counted anew");

        // Cleared in place, the same text written again: new.
        let mut rows = Rows::default();
        assert_eq!(rows.new_from(&one, 9, 2), 9);
        rows.above = Some((2, (1, 0)));
        assert!(!rows.seen(0, 0, 4, true));
        assert_eq!(rows.new_from(&told(1, json!([[1, 2], [2, 4]])), 5, 2), 2);
        assert!(rows.seen(1, 0, 4, true));

        // An older imux's session: from the top once the cursor is above.
        let mut rows = Rows::default();
        assert_eq!(rows.new_from(&json!({}), 9, 2), 9);
        assert_eq!(rows.new_from(&json!({}), 1, 0), 0);
    }

    /// The rows looked in: around the commands' lines, the prompt shown
    /// on its own.
    #[test]
    fn a_wait_leaves_out_the_lines_typed() {
        assert_eq!(segments(0, &[], None), (vec![(0, u64::MAX)], None));
        // Lines 3..5 and 8..9 typed; the prompt from row 12.
        assert_eq!(
            segments(0, &[(3, 5), (8, 9)], Some(12)),
            (vec![(0, 3), (5, 8), (9, 12)], Some((12, u64::MAX)))
        );
        // A fresh wait from row 6: the line before it not looked at.
        assert_eq!(
            segments(6, &[(3, 5), (8, 9)], None),
            (vec![(6, 8), (9, u64::MAX)], None)
        );
        // The prompt above where a fresh wait began: from its start.
        assert_eq!(segments(6, &[], Some(4)), (vec![], Some((6, u64::MAX))));
    }

    /// Text in a command line typed is never found; in the prompt shown,
    /// only when it is still a prompt the next look.
    #[test]
    fn text_typed_at_the_prompt_is_found_only_if_it_stays_a_prompt() {
        let mut rows = Rows::default();
        // Typed and entered: seen once in the prompt, then its line.
        assert!(!rows.seen(0, 1, 4, false));
        assert!(!rows.seen(0, 0, 5, false));
        assert!(rows.seen(1, 0, 6, false), "its output");
        // A prompt waited for: found the second look.
        let mut rows = Rows::default();
        assert!(!rows.seen(0, 1, 4, false));
        assert!(rows.seen(0, 1, 4, false));
    }

    /// Fresh: an old match scrolling away as a new one comes is new text
    /// found (rows from where the wait began: the old is not among them).
    #[test]
    fn fresh_text_is_found_however_much_scrolls_away() {
        let mut rows = Rows::default();
        assert!(!rows.seen(0, 0, 9, true));
        assert!(!rows.seen(0, 0, 9, true));
        assert!(rows.seen(1, 0, 10, true));
        // What was in the rows already is not new.
        let mut rows = Rows::default();
        assert!(!rows.seen(1, 1, 9, true));
        assert!(!rows.seen(1, 1, 9, true));
        assert!(rows.seen(2, 1, 9, true));
        // Its command over, the prompt is on the row of a line it left
        // unended: that line's text is no news there, more of it is.
        let mut rows = Rows::default();
        assert!(!rows.seen(1, 0, 9, true));
        for _ in 0..3 {
            assert!(!rows.seen(0, 1, 11, true));
        }
        assert!(!rows.seen(0, 2, 12, true));
        assert!(rows.seen(0, 2, 12, true));
    }

    #[test]
    fn start_session_says_what_the_start_said() {
        #[expect(clippy::unnecessary_wraps, reason = "a Starter's signature")]
        fn noted(
            _: &str,
            _: &[String],
            _: Option<&Path>,
            _: bool,
        ) -> Result<Option<String>, String> {
            Ok(Some("its saved layout is left as it is".to_owned()))
        }
        let said = call(
            Path::new("/nonexistent"),
            &noted,
            "start_session",
            &json!({"name": "x"}),
        );
        assert!(
            said.as_deref()
                .is_ok_and(|said| said.contains("left as it is")),
            "{said:?}"
        );
    }

    #[test]
    fn it_introduces_itself_and_its_tools() {
        let dir = Path::new("/nonexistent");
        let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}}});
        let Some(answer) = answer(dir, &nothing, &hello) else {
            panic!("initialize is answered");
        };
        assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answer["result"]["serverInfo"]["name"], "imux");

        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert!(super::answer(dir, &nothing, &note).is_none());

        let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        let Some(answer) = super::answer(dir, &nothing, &list) else {
            panic!("tools/list is answered");
        };
        let names: Vec<&str> = answer["result"]["tools"]
            .as_array()
            .map(|tools| tools.iter().filter_map(|t| t["name"].as_str()).collect())
            .unwrap_or_default();
        for name in [
            "list_sessions",
            "read_pane",
            "type_text",
            "wait_for",
            "run_command",
            "list_actions",
            "trigger_action",
        ] {
            assert!(names.contains(&name), "{name} is listed");
        }
    }

    #[test]
    fn failures_are_said_as_tool_errors() {
        let dir = Path::new("/nonexistent");
        let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "read_pane", "arguments": {}}});
        let Some(answer) = answer(dir, &nothing, &call) else {
            panic!("tools/call is answered");
        };
        assert_eq!(answer["result"]["isError"], true);
        let unknown = json!({"jsonrpc": "2.0", "id": 4, "method": "nope"});
        let Some(answer) = super::answer(dir, &nothing, &unknown) else {
            panic!("an unknown method is answered");
        };
        assert_eq!(answer["error"]["code"], -32601);
    }

    #[test]
    fn a_wrongly_typed_argument_is_refused_as_the_api_refuses_it() {
        let dir = Path::new("/nonexistent");
        let said = |name: &str, args: Value| {
            super::call(dir, &nothing, name, &args)
                .err()
                .unwrap_or_default()
        };
        assert!(said("read_pane", json!({"scrollback": "10"})).contains("scrollback"));
        assert!(said("type_text", json!({"text": "x", "enter": "yes"})).contains("enter"));
        assert!(said("press_keys", json!({"keys": ["Return", 5]})).contains("keys"));
        assert!(said("kill_session", json!({"session": "a/b"})).contains("letters, digits"));
        assert!(said("open_pane", json!({"command": "top -b"})).contains("\"command\" is"));
        assert!(said("open_pane", json!({"cwd": 5})).contains("\"cwd\" is"));
        assert!(said("start_session", json!({"command": "sleep 100"})).contains("\"command\" is"));
        assert!(said("wait_for", json!({"text": 5})).contains("\"text\" is"));
        assert!(said("wait_for", json!({"timeout_ms": "1"})).contains("\"timeout_ms\" is"));
        assert!(said("list_panes", json!({"session": 5})).contains("\"session\" is"));
    }

    /// Serves `lines` with `most` slow requests at once, each tool call
    /// waiting `ms` milliseconds, or until cancelled; the lines answered,
    /// in the order said.
    fn served(lines: &[Value], most: usize, ms: u64) -> Vec<Value> {
        let answering = |message: &Value| -> Option<Value> {
            if message["method"] == "tools/call" {
                let since = Instant::now();
                while since.elapsed() < Duration::from_millis(ms) {
                    if cancelled() {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let id = message.get("id")?;
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} }))
        };
        let text: String = lines.iter().map(|line| line.to_string() + "\n").collect();
        let out = std::sync::Mutex::new(Vec::new());
        let served = serve_on(&mut text.as_bytes(), &out, &answering, most);
        assert!(served.is_ok(), "{served:?}");
        let out = out.into_inner().unwrap_or_default();
        String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn tool_call(id: u64) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "wait_for", "arguments": {}}})
    }

    fn cancel(id: u64) -> Value {
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": id}})
    }

    #[test]
    fn a_cancel_sent_as_a_request_is_answered() {
        let mut asked = cancel(7);
        asked["id"] = json!(8);
        let answers = served(&[asked, cancel(9)], 2, 0);
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(answers[0]["id"], 8);
    }

    #[test]
    fn calls_past_the_most_in_flight_are_answered_busy() {
        let mut lines: Vec<Value> = (1..=5).map(tool_call).collect();
        lines.push(json!({"jsonrpc": "2.0", "id": 99, "method": "ping"}));
        let answers = served(&lines, 2, 400);
        assert_eq!(answers.len(), 6, "{answers:?}");
        let busy = answers
            .iter()
            .filter(|answer| answer["error"]["code"] == BUSY)
            .count();
        let done = answers
            .iter()
            .filter(|answer| answer.get("result").is_some() && answer["id"] != 99)
            .count();
        assert_eq!((busy, done), (3, 2), "{answers:?}");
        // The ping is not kept waiting behind the calls.
        let ping = answers.iter().position(|answer| answer["id"] == 99);
        assert!(ping.is_some_and(|at| at < 5), "{answers:?}");
    }

    #[test]
    fn an_id_in_flight_is_not_taken_twice_nor_its_cancel_lost() {
        // Two calls with id 7, then 7 cancelled: the first is cancelled
        // (not answered), the second refused.
        let answers = served(&[tool_call(7), tool_call(7), cancel(7)], 8, 3_000);
        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(answers[0]["id"], 7);
        assert_eq!(answers[0]["error"]["code"], -32600);
    }

    #[test]
    fn a_batched_call_waits_on_a_thread_and_may_be_cancelled() {
        let batch = json!([tool_call(1), {"jsonrpc": "2.0", "id": 2, "method": "ping"}]);
        let ping = json!({"jsonrpc": "2.0", "id": 3, "method": "ping"});
        let started = Instant::now();
        let answers = served(&[batch, ping, cancel(1)], 8, 3_000);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the cancel stopped it"
        );
        assert_eq!(answers.len(), 2, "{answers:?}");
        // The ping after the batch is answered first; the batch without
        // its cancelled call.
        assert_eq!(answers[0]["id"], 3);
        assert_eq!(
            answers[1],
            json!([{"jsonrpc": "2.0", "id": 2, "result": {}}])
        );
    }

    /// A batch's cancel is done as a lone one is: the call in flight it
    /// names stopped and not answered, one of its own batch never begun.
    #[test]
    fn a_cancel_in_a_batch_is_done() {
        let started = Instant::now();
        let ping = json!({"jsonrpc": "2.0", "id": 3, "method": "ping"});
        let answers = served(&[tool_call(1), json!([cancel(1), ping])], 8, 3_000);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the cancel stopped it"
        );
        assert_eq!(
            answers,
            vec![json!([{"jsonrpc": "2.0", "id": 3, "result": {}}])]
        );
        // A call cancelled later in its own batch: never answered.
        let answers = served(&[json!([tool_call(4), cancel(4)])], 8, 3_000);
        assert!(answers.is_empty(), "{answers:?}");
    }

    /// No such tool, or arguments that are no object: the protocol's
    /// error (-32602), not a tool's.
    #[test]
    fn a_call_the_protocol_gets_wrong_is_a_protocol_error() {
        let dir = Path::new("/nonexistent");
        let asked = |params: Value| {
            let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": params});
            answer(dir, &nothing, &call).unwrap_or_default()
        };
        assert_eq!(asked(json!({"name": "nope"}))["error"]["code"], -32602);
        assert_eq!(asked(json!({}))["error"]["code"], -32602);
        for args in [json!([]), json!("x"), json!(5), Value::Null] {
            let said = asked(json!({"name": "list_panes", "arguments": args}));
            assert_eq!(said["error"]["code"], -32602, "{said}");
        }
        // Left out: none given.
        let said = asked(json!({"name": "read_pane"}));
        assert_eq!(said["result"]["isError"], true, "{said}");
    }

    /// Lines read one after another, each after its pause.
    #[cfg(unix)]
    struct Paced(std::collections::VecDeque<(Duration, Vec<u8>)>);

    #[cfg(unix)]
    impl io::Read for Paced {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some((pause, mut line)) = self.0.pop_front() else {
                return Ok(0);
            };
            std::thread::sleep(pause);
            let n = line.len().min(buf.len());
            buf[..n].copy_from_slice(&line[..n]);
            if n < line.len() {
                self.0.push_front((Duration::ZERO, line.split_off(n)));
            }
            Ok(n)
        }
    }

    /// A call to a method that never answers, cancelled, gives its slot
    /// back at once: the next call is taken, not answered busy.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_call_gives_its_slot_back() {
        let dir = std::env::temp_dir().join(format!("imux-mcp-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let socket = paths::socket(&dir, "s");
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket);
        assert!(listener.is_ok(), "{listener:?}");
        let Ok(listener) = listener else { return };
        // A session that takes the call and never answers (for a while).
        std::thread::spawn(move || {
            if let Ok((held, _)) = listener.accept() {
                std::thread::sleep(Duration::from_secs(5));
                drop(held);
            }
        });
        let answering = |message: &Value| -> Option<Value> {
            if message["params"]["name"] == "call_method" {
                let asked = Control::Call {
                    method: "never".to_owned(),
                    params: json!({}),
                };
                if let Err(why) = control(&dir, &json!({"session": "s"}), asked)
                    && why == CANCELLED
                {
                    return None;
                }
            }
            Some(json!({ "jsonrpc": "2.0", "id": message.get("id")?, "result": {} }))
        };
        let blocking = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "call_method", "arguments": {}}});
        let lines = [
            (Duration::ZERO, blocking),
            (Duration::from_millis(300), cancel(1)),
            (Duration::from_millis(500), tool_call(2)),
        ];
        let paced = Paced(
            lines
                .into_iter()
                .map(|(pause, line)| (pause, (line.to_string() + "\n").into_bytes()))
                .collect(),
        );
        let out = std::sync::Mutex::new(Vec::new());
        let started = Instant::now();
        let served = serve_on(&mut io::BufReader::new(paced), &out, &answering, 1);
        assert!(served.is_ok(), "{served:?}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "not held by the call"
        );
        let out = out.into_inner().unwrap_or_default();
        let answers: Vec<Value> = String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert_eq!(
            answers,
            vec![json!({"jsonrpc": "2.0", "id": 2, "result": {}})]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
