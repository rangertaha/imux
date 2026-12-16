# imux-nu

`imux-nu` is a [Nushell](https://www.nushell.sh) plugin. It builds the
program `nu_plugin_imux`, which gives nu commands to list and start
imux sessions, open panes, type into them, read what they show, call a
session's methods, and publish and hear messages. Answers come back as
nu tables and records, and a topic's messages as a stream, so `where`,
`get`, `first` and `each` work on them.

It sits outside the session. Each command runs the `imux` program
(`imux list --json`, `imux call`, `imux subscribe --json`, …) and turns
what it prints into nu values. The plugin holds no connection of its
own, so it works with whatever imux it finds.
[nushell.md](../nushell.md) is the guide; this page lists everything
in the crate. The other way round, nu running inside an imux pane, is
[the nushell pane](../nushell.md#the-nushell-pane).

![nu runs nu_plugin_imux; each command runs the imux program, its JSON made nu values](../diagrams/crate-imux-nu-flow.svg)

## Install

The plugin works with one minor version of nu: the `nu-plugin` and
`nu-protocol` crates it is built on are 0.117, so it is for nu 0.117.

```console
$ cargo install --locked imux-nu
$ nu -c 'plugin add ~/.cargo/bin/nu_plugin_imux'
```

In a nu already running, `plugin use imux` loads it; a new nu loads it
by itself.

The imux program it runs is the one `IMUX_BIN` names (when not empty),
else `imux` in the plugin's own folder, else `imux` on the `PATH`.

## The commands

All are in nu's `imux` category: `help imux sub` shows one's flags and
examples. Every
command but `imux sessions` and `imux new` takes `--session` (`-t`):
the session, by default the one this nu runs in (`IMUX_SESSION`), else
`0`.

| command | input → output | runs | what it does |
|---|---|---|---|
| `imux sessions` | nothing → table | `imux list --json` | the sessions: running ones, and saved ones `imux new` restores |
| `imux new [name] [command...]` | nothing → string | `imux new -d` | starts a session, detached; gives its name |
| `imux kill [--keep]` | nothing → nothing | `imux kill` | ends a session and every program in it |
| `imux panes` | nothing → table | `imux panes --json` | a session's panes: number, title, kind, its program's status |
| `imux open [command...] [--cwd] [--hold]` | nothing → int | `imux open` | opens a terminal beside the focused pane; gives its number |
| `imux run <line>` | nothing → nothing | `imux run` | runs a line of imux's command line |
| `imux send [text] [--pane] [--enter]` | nothing or string → nothing | `imux call pane.type` | types text into a pane's program |
| `imux keys [keys...] [--pane]` | nothing → nothing | `imux send-keys` | presses keys by name |
| `imux read [--pane] [--scrollback]` | nothing → string | `imux capture` | what a pane shows, as text |
| `imux focus <pane>` | nothing → nothing | `imux call pane.focus` | focuses a pane, showing its workspace |
| `imux call <method> [params]` | nothing or record → any | `imux call` | calls a method of the session's kernel |
| `imux pub <topic> [message]` | any → nothing | `imux publish` | publishes a message under a topic |
| `imux notify <text> [--level] [--title] [--pane]` | nothing → nothing | `imux notify` | posts a notice |
| `imux sub [topics...] [--count]` | nothing → list of records | `imux subscribe --json` | the messages under the topics, as they come |

A command that fails shows what imux said on stderr, labelled
"imux said so" at the command.

### imux sessions

A table with `name` and `state` (`running`, `busy`, `saved`); a running
session also has `panes`, `clients`, `size` (`[columns, rows]`) and
`started` (Unix seconds).

```nu
imux sessions | where state == running
```

### imux new

| argument | what it is |
|---|---|
| `name` | its name; the first free number when left out |
| `command...` | what its first pane runs; the shell when none |

Gives the session's name. Unnamed, it is the one that was not listed
before.

```nu
imux new build cargo watch
let s = (imux new)
```

### imux kill

| flag | what it does |
|---|---|
| `-t`, `--session` | the session |
| `--keep` | keep its layout, for `imux new` to bring back |

```nu
imux kill -t build
```

### imux panes

The session's panes, as `imux panes --json` gives them.

```nu
imux panes | where status.exit_code? != null
imux panes -t work | select pane title
```

### imux open

| argument or flag | what it is |
|---|---|
| `command...` | the program and its arguments; the shell when none |
| `-c`, `--cwd` | where it starts |
| `--hold` | the pane stays when its program ends |

Gives the new pane's number.

```nu
let pane = (imux open -t work htop)
```

### imux run

Runs one line of imux's command line: `split v`, `workspace 2`,
`layout tabbed`. Gives what the line printed, if anything.

```nu
imux run 'layout tabbed'
```

### imux send

| argument or flag | what it is |
|---|---|
| `text` | the text; what is piped in when left out |
| `-p`, `--pane` | the pane; the focused one when left out |
| `-e`, `--enter` | press Enter after it |

The text is typed as given: a newline in it runs a line. Its text goes
to `imux call pane.type` on stdin, never on a command line `ps` shows.

```nu
imux send -p 2 -e 'cargo test'
open notes.txt | imux send
```

### imux keys

Keys by name, as `imux send-keys` reads them: `Enter`, `C-c`, `Ctrl+c`,
`Up`, `F5`, `M-x`. `-p` names the pane. With no keys it does nothing.

```nu
imux keys -p 2 C-c
```

### imux read

| flag | what it is |
|---|---|
| `-p`, `--pane` | the pane; the focused one when left out |
| `-S`, `--scrollback` | lines of scrollback before the screen |

```nu
imux read -p 2 -S 200 | lines | where $it =~ error
```

### imux focus

```nu
imux focus 3
```

### imux call

| argument | what it is |
|---|---|
| `method` | the method: `pane.list`, `pane.read`, a service's own (`imux api` lists the session's) |
| `params` | a record of parameters; what is piped in when left out, else none |

The parameters go as JSON on stdin. Records, lists, text, numbers,
booleans and nothing turn into JSON; a filesize, a duration or a date
goes as nu writes it, as text. A closure or binary is refused, the
error pointing at it. The answer comes back as nu values: objects as
records (their keys in order), arrays as lists, whole numbers as ints.

```nu
imux call pane.read {pane: 1, scrollback: 50} | get text
{name: work} | imux call session.rename
imux call agent.list | where state == needs-person
```

### imux pub

| argument | what it is |
|---|---|
| `topic` | the topic: `build.done`, `chat` |
| `message` | the message; what is piped in when left out |

Text goes as it is; anything else as JSON (`imux publish --json`). The
message goes on stdin, where `imux publish` takes each line as a
message of its own, so text of several lines publishes several
messages.

```nu
imux pub build.done {crate: imux, ok: true}
"deploy started" | imux pub chat
```

### imux notify

| argument or flag | what it is |
|---|---|
| `text` | what it says |
| `-l`, `--level` | `info`, `warn` or `error`; `info` when left out |
| `--title` | its title |
| `-p`, `--pane` | the pane it is about |

A notice is counted on the session's bar, and told to the desktop when
no one is looking.

```nu
imux notify -l warn 'disk almost full'
```

### imux sub

| argument or flag | what it is |
|---|---|
| `topics...` | one or more topics: `build.*`, `chat`, or `*` (the session's own events too: `pane.*`) |
| `-n`, `--count` | stop after this many messages |

A stream of `{topic, data}` records, as messages come. A line that is
not JSON comes as text. The stream keeps reading until it is stopped:
`first`, `take`, `--count` or Ctrl+C. When nu stops reading, the
`imux subscribe` behind it is ended.

```nu
imux sub pane.failed | first
imux sub 'build.*' -n 3 | get data
imux sub 'agent.*' | each {|m| $"($m.topic): ($m.data.agent)" }
```

## A longer example

A test run in a pane of its own, waiting for it to fail, then its
failures read back:

```nu
let pane = (imux open -t work)
imux send -t work -p $pane -e 'cargo test'
imux sub -t work pane.failed | first
imux read -t work -p $pane -S 500 | lines | where $it =~ FAILED
```

## The crate

The crate is a program, not a library. Its modules:

| module | what it holds |
|---|---|
| `main.rs` | the plugin, `Imux`: its version (the crate's) and its commands; served over msgpack |
| `commands.rs` | every command: thirteen that answer one value, and `imux sub`, which streams |
| `program.rs` | finding the imux program, running it, its output read as JSON |
| `json.rs` | JSON to nu values and back |
