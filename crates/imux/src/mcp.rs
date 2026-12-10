//! `imux mcp`: a Model Context Protocol server on stdin and stdout, for an
//! AI agent to drive imux as a person would. It starts and ends sessions,
//! lists their panes, reads what a pane shows, types and presses keys in
//! it, opens and closes panes, runs ctm's command line, and waits for
//! output to appear or settle.
//!
//! Each message is a line of JSON-RPC 2.0. The server speaks to sessions
//! as any client does, over their sockets ([`client::control`]), so the
//! agent's sessions are the person's: `imux attach` shows what it does.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod context;
mod mesh;
mod shape;
mod shell;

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
own, never repeated), mesh_leave, mesh_call (a method on a node) and mesh_run (a command on \
a node: its output and exit code).

Sub-agents (the agents service): spawn_agent starts an agent CLI on a prompt in a pane and \
a git worktree of its own; list_agents says which work, wait for an answer (answer_agent), \
wait for a person (only they may answer), or are done; agent_result gives its output and \
diff. Performance (the store, with `:instrument on`): perf_graph, perf_hot, perf_compare.";

/// Starts a session detached: its name, its first command, where.
pub(crate) type Starter<'a> =
    &'a dyn Fn(&str, &[String], Option<&Path>, bool) -> Result<Option<String>, String>;

/// Serves the protocol on stdin and stdout until stdin ends.
pub(crate) fn serve(dir: &Path, start: Starter<'_>) -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut bytes = Vec::new();
    // A line longer than the most a message may be: said once, skipped to
    // its end.
    let mut skipping = false;
    while let Some(ended) =
        imux_kernel::read::line(&mut stdin, &mut bytes, imux_kernel::read::MOST_LINE)?
    {
        if skipping || !ended {
            if !skipping {
                let said = failure(
                    &Value::Null,
                    -32700,
                    "a message longer than the most a line may be",
                );
                serde_json::to_writer(&mut out, &said)?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
            skipping = !ended;
            continue;
        }
        // A line not UTF-8 is a message not understood, not the end.
        let line = String::from_utf8_lossy(&bytes);
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            // A batch: each answered, the answers together (none: none).
            Ok(Value::Array(batch)) if !batch.is_empty() => {
                let answers: Vec<Value> = batch
                    .iter()
                    .filter_map(|message| answer(dir, start, message))
                    .collect();
                (!answers.is_empty()).then(|| Value::Array(answers))
            }
            Ok(Value::Array(_)) => Some(failure(&Value::Null, -32600, "an empty batch")),
            Ok(message) => answer(dir, start, &message),
            Err(err) => Some(failure(&Value::Null, -32700, &format!("not JSON: {err}"))),
        };
        if let Some(answer) = answer {
            serde_json::to_writer(&mut out, &answer)?;
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
    Ok(())
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// The answer to `message`: none for a notification.
fn answer(dir: &Path, start: Starter<'_>, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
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
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call(dir, start, name, &args) {
                Ok(text) => shape::result(text, false),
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
    tools.extend(agent_tools(&session));
    tools.extend(perf_tools(&session));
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
            "Starts a service in this session, until it ends (imux NAME start)",
            &json!({ "session": session, "name": name }),
            &["name"],
        ),
        tool(
            "stop_service",
            "Stops a service in this session, until it ends (imux NAME stop)",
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
                "timeout_ms": { "type": "integer", "description": "How long to wait at most (default 120000)" },
                "max_lines": { "type": "integer", "description": "The most lines of output answered, its last (default 200)" },
            }),
            &["node", "command"],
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
            "The architecture's graph as instrumented: each node (imux.draw, ctm.render, ctm.pane, imux.term.parse...) with its calls and time (total, p50, p95, max, in microseconds), each parent-to-child edge with its calls and time",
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
                "command": { "type": "array", "items": { "type": "string" }, "description": "Another agent program; {prompt} is replaced" },
                "waiting": { "type": "array", "items": { "type": "string" }, "description": "With command: text on its last lines when it waits for an answer" },
                "args": { "type": "array", "items": { "type": "string" }, "description": "More arguments for the CLI (a model, --max-turns)" },
                "cwd": { "type": "string", "description": "The repository or folder it works in" },
                "node": { "type": "string", "description": "A fleet node to run it on, over ssh (fleet.toml); here when left out" },
                "name": { "type": "string", "description": "Its name; made up when left out" },
                "worktree": { "type": "boolean", "description": "A git worktree of its own (default true)" },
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
            "Waits until a pane shows some text, or, with none given, until its output settles; then answers with what it shows",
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
                Some(name) => crate::session_name(&name)?.to_owned(),
                None => paths::free_name(dir),
            };
            let cwd = text("cwd")?.map(PathBuf::from);
            let note = start(
                &name,
                &imux_kernel::params::words(args, "command")?,
                cwd.as_deref(),
                imux_kernel::params::flag(args, "fresh")?,
            )?;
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
        "list_methods" => Ok(context::list_methods(dir, args)),
        "call_method" => context::call_method(dir, args),
        "list_services" => context::list_services(dir, args),
        "start_service" => context::switch_service(dir, args, true),
        "stop_service" => context::switch_service(dir, args, false),
        "run_shell_command" => shell::run(dir, args),
        "mesh_status" => mesh::status(dir, args),
        "mesh_join" => mesh::join(dir, args),
        "mesh_leave" => mesh::leave(dir, args),
        "mesh_call" => mesh::call(dir, args),
        "mesh_run" => mesh::run(dir, args),
        "input_history" | "search_notes" | "read_note" | "save_note" | "chat_send"
        | "chat_read" | "chat_who" => {
            let method = match name {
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
            let answer = control(
                dir,
                args,
                Control::Call {
                    method: method.to_owned(),
                    params,
                },
            )?;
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
    let answer = control(
        dir,
        args,
        Control::Call {
            method: method.to_owned(),
            params,
        },
    )?;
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
            let answer = control(dir, args, asked)?;
            Ok(format!("typed into pane {}", answer["pane"]))
        }
        "press_keys" => {
            let answer = control(dir, args, crate::host::control_of("pane.keys", args)?)?;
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
            let asked = crate::host::control_of(method, args)?;
            let pane = match &asked {
                Control::Focus { pane } | Control::Close { pane } => *pane,
                _ => 0,
            };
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
            let answer = control(dir, args, crate::host::control_of("command.run", &asked)?)?;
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
    let live: Vec<String> = sessions(dir)
        .into_iter()
        .filter_map(|session| session["name"].as_str().map(str::to_owned))
        .collect();
    match live.as_slice() {
        [only] => Ok(paths::socket(dir, only)),
        [] => Err("no session is running: start_session starts one".to_owned()),
        many => Err(format!("which session? {} are running", many.join(", "))),
    }
}

fn control(dir: &Path, args: &Value, control: Control) -> Result<Value, String> {
    // A call reaches a service, which may answer late (a mesh peer, a
    // node restarted): waited for as long as a call may wait.
    let wait = if matches!(control, Control::Call { .. }) {
        CALL_WAIT
    } else {
        Duration::from_secs(10)
    };
    client::control_waiting(&socket(dir, args)?, control, wait)
}

/// How long a method call through the session is waited for.
const CALL_WAIT: Duration = Duration::from_secs(60);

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
    let socket = socket(dir, args)?;
    let since = Instant::now();
    let mut last = String::new();
    let mut same_since = Instant::now();
    // Fresh: how many times the text was there already; lowered as old
    // ones scroll away, so only one more than that is new.
    let mut seen: Option<usize> = None;
    loop {
        let answer = client::control(&socket, Control::Read { pane, scrollback })?;
        // No pane named: the one focused as the wait began, read to its
        // end wherever the focus goes.
        if pane.is_none() {
            pane = answer["pane"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok());
        }
        let text = answer["text"].as_str().unwrap_or("").to_owned();
        let done = if let Some(wanted) = wanted {
            let count = text.matches(wanted).count();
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
}
