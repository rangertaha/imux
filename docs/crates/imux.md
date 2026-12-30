# imux

`crates/imux` is the program: the `imux` binary. i3tui tiles the panes
and draws the screen; this crate adds what makes it a multiplexer. A
session is a server of its own that holds the panes and outlives the
terminals attached to it. The panes are terminals and a few kinds of
imux's own. The command line drives a session from any shell, `imux
mcp` lets an agent drive it, and the extensions (mesh, store, fleet,
dag, agents, search) are compiled in and run as services.

![Four terminals tiled, each named](../img/hero.svg)

This page is a map of the crate. Each section says what a part is, how
to use it, and where the book covers it in depth.

## The crate's files

| area | files |
|---|---|
| the command line, the config imux adds | `main.rs`, `example_config.rs`, `themes.rs`, `paths.rs` |
| sessions: server, client, wire | `server.rs`, `client.rs`, `proto.rs`, `transport.rs`, `caps.rs`, `os_keys.rs`, `keys.rs` |
| the terminal pane and the iterm | `term.rs`, `term/iterm_pane.rs`, `iterm.rs`, `copy.rs`, `wrap.rs` |
| other panes | `chat.rs`, `nu/`, `fdc3_pane.rs`, `feed.rs`, `table/`, `fed_widget.rs` (candles, ladder) |
| finders and lists | `find.rs`, `status.rs`, `typed_finder.rs`, `services.rs`, `prefetch.rs` |
| what panes say | `osc.rs`, `hooks.rs` (shell integration), `desktop.rs` (notices) |
| history and notes | `typed.rs` (input history), `notes.rs` |
| programs and services | `streams.rs`, `streams/senders.rs`, `host.rs`, `api.rs`, `ext.rs` |
| Rune scripts | `script.rs`, `script_service.rs`, `script_program.rs` |
| FDC3 | `fdc3.rs` (i3tui's agent, embedded), `fdc3_daemon.rs` (the desktop-wide one), `fdc3_apps.rs` (the socket for apps in panes), `fdc3_cli.rs`, `server/fdc3_host.rs`, `server/fdc3_joined.rs` |
| MCP | `mcp.rs`, `mcp/context.rs`, `mcp/shell.rs`, `mcp/mesh.rs`, `mcp/shape.rs` |
| cost and speed | `metrics.rs`, `speculate.rs`, `warmup.rs` |

The other crates it builds on: i3tui (the tiling, the drawing, the
table, charts and forms), imux-kernel (the message
router), and the extensions' crates, each started as `imux NAME`.

## Sessions: server and clients

![A session's server, what connects to its socket, and the services its kernel routes](../diagrams/crate-imux-session.svg)

A session is a server process with one socket. `imux new` starts the
server apart from the terminal and attaches to it; the server holds the
panes, their programs and i3tui's tree, and draws a screen for each client
attached. Close the terminal and the programs run on; `imux attach`
comes back.

- **The socket.** One a session, `NAME.sock`, in `$XDG_RUNTIME_DIR/imux/`
  (or `$IMUX_DIR`; with neither, a private folder in the system's temp
  folder). On Windows it is a TCP port on the loopback, its number and a
  secret kept in the file where the socket would be (`transport.rs`).
- **The wire.** A client and a server speak in frames: a tag byte, the
  payload's length in four bytes, the payload (`proto.rs`). The client
  sends its size and the terminal's events; the server sends the bytes
  to write. Every other request (`imux run`, `imux panes`, a stream, a
  service) is a connection to the same socket.
- **Views.** Each client arranges the session's one pool of panes in a
  view of its own: its own workspaces, layouts and focus. `--view NAME`
  picks one; `imux views` lists them.
- **The saved layout.** A session's layout is saved as it changes in
  imux's encrypted database (a file with no keychain to keep its key:
  `kept.rs`, `layouts.rs`). `imux new -s NAME` brings it back;
  `--fresh` starts over; `imux forget NAME` deletes it.
- **Inside a pane.** Programs see `IMUX` (the socket), `IMUX_SESSION`
  and `IMUX_TERMINAL` (the pane's terminal number). Attaching from
  inside a session (`imux`, `imux attach`, `imux new` without `-d`) is
  refused unless `IMUX` is unset.
- **A client's terminal.** The client reads what its terminal can show
  from `COLORTERM`, `TERM` and `TERM_PROGRAM`; `IMUX_COLORS` (`truecolor`,
  `256`, `16`, `none`), `IMUX_GLYPHS` (`unicode`, `basic`, `ascii`) and
  `IMUX_OS` (`nix`, `win`, `mac`) say it outright (`caps.rs`).

```console
$ imux new -s work -d -- htop     # started detached, its first pane htop
$ imux attach -t work --view ann  # attach, in a view of your own
$ imux attach -r -t work          # watch only: q or Escape detaches
$ imux ls --json                  # running and saved sessions
$ imux kill --keep -t work        # end it, its layout kept for `new`
$ imux new -d --die-with $$       # ended when this shell ends
```

`imux server -s NAME` runs a session's server in the foreground, for a
service manager (`contrib/systemd/imux@.service`).

In depth: [Using imux](../guide/sessions.md),
[views](../guide/sessions.md#views-each-client-its-own-layout),
[sessions and layouts](../guide/sessions.md#sessions-and-layouts),
[running as a service](../platforms.md#as-a-service),
[architecture](../architecture.md).

## Kinds of pane

![imux's kinds of pane: those opened from the picker, and those a source fills](../diagrams/crate-imux-panes.svg)

Every kind has a name that `:open KIND` and the API's `pane.open`
(`"kind": …`) take. imux's own are `terminal`, `chat`, `feed`, `table`,
`candles`, `ladder`, `nu` and `channels`, and a terminal shown as an
`iterm`. A Rune script may add its own; it may not take one of these
names. `feed`, `table`, `candles` and `ladder` are filled by a source,
so they open only through `pane.open`, never empty from the picker.

### terminal

A program in a pseudo-terminal, its output read into a vt100 screen on
a thread of its own (`term.rs`). Every key but `$mod`'s goes to the
program in INPUT. It keeps 2000 lines of scrollback (`set $scrollback`);
its scroll mode, below VISUAL, reads back through them, searches them
and copies to the clipboard and the session's paste buffers.

A terminal's own commands, run with `:pane …` or `imux pane`: `scroll`,
`search [regex]`, `nohl`, `paste [n]`, `buffers`, `edit` (the scrollback
in your editor), `send TEXT`, `key KEYS`, `clear`, `size ROWS COLS`,
`iterm [on|off|editor imux|shell]` and `blocks`.

```console
$ imux open -c ~/src --hold -- make test   # a terminal beside the focus; prints its number
$ imux pane -p 3 search error              # search pane 3's scrollback
$ imux popup -- lazygit                    # a floating terminal, gone when it ends
```

![A pane's scrollback, searched](../img/scrollback.svg)

In depth: [scrollback, finding and the panes list](../guide/scrollback.md#scrollback-finding-and-the-panes-list).

### iterm

A terminal shown another way: typed into from a box at its foot, what
the shell writes above it in blocks, one a command (`iterm.rs`,
`term/iterm_pane.rs`). The blocks need the shell's OSC 133 marks, which
imux's shell integration writes. A program on the alternate screen, or
one that reads keys one by one, gets the whole pane until it is done.

```text
default_pane iterm     # every new shell pane an iterm
iterm_editor shell     # the box is the shell's own line editor, not imux's
```

`Space t i` opens one, `$mod+Shift+i` switches the focused terminal
between the two ways, `Space b` walks its blocks.

In depth: [the iterm](../guide/iterm.md#the-iterm-a-box-below-the-output-above).

### nu

`:open nu` runs a live `nu --mcp` for the pane (`nu/`). Lines are typed
in the iterm's box; each result is a block above it, a table shown as
i3tui's table. It takes part in FDC3: a context told to it is
`$env.CONTEXT` for the next line. It needs `nu` on the `PATH`.

In depth: [the nushell pane](../nushell.md#the-nushell-pane).

### chat

`:chat` opens the chat's pane, or goes to it (`chat.rs`): operators and
their agents talking. A message is published as `chat.say`, presence as
`chat.presence`; imux mesh carries them to other nodes when mesh.toml
shares them. `:uname NAME`, `:status WORD`, `:who`, `:me TEXT` and `:msg
NAME TEXT` are its commands.

In depth: [chat](../guide/notes-and-chat.md#chat).

### channels

`:open channels` shows the FDC3 desktop agent in two tables: the
channels with their panes and last context, and the intents with their
handlers (`fdc3_pane.rs`). The session fills it only while one is open.

In depth: [the channels pane](../fdc3-panes.md#the-channels-pane).

### feed, table, candles, ladder

Panes a source fills through the pane's `feed` stream; what is done in
them comes back on its `events` stream.

- **feed** (`feed.rs`): what is written is terminal output, drawn as a
  terminal draws it. The pane an extension uses to draw anything.
- **table** (`table/`): JSON lines of a schema, rows, upserts, actions
  and alerts, drawn by i3tui's table.
- **candles** and **ladder** (`fed_widget.rs`): a candlestick chart and
  a depth ladder, filled the way a table is.

```console
$ imux call pane.open '{"kind": "table", "name": "prices"}'
{"pane":7}
$ ./prices.py | imux stream --send -p 7 feed &
$ imux stream -p 7 events
```

In depth: [the table pane](../table.md), [candles and
ladder](../charts.md), [feed panes](../extending.md#feed-panes).

### A script's panes

`imux::pane(#{ name, title, render, key, … })` in a Rune script defines
a kind of pane; `:open NAME` opens one. Its functions draw it, text or
widgets.

In depth: [scripting](../rune.md), [plugins, step 7](../rune-tutorial.md#7-a-pane-of-text).

### Notes, finders and lists

Not kinds of pane, but parts of the session drawn over it:

| command | file | what it is |
|---|---|---|
| `:note TITLE`, `:notes` | `notes.rs` | notes in your editor, kept in imux's database; the finder lists them |
| `host find` | `find.rs` | one fuzzy search over the panes, their output and the shell's history |
| `host panes` | `status.rs` | the panes and how each is; Tab ticks, Enter brings them here |
| `:input` | `typed_finder.rs` | the input history; Enter pastes one into the focused terminal |
| `:services` | `services.rs` | the extensions and the plugins' services, started and stopped from the list |

In depth: [notes](../guide/notes-and-chat.md),
[input history](../guide/input-history.md#input-history-what-you-typed-and-pasted),
[the extensions](../services.md).

## The command line

![imux's subcommands, by what they are for](../diagrams/crate-imux-commands.svg)

With no command, `imux` attaches to session 0, starting it when it is
not running. `--config FILE` names a config in place of
`$XDG_CONFIG_HOME/imux/config`. Most commands take `-t NAME` for the
session (default: the one they run in, else 0) and, where a pane is
meant, `-p N` (default: the one they run in, else the focused one).

### Sessions

| command | alias | does |
|---|---|---|
| `new [-s NAME] [-d] [--fresh] [--die-with PID] [-- CMD…]` | | starts a session and attaches |
| `attach [-t NAME] [-r] [--view VIEW]` | `a` | attaches to a running session |
| `list [--json]` | `ls` | the running sessions and the saved layouts |
| `kill [-t NAME] [--keep]` | | ends a session, its layout forgotten unless `--keep` |
| `forget NAME…` | | deletes saved layouts (a running session is refused) |
| `rename [-t NAME] TO` | `rename-session` | renames a session |
| `server -s NAME [--fresh] [--die-with PID] [-- CMD…]` | | a session's server in the foreground |

`--die-with` also reads `IMUX_DIE_WITH` for `new`.

### Driving panes

| command | alias | does |
|---|---|---|
| `send-keys [-p N] [-l] KEYS…` | `send` | types into a pane: keys by name (`Enter`, `C-c`, `Ctrl+c`, `Up`, `F5`, `M-x`) or text; `-l` all text |
| `capture [-p N] [-S LINES]` | `capture-pane` | prints what a pane shows, `-S` lines of scrollback first |
| `run LINE…` | `cmd` | runs a line of the command line: `split v`, `workspace 2`, `layout tabbed` |
| `open [-c DIR] [--hold] [-- CMD…]` | `split-window` | a terminal beside the focus; prints its number |
| `popup [-c DIR] [-- CMD…]` | `display-popup` | a floating terminal, gone when its program ends |
| `pane [-p N] LINE…` | | one of a terminal's commands |
| `panes [--json]` | `list-panes` | the session's panes |
| `trigger ACTION [key=value…]` | | a script's action, each parameter read as its type |

```console
$ imux send-keys -t work 'make test' Enter
$ imux capture -t work -p 2 -S 100
$ imux cmd -t work layout tabbed
$ imux trigger deploy env=prod
```

In depth: [sessions from the shell](../guide/sessions.md),
[actions](../rune-actions.md#actions-messages-with-parameters).

### The session

| command | alias | does |
|---|---|---|
| `views` | | the views: who is in each, who follows it, its panes |
| `keys [--conflicts]` | | the keys the config binds, by mode; `--conflicts` only those bound twice, and `$mod` keys shells and editors bind with Alt |
| `reload` | `source-file` | reads the config again |
| `notify [-p N] [-l info\|warn\|error] [--title T] TEXT…` | | posts a notice: on the bar, and the desktop when no one is looking |
| `progress STATE [PERCENT]` | | writes OSC 9;4 to the terminal it runs in: `42`, `busy`, `error 80`, `paused 50`, `done` |
| `history [-k KIND] [-n N] [--json] [WORDS…]` | | searches the input history; KIND is `line`, `paste`, `command` or `snippet` |

```console
$ imux notify --level warn --title build 'tests failed'
$ for i in $(seq 0 10 100); do imux progress "$i"; sleep 1; done; imux progress done
$ imux history -k command -n 20 cargo
```

![The monitor: every pane in progress, in any workspace](../img/monitor.svg)

In depth: [notices and progress](../guide/notices.md#notices-progress-and-running-commands),
[keys and conflicts](../key-design.md#the-conflicts-today).

### Programs: streams, topics, FDC3

| command | alias | does |
|---|---|---|
| `stream [-p N] [--send] STREAM` | | stdin and stdout on a pane's stream: `output`, `input`, `events`, or a channel of any other name |
| `streams [-p N]` | | a pane's streams being read |
| `publish [--json] TOPIC [MESSAGE…]` | `pub` | publishes a message; with no words, each line of stdin |
| `subscribe [--json\|--topic] [-n N] [--ready] TOPIC…` | `sub` | prints what is published under the topics |
| `channel TOPIC…` | | both ways, JSON lines in and out |
| `fdc3 [-p N] VERB` | | the FDC3 agent: `channels`, `join`, `leave`, `current`, `broadcast`, `context`, `listen`, `add`, `remove`, `intents`, `raise`, `result`, `raised` |

```console
$ imux stream -p 2 output | tee build.log
$ imux sub --topic 'build.*'
$ imux pub build.done ok
$ imux fdc3 join red
$ imux fdc3 broadcast '{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}'
$ imux fdc3 raise ViewChart '{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}' --wait 10
```

In depth: [streams](../streams.md), [publish and subscribe](../extending.md#publish-and-subscribe-from-a-shell),
[FDC3](../fdc3.md).

### Services and extensions

| command | does |
|---|---|
| `services` | the kernel's services: their topics and methods |
| `call [--list] METHOD [PARAMS]` | calls a method with JSON parameters (`-`: from stdin); `--list` lists the host's methods and events |
| `api [--markdown]` | the host API: every method with its role, every event |
| `service NAME` | joins the kernel as a service: a JSON object a line on stdin and stdout |
| `ext list\|enable NAME\|disable NAME\|logs NAME` | the extensions' manifests, switched on or off, their output |
| `mcp` | the MCP server, below |

```console
$ imux call pane.read '{"pane": 2}'
$ imux call --list
$ imux ext enable builds
```

In depth: [the kernel and the extensions](../services.md),
[extending imux](../extending.md).

### imux's own extensions

`mesh`, `store`, `fleet`, `dag`, `agents` and `search` are part of the
binary. `imux NAME VERB` switches each, for every verb in
`enable`, `disable`, `start`, `stop`, `status`, `logs`; any other words
go to the extension's own command line, in its own crate (`imux NAME
--help`).

```console
$ imux store enable          # with every session from now, and this one at once
$ imux search start -t work  # in session work only, until it ends
$ imux mesh status
$ imux dag --dry-run plan.toml
```

`enable` writes `~/.config/imux/extensions/NAME.toml` with `autostart =
true`. A session runs them with the very binary it runs, so one started
after an upgrade still speaks the session's protocol. `mesh` and `store`
are cargo features (on by default); a build without one says so.

In depth: [imux's own extensions](../services.md), [the
mesh](../mesh.md), and the crates' pages: [imux-mesh](imux-mesh.md),
[imux-store](imux-store.md), [imux-fleet](imux-fleet.md),
[imux-dag](imux-dag.md), [imux-agents](imux-agents.md),
[imux-search](imux-search.md).

## MCP

`imux mcp` serves the Model Context Protocol on stdin and stdout, a line
of JSON-RPC 2.0 each. It speaks to sessions over their sockets as any
client does, so `imux attach` shows what an agent does.

```json
{ "mcpServers": { "imux": { "command": "imux", "args": ["mcp"] } } }
```

Its tools, by group:

| group | tools |
|---|---|
| sessions | `list_sessions`, `start_session`, `kill_session`, `session_overview` |
| panes | `list_panes`, `read_pane`, `type_text`, `press_keys`, `wait_for`, `open_pane`, `close_pane`, `focus_pane`, `run_command`, `run_shell_command`, `input_history` |
| methods and services | `list_methods`, `call_method`, `list_services`, `start_service`, `stop_service` |
| actions | `list_actions`, `trigger_action` |
| chat and notes | `chat_send`, `chat_read`, `chat_who`, `search_notes`, `read_note`, `save_note` |
| FDC3 | `list_channels`, `broadcast_context`, `raise_intent`, `intent_result` |
| mesh | `mesh_status`, `mesh_join`, `mesh_leave`, `mesh_call`, `mesh_run` |
| agents | `spawn_agent`, `list_agents`, `read_agent`, `answer_agent`, `stop_agent`, `agent_result`, `remove_agent` |
| performance | `perf_graph`, `perf_hot`, `perf_compare` |

`run_shell_command` types a line, waits for the shell's OSC 133 mark
that it ended, and answers with its output, exit code and time; one
command at a time a pane (`mcp/shell.rs`).

In depth: [AI agents (MCP)](../mcp.md).

## The host and its API

The session is the kernel's host (`host.rs`): it publishes events
(`pane.opened`, `pane.exited`, `notice.posted`, …), made only when a
service listens, and answers 57 methods, each with the role it needs
(`api.rs`): `pane.*`, `fdc3.*`, `note.*`, `input.*`, `chat.*`,
`session.*`, `command.*`, `notice.*`, `action.*`, and a few more. `imux
api --markdown` prints them as tables.

```console
$ imux call pane.open '{"kind": "nu", "cwd": "/tmp"}'
$ imux api
```

In depth: [the host API](../extending.md#the-host-api).

## Rune scripts

`~/.config/imux/init.rn`, then `plugins/*.rn` by name, run as a session
starts (`script.rs`). Through the `imux` module a script runs commands,
opens terminals, binds keys, defines commands, adds status-line
segments, hooks events and output, adds panes, starts programs
(`script_program.rs`) and declares services that join the kernel in
imux's process (`script_service.rs`). `:reload` runs them again.

```text
// ~/.config/imux/plugins/hello.rn
pub fn main() {
    imux::define("hello", |args| imux::notify("hello"));
}
```

In depth: [scripting in Rune](../rune.md), [writing
plugins](../rune-tutorial.md).

## What imux binds over i3tui's keys

i3tui's defaults come first; imux reads its own over them (`DEFAULTS` in
`main.rs`), then your config. `imux keys` lists the result.

| key | mode | command | does |
|---|---|---|---|
| `$mod+Shift+c` | any | `host reload` | reads the config again |
| `$mod+Shift+e` | any | `host detach` | detaches; the session runs on |
| `$mod+PageUp` | any | `pane scroll` | the terminal's scrollback |
| `$mod+Shift+i` | any | `pane iterm` | the focused terminal shown as an iterm, or back |
| `$mod+m` | any | `split v; open terminal` | a terminal below |
| `$mod+n` | any | `split h; open terminal` | a terminal beside |
| `Space y` | leader | `pane scroll` | the scrollback |
| `Space /` | leader | `pane search` | a search in it |
| `Space f a` | leader | `host panes` | the panes and how each is |
| `Space f b` | leader | `pane buffers` | the paste buffers |
| `Space t -` | leader | `host hide` | the pane out of this view, running on |
| `Space t b` | leader | `host panes bring` | bring panes here |
| `Space t i` | leader | `open iterm` | an iterm |
| `Space t t` | leader | `open terminal` | a terminal |
| `Space b` | leader | `pane blocks` | walk an iterm's blocks |
| `Space s S` | leader | `host sessions` | choose a session, or name a new one |
| `Space s d` | leader | `host detach` | detach |
| `]` | COMMAND | `pane paste` | paste the last copy |
| `/` | COMMAND | `host find panes` | find a pane |
| `Shift+e` | COMMAND | `host detach` | detach |
| `Return` | VISUAL | `pane scroll` | into the scrollback |
| `/` | VISUAL | `pane search` | search the scrollback |

The leader is `Space` in COMMAND, or `$mod+o` from every mode. A
terminal's commands `:noh` and `:nohlsearch` take a search's marks off.
A terminal and a table are given at least 40 cells across (`min_width
40` in their `pane` blocks).

In depth: [keys](../keys.md), [panes and keys](../guide/panes.md#panes-and-keys).

## The config imux adds

The config is i3's grammar, read by i3tui. imux keeps a few lines for
itself (`own_lines_over` in `main.rs`):

```text
set $scrollback 5000            # lines a terminal keeps (2000 by default)
set $unshown_ttl 7d             # how long a pane no view shows is kept (24h; 0: for ever)
set $mesh_proxy 1080            # ALL_PROXY in new panes, an imux mesh proxy's port (off)
service finder off              # a built-in off: finder, panes, sessions, shell-integration
service dag on                  # one of imux's own on; dag is off unless said
exec-service builds /usr/local/bin/builds-watch --serve   # a program kept running as a service
```

i3tui reads these too, and imux acts on them: `default_pane`,
`iterm_editor`, `editor`, `input-history`, `desktop-notices`,
`speculate`, `option_as_alt`, `glyphs` and `os`.

The first time imux starts with no config, it writes one with every
setting at its default, commented out (`example_config.rs`), and a
`themes/` folder beside it (`amber`, `ember`, `forest`, `light`, `mono`,
`ocean`, `tron`), each read with `include themes/NAME`.

In depth: [config](../guide/config.md#config), [your config](../start/config.md).

## Building

The cargo features: `store`, `mesh` and `models` are on by default;
`piv` adds YubiKeys to the mesh (it needs the PC/SC library). A build
with `--no-default-features` leaves the store and the mesh out.

In depth: [install and build](../install.md), [development](../development.md).
