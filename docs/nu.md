# The nushell pane

`:open nu` (or `pane.open {"kind": "nu", "cwd": "/some/folder"}`) opens
a pane that runs [nushell](https://www.nushell.sh). You type lines in a
box at the bottom, as in an iterm. Each line's result is a block above
the box, newest last. A value that is a table (a list of records, a
record, a list) is shown as a [table](table.md): it scrolls and sorts.
For now its menu and row actions are turned off: no `M`, no `A`. It
never has a status bar. Any other value is shown as text.

Each pane has one `nu --mcp` of its own. Lines run in it one after
another, so what a line does stays for the next: `cd`, `let`, `$env`.
The pane needs `nu` on the `PATH`.

## Keys

In the box, the iterm's keys: Enter runs the line, Shift+Enter or
Ctrl+J adds a line, Up and Down go through the lines run before, and `:`
on an empty box opens imux's command line. Ctrl+C with nothing typed
stops the line running. Stopping it ends that `nu`, so the next line
starts a new one, without the variables. Ctrl+L forgets the blocks.
Page Up and Page Down, or the wheel, scroll back.

Ctrl+Up picks the newest block, and the keys then go to it. In a table
block: `j` `k` move, Enter picks a row, `s` sorts. Ctrl+Up and Ctrl+Down step through the
blocks. Escape goes back to the box.

## FDC3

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

## Commands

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

## Limits

nushell's MCP server answers a table of one row as that row's record,
so such a table is shown as a record: names and values.

A pane keeps its newest 200 blocks. A text block keeps its last 2000
lines. A table block keeps 100,000 rows and 64 columns, and shows 12
rows at a time (30 while picked). A value bigger than 16 MiB of JSON is
not shown.
