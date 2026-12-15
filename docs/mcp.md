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
the rows between those marks, read from the main screen; where the
command cleared the screen, reset it (`ESC c`) or sent the cursor up,
from the screen's top. A command that ends on the alternate screen (a
full-screen program left open, `printf '\e[?1049h'`) wrote there in no
row of the main screen's: its output is what it wrote on the main screen
first, then what the alternate screen shows of it (the next prompt left
out), said in a note; the alternate screen keeps no scrollback, so where
the command's own line scrolled off it (output longer than the screen),
its first lines are lost, said so too. One begun there and ended back on
the main screen is what it wrote once back. Never the main screen's rows from before it
began. A mark a program prints (`cat` of a file holding one, a prompt
mark too, or the shell's own `printf` of one) is not the shell's and is
passed over: a hooked shell's command is waited on until the shell
itself says it ended. A prompt mark not signed by the hooks is taken to
mean the shell was replaced only while a command runs and the shell is
no longer the program that said things signed (it ran `exec`); still
that one, the command goes on however long it waits (`read`), and at a
prompt it is your own integration's mark (p10k, `PROMPT_COMMAND`) and
passed over. Where the system does not tell (no `/proc`), it is taken so
once nothing signed follows it and the pane has stayed quiet for most of
a second with the shell idle in front.
Where the marks make no span, what the pane added is read instead. A
shell not given the hooks (its own integration, a remote's) is waited on
by its marks only once it said this command started (133;C) after the
line was typed: an end, or a start, a file held and `cat` showed
before, never makes the call wait for an end that will not come. A
start a shell not given the hooks said, with the pane then quiet for two
seconds and the shell idle in front, is taken to be stale: what it said
running ends there, unsaid, so the pane is not refused as running a
command for good. That holds only while its marks have never said an
end with an exit code for a command they said started: once they
have (`ssh` to a host with an integration, always idle in front), its
starts are its integration's, and a quiet command (`sleep 60` on the
remote) runs until its end is said or its next prompt is drawn. An end
alone (a file shown holding one) says nothing of the kind, and a prompt
drawn while a start runs with its end unsaid takes it back (a shell
that says no ends took over). An end said with no command running adds
no record, unless the marks never said a start: an integration that
says only ends and prompts has an end recorded, code and failure, with
no time, where a line was typed since its last (an empty Enter, whose
end says the last code again, adds none).
In a shell not hooked, it waits for the output to settle with the
prompt the command was typed at drawn again as the pane's last line (or,
its text changed by a `cd`, one ending with the same `$`, `#`, `%` or
`>`), and says the code is unknown; a quiet pane alone is no end (`read
v` waiting, a builtin's busy loop, a program that is no shell): past
`timeout_ms` it answers `done: false`. The output is what the pane added
after the command's line, the new prompt left out (as many lines as the
prompt it was typed at, none for an empty one; drawn on the output's
last line where that line was not ended, `printf 'a\nb'`, cut from it). A command that closes its pane
(`exit`) is done, its output gone with the pane, said so. Its exit
code, time and output are its own: the pane keeps the last eight
commands ended, each by its number, so a line typed ahead that ends
right after it is never taken for it (said in a note; where even its
record is gone, its exit code is null, said so). A command whose shell
never says it ended (`exec bash`, `exec zsh`, `eval exec bash`, a
function or alias that runs `exec`: the shell is replaced; or a new
prompt drawn first) is done as the shell is replaced or its prompt has
stood quiet: its exit code null, said so, and the pane free for the
next. Where the system tells (`/proc`), the shell is looked at about
once a second while its command runs, so however the `exec` was written
it is seen within a second or so; `exec` that only redirects (`exec
3>/dev/null`) replaces nothing, and its line runs on to its end. Where
the system does not tell, a line starting `exec` followed by a program
is taken to replace the shell at once.

imux's hooks keep their own variables, the secret their marks are
signed with among them, out of the environment of what the shell runs,
under `set -a` (zsh's `allexport`) too: a program cannot read it to
forge the shell's word.

A pane runs one agent's command at a time: `run_shell_command` claims
it (a lock on a file beside the session's socket, named for the
session's server process so a rename never lifts it, holding the
claiming `imux mcp`'s process id, removed when let go, let go if that
process dies) while it waits, and a second asking for that pane is refused
(this agent's own command still running there, or another's), as is a
pane already running a command: `new_pane` gives one of its own. While
it is claimed, another agent's writing to it is refused too, by any
tool: `type_text`, `press_keys`, `close_pane`, `call_method` (`pane.type`,
`pane.keys`, `pane.run` of `send`, `key`, `paste`, `buffers` or `clear`,
`pane.close`, `input.replay`); the claiming agent's own go in (an
answer its command asks for). Focusing it or reading it is not refused.
While any pane of the session is claimed by another agent, what may
write to any pane or end the session is refused too, whichever pane
has the focus: `trigger_action` (`action.trigger`), `kill_session`,
`session.rename` (the session's socket is renamed under the waiting
command), `start_service` and `stop_service` (a service's panes opened
or closed with it), `session.reload`, the agents' `answer_agent`,
`stop_agent` and `remove_agent`, any `call_method` of a service's method
(what it does is the service's to say) unless it only reads (a viewer's
method) or is known to write to no pane (`agent.spawn`, `agent.list`,
`agent.read`, `agent.result`, `bar.set`, `keys.bind`,
`command.register`), a `pane.run` of one word, and a `run_command` line (or `call_method`
`command.run`) unless every command in it only moves the focus,
arranges or scrolls (`focus …`, `move …`, `workspace …`, `split …`,
`layout …`, `resize …`, `fullscreen toggle`, `floating toggle`,
`scroll …`, `tab …`, `explode …`, `numbers …`, `matches …`, `rank …`,
`errors next|previous`). So `pane send`, `kill`, `close workspace`,
`exit`, `qa`, `host …`, the host's commands (`input put`, `exec`,
`trigger`, a script's), a name a pane defined and any one word alone
(what it runs is known only to the session) wait for the claim to go.
Not held back: a script's own listener typing into the focused pane
(`imux::send`), which runs in the session, not through `imux mcp`; an
extension started; and a script's command named as one of those let
be, which the session runs as the script's. Whatever was left typed on
the pane's line is cleared first (`Ctrl+e`, `Ctrl+u`). The line goes
in as one bracketed paste where the shell asked for pastes so (zsh, bash
from 5.1), so a long line is read whole, never key by key by a line
editor slower than the typing; typed otherwise. A hooked shell that has
not said the command started when `timeout_ms` runs out is still
reading the line: the answer says so, and the pane stays claimed until
the command starts, a new prompt is drawn (`Ctrl+c`), or five minutes
pass, so the next command is refused rather than typed in behind it. A
command holding a control character (a tab, an escape) is refused: the
terminal would take it as keys. It waits
`timeout_ms` (two minutes by default, five at most); the output is cut
to its last `max_lines` (200) and 50,000 characters as JSON writes
them (a quote or a newline in two), from a line's start, said so.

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
taken while one waits; a cancelled call stops waiting (a `call_method`
waiting on a service that does not answer too), its command is
interrupted, and it is not answered, its place free at once. At most 32
are answered at once: one more is answered with error -32000 (busy), to
ask again later. An id still being answered is not taken again
(-32600). A batch (protocol revisions before 2025-06-18) with a call in
it is answered on a thread too, each call in it cancellable by its id;
a cancel inside a batch is done as a lone one is (one naming a call
earlier in the same batch: that call is never begun). A call of no
such tool, or with `arguments` that are no object, is a protocol error
(-32602), not a tool's.

`examples/mcp/ask.py` calls one tool from a shell, as an agent calls it:
the tools with their hints, a command run in a pane of its own, a
session's overview.

<div class="cast" data-src="casts/mcp.cast"></div>

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `session_overview` | a session at once: panes and what runs in them, failures, unseen notices, services, agents |
| `run_shell_command` | a command line run in a pane (`new_pane` for one of its own, `cwd`): its output, exit code and time |
| `list_methods`, `call_method` | every method there is, the session's and each service's, and any of them called (`method`, `params`) |
| `list_services`, `start_service`, `stop_service` | the services (imux's own, extensions, Rune plugins', the session's own: `chat`, `scripts`, of `kind` `session` and `switchable` false, as they run as long as the session), each with its state and measurements; started or stopped in this session (`start_service` answers once the service gives its methods, or it is `failing` or stopped, or after 5 seconds, `ready` saying which) |
| `list_sessions` | the running sessions                                             |
| `start_session` | start one in the background (`session`, `command`, `cwd`, `fresh`) |
| `kill_session`  | end one, its saved layout kept or forgotten (`layout`, required) |
| `list_panes`    | a session's panes: number, workspace, title, focus               |
| `read_pane`     | what a pane shows, as text (`scrollback` lines before it)        |
| `type_text`     | type into a pane's program (`enter` presses Return after)        |
| `press_keys`    | keys by name: `Return`, `Ctrl+c`, `Up`, `F5`, `Alt+b`            |
| `wait_for`      | until a pane shows `text`, or its output settles; then its text (`fresh`: only text new since it began, below where the cursor was) |
| `open_pane`     | a terminal beside the focused pane (`command`, `cwd`)            |
| `focus_pane`, `close_pane` | as named                                              |
| `run_command`   | a `line` of the command line: `split v`, `layout tabbed`, `workspace 2` |
| `search_notes`, `read_note`, `save_note` | the person's notes: found by every word, read whole, written (a new one without an `id`; its first line is its title) |
| `chat_send`, `chat_read`, `chat_who` | the operators' chat: say something as an agent (`name`, `to` for one person; `@name` tells them), its newest messages, who is in it |
| `input_history` | what the person typed and pasted, the commands their shells ran (with how each ended), their snippets: `text`, `kind`, `limit` |
| `list_actions`  | the actions the session's [Rune scripts](scripting.md#actions-messages-with-parameters) registered: each one's name, description, parameters and their types, and the script's name |
| `trigger_action` | one of them triggered (`name`, `params`): its parameters checked as the script declared them, its listeners run; it acts, so it needs an operator's session |
| `list_channels` | [FDC3](fdc3.md)'s user channels: each one's id, name, colour, the panes on it and the type of its last context (`fdc3.channels`) |
| `broadcast_context` | an FDC3 `context` broadcast on a `channel` (the focused pane's when left out), told to every pane on it (`fdc3.broadcast`) |
| `raise_intent` | an FDC3 `intent` raised with a `context`, told to its one handler or the `target_pane`/`target_app` named; answers the raise's `id` (`fdc3.raise`) |
| `intent_result` | a raise by its `id`: its handler, and its result once it came (`fdc3.raised`) |

`wait_for` looks for text in a terminal's main screen by its rows, so
`fresh` finds new text however much scrolls away meanwhile. In a hooked
shell the rows of each command's prompt and line are left out: a line
typed (`sleep 1; echo READY`) is not what it waits for, its output is.
The prompt shown counts once it is still a prompt a look later (a line
entered there becomes a command's a moment after); the last 256
commands' lines are known, as long as they are still on the screen or
in its scrollback. `fresh` text is new from where the main screen's
cursor was as the wait began, whichever screen showed then: text printed
as a program's alternate screen ends is found, and so is text on an
alternate screen shown after the wait began. In a shell not hooked, or a program on the
alternate screen, the line typed is text like any other: wait for text
it does not hold (`echo DO""NE`), or use `run_shell_command`.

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
| `mesh_copy`     | files copied to or from a node, as `imux cp` (`from`, `to`, one of them `NODE:PATH`, the other a path here from /; `force`, `also` for other nodes to take chunks from): what it copied, or why not |
| `mesh_transfers` | the transfers peers have going on this node: each one's peer, `get` or `put`, path, bytes done of the total |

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
