# Nushell

Two ways to use [Nushell](https://www.nushell.sh) with imux: a pane that runs it,
its tables drawn as imux's, and a plugin, `nu_plugin_imux`, that drives imux
from any Nushell.

## The nushell pane

`:open nu` (or `pane.open {"kind": "nu", "cwd": "/some/folder"}`) opens
a pane that runs [nushell](https://www.nushell.sh). You type lines in a
box at the bottom, as in an iterm. Each line's result is a block above
the box, newest last. A value that is a table (a list of records, a
record, a list) is shown as a [table](table.md): it scrolls and sorts.
For now its menu and row actions are turned off: no `≡`, no row actions. It
never has a status bar. Any other value is shown as text.

![Three lines run in the nushell pane, each result a table above the box](img/nushell.svg)

Each pane has one `nu --mcp` of its own. Lines run in it one after
another, so what a line does stays for the next: `cd`, `let`, `$env`.
The pane needs `nu` on the `PATH`.

### Keys

In the box, the iterm's keys: Enter runs the line, Shift+Enter or
Ctrl+J adds a line, Up and Down go through the lines run before, and `:`
on an empty box opens imux's command line. Ctrl+C with nothing typed
stops the line running. Stopping it ends that `nu`, so the next line
starts a new one, without the variables. Ctrl+L forgets the blocks.
Page Up and Page Down, or the wheel, scroll back.

Ctrl+Up picks the newest block, and the keys then go to it. In a table
block: `j` `k` move, Enter picks a row, `s` sorts. Ctrl+Up and Ctrl+Down step through the
blocks. Escape goes back to the box.

### FDC3

The pane takes part in [FDC3](fdc3.md) as any pane does. Put it on a
channel with `$mod+c` or `imux fdc3 -p N join red`.

* The context it is told (its channel's, or an intent's) is
  `$env.CONTEXT` for the next line:
  `$env.CONTEXT.id.ticker`.
* `follow` (the pane's command, `:follow`) runs the last line again each
  time a context comes. Run something like
  `open prices.csv | where ticker == $env.CONTEXT.id.ticker`, turn
  `follow` on, and pick a quote in another pane on the channel.
* Enter on a table's row broadcasts the row's context on the channel.
  A row with a `type` that has a dot in it is its own context. A row
  with a `ticker` or `symbol` field is an `fdc3.instrument`. Any other
  row is `{"type": "nushell.row", "row": {...}}`.
* A row's actions raise intents with its context: by default `w` Chart
  (`fdc3.ViewChart`), `n` News (`fdc3.ViewNews`) and `o` Instrument
  (`fdc3.ViewInstrument`). `intent KEY INTENT NAME` adds one, or
  replaces the one on that key, for the tables made from then on. The
  actions are kept, but not offered while a table's actions are turned
  off.

### Commands

| command | does |
|---------|------|
| `run <line>` | runs a line, as Enter in the box does |
| `key <keys>` | presses keys in it (`Ctrl+Up j Enter`) |
| `follow [on\|off]` | runs the last line again each time a context comes |
| `intent <key> <intent> <name>` | a row action raising an FDC3 intent |
| `clear` | forgets the blocks |
| `stop` | stops the line running |

`pane.read` gives the blocks as text: each line after `❯`, then what it
came to, with a table's cells a tab apart. `pane.list` reports `cwd`,
`follow`, `running` and the `context` it holds. The pane keeps its
folder, `follow` and actions with the session.

### Limits

nushell's MCP server answers a table of one row as that row's record,
so such a table is shown as a record: names and values. It answers a
program that failed (`^false`) as one that did not, so its block shows ✓.

A pane keeps its newest 200 blocks. A text block keeps its last 2000
lines. A table block keeps 100,000 rows and 64 columns, and shows 12
rows at a time (30 while picked). A value bigger than 16 MiB of JSON is
not shown.

## The plugin: nu_plugin_imux

`nu_plugin_imux` (the crate `imux-nu`) gives [Nushell](https://www.nushell.sh)
commands that drive imux sessions: list and start them, open panes, run
imux's commands, type into a pane, read what it shows, call the
session's methods, and publish and hear messages. Answers come back as
nu's own tables and records, and a topic's messages as a stream, so
nu's `where`, `get`, `first` and `each` work on them.

### Install

The plugin is built for one minor version of Nushell: 0.117 for this
release. It comes in each release's archive beside imux (`nu_plugin_imux`,
but the FreeBSD one's), and from crates.io as the crate `imux-nu`.
Install it, and register it with nu once:

```console
$ cargo install --locked imux-nu                 # or the release archive's nu_plugin_imux
$ nu -c 'plugin add ~/.cargo/bin/nu_plugin_imux'
```

In a nu already running, `plugin use imux` loads it; a new nu loads it
by itself. The plugin runs the imux program for each command: the one
`IMUX_BIN` names, else the `imux` next to the plugin, else `imux` on the
`PATH`.

### The commands

Every command takes `--session` (`-t`). Without it, the command uses the
session nu runs in (from inside a pane), else session 0, as imux's own
commands do.

| Command | What it does |
|---|---|
| `imux sessions` | the sessions, a table: `name`, `state` (`running`, `busy`, `saved`), `panes`, `clients`, `size`, `started` |
| `imux new [name] [command...]` | starts a session, detached; gives its name |
| `imux kill [--keep]` | ends a session (`--keep` keeps its layout for `imux new`) |
| `imux panes` | a session's panes, a table, as `imux panes --json` |
| `imux open [command...] [--cwd] [--hold]` | opens a terminal beside the focused pane; gives its number |
| `imux run <line>` | runs a line of imux's command line: `split v`, `workspace 2`, `layout tabbed` |
| `imux send [text] [--pane] [--enter]` | types text into a pane (or what is piped in); `--enter` presses Enter after it |
| `imux keys <keys...> [--pane]` | presses keys by name: `Enter`, `C-c`, `Up`, `F5` |
| `imux read [--pane] [--scrollback N]` | what a pane shows, as text |
| `imux focus <pane>` | focuses a pane |
| `imux call <method> [params]` | calls one of the session's methods (`imux api` lists them) with a record; gives its answer |
| `imux pub <topic> [message]` | publishes a message (or what is piped in): text as it is, anything else as JSON |
| `imux sub <topics...> [--count N]` | the messages published under the topics, as they come: a stream of `{topic, data}` |
| `imux notify <text> [--level] [--title] [--pane]` | posts a notice |

`help imux sub` and the others show each command's flags and examples.

### Examples

```nu
# The sessions running, and their panes.
imux sessions | where state == running
imux panes -t work | select pane title

# A test run in a pane of its own, and its failures read back.
let pane = (imux open -t work)
imux send -t work -p $pane -e 'cargo test'
imux sub -t work pane.failed | first
imux read -t work -p $pane -S 500 | lines | where $it =~ FAILED

# A method called with a record, its answer a record.
imux call pane.read {pane: 1, scrollback: 50} | get text

# Messages both ways.
imux pub build.done {crate: imux, ok: true}
imux sub 'build.*' -n 3 | get data
```

`imux sub` keeps reading until it is stopped: `first`, `take` and
`--count` stop it, and so does Ctrl+C. Its subscription ends with it; after
`first` or `take`, when the topic's next message comes.
