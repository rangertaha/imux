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

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `list_sessions` | the running sessions                                             |
| `start_session` | start one in the background (`name`, `command`, `cwd`)           |
| `kill_session`  | end one                                                          |
| `list_panes`    | a session's panes: number, workspace, title, focus               |
| `read_pane`     | what a pane shows, as text (`scrollback` lines before it)        |
| `type_text`     | type into a pane's program (`enter` presses Return after)        |
| `press_keys`    | keys by name: `Return`, `Ctrl+c`, `Up`, `F5`, `Alt+b`            |
| `wait_for`      | until a pane shows `text`, or its output settles; then its text  |
| `open_pane`     | a terminal beside the focused pane (`command`, `cwd`)            |
| `focus_pane`, `close_pane` | as named                                              |
| `run_command`   | a line of the command line: `split v`, `layout tabbed`, `workspace 2` |

A pane is named by its number; left out, the focused one. A session left
out is the only one running.

With [imux-agents](extensions.md#agents-imux-agents) in the session, an
agent can run other agents, each in a pane (and a git worktree) of its
own:

| tool            | what it does                                                     |
|-----------------|------------------------------------------------------------------|
| `spawn_agent`   | an agent CLI on a task (`prompt`, `cli`: claude, codex, aider, gemini, or `command`; `cwd`, `worktree`, `node` for a fleet node) |
| `list_agents`   | the agents and their state: working, waiting for an answer, done |
| `read_agent`    | what an agent's pane shows                                       |
| `answer_agent`  | answers what it asks (`text`, Return after)                      |
| `agent_result`, `stop_agent`, `remove_agent` | its outcome; stop it; remove it and its worktree |

## Orchestrating a crew

A lead agent hands out work a pane each and waits on one place for the
answers, rather than polling every pane: each worker ends by publishing
how it went (`imux pub crew.done "name exit 0"`), and a board pane
prints the topic (`imux sub 'crew.*'`). The lead waits on the board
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
