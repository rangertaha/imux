# MCP tools

Every tool `imux mcp` gives an agent, with its parameters (`name` is
required, `name?` may be left out). How to connect an agent, and
what each part is for, is in [MCP](../mcp.md).

<!-- Made from the code (mcp.rs, tools()): BLESS=1 cargo test -p imux mcp_tools_page -->

## The session

| tool | does | parameters |
|---|---|---|
| `session_overview` | Start here: a session's panes (what each runs, its folder, whether its shell runs a command, how its last ended, which failed), its unseen notices, its services with their measurements, and its agents | `session?` |
| `list_methods` | Every method there is to call: the session's own (each with the role it needs, its parameters and what it answers) and each service's | `session?` |
| `call_method` | Calls a method, the session's or a service's (list_methods), as `imux call` does: its answer as JSON | `session?`, `method`, `params?` |
| `list_services` | The services: imux's own (mesh, store, fleet, dag, agents, search), other extensions and the Rune plugins': whether each is enabled, started and running, and what the kernel measured of it (messages and bytes each way, events, calls served, errors, latency) | `session?` |
| `start_service` | Starts a service in this session, until it ends (as Enter on its row in :services does) | `session?`, `name` |
| `stop_service` | Stops a service in this session, until it ends (as Enter on its row in :services does) | `session?`, `name` |
| `list_sessions` | The sessions running: their names, panes, attached clients |  |
| `start_session` | Starts a session in the background; the person can attach to it | `session?`, `command?`, `cwd?`, `fresh?` |
| `kill_session` | Ends a session and every program in it; its saved layout kept for start_session to bring back, or forgotten, as `layout` says | `session`, `layout` |
| `list_panes` | A session's panes: number, workspace, title, kind, which has the focus | `session?` |
| `read_pane` | What a pane shows, as text, with scrollback before it when asked | `session?`, `pane?`, `scrollback?`, `max_lines?` |
| `run_shell_command` | Runs a shell command line in a terminal pane (typed, Return pressed), waits until its shell says it ended, and answers with its output, exit code and time. Prefer it to type_text + wait_for + read_pane for commands that end | `session?`, `pane?`, `command`, `new_pane?`, `cwd?`, `timeout_ms?`, `max_lines?` |
| `type_text` | Types text into a pane's program, as if pasted key by key | `session?`, `pane?`, `text`, `enter?` |
| `press_keys` | Presses keys in a pane's program, in turn: Return, Tab, Escape, BackSpace, Up, Down, PageUp, F1, Ctrl+c, Ctrl+d, Alt+b | `session?`, `pane?`, `keys` |
| `wait_for` | Waits until a pane shows some text, or, with none given, until its output settles; then answers with what it shows. In a hooked shell the command lines typed are not searched, only output; in other programs a line typed is text like any other: wait for text it does not hold (echo DO""NE), or use run_shell_command | `session?`, `pane?`, `text?`, `timeout_ms?`, `quiet_ms?`, `scrollback?`, `fresh?` |
| `open_pane` | Opens a terminal pane beside the focused one; answers with its number | `session?`, `command?`, `cwd?` |
| `focus_pane` | Puts the focus on a pane, showing its workspace | `session?`, `pane` |
| `close_pane` | Closes a pane, ending its program | `session?`, `pane` |
| `run_command` | Runs a line of imux's command line, as $mod+: does: split h, split v, layout tabbed, workspace 2, move left, fullscreen toggle, kill | `session?`, `line` |
| `list_actions` | The actions the session's Rune scripts registered (imux::action): each one's name, what it does, its parameters with their types (string, number, bool, any; a ? after one that may be left out) and the script that registered it | `session?` |
| `trigger_action` | Triggers one of the scripts' actions (list_actions) with its parameters: each required one given, of its type; the scripts listening run (it may start programs, deploy, anything a script does), and action.NAME is published with them | `session?`, `name`, `params?` |
| `list_channels` | FDC3's user channels: each one's id, name, colour and description, the panes on it, and the type of the last context broadcast on it | `session?` |
| `broadcast_context` | Broadcasts an FDC3 context on a channel: kept as the channel's newest of its type and told to every pane on it, which may act on it (a chart showing the instrument) | `session?`, `context`, `channel?` |
| `raise_intent` | Raises an FDC3 intent (ViewChart, ViewNews...) with a context: told to the one pane or app that handles it, or the target named; when several do, the person picks one. Its handler's result comes later: intent_result with the id it answers | `session?`, `intent`, `context`, `target_pane?`, `target_app?` |
| `intent_result` | A raised intent as it stands: its handler, and its result once the handler gave one (kept ten minutes) | `session?`, `id` |
| `search_notes` | The person's notes holding every word of text (all when left out), the newest saved first: each one's id, title (its first line) and when | `session?`, `text?` |
| `read_note` | A note, whole | `session?`, `id` |
| `save_note` | Writes a note whole, a new one when no id is given: its first line is its title | `session?`, `text`, `id?` |
| `chat_send` | Says something in the operators' chat, as an agent: every person and agent sharing the chat over the mesh sees it; @name in it tells that person | `session?`, `text`, `name?`, `to?` |
| `chat_read` | The operators' chat: its newest messages, the oldest of them first | `session?`, `limit?` |
| `chat_who` | Who is in the operators' chat, with what each says they are (online, busy, away) | `session?` |
| `input_history` | What the person typed and pasted into the session's terminals (passwords typed at a prompt too), the commands their shells ran with how each ended, and their snippets: the newest first, each text once | `session?`, `text?`, `kind?`, `limit?` |

## Across machines

| tool | does | parameters |
|---|---|---|
| `mesh_status` | This node of the mesh: its ID, where it listens, its peers (connected or not, their roles), and its configuration (secrets' files named, never their contents) | `session?` |
| `mesh_join` | Joins a mesh network: its nodes' addresses, its private key, its CA and this node's chain, its peers. The secrets given are written to files of their own (mode 0600) and named in the configuration; no answer repeats them. Needs the mesh running (start_service mesh) and an admin's session | `session?`, `bootstrap?`, `relays?`, `listen?`, `mdns?`, `pnet_key?`, `ca_root?`, `ca_most?`, `chain?`, `peers?` |
| `mesh_leave` | Leaves the mesh network joined: its addresses, private key and CA taken out of the configuration, its secrets' files deleted; its peers too when asked. This node's key and where it listens stay | `session?`, `forget_peers?` |
| `mesh_call` | Calls a method on another node of the mesh (pane.list, pane.read, a service's), as the role that node gives this one | `session?`, `node`, `method`, `params?` |
| `mesh_run` | Runs a shell command on another node of the mesh, in a pane there that closes when it ends: its output, errors and exit code | `session?`, `node`, `command`, `timeout_ms?`, `max_lines?` |
| `mesh_copy` | Copies files or a folder to or from another node of the mesh, as `imux cp` does: one side NODE:PATH (a folder there shared under [files]), the other a path here from /. Only the chunks the receiving side lacks are sent; a file there with other content is refused unless force | `session?`, `from`, `to`, `force?`, `also?`, `timeout_ms?` |
| `mesh_transfers` | The transfers of files peers have going on this node: each one's peer, get or put, path, and bytes done of the total | `session?` |
| `mesh_forward` | Makes a port here reach a TCP service on another node of the mesh, as `imux forward` does (ssh -L), or with reverse a port on the node reach a service here (ssh -R): it runs in a pane of its own for as long as that pane is open; close_pane stops it. The node forwards only to what it lists under [forward] allow, and listens only where [forward] listen says | `session?`, `to`, `port?`, `bind?`, `reverse?` |
| `mesh_proxy` | Starts a SOCKS5 proxy into the mesh here, as `imux mesh proxy` does: NODE.mesh:PORT through it is that port on the node's own localhost. Use it as socks5h://127.0.0.1:PORT, so names go to it and not to DNS. It runs in a pane of its own for as long as that pane is open; close_pane stops it. A node lets only what it lists under [forward] allow | `session?`, `port?`, `via?` |

## Agents

| tool | does | parameters |
|---|---|---|
| `spawn_agent` | Starts an AI agent CLI on a prompt, in a pane and a git worktree of its own | `session?`, `prompt`, `cli?`, `command?`, `waiting?`, `args?`, `cwd?`, `node?`, `name?`, `worktree?` |
| `list_agents` | The agents: state (working, waiting, needs-person, done, failed), pane, worktree, time running | `session?` |
| `read_agent` | What an agent's pane shows, with its scrollback | `session?`, `agent`, `scrollback?` |
| `answer_agent` | Types an answer to an agent waiting for one (not one waiting for a person) | `session?`, `agent`, `text`, `enter?` |
| `stop_agent` | Interrupts an agent (Ctrl+C) | `session?`, `agent` |
| `agent_result` | An agent's state, its last output, and the changes in its worktree (status, stat, diff) | `session?`, `agent` |
| `remove_agent` | Closes an agent's pane; its worktree kept, or deleted when asked | `session?`, `agent`, `delete_worktree?` |

## Performance

| tool | does | parameters |
|---|---|---|
| `perf_graph` | The architecture's graph as instrumented: each node (imux.draw, i3tui.render, i3tui.pane, imux.term.parse...) with its calls and time (total, p50, p95, max, in microseconds), each parent-to-child edge with its calls and time | `session?`, `since?`, `of?` |
| `perf_hot` | The slowest spans: each with its node, what it was about, its path from its root, its time and when | `session?`, `since?`, `of?`, `limit?` |
| `perf_compare` | Each node's median time over the last window against the same window ending `before` ago, the most changed first (p50_ratio > 1: slower now) | `session?`, `of?`, `window?`, `before?` |

**Next:** [MCP](../mcp.md), or the [commands](commands.md).
