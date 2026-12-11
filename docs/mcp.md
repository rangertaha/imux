---
title: AI agents (MCP)
---

# AI agents (MCP)

`imux mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server on stdin and stdout: an agent starts sessions, reads panes, types
and presses keys, and waits for output, in sessions you can attach to and
watch (`imux attach -t NAME`). For Claude Code, in `.mcp.json`:

```json
{ "mcpServers": { "imux": { "command": "imux", "args": ["mcp"] } } }
```

or `claude mcp add imux -- imux mcp`.

An agent starts with `session_overview`: one call gives a session's panes
(what each runs, its folder, whether its shell runs a command and how
the last one ended), the panes that failed, the notices not seen, the
services with what the kernel measured of each, and the agents. A shell
command it runs with `run_shell_command`, which types the line, waits for
the shell to say the command ended (the OSC 133 marks imux's shell hooks
write), and answers with its output, exit code and time. The output is
the rows between those marks, read from the main screen (an editor left
open shows another); where the command cleared the screen, reset it
(`ESC c`) or sent the cursor up, from the screen's top. A mark a program
prints (`cat` of a file holding one) is not the shell's and is passed
over: a hooked shell's command is waited on until the shell itself says
it ended. Where the marks make no span, what the pane added is read
instead. In a shell not hooked, it waits for the output to settle and
says the code is unknown; the output is what the pane added after the
command's line, the new prompt left out (as many lines as the prompt it
was typed at, none for an empty one). A command that closes its pane
(`exit`) is done, its output gone with the pane, said so.

A pane runs one agent's command at a time: `run_shell_command` claims
it (a lock on a file beside the session's socket, let go if the agent's
`imux mcp` dies) while it waits, and a second asking for that pane is
refused, as is a pane already running a command: `new_pane` gives one
of its own. Whatever was left typed on the pane's line is cleared first
(`Ctrl+e`, `Ctrl+u`). A command holding a control character (a tab, an
escape) is refused: the terminal would take it as keys. It waits
`timeout_ms` (two minutes by default, five at most); the output is cut
to its last `max_lines` (200) and 50,000 characters, said so.

Every tool carries a title and hints (read-only, destructive, idempotent,
reaching other machines), so a client can ask before the ones that
change things. A JSON answer is also given as structured content. Long
text is cut to its last lines (`max_lines` asks for more or fewer), and
the cut is said. An answer is at most 60,000 characters: a JSON one too
long stays JSON, its longest texts cut to their ends first, then the
oldest items of its longest lists dropped (the newest kept: the first
of a list, or the last of one that holds its newest first, as
`input_history` and `search_notes` do), each cut said where it was
made. The sessions are resources too
(`imux://session/NAME`, `imux://session/NAME/pane/N`), to attach as
context.

A tool call or a resource read is answered on a thread of its own, so
pings, other calls and cancellations (`notifications/cancelled`) are
taken while one waits; a cancelled call stops waiting, its command is
interrupted, and it is not answered. At most 32 are answered at once:
one more is answered with error -32000 (busy), to ask again later. An
id still being answered is not taken again (-32600). A batch (protocol
revisions before 2025-06-18) with a call in it is answered on a thread
too, each call in it cancellable by its id.

`examples/mcp/ask.py` calls one tool from a shell, as an agent calls it:
the tools with their hints, a command run in a pane of its own, a
session's overview.

<div class="cast" data-src="casts/mcp.cast"></div>

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `session_overview` | a session at once: panes and what runs in them, failures, unseen notices, services, agents |
| `run_shell_command` | a command line run in a pane (`new_pane` for one of its own, `cwd`): its output, exit code and time |
| `list_methods`, `call_method` | every method there is, the session's and each service's, and any of them called (`method`, `params`) |
| `list_services`, `start_service`, `stop_service` | the services (imux's own, extensions, Rune plugins'), each with its state and measurements; started or stopped in this session (`start_service` answers once the service gives its methods, or it is `failing` or stopped, or after 5 seconds, `ready` saying which) |
| `list_sessions` | the running sessions                                             |
| `start_session` | start one in the background (`session`, `command`, `cwd`, `fresh`) |
| `kill_session`  | end one, its saved layout kept or forgotten (`layout`, required) |
| `list_panes`    | a session's panes: number, workspace, title, focus               |
| `read_pane`     | what a pane shows, as text (`scrollback` lines before it)        |
| `type_text`     | type into a pane's program (`enter` presses Return after)        |
| `press_keys`    | keys by name: `Return`, `Ctrl+c`, `Up`, `F5`, `Alt+b`            |
| `wait_for`      | until a pane shows `text`, or its output settles; then its text  |
| `open_pane`     | a terminal beside the focused pane (`command`, `cwd`)            |
| `focus_pane`, `close_pane` | as named                                              |
| `run_command`   | a `line` of the command line: `split v`, `layout tabbed`, `workspace 2` |
| `search_notes`, `read_note`, `save_note` | the person's notes: found by every word, read whole, written (a new one without an `id`; its first line is its title) |
| `chat_send`, `chat_read`, `chat_who` | the operators' chat: say something as an agent (`name`, `to` for one person; `@name` tells them), its newest messages, who is in it |
| `input_history` | what the person typed and pasted, the commands their shells ran (with how each ended), their snippets: `text`, `kind`, `limit` |
| `list_actions`  | the actions the session's [Rune scripts](scripting.md#actions-messages-with-parameters) registered: each one's name, description, parameters and their types, and the script's name |
| `trigger_action` | one of them triggered (`name`, `params`): its parameters checked as the script declared them, its listeners run; it acts, so it needs an operator's session |

A pane is named by its number; left out, the focused one (`focus_pane`
and `close_pane` need one). A session left out is the only one running
(`kill_session` needs one).

With the [mesh](mesh.md) running in the session, an agent reaches
sessions on other machines, and can join and leave a network itself:

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `mesh_status`   | this node: its ID, where it listens, its peers and whether each is connected, its configuration |
| `mesh_join`     | a network joined: `bootstrap`, `relays`, `listen`, `mdns`, `pnet_key` (its private key), `ca_root`, `ca_most` and `chain` (its CA, this node's certificates), `peers` by name |
| `mesh_leave`    | the network left: its addresses, key and CA taken out, its secrets' files deleted (`forget_peers` for its peers too) |
| `mesh_call`     | a method called on a node (`node`, `method`, `params`), as the role that node gives this one |
| `mesh_run`      | a command run on a node, in a pane there that closes as it ends: its output and exit code; cancelled or out of time (`timeout_ms`), its pane there is closed too |

A secret given to `mesh_join` (the private key, the chain) is written to
a file of its own in the mesh's state folder, mode 0600, and the
configuration names that file, as a person's would. No answer repeats
it, `mesh_status` included. `mesh_leave` deletes those files. Joining
and leaving restart the node, since where it listens, its key and its CA
are taken only at a start; this node's own key stays. Both need an
admin's session, as `mesh.configure` does.

With [imux agents](extensions.md#agents-imux-agents) in the session, an
agent can run other agents, each in a pane (and a git worktree) of its
own:

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `spawn_agent`   | an agent CLI on a task (`prompt`, `cli`: claude, codex, aider, gemini, or `command` with the `waiting` text it shows when it asks; `cwd`, `worktree`, `node` for a fleet node) |
| `list_agents`   | the agents and their state: working, waiting for an answer, done |
| `read_agent`    | what an agent's pane shows                                       |
| `answer_agent`  | answers what it asks (`text`, Return after)                      |
| `agent_result`, `stop_agent`, `remove_agent` | its outcome; stop it; remove it (its worktree too with `delete_worktree`) |

With `imux store` running and `:instrument on`, an agent can read the
architecture's instrumentation, to find what to make faster and to check
that a change did ([performance](performance.md#instrumentation-the-architecture-as-a-graph)):

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `perf_graph`    | each node's calls and time (total, p50, p95, max µs) and each edge's, over `since` |
| `perf_hot`      | the slowest spans, each with its node, detail and path           |
| `perf_compare`  | each node's median now against a `window` ending `before` ago, the most changed first |

## Orchestrating a crew

A lead agent hands out work a pane each and waits on one place for the
answers, rather than polling every pane: each worker ends by publishing
how it went (`imux pub crew.done "name exit 0"`), and a board pane
prints the topic (`imux sub -n N crew.done`). The lead waits on the board
(`wait_for` with `fresh`), then reads only the panes of those that
failed. You watch the whole crew live with `imux attach -t crew -r`.

[`examples/mcp/crew.py`](https://github.com/rangertaha/imux/blob/main/examples/mcp/crew.py)
does it as a plain MCP client, so each step is a tool call an agent
makes:

```console
$ examples/mcp/crew.py                                   # three test runs
$ examples/mcp/crew.py 'lint=cargo clippy -q' 'doc=cargo doc -q'
$ examples/mcp/crew.py --agent claude --prompt 'fix the failing test'
lead: session crew started; watch it: imux attach -t crew -r
lead: kernel: pane 2: cargo test -q --offline -p imux-kernel
...
lead: kernel reported exit 0
lead: all passed
```

Asked in Claude Code, with imux's MCP server added, the same goes as:
"start a session crew, open a pane per crate running its tests, each
publishing `crew.done` when it ends, and tell me which failed and why".

### Across containers

A worker or an agent can run in a container of its own image, while its
pane, the board and the lead stay on the host: the pane runs
`docker run` (or `docker compose exec`), and publishes how it went
when the container is done. A task written `NAME@IMAGE=COMMAND` runs in a
new container of that image with this folder at `/work`; with
`--compose`, `NAME@SERVICE=COMMAND` runs in that service, kept running
for the crew.
[`examples/mcp/compose.yaml`](https://github.com/rangertaha/imux/blob/main/examples/mcp/compose.yaml)
has four: `rust`, `python`, `node` and `alpine`.

```console
$ examples/mcp/crew.py 'py@python:3.13-slim=python -V' 'os@alpine:3=cat /etc/os-release'
$ examples/mcp/crew.py --compose examples/mcp/compose.yaml \
    'kernel@rust=cargo test -q --locked -p imux-kernel' \
    'docs@alpine=ls docs/*.md | wc -l' \
    --agent claude --agent-in node --prompt 'list the docs that need updating'
```

`--agent-in` runs the agent CLI inside the service
(`docker compose exec -it node claude "…"`), so it sees only that
container's files and tools; it needs to be installed there, and its key
given to the service's environment. `--waiting TEXT` is what it shows
when it asks something (`spawn_agent`'s `waiting`), for the lead to see
it waiting and answer.

A run across the four images, each worker in its own container and an
agent in the alpine one:

```console
lead: kernel: pane 2: docker compose … exec -T rust sh -c 'cargo test -q --locked -p imux-kernel …'
lead: shots: pane 3: docker compose … exec -T python sh -c 'python -m py_compile docs/shots/shoot.py …'
lead: site: pane 4: docker compose … exec -T node sh -c 'node --version && …'
lead: docs: pane 5: docker compose … exec -T alpine sh -c 'grep -L "^title:" docs/*.md …'
lead: docs reported exit 0
lead: site reported exit 0
lead: shots reported exit 0
lead: kernel reported exit 0
lead: helper asked '> 1. Yes': answered 1
lead: all passed
```

### Claude Code agents in a container

The `claude` service (`examples/mcp/claude.Dockerfile`, under the
`agents` profile) is Claude Code run as an unprivileged user, the
repository mounted read-only: an agent there reads and reports, and
changes nothing. Its credential is a token from `claude setup-token`,
kept in a file of yours and handed to the container through its
environment only (`--token-file`), never written into the repository or
the image. Several agents run at once, a pane each:

```console
$ examples/mcp/crew.py --compose examples/mcp/compose.yaml --profile agents \
    --token-file ~/.config/claude-crew/token 'docs@alpine=ls docs/*.md | wc -l' \
    --agent claude --agent-in claude \
    --agent-args '-p --model claude-haiku-5-5 --allowedTools Read,Grep,Glob --max-turns 20' \
    --agent-task 'kernel=Review the routing in crates/imux-kernel/src/lib.rs; at most 5 findings, file:line' \
    --agent-task 'docs=Where do README.md and docs/usage.md disagree? At most 5, file:line'
```

The lead spawns them all, answers any that asks, waits for each to end,
and prints what each found (`agent_result`).

### Across a cluster

With a cluster from `make cluster` ([mesh](mesh.md#a-cluster-in-containers)),
`--cluster` runs the crew in the cluster's host session, and a task
`NAME@NODE=COMMAND` runs in that container over the mesh (`imux mesh
run`). Each such worker says it is done from inside its container
(`imux pub crew.done` there); the lead's board, on this machine, hears
it only through that node's `crew.*` channel, a QUIC stream of its own:

```console
$ make cluster
$ examples/mcp/crew.py --cluster target/cluster \
    'a@node1=hostname; nproc' 'b@node2=ls /opt/imux | head -3' 'c@node3=uname -sr' \
    'here=echo on the host'
lead: crew in session cluster; watch it: imux attach -t cluster -r
lead: here reported exit 0
lead: a reported exit 0
lead: b reported exit 0
lead: c reported exit 0
lead: all passed
$ make cluster-down
```

The crew's panes are closed at the end; the cluster's session stays.

Claude Code agents run across it too. `make cluster CLAUDE=1
TOKEN_FILE=~/.config/claude-crew/token` puts Claude Code in the nodes and
the repository at `/work` (read-only), the token handed to them through
compose's environment only. An agent task `NAME@NODE=PROMPT` then runs
in that node: imux agents in the host session spawns and watches it (its
pane here, over `imux mesh run`), and it says it is done from the node
(`crew.agent`), heard here over the node's channel:

```console
$ examples/mcp/crew.py --cluster target/cluster --agent claude \
    --agent-args '-p --model claude-haiku-5-5 --allowedTools Read,Grep,Glob --max-turns 20' \
    --agent-task 'store@node1=Review crates/imux-store/src/main.rs for bugs; at most 3 findings' \
    --agent-task 'search@node2=Review crates/imux-search/src/main.rs for bugs; at most 3 findings' \
    --agent-task 'fleet@node3=Review crates/imux-fleet/src/lib.rs for bugs; at most 3 findings'
lead: heard over the nodes' channels: fleet exit 0; search exit 0; store exit 0
lead: store done after 42s (exit 0): …
lead: all passed
```
