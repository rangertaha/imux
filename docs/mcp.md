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
