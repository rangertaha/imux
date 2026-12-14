# Nushell

`nu_plugin_imux` (the crate `imux-nu`) gives [Nushell](https://www.nushell.sh)
commands that drive imux sessions: list and start them, open panes, run
imux's commands, type into a pane, read what it shows, call the
session's methods, and publish and hear messages. Answers come back as
nu's own tables and records, and a topic's messages as a stream, so
nu's `where`, `get`, `first` and `each` work on them.

## Install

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

## The commands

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

## Examples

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
`--count` stop it, and so does Ctrl+C. Its subscription ends with it.
