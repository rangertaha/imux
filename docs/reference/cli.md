# The imux program

Every command of the `imux` program, grouped by what it is for, each with
its usage and options as `imux COMMAND --help` prints them. The commands
typed after `:` inside imux are in [commands](commands.md).

<!-- Made from imux's own help: make cli-reference -->

| group | commands |
|---|---|
| [Sessions](#sessions) | `new`, `tutor`, `attach`, `list`, `kill`, `forget`, `rename`, `views`, `backup`, `restore`, `state`, `server` |
| [Panes](#panes) | `open`, `popup`, `panes`, `pane`, `send-keys`, `capture`, `run`, `keys`, `reload`, `trigger` |
| [Programs and services](#programs-and-services) | `stream`, `streams`, `service`, `services`, `call`, `api`, `ext`, `publish`, `subscribe`, `channel` |
| [Signals](#signals) | `notify`, `progress`, `fdc3` |
| [History](#history) | `history`, `search`, `store`, `notes-export` |
| [Automation and agents](#automation-and-agents) | `dag`, `agents`, `mcp` |
| [Networking](#networking) | `mesh`, `cloud`, `cp`, `forward`, `fleet` |

## Sessions

Start, attach, list and end sessions.

### `imux new`

Starts a session, and attaches to it

```text
Usage: imux new [OPTIONS] [COMMAND]...

Arguments:
  [COMMAND]...  The program its first pane runs; the shell when none

Options:
      --config <FILE>   A config in i3's grammar, read over the defaults when a session starts
                        [default: `$XDG_CONFIG_HOME/imux/config`]
  -s, --session <NAME>  Its name [default: the first free number]
  -d, --detached        Start it without attaching
      --fresh           Start afresh, forgetting a layout saved under its name
      --die-with <PID>  End the session, its layout forgotten, when process PID ends (a test's, a
                        script's: its sessions go with it) [env: IMUX_DIE_WITH=]
  -h, --help            Print help
```

### `imux tutor`

Teaches imux, a lesson at a time: in a session of its own, or in this one on a free workspace

```text
Usage: imux tutor [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

### `imux attach`

Attaches to a running session

```text
Usage: imux attach [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  Its name [default: 0]
  -r, --read-only      Watch only: keys do nothing but `q` or Escape, which detach
      --view <VIEW>    The view to arrange and see the panes in, by name: made if new [default: the
                       session's first, its starter's]
  -h, --help           Print help
```

### `imux list`

Lists the running sessions, and the saved layouts `new` restores

```text
Usage: imux list [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
      --json           As JSON: a list of `{"name", "state"}` (`running`, `busy`, `saved`), a
                       running one's `panes`, `clients`, `size` and `started` (Unix seconds) too
  -h, --help           Print help
```

### `imux kill`

Ends a session and every program in it, its saved layout forgotten

```text
Usage: imux kill [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
      --keep           Keep its layout, for `new` to bring back
  -h, --help           Print help
```

### `imux forget`

Forgets saved sessions: their layouts, which `new` would restore, deleted (a running session is refused: kill it first)

```text
Usage: imux forget [OPTIONS] <NAMES>...

Arguments:
  <NAMES>...  The saved sessions, by name, as `ls` lists them

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

### `imux rename`

Renames a session

```text
Usage: imux rename [OPTIONS] <TO>

Arguments:
  <TO>  Its new name

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux views`

Lists a session's views: who is in each, who follows it, its panes

```text
Usage: imux views [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux backup`

Writes what imux keeps to one file, sealed with a passphrase: the layouts, notes, history, settings and keys, for `restore`

```text
Usage: imux backup [OPTIONS] <FILE>

Arguments:
  <FILE>  The file to write; one there is never written over

Options:
      --config <FILE>     A config in i3's grammar, read over the defaults when a session starts
                          [default: `$XDG_CONFIG_HOME/imux/config`]
      --passphrase-stdin  Read the passphrase from stdin's first line, not the terminal
  -h, --help              Print help
```

### `imux restore`

Puts back what `backup` wrote (every session ended first)

```text
Usage: imux restore [OPTIONS] <FILE>

Arguments:
  <FILE>  The backup

Options:
      --config <FILE>     A config in i3's grammar, read over the defaults when a session starts
                          [default: `$XDG_CONFIG_HOME/imux/config`]
      --list              Say what is in it, and change nothing
      --replace           Put it in place of what is here, which is set aside
      --keep-config       Leave the config folder here as it is
      --passphrase-stdin  Read the passphrase from stdin's first line, not the terminal
  -h, --help              Print help
```

### `imux state`

What imux keeps on this machine

```text
Usage: imux state [OPTIONS] <COMMAND>

Commands:
  clean  Lists the files an older imux kept things in, moved since into the database or the keychain
         (`NAME.moved`), and deletes them once you say so. A key the keychain does not have stays
  help   Print this message or the help of the given subcommand(s)

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

#### `imux state clean`

Lists the files an older imux kept things in, moved since into the database or the keychain (`NAME.moved`), and deletes them once you say so. A key the keychain does not have stays

```text
Usage: imux state clean [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
      --yes            Delete them without asking
  -h, --help           Print help
```

### `imux server`

Runs a session's server in the foreground (what `new` starts in the background): for a service manager, as systemd's imux@.service

```text
Usage: imux server [OPTIONS] --session <NAME> [COMMAND]...

Arguments:
  [COMMAND]...  The program its first pane runs; the shell when none

Options:
      --config <FILE>   A config in i3's grammar, read over the defaults when a session starts
                        [default: `$XDG_CONFIG_HOME/imux/config`]
  -s, --session <NAME>  The session's name
      --fresh           Start afresh, forgetting a layout saved under its name
      --die-with <PID>  End the session, its layout forgotten, when process PID ends [env:
                        IMUX_DIE_WITH=]
  -h, --help            Print help
```

## Panes

Drive a session's panes from a shell or a script, as tmux's commands do.

### `imux open`

Opens a terminal in a session, beside its focused pane; prints its number

```text
Usage: imux open [OPTIONS] [COMMAND]...

Arguments:
  [COMMAND]...  The program it runs; the shell when none

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -c, --cwd <CWD>      Where it starts
      --hold           The pane stays when its program ends, showing how it ended
  -h, --help           Print help
```

### `imux popup`

Opens a terminal floating over a session's panes, gone when its program ends, as tmux's display-popup

```text
Usage: imux popup [OPTIONS] [COMMAND]...

Arguments:
  [COMMAND]...  The program it runs; the shell when none

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -c, --cwd <CWD>      Where it starts
  -h, --help           Print help
```

### `imux panes`

Lists a session's panes

```text
Usage: imux panes [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
      --json           As JSON
  -h, --help           Print help
```

### `imux pane`

Runs one of a terminal pane's commands in it: `scroll`, `search`, `nohl`, `paste`, `buffers`, `send TEXT`, `key KEYS`, `clear`, `edit`

```text
Usage: imux pane [OPTIONS] <LINE>...

Arguments:
  <LINE>...  The command

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

### `imux send-keys`

Types into a pane: each word a key by name (Enter, C-c, Ctrl+c, Up, F5, M-x) or text, as tmux's send-keys

```text
Usage: imux send-keys [OPTIONS] <KEYS>...

Arguments:
  <KEYS>...  The keys and text, in turn

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -l, --literal        Every word is text, none a key
  -h, --help           Print help
```

### `imux capture`

Prints what a pane shows, as tmux's capture-pane -p does (here it always prints: `-p N` names the pane, `-S N` is N lines back)

```text
Usage: imux capture [OPTIONS]

Options:
      --config <FILE>            A config in i3's grammar, read over the defaults when a session
                                 starts [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>            The session [default: this one, else 0]
  -p, --pane <PANE>              The pane, by number [default: the one this runs in, else the
                                 focused one]
  -S, --scrollback <SCROLLBACK>  Lines of scrollback before the screen [default: 0]
  -h, --help                     Print help
```

### `imux run`

Runs a line of the command line in a session: `split v`, `workspace 2`, `layout tabbed`, `kill`

```text
Usage: imux run [OPTIONS] <LINE>...

Arguments:
  <LINE>...  The line

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux keys`

Lists the keys the config binds, by mode

```text
Usage: imux keys [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
      --conflicts      Only what may get in the way: keys bound twice in the config, and `$mod` keys
                       a shell or an editor binds with Alt
  -h, --help           Print help
```

### `imux reload`

Reads a session's config again

```text
Usage: imux reload [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux trigger`

Triggers a script's action (`imux::action`) with its parameters, each `key=value`, read as its type: `imux trigger deploy env=prod`

```text
Usage: imux trigger [OPTIONS] <ACTION> [PARAMS]...

Arguments:
  <ACTION>     The action
  [PARAMS]...  Its parameters: key=value

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

## Programs and services

Read and write panes' streams, join the kernel, publish and subscribe.

### `imux stream`

Connects stdin and stdout to a pane's stream: `output` (what its program writes), `input` (typed into it), `events` (JSON lines: title, bell, failed, exit), or a channel of any other name, shared by every program connected to it

```text
Usage: imux stream [OPTIONS] <STREAM>

Arguments:
  <STREAM>  The stream

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
      --send           Only write stdin to it, ending with stdin
  -h, --help           Print help
```

### `imux streams`

Lists a pane's streams that programs are reading

```text
Usage: imux streams [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

### `imux service`

Joins the session's kernel as a service: stdin and stdout carry its messages, a JSON object a line (`{"subscribe":{"topics":["pane.*"]}}`)

```text
Usage: imux service [OPTIONS] <SERVICE>

Arguments:
  <SERVICE>  The service's name

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux services`

Lists the session kernel's services: their topics and methods

```text
Usage: imux services [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux call`

Calls a kernel method (`pane.list`, `pane.read`, a service's own) with JSON parameters; prints the answer

```text
Usage: imux call [OPTIONS] [METHOD] [PARAMS]

Arguments:
  [METHOD]  The method
  [PARAMS]  Its parameters, as JSON; `-` reads them from stdin (what should not be on a command
            line, where `ps` shows it) [default: {}]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
      --list           List the host's methods and events instead, as `imux api` does (a service's
                       own are not among them)
  -h, --help           Print help
```

### `imux api`

Prints the host API: every method a service may call, with the role it needs, and every event

```text
Usage: imux api [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
      --markdown       As Markdown tables (what docs/extending.md holds)
  -h, --help           Print help
```

### `imux ext`

Extensions: list them, switch them on or off, read their logs

```text
Usage: imux ext [OPTIONS] <COMMAND>

Commands:
  list     The extensions' manifests, and which run in the session
  enable   Starts an extension with every session (autostart = true)
  disable  Stops starting an extension (autostart = false), and stops it
  logs     Prints an extension's output in the session
  help     Print this message or the help of the given subcommand(s)

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

#### `imux ext list`

The extensions' manifests, and which run in the session

```text
Usage: imux ext list [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

#### `imux ext enable`

Starts an extension with every session (autostart = true)

```text
Usage: imux ext enable [OPTIONS] <EXTENSION>

Arguments:
  <EXTENSION>  The extension

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

#### `imux ext disable`

Stops starting an extension (autostart = false), and stops it

```text
Usage: imux ext disable [OPTIONS] <EXTENSION>

Arguments:
  <EXTENSION>  The extension

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

#### `imux ext logs`

Prints an extension's output in the session

```text
Usage: imux ext logs [OPTIONS] <EXTENSION>

Arguments:
  <EXTENSION>  The extension

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

### `imux publish`

Publishes a message under a topic, for the programs subscribed to it (`imux subscribe`, services, extensions): the words given, or each line stdin reads

```text
Usage: imux publish [OPTIONS] <TOPIC> [MESSAGE]...

Arguments:
  <TOPIC>       The topic: a word, dots between its parts (`chat`, `build.done`)
  [MESSAGE]...  The message [default: each line of stdin, a message each]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
      --json           The message is JSON (an object, a number), not text
  -h, --help           Print help
```

### `imux subscribe`

Prints the messages published under topics, as they come: `chat`, `build.*`, `*` (the session's own events too: `pane.*`)

```text
Usage: imux subscribe [OPTIONS] <TOPICS>...

Arguments:
  <TOPICS>...  The topics

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
      --json           Each message as a JSON line: `{"topic": …, "data": …}`
      --topic          Each message after its topic and a space
  -n, --count <COUNT>  Stop after this many messages
      --ready          Say `ready` on stderr once subscribed: what is published after it is heard
  -h, --help           Print help
```

### `imux channel`

A channel both ways, as JSON lines: what is published under the topics comes out (`{"topic": …, "data": …}`), and each such line read in is published (its topic one of the channel's); what it publishes itself does not come back

```text
Usage: imux channel [OPTIONS] <TOPICS>...

Arguments:
  <TOPICS>...  The topics (`crew.*`)

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -h, --help           Print help
```

## Signals

Tell the session and the person how things are going.

### `imux notify`

Posts a notice: counted on the session's bar (⚑), and told to the desktop when no one is looking. From inside a pane, about that pane

```text
Usage: imux notify [OPTIONS] <TEXT>...

Arguments:
  <TEXT>...  What it says

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane it is about, by number [default: the one this runs in, else none]
  -l, --level <LEVEL>  How much it asks for attention: info, warn or error [default: info]
      --title <TITLE>  Its title
  -h, --help           Print help
```

### `imux progress`

Shows how far a script has got on its pane's top line (OSC 9;4, written to the terminal it runs in): `imux progress 42`, `busy`, `error 80`, `paused 50`, `done`

```text
Usage: imux progress [OPTIONS] <STATE> [PERCENT]

Arguments:
  <STATE>    A percent (0 to 100), or busy, error, paused or done
  [PERCENT]  The percent an error or a pause stopped at

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

### `imux fdc3`

FDC3: context channels and intents between panes and programs (`imux fdc3 join red`, `broadcast`, `listen`, `raise`). From inside a pane, about that pane

```text
Usage: imux fdc3 [OPTIONS] <COMMAND>

Commands:
  channels   The channels, each with the panes on it
  join       Puts the pane on a channel (by id or name: `red`, `Red`)
  leave      Takes the pane off its channel
  current    The channel the pane is on
  broadcast  Broadcasts a context on the pane's channel: a JSON object with a `type` (`{"type":
             "fdc3.instrument", "id": {"ticker": "AAPL"}}`); `-` reads it from stdin
  context    The channel's newest context, of a type if named
  listen     Prints what the pane is told, a JSON line each: contexts on its channel, intents raised
             to it (or, with --app, to that app)
  add        Declares that the pane (or --app) handles an intent, for these context types (none:
             any)
  remove     The pane (or --app) no longer handles the intent (any, unnamed)
  intents    The handlers of an intent, or of a context type (either: any)
  raise      Raises an intent with a context (`-`: from stdin); prints its id and handler, or with
             --wait, its result when it comes
  result     A handler's result for raise ID: a context (JSON), or none
  raised     A raise as it stands: its handler, its result once it came
  help       Print this message or the help of the given subcommand(s)

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 channels`

The channels, each with the panes on it

```text
Usage: imux fdc3 channels [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 join`

Puts the pane on a channel (by id or name: `red`, `Red`)

```text
Usage: imux fdc3 join [OPTIONS] <CHANNEL>

Arguments:
  <CHANNEL>  The channel

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 leave`

Takes the pane off its channel

```text
Usage: imux fdc3 leave [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 current`

The channel the pane is on

```text
Usage: imux fdc3 current [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 broadcast`

Broadcasts a context on the pane's channel: a JSON object with a `type` (`{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}`); `-` reads it from stdin

```text
Usage: imux fdc3 broadcast [OPTIONS] <CONTEXT>

Arguments:
  <CONTEXT>  The context

Options:
      --channel <CHANNEL>  On this channel, not the pane's
      --config <FILE>      A config in i3's grammar, read over the defaults when a session starts
                           [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>      The session [default: this one, else 0]
  -p, --pane <PANE>        The pane, by number [default: the one this runs in, else the focused one]
  -h, --help               Print help
```

#### `imux fdc3 context`

The channel's newest context, of a type if named

```text
Usage: imux fdc3 context [OPTIONS] [KIND]

Arguments:
  [KIND]  The context type

Options:
      --channel <CHANNEL>  This channel's, not the pane's
      --config <FILE>      A config in i3's grammar, read over the defaults when a session starts
                           [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>      The session [default: this one, else 0]
  -p, --pane <PANE>        The pane, by number [default: the one this runs in, else the focused one]
  -h, --help               Print help
```

#### `imux fdc3 listen`

Prints what the pane is told, a JSON line each: contexts on its channel, intents raised to it (or, with --app, to that app)

```text
Usage: imux fdc3 listen [OPTIONS]

Options:
      --app <APP>      What app NAME is told, not the pane
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -n, --count <COUNT>  Stop after this many
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 add`

Declares that the pane (or --app) handles an intent, for these context types (none: any)

```text
Usage: imux fdc3 add [OPTIONS] <INTENT> [CONTEXTS]...

Arguments:
  <INTENT>       The intent (`ViewChart`)
  [CONTEXTS]...  The context types it takes

Options:
      --app <APP>      An app's, by name, not the pane's
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 remove`

The pane (or --app) no longer handles the intent (any, unnamed)

```text
Usage: imux fdc3 remove [OPTIONS] [INTENT]

Arguments:
  [INTENT]  The intent

Options:
      --app <APP>      An app's, by name, not the pane's
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 intents`

The handlers of an intent, or of a context type (either: any)

```text
Usage: imux fdc3 intents [OPTIONS]

Options:
      --config <FILE>    A config in i3's grammar, read over the defaults when a session starts
                         [default: `$XDG_CONFIG_HOME/imux/config`]
      --intent <INTENT>  The intent
  -t, --target <NAME>    The session [default: this one, else 0]
  -p, --pane <PANE>      The pane, by number [default: the one this runs in, else the focused one]
      --type <KIND>      The context type
  -h, --help             Print help
```

#### `imux fdc3 raise`

Raises an intent with a context (`-`: from stdin); prints its id and handler, or with --wait, its result when it comes

```text
Usage: imux fdc3 raise [OPTIONS] <INTENT> <CONTEXT>

Arguments:
  <INTENT>   The intent
  <CONTEXT>  The context

Options:
      --config <FILE>      A config in i3's grammar, read over the defaults when a session starts
                           [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>      The session [default: this one, else 0]
      --to-pane <TO_PANE>  To this pane's handler, when several take it
  -p, --pane <PANE>        The pane, by number [default: the one this runs in, else the focused one]
      --to-app <TO_APP>    To this app's handler, when several take it
      --wait <WAIT>        Wait this many seconds for the result
  -h, --help               Print help
```

#### `imux fdc3 result`

A handler's result for raise ID: a context (JSON), or none

```text
Usage: imux fdc3 result [OPTIONS] <ID> [RESULT]

Arguments:
  <ID>      The raise
  [RESULT]  Its result

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

#### `imux fdc3 raised`

A raise as it stands: its handler, its result once it came

```text
Usage: imux fdc3 raised [OPTIONS] <ID>

Arguments:
  <ID>  The raise

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -p, --pane <PANE>    The pane, by number [default: the one this runs in, else the focused one]
  -h, --help           Print help
```

## History

Find what happened and what you typed.

### `imux history`

Searches the input history: what you typed and pasted, the commands your shell ran, your snippets; the newest last

```text
Usage: imux history [OPTIONS] [WORDS]...

Arguments:
  [WORDS]...  Words each entry holds, the options before them

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -t, --target <NAME>  The session [default: this one, else 0]
  -k, --kind <KIND>    Only these: line, paste, command or snippet
  -n, --limit <LIMIT>  How many at most [default: 50]
      --json           Print each entry as JSON, with its time, pane and status
  -h, --help           Print help
```

### `imux search`

Search imux panes' output by meaning: vectors of what panes show, kept in memory, never the text

```text
Usage: imux search [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
      --model <MODEL>     The Model2Vec model: a Hugging Face repo or a local folder; `hash` for
                          hashed words and no model [default: minishlab/potion-base-8M]
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
  -V, --version           Print version
```

### `imux store`

imux's history: runs, the output archive, metrics and the audit log, kept in SQLite through SeaORM

```text
Usage: imux store [OPTIONS]

Options:
  -t, --target <SESSION>             The session [default: the one this runs in, else 0]
      --db <DB>                      The database's folder [default: `$XDG_STATE_HOME/imux/store`]
      --archive-mb <ARCHIVE_MB>      The archive's size cap, in megabytes; 0 is none [default: 200]
      --metrics-days <METRICS_DAYS>  How many days of metrics samples are kept; 0 keeps them for
                                     ever [default: 7]
      --event-days <EVENT_DAYS>      How many days of events are kept; 0 keeps them for ever
                                     [default: 30]
      --input-days <INPUT_DAYS>      How many days of input history (what was typed and pasted, the
                                     commands run, snippets) are kept; 0 keeps it for ever [default:
                                     30]
      --chat-days <CHAT_DAYS>        How many days of the chat's messages are kept; 0 keeps them for
                                     ever [default: 30]
      --perf-hours <PERF_HOURS>      How many hours of the instrumentation's spans are kept; 0 keeps
                                     them for ever [default: 6]
      --imux <IMUX>                  The imux program [default: beside this one, else imux on PATH]
                                     [env: IMUX_BIN=]
  -h, --help                         Print help
  -V, --version                      Print version
```

### `imux notes-export`

Writes every note to a folder, each a Markdown file (`:notes` finds and edits them in a session)

```text
Usage: imux notes-export [OPTIONS] <FOLDER>

Arguments:
  <FOLDER>  The folder; a file there is never written over

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

## Automation and agents

Plans of tasks, agent CLIs, and the MCP server.

### `imux dag`

Runs a DAG of tasks in an imux session: each task in a pane, once what it needs has succeeded

```text
Usage: imux dag [OPTIONS] [PLAN]

Arguments:
  [PLAN]  The plan: a TOML file of [task.NAME] tables

Options:
      --serve             Serve the session as an extension: `:dag PLAN` runs a plan from its
                          command line, its outcome a notice
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
      --dry-run           Print the plan's levels and stop
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
  -V, --version           Print version
```

### `imux agents`

AI agents in imux panes: spawned in worktrees, watched, answered, their results collected; for people and for other agents (MCP)

```text
Usage: imux agents [OPTIONS]

Options:
  -t, --target <SESSION>     The session [default: the one this runs in, else 0]
      --settings <SETTINGS>  The settings [default: `$XDG_CONFIG_HOME/imux/agents.toml`]
      --imux <IMUX>          The imux program [default: beside this one, else imux on PATH] [env:
                             IMUX_BIN=]
  -h, --help                 Print help
  -V, --version              Print version
```

### `imux mcp`

Serves the Model Context Protocol on stdin and stdout, for an AI agent to drive sessions

```text
Usage: imux mcp [OPTIONS]

Options:
      --config <FILE>  A config in i3's grammar, read over the defaults when a session starts
                       [default: `$XDG_CONFIG_HOME/imux/config`]
  -h, --help           Print help
```

## Networking

Other machines: the mesh, files, ports and the fleet.

### `imux mesh`

imux sessions on many machines, over WireGuard: peers allowed by key, roles checked by the node that owns the panes, every request audited

```text
Usage: imux mesh [OPTIONS] [COMMAND]

Commands:
  id        Print this node's peer ID (its key made when there is none), to put in other nodes'
            allow lists
  unlock    Open this node's key, sealed to a `YubiKey`: its PIN asked here (not shown), then a
            touch; the session's node, locked, starts
  invite    An invitation for another machine's node to be peer NAME here: prints a code for `imux
            mesh accept` there (once, for --minutes)
  accept    Accept an invitation (imux mesh invite's code): the inviting node added as a peer here,
            and this one there
  enroll    The same as `imux mesh join CODE`: enroll this node with a fleet CA's issuing node (imux
            mesh ca enroll's code): it signs a certificate for this node's key, which joins the
            network with it and renews it from there
  ca        The fleet's CA: made, and signing certificates (docs/pki.md)
  key       A person's keys: made, shown
  login     A session certificate for this machine's key, signed by a person's: their rights here
            for some hours (docs/pki.md)
  cert      Certificates: shown
  audit     Print the audit log's last lines: every request this machine's nodes answered, or
            refused, a JSON line each
  pnet-key  Print a new private network key (swarm.key): every node of the network names the same
            one (`pnet = "PATH"`); keep it secret
  config    The mesh's configuration as the session's node takes it (the store's while it runs, else
            mesh.toml's): shown, or a file's kept in the store
  peer      A peer of the configuration the store keeps: added or changed, or taken away; the node
            takes it at once
  admit     Let a new machine in: prints a code for `imux mesh join CODE` there, good once. This
            session's node signs its certificate as it joins (its `[ca] issue`; the same as `imux
            mesh ca enroll`)
  join      Join a mesh network, by a code (imux mesh admit's) or by hand: its addresses, its
            private key, its CA and this node's chain, its peers; secrets read from files, kept in
            files of their own (mode 0600), never in the configuration
  leave     Leave the mesh network joined: its addresses, key and CA taken out, its secrets' files
            deleted
  stream    Connect stdin and stdout to a pane's stream on another node: `output` (what its program
            writes), `events`, or `input` (an operator's: stdin typed into it)
  channel   Connect stdin and stdout to a channel on another node: a stream of its own, JSON lines
            both ways (`{"topic": …, "data": …}`): what is published there under the topics comes
            out; each line in is published there, as far as that node lets this one publish
  run       Run a command on another node, as ssh runs one: in a pane of its own there, its output
            here, its exit code this one's
  forward   Forward a port here to a service on another node, as `ssh -L` does: `db1:5432` (the
            node's own localhost), `db1:10.0.0.5:5432`. Each connection made here goes to the node,
            which connects to the service where its `[forward]` lets it; until Ctrl+C. With -R, the
            other way, as `ssh -R`: the node listens on the port, where its `[forward] listen` lets
            it, and each connection to it reaches localhost:LOCAL here
  proxy     A SOCKS5 proxy into the mesh, for a program that takes one (a browser, curl):
            `web1.mesh:8080` is port 8080 on the node web1, its own localhost, where its `[forward]`
            lets it; until Ctrl+C. Give the program `socks5h://`, so names come here and not to DNS
  cp        Copy files to or from another node, as scp does: one side `NODE:PATH` (a peer's name in
            mesh.toml), the other here. Only the chunks the receiving side lacks are sent
  help      Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
      --config <CONFIG>   The mesh's configuration [default: ~/.config/imux/mesh.toml]
      --key <KEY>         The node's key, in a file [default: the system keychain's]
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
  -V, --version           Print version
```

#### `imux mesh id`

Print this node's peer ID (its key made when there is none), to put in other nodes' allow lists

```text
Usage: imux mesh id [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh unlock`

Open this node's key, sealed to a `YubiKey`: its PIN asked here (not shown), then a touch; the session's node, locked, starts

```text
Usage: imux mesh unlock [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh invite`

An invitation for another machine's node to be peer NAME here: prints a code for `imux mesh accept` there (once, for --minutes)

```text
Usage: imux mesh invite [OPTIONS] <NAME>

Arguments:
  <NAME>  Its name here

Options:
      --role <ROLE>        What it may do here: viewer, operator, admin, or none [default: viewer]
      --minutes <MINUTES>  How long the code works, 1 to 60 [default: 15]
  -t, --target <SESSION>   The session [default: the one this runs in, else 0]; before or after the
                           command's name alike
  -h, --help               Print help
```

#### `imux mesh accept`

Accept an invitation (imux mesh invite's code): the inviting node added as a peer here, and this one there

```text
Usage: imux mesh accept [OPTIONS] <CODE>

Arguments:
  <CODE>  The code

Options:
      --name <NAME>       Its name here [default: the one it offers, its host's]
      --role <ROLE>       What it may do here: viewer, operator, admin, or none [default: viewer]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh enroll`

The same as `imux mesh join CODE`: enroll this node with a fleet CA's issuing node (imux mesh ca enroll's code): it signs a certificate for this node's key, which joins the network with it and renews it from there

```text
Usage: imux mesh enroll [OPTIONS] <CODE>

Arguments:
  <CODE>  The code

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh ca`

The fleet's CA: made, and signing certificates (docs/pki.md)

```text
Usage: imux mesh ca [OPTIONS] <COMMAND>

Commands:
  init    Make a root and a fleet CA (software keys, in the CA's folder); print the root's key, for
          `[ca] root` in every node's mesh.toml
  sign    Sign a certificate for a node or a person; print its chain (it, then the CA's), to give
          them
  enroll  Enrollment codes from this session's node, whose `[ca] issue` names the issuing CA: each
          enrolls one server (`imux mesh enroll CODE` there) as node NAME, or NAME-1…NAME-N with
          --count, once, within --hours (docs/pki.md, enrollment)
  revoke  Revoke certificates (by serial) or keys (by peer ID): the CA's signed list written again
          (`revocations` in the CA's folder), to give every node (`imux call mesh.revocations`)
  help    Print this message or the help of the given subcommand(s)

Options:
      --dir <DIR>         The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh ca init`

Make a root and a fleet CA (software keys, in the CA's folder); print the root's key, for `[ca] root` in every node's mesh.toml

```text
Usage: imux mesh ca init [OPTIONS]

Options:
      --root-slot <ROOT_SLOT>  With --pkcs11: the root's slot on the token too (else the root is a
                               software key: in the system keychain, or with --dir in that folder,
                               to keep offline)
      --root-key <FILE>        The root's key, a file there already (the first CA's root.key): the
                               root a second CA is signed by
      --issuing                An issuing CA, for a node to enroll servers with (`[ca] issue`): its
                               key in the keychain (with --dir, a file in that folder), whatever the
                               token holds, the root's slot alone on it
      --days <DAYS>            How long the CA's certificate lasts, 1 to 36500 days [default: 1825,
                               five years; 30 with --issuing]
      --dir <DIR>              The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
      --pkcs11 <PKCS11>        A PKCS#11 module: the key is on a token (a `YubiKey`:
                               `libykcs11.so`), its PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>            The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a
                               CA's, 9a for a person's]
  -t, --target <SESSION>       The session [default: the one this runs in, else 0]; before or after
                               the command's name alike
  -h, --help                   Print help
```

##### `imux mesh ca sign`

Sign a certificate for a node or a person; print its chain (it, then the CA's), to give them

```text
Usage: imux mesh ca sign [OPTIONS] --key <KEY> <KIND> <NAME>

Arguments:
  <KIND>
          Whose

          Possible values:
          - node: A node: its key
          - user: A person: their key

  <NAME>
          Their name (`web1`, `alice`)

Options:
      --key <KEY>
          Their key: `ed25519:…`, `ecdsa:…`, or a node's peer ID

      --role <ROLE>
          The role it gives: none, viewer, operator, admin
          
          [default: viewer]

      --tags <TAGS>
          The nodes it applies to, by tag (all, when none); a node's own tags, for a node

      --sessions <SESSIONS>
          The sessions it is an operator in

      --dir <DIR>
          The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]

      --open <OPEN>
          The command lines it may open panes with (`make test`, or `make *` for any arguments)

      --pkcs11 <PKCS11>
          A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its PIN in
          `IMUX_PKCS11_PIN`

      --publish <PUBLISH>
          The mesh topics it may publish

      --days <DAYS>
          How long it lasts, 1 to 36500 days [default: 90 for a node, 365 for a person]

      --slot <SLOT>
          The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's, 9a for a
          person's]

  -t, --target <SESSION>
          The session [default: the one this runs in, else 0]; before or after the command's name
          alike

  -h, --help
          Print help (see a summary with '-h')
```

##### `imux mesh ca enroll`

Enrollment codes from this session's node, whose `[ca] issue` names the issuing CA: each enrolls one server (`imux mesh enroll CODE` there) as node NAME, or NAME-1…NAME-N with --count, once, within --hours (docs/pki.md, enrollment)

```text
Usage: imux mesh ca enroll [OPTIONS] <NAME>

Arguments:
  <NAME>  The node's name

Options:
      --role <ROLE>       The role its certificate gives: none, viewer, operator, admin [default:
                          viewer]
      --tags <TAGS>       Its tags
      --count <COUNT>     How many codes: NAME-1 to NAME-N
      --hours <HOURS>     How long the codes work, 1 to 24 [default: 1]
      --dir <DIR>         The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh ca revoke`

Revoke certificates (by serial) or keys (by peer ID): the CA's signed list written again (`revocations` in the CA's folder), to give every node (`imux call mesh.revocations`)

```text
Usage: imux mesh ca revoke [OPTIONS] <ITEMS>...

Arguments:
  <ITEMS>...  Serials (hex, as `cert show` shows them) or peer IDs

Options:
      --dir <DIR>         The CA's folder [default: `$XDG_STATE_HOME/imux/mesh/ca`]
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh key`

A person's keys: made, shown

```text
Usage: imux mesh key [OPTIONS] <COMMAND>

Commands:
  new     Make a person's key (P-256, as a `YubiKey` holds them) in a file of its own (mode 0600),
          or (--yubikey) on the `YubiKey`, in --slot; print its public key, for `ca sign`
  chain   A chain kept on the `YubiKey`, in --slot's certificate: `put` one (`ca sign`'s, for the
          key there), `show` the one there
  slots   What each PIV slot of the `YubiKey` holds: a key, a certificate, a chain
  show    Print a key's public key: a file's, or (--pkcs11) a token's
  list    This node's keys: the keychain's, the store's (sealed) and the state folder's
  export  Write this node's key, open, to a new file (mode 0600): to move it to another machine, or
          keep it somewhere safe
  rotate  Give this node a new key its peers follow it to: each is handed it over, signed by both
          keys, now and as it connects; the node runs the old key until it restarts (imux mesh stop;
          imux mesh start)
  import  Make the key in a file this node's (sealed to the `YubiKey` when one is set up). Its peer
          ID changes: peers know it by the old one
  token   Keep this node's own key on a `YubiKey` (--pkcs11 MODULE, --slot, 9e by default; ykman piv
          keys generate --touch-policy CACHED 9e): it never leaves it, and signs a day's session
          certificate for a key the node makes at each start (imux mesh unlock: its PIN, a touch).
          Prints its key, for `ca sign node NAME --key`
  seal    Seal this node's key to a `YubiKey` (--pkcs11 MODULE): kept in the store, opened with its
          PIN and a touch; the open key file removed
  help    Print this message or the help of the given subcommand(s)

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key new`

Make a person's key (P-256, as a `YubiKey` holds them) in a file of its own (mode 0600), or (--yubikey) on the `YubiKey`, in --slot; print its public key, for `ca sign`

```text
Usage: imux mesh key new [OPTIONS] [FILE]

Arguments:
  [FILE]  The file (not with --yubikey)

Options:
      --yubikey                      Make it on the `YubiKey`, in --slot: it never leaves it
      --name <NAME>                  Its name in the slot's certificate [default: the slot's]
      --pin-policy <PIN_POLICY>      When the `YubiKey` asks its PIN: never, once (a session),
                                     always [default: once]
      --touch-policy <TOUCH_POLICY>  When it asks a touch: never, always, cached (15 seconds)
                                     [default: always]
      --force                        Put it in place of a key the slot holds (that one gone for
                                     good)
      --serial <SERIAL>              Which `YubiKey`, when more than one is in
      --pkcs11 <PKCS11>              A PKCS#11 module: the key is on a token (a `YubiKey`:
                                     `libykcs11.so`), its PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>                  The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c
                                     for a CA's, 9a for a person's]
  -t, --target <SESSION>             The session [default: the one this runs in, else 0]; before or
                                     after the command's name alike
  -h, --help                         Print help
```

##### `imux mesh key chain`

A chain kept on the `YubiKey`, in --slot's certificate: `put` one (`ca sign`'s, for the key there), `show` the one there

```text
Usage: imux mesh key chain [OPTIONS] <COMMAND>

Commands:
  put   Keep the chain in FILE in --slot's certificate on the `YubiKey`: its PIN and a touch
  show  Print the chain in --slot (--pkcs11 MODULE): no PIN asked
  help  Print this message or the help of the given subcommand(s)

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

###### `imux mesh key chain put`

Keep the chain in FILE in --slot's certificate on the `YubiKey`: its PIN and a touch

```text
Usage: imux mesh key chain put [OPTIONS] <FILE>

Arguments:
  <FILE>  The chain (`ca sign`'s)

Options:
      --serial <SERIAL>   Which `YubiKey`, when more than one is in
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

###### `imux mesh key chain show`

Print the chain in --slot (--pkcs11 MODULE): no PIN asked

```text
Usage: imux mesh key chain show [OPTIONS]

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key slots`

What each PIV slot of the `YubiKey` holds: a key, a certificate, a chain

```text
Usage: imux mesh key slots [OPTIONS]

Options:
      --serial <SERIAL>   Which `YubiKey`, when more than one is in
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key show`

Print a key's public key: a file's, or (--pkcs11) a token's

```text
Usage: imux mesh key show [OPTIONS] [FILE]

Arguments:
  [FILE]  The file

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key list`

This node's keys: the keychain's, the store's (sealed) and the state folder's

```text
Usage: imux mesh key list [OPTIONS]

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key export`

Write this node's key, open, to a new file (mode 0600): to move it to another machine, or keep it somewhere safe

```text
Usage: imux mesh key export [OPTIONS] <FILE>

Arguments:
  <FILE>  The file, made new

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key rotate`

Give this node a new key its peers follow it to: each is handed it over, signed by both keys, now and as it connects; the node runs the old key until it restarts (imux mesh stop; imux mesh start)

```text
Usage: imux mesh key rotate [OPTIONS]

Options:
      --status            Only how far the handover under way has got
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key import`

Make the key in a file this node's (sealed to the `YubiKey` when one is set up). Its peer ID changes: peers know it by the old one

```text
Usage: imux mesh key import [OPTIONS] [FILE]

Arguments:
  [FILE]  The file (as `export` writes, or an old `key`); none: the key a rotation kept and could
          not put in place

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key token`

Keep this node's own key on a `YubiKey` (--pkcs11 MODULE, --slot, 9e by default; ykman piv keys generate --touch-policy CACHED 9e): it never leaves it, and signs a day's session certificate for a key the node makes at each start (imux mesh unlock: its PIN, a touch). Prints its key, for `ca sign node NAME --key`

```text
Usage: imux mesh key token [OPTIONS]

Options:
      --off               Back to the node's key in the state folder
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh key seal`

Seal this node's key to a `YubiKey` (--pkcs11 MODULE): kept in the store, opened with its PIN and a touch; the open key file removed

```text
Usage: imux mesh key seal [OPTIONS] [SLOT]

Arguments:
  [SLOT]  The PIV slot holding the key (ykman piv keys generate --touch-policy ALWAYS 9d), as --slot
          says it [default: 9d]

Options:
      --pkcs11 <PKCS11>   A PKCS#11 module: the key is on a token (a `YubiKey`: `libykcs11.so`), its
                          PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>       The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a CA's,
                          9a for a person's]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh login`

A session certificate for this machine's key, signed by a person's: their rights here for some hours (docs/pki.md)

```text
Usage: imux mesh login [OPTIONS]

Options:
      --user-key <USER_KEY>      The person's key (`imux mesh key new`), unless on a token
      --user-chain <USER_CHAIN>  The person's chain (`imux mesh ca sign user`) [default: the one in
                                 the token's slot, with --pkcs11]
      --hours <HOURS>            How long it lasts, 1 to 8760 hours (a year) [default: 8]
      --role <ROLE>              The role it asks for: never more than the person's [default: admin]
      --out <OUT>                A file the chain goes to [default: kept by imux, as
                                 `kept:session`]: what `[ca] chain` names
      --pkcs11 <PKCS11>          A PKCS#11 module: the key is on a token (a `YubiKey`:
                                 `libykcs11.so`), its PIN in `IMUX_PKCS11_PIN`
      --slot <SLOT>              The key's PIV slot (9a, 9c, 9d, 9e) or `id:HEX` [default: 9c for a
                                 CA's, 9a for a person's]
  -t, --target <SESSION>         The session [default: the one this runs in, else 0]; before or
                                 after the command's name alike
  -h, --help                     Print help
```

#### `imux mesh cert`

Certificates: shown

```text
Usage: imux mesh cert [OPTIONS] <COMMAND>

Commands:
  show  Show a chain's certificates, as JSON
  help  Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh cert show`

Show a chain's certificates, as JSON

```text
Usage: imux mesh cert show [OPTIONS] <FILE>

Arguments:
  <FILE>  The file (a certificate a line, leaf first), or `kept:NAME`

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh audit`

Print the audit log's last lines: every request this machine's nodes answered, or refused, a JSON line each

```text
Usage: imux mesh audit [OPTIONS]

Options:
  -n, --last <LAST>       How many [default: 100]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh pnet-key`

Print a new private network key (swarm.key): every node of the network names the same one (`pnet = "PATH"`); keep it secret

```text
Usage: imux mesh pnet-key [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh config`

The mesh's configuration as the session's node takes it (the store's while it runs, else mesh.toml's): shown, or a file's kept in the store

```text
Usage: imux mesh config [OPTIONS] <COMMAND>

Commands:
  show    Print the configuration the node takes, as mesh.toml's text, and where it is kept
  import  Keep a file's configuration in the store (mesh.toml's, unless named), in place of what it
          keeps, and take it
  help    Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh config show`

Print the configuration the node takes, as mesh.toml's text, and where it is kept

```text
Usage: imux mesh config show [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh config import`

Keep a file's configuration in the store (mesh.toml's, unless named), in place of what it keeps, and take it

```text
Usage: imux mesh config import [OPTIONS] [FILE]

Arguments:
  [FILE]  The file [default: ~/.config/imux/mesh.toml]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh peer`

A peer of the configuration the store keeps: added or changed, or taken away; the node takes it at once

```text
Usage: imux mesh peer [OPTIONS] <COMMAND>

Commands:
  add   Add a peer, or change one: what is given replaces what it had, the rest kept
  rm    Take a peer away: it is disconnected
  help  Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh peer add`

Add a peer, or change one: what is given replaces what it had, the rest kept

```text
Usage: imux mesh peer add [OPTIONS] <NAME>

Arguments:
  <NAME>  Its name

Options:
      --id <ID>           Its peer ID (`imux mesh id` there)
      --role <ROLE>       What it may do here: viewer, operator, admin, or none
      --addr <ADDR>       Where to reach it (a multiaddr); repeat for more
      --tag <TAG>         Its tags (the tree groups by the first); repeat for more
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

##### `imux mesh peer rm`

Take a peer away: it is disconnected

```text
Usage: imux mesh peer rm [OPTIONS] <NAME>

Arguments:
  <NAME>  Its name

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh admit`

Let a new machine in: prints a code for `imux mesh join CODE` there, good once. This session's node signs its certificate as it joins (its `[ca] issue`; the same as `imux mesh ca enroll`)

```text
Usage: imux mesh admit [OPTIONS] <NAME>

Arguments:
  <NAME>  The node's name

Options:
      --role <ROLE>       The role its certificate gives: none, viewer, operator, admin [default:
                          viewer]
      --tags <TAGS>       Its tags
      --count <COUNT>     How many codes: NAME-1 to NAME-N
      --hours <HOURS>     How long the codes work, 1 to 24 [default: 1]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh join`

Join a mesh network, by a code (imux mesh admit's) or by hand: its addresses, its private key, its CA and this node's chain, its peers; secrets read from files, kept in files of their own (mode 0600), never in the configuration

```text
Usage: imux mesh join [OPTIONS] [CODE]

Arguments:
  [CODE]  A code from `imux mesh admit`, which says all the rest

Options:
      --bootstrap <BOOTSTRAP>  A node of it to find the rest by (a multiaddr); repeat for more
      --relay <RELAY>          A relay, for a node behind NAT; repeat for more
      --listen <LISTEN>        Where to listen (a multiaddr); repeat for more [default: as before,
                               else port 4001]
      --pnet-key <PNET_KEY>    The network's private key: a swarm.key file (imux mesh pnet-key)
      --ca-root <CA_ROOT>      The CA's root key, as `imux mesh ca init` printed it
      --ca-most <CA_MOST>      The most a CA-signed peer may be here [default: viewer]
      --chain <CHAIN>          This node's chain from that CA: a file (imux mesh ca sign node)
      --mdns                   Find peers on the LAN too
  -t, --target <SESSION>       The session [default: the one this runs in, else 0]; before or after
                               the command's name alike
  -h, --help                   Print help
```

#### `imux mesh leave`

Leave the mesh network joined: its addresses, key and CA taken out, its secrets' files deleted

```text
Usage: imux mesh leave [OPTIONS]

Options:
      --forget-peers      Forget its peers too
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh stream`

Connect stdin and stdout to a pane's stream on another node: `output` (what its program writes), `events`, or `input` (an operator's: stdin typed into it)

```text
Usage: imux mesh stream [OPTIONS] <NODE> [KIND]

Arguments:
  <NODE>  The node: a peer's name in mesh.toml
  [KIND]  The stream [default: output] [possible values: output, events, input, gate]

Options:
  -p, --pane <PANE>       The pane, by number [default: the focused one]
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh channel`

Connect stdin and stdout to a channel on another node: a stream of its own, JSON lines both ways (`{"topic": …, "data": …}`): what is published there under the topics comes out; each line in is published there, as far as that node lets this one publish

```text
Usage: imux mesh channel [OPTIONS] <NODE> <TOPICS>...

Arguments:
  <NODE>       The node: a peer's name in mesh.toml
  <TOPICS>...  The topics (`crew.*`)

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh run`

Run a command on another node, as ssh runs one: in a pane of its own there, its output here, its exit code this one's

```text
Usage: imux mesh run [OPTIONS] <NODE> -- <COMMAND>...

Arguments:
  <NODE>        The node: a peer's name in mesh.toml
  <COMMAND>...  The command

Options:
  -T, --tty               Stdin to it too, the terminal raw meanwhile (`-T`: `-t` is the session, as
                          everywhere)
      --cwd <CWD>         The folder to run it in, there
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh forward`

Forward a port here to a service on another node, as `ssh -L` does: `db1:5432` (the node's own localhost), `db1:10.0.0.5:5432`. Each connection made here goes to the node, which connects to the service where its `[forward]` lets it; until Ctrl+C. With -R, the other way, as `ssh -R`: the node listens on the port, where its `[forward] listen` lets it, and each connection to it reaches localhost:LOCAL here

```text
Usage: imux mesh forward [OPTIONS] <TO> [LOCAL]

Arguments:
  <TO>     NODE:PORT, NODE:HOST:PORT or NODE:unix:PATH (with -R: where the node listens)
  [LOCAL]  The port or socket here [default: the service's port, with -R the node's]

Options:
      --bind <BIND>       The address to listen on here [default: 127.0.0.1]
  -R, --reverse           A port on the node reaching a service here (`ssh -R`)
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh proxy`

A SOCKS5 proxy into the mesh, for a program that takes one (a browser, curl): `web1.mesh:8080` is port 8080 on the node web1, its own localhost, where its `[forward]` lets it; until Ctrl+C. Give the program `socks5h://`, so names come here and not to DNS

```text
Usage: imux mesh proxy [OPTIONS] [LOCAL]

Arguments:
  [LOCAL]  The port or socket here [default: 1080]

Options:
      --bind <BIND>       The address to listen on here [default: 127.0.0.1]
      --via <NODE>        Every address but NODE.mesh through this node (without it they are
                          refused)
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

#### `imux mesh cp`

Copy files to or from another node, as scp does: one side `NODE:PATH` (a peer's name in mesh.toml), the other here. Only the chunks the receiving side lacks are sent

```text
Usage: imux mesh cp [OPTIONS] <FROM> <TO>

Arguments:
  <FROM>  What to copy: a file or folder here, or `NODE:PATH`
  <TO>    Where to: a folder takes it inside, else it is the new name

Options:
  -f, --force             Replace a file there with other content
      --from <NODE>       Another node to take chunks from too, when pulling: each node a share of
                          each large file, at once (it answers from files it has sent or taken, in
                          folders it shares)
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

### `imux cloud`

Relays for your mesh on Google Cloud, made with OpenTofu.

```text
Nothing is made, changed or removed before you have seen it and said yes.

Usage: imux cloud [OPTIONS] <COMMAND>

Commands:
  init      Say which project the relays go in, and where their imux comes from
  get-tofu  Download the OpenTofu it works with, for a machine that has none
  add       Add relays
  list      The relays there are [alias: ls]
  remove    Take relays away
  destroy   Take away everything it made
  help      Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>
          The session whose mesh it is [default: the one this runs in, else 0]

      --imux <IMUX>
          The imux program [default: beside this one, else imux on PATH]
          
          [env: IMUX_BIN=]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

#### `imux cloud init`

Say which project the relays go in, and where their imux comes from

```text
They serve the nodes the session's CA certified. You log in with Google's own tool first (`gcloud
auth login`): imux keeps no login

Usage: imux cloud init [OPTIONS] --project <PROJECT> <--image|--archive <URL#SHA256>>

Options:
      --project <PROJECT>
          The Google Cloud project

  -t, --target <SESSION>
          The session whose mesh it is [default: the one this runs in, else 0]

      --image
          The image made in the project with Packer (infra/gcp-relay/image)

      --imux <IMUX>
          The imux program [default: beside this one, else imux on PATH]
          
          [env: IMUX_BIN=]

      --archive <URL#SHA256>
          A release's archive for Linux on x86-64: its https:// address, `#` and its SHA-256

  -h, --help
          Print help (see a summary with '-h')
```

#### `imux cloud get-tofu`

Download the OpenTofu it works with, for a machine that has none

```text
One version, checked against its published SHA-256, for imux alone: nothing is installed. In a
terminal the other commands offer it

Usage: imux cloud get-tofu [OPTIONS]

Options:
  -t, --target <SESSION>
          The session whose mesh it is [default: the one this runs in, else 0]

      --imux <IMUX>
          The imux program [default: beside this one, else imux on PATH]
          
          [env: IMUX_BIN=]

  -h, --help
          Print help (see a summary with '-h')
```

#### `imux cloud add`

Add relays

```text
Usage: imux cloud add [OPTIONS] <COMMAND>

Commands:
  relay  A relay in each place named: us, eu, asia, au, br, in, jp, uk, za, or NAME=REGION
  help   Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>  The session whose mesh it is [default: the one this runs in, else 0]
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
```

##### `imux cloud add relay`

A relay in each place named: us, eu, asia, au, br, in, jp, uk, za, or NAME=REGION

```text
Run again to finish one that was interrupted.

Usage: imux cloud add relay [OPTIONS] <PLACES>...

Arguments:
  <PLACES>...
          Where

Options:
  -t, --target <SESSION>
          The session whose mesh it is [default: the one this runs in, else 0]

      --yes
          Without asking

      --imux <IMUX>
          The imux program [default: beside this one, else imux on PATH]
          
          [env: IMUX_BIN=]

  -h, --help
          Print help (see a summary with '-h')
```

#### `imux cloud list`

The relays there are

```text
Usage: imux cloud list [OPTIONS]

Options:
  -t, --target <SESSION>  The session whose mesh it is [default: the one this runs in, else 0]
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
```

#### `imux cloud remove`

Take relays away

```text
Usage: imux cloud remove [OPTIONS] <NAMES>...

Arguments:
  <NAMES>...  Their names

Options:
  -t, --target <SESSION>  The session whose mesh it is [default: the one this runs in, else 0]
      --yes               Without asking
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
```

#### `imux cloud destroy`

Take away everything it made

```text
Usage: imux cloud destroy [OPTIONS]

Options:
  -t, --target <SESSION>  The session whose mesh it is [default: the one this runs in, else 0]
      --yes               Without asking
      --imux <IMUX>       The imux program [default: beside this one, else imux on PATH] [env:
                          IMUX_BIN=]
  -h, --help              Print help
```

### `imux cp`

Copy files to or from another node, as scp does: one side `NODE:PATH` (a peer's name in mesh.toml), the other here. Only the chunks the receiving side lacks are sent

```text
Usage: imux mesh cp [OPTIONS] <FROM> <TO>

Arguments:
  <FROM>  What to copy: a file or folder here, or `NODE:PATH`
  <TO>    Where to: a folder takes it inside, else it is the new name

Options:
  -f, --force             Replace a file there with other content
      --from <NODE>       Another node to take chunks from too, when pulling: each node a share of
                          each large file, at once (it answers from files it has sent or taken, in
                          folders it shares)
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

### `imux forward`

Forward a port here to a service on another node, as `ssh -L` does: `db1:5432` (the node's own localhost), `db1:10.0.0.5:5432`. Each connection made here goes to the node, which connects to the service where its `[forward]` lets it; until Ctrl+C. With -R, the other way, as `ssh -R`: the node listens on the port, where its `[forward] listen` lets it, and each connection to it reaches localhost:LOCAL here

```text
Usage: imux mesh forward [OPTIONS] <TO> [LOCAL]

Arguments:
  <TO>     NODE:PORT, NODE:HOST:PORT or NODE:unix:PATH (with -R: where the node listens)
  [LOCAL]  The port or socket here [default: the service's port, with -R the node's]

Options:
      --bind <BIND>       The address to listen on here [default: 127.0.0.1]
  -R, --reverse           A port on the node reaching a service here (`ssh -R`)
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]; before or after the
                          command's name alike
  -h, --help              Print help
```

### `imux fleet`

A fleet of servers in imux panes, over SSH: shells, commands across tagged nodes, remote sessions

```text
Usage: imux fleet [OPTIONS] [COMMAND]

Commands:
  add     Adds a node: one of --ssh, --docker, --mesh, --pod
  tag     Adds tags to a node
  untag   Takes tags from a node
  remove  Removes a node
  reset   Forgets the store's inventory: fleet.toml again
  help    Print this message or the help of the given subcommand(s)

Options:
  -t, --target <SESSION>       The session [default: the one this runs in, else 0]
      --inventory <INVENTORY>  The inventory [default: the store's, once changed there, else
                               `$XDG_CONFIG_HOME/imux/fleet.toml`]
      --imux <IMUX>            The imux program [default: beside this one, else imux on PATH] [env:
                               IMUX_BIN=]
  -h, --help                   Print help
  -V, --version                Print version
```

#### `imux fleet add`

Adds a node: one of --ssh, --docker, --mesh, --pod

```text
Usage: imux fleet add [OPTIONS] <NODE>

Arguments:
  <NODE>  

Options:
      --ssh <SSH>              What ssh takes: user@host, an alias
  -t, --target <SESSION>       The session [default: the one this runs in, else 0]
      --docker <DOCKER>        A container's name
      --mesh <MESH>            A mesh peer
      --pod <POD>              A Kubernetes pod (with --context, --namespace, --container)
      --context <CONTEXT>      
      --namespace <NAMESPACE>  
      --container <CONTAINER>  
      --tag <TAGS>             A tag (again for more)
      --option <OPTIONS>       An option of the program reaching it (again for more): `-p`, `2222`
  -h, --help                   Print help
```

#### `imux fleet tag`

Adds tags to a node

```text
Usage: imux fleet tag [OPTIONS] <NODE> <TAGS>...

Arguments:
  <NODE>     
  <TAGS>...  

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
  -h, --help              Print help
```

#### `imux fleet untag`

Takes tags from a node

```text
Usage: imux fleet untag [OPTIONS] <NODE> <TAGS>...

Arguments:
  <NODE>     
  <TAGS>...  

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
  -h, --help              Print help
```

#### `imux fleet remove`

Removes a node

```text
Usage: imux fleet remove [OPTIONS] <NODE>

Arguments:
  <NODE>  

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
  -h, --help              Print help
```

#### `imux fleet reset`

Forgets the store's inventory: fleet.toml again

```text
Usage: imux fleet reset [OPTIONS]

Options:
  -t, --target <SESSION>  The session [default: the one this runs in, else 0]
  -h, --help              Print help
```
