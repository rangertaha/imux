# Writing an extension, in any language

imux is a small core (the multiplexer and its kernel) that programs
outside it extend. An **extension** is a program, in any language, that
joins a session's kernel as a **service**: it hears the session's events,
calls the session's methods, provides methods of its own, reads and
writes panes' streams, and can draw panes of its own. This page is the
contract an extension is written to: **v0** (it may change until imux
1.0; the protocol version says which).

* [Joining a session](#joining-a-session)
* [Messages](#messages)
* [Roles](#roles)
* [The host API](#the-host-api)
* [Streams](#streams)
* [Feed panes](#feed-panes)
* [Commands, keys and the bar](#commands-keys-and-the-bar)
* [Extensions: manifests and lifecycle](#extensions-manifests-and-lifecycle)
* [Reserved interfaces](#reserved-interfaces)
* [Writing one in Python](#writing-one-in-python)

## Joining a session

A session listens on its socket: `$IMUX` inside its panes, else
`$XDG_RUNTIME_DIR/imux/NAME.sock` (`$IMUX_DIR` overrides the folder). On
Windows the socket's file holds `PORT SECRET`: connect to the port on
127.0.0.1 and send the secret and a newline first.

The first message on a connection is a **frame**: a byte `1`, the
payload's length as 4 bytes big-endian, then the JSON

```json
{"Service": {"name": "my-extension"}}
```

From then on the connection carries the kernel's messages, **one JSON
object a line**, each way. The simplest way in is through `imux` itself,
which does the framing and passes the lines through stdin and stdout:

```console
$ imux service my-extension          # -t SESSION; inside a pane, its own session
{"welcome":{"service":3,"session":"work","protocol":0,"role":"admin"}}
```

The kernel speaks first: `welcome` gives the service its number, the
session's name, the protocol version (`0`) and the role it was given.
The service then says `hello`, with its name, the protocol it speaks,
and its capabilities (free words other services can read in
`kernel.services`):

```json
{"hello":{"name":"my-extension","protocol":0,"capabilities":["feed-panes"]}}
```

A service whose connection closes is gone: its subscriptions and methods
with it, and calls waiting on it are answered with an error.

## Messages

To the kernel:

| message | does |
|---|---|
| `{"hello":{"name","protocol","capabilities"}}` | introduces the service |
| `{"subscribe":{"topics":["pane.*"]}}` | sends it events of these topics: exact, `prefix.*`, or `*` |
| `{"unsubscribe":{"topics":[…]}}` | no longer |
| `{"provide":{"methods":["build.status"],"roles"?:{"build.status":"viewer"}}}` | calls of these methods come to it, each from a caller of at least the role `roles` gives it (an `operator` when not named; the kernel refuses less) |
| `{"publish":{"topic","data"}}` | an event, for whoever subscribes |
| `{"call":{"id","method","params","role"?}}` | calls a method: a service's, else the session's; with `role`, as that role when it is below the service's own (for someone it acts for: the mesh, for a peer) |
| `{"reply":{"id","result":{"Ok":…}}}` | answers a call brought to it (`{"Err":"why"}` for a failure) |

From the kernel:

| message | means |
|---|---|
| `{"welcome":{"service","session","protocol","role"}}` | it joined |
| `{"event":{"topic","data"}}` | an event it subscribes to |
| `{"call":{"id","method","params","role"}}` | a call of a method it provides; `role` is the caller's |
| `{"reply":{"id","result"}}` | the answer to its call, with the `id` it gave |
| `{"refused":{"message", "topic"?}}` | something it asked was not allowed; `topic` names a publish refused (that one message dropped, the rest go on) |

A method belongs to the first service to provide it: another that
provides it too is refused while the first stays (an admin's excepted,
which takes it over). A service never receives its own calls or its own
events.

## Roles

Every service has a role; each allows what the one before does and more.

| role | may |
|---|---|
| `viewer` | subscribe; call methods that read (`pane.list`, `pane.read`) |
| `operator` | also call methods that act (type, open, close, run commands); publish its own topics; provide methods of its own |
| `admin` | also publish the session's topics (`session.*`, `client.*`, `pane.*`, `kernel.*`, `notice.*`, `input.*`, `chat.*`, `note.*`, `metrics.*`, `usage.*`, `operator.*`, `perf.*`, `mesh.*`, `action.*`, `fdc3.*`); provide, and so replace, the session's methods; rename and reload the session |

A program that joins through the session's socket is its owner's (the
socket's folder is the owner's alone) and is an `admin`. The host refuses
a call from a role below the method's, and the kernel does the same for a
service's method, by the least role it named when it provided it (an
`operator`'s when it named none: name `viewer` for one that only reads);
a provider sees its caller's role in each call and may refuse more.

## The host API

Any call may name the `view` it acts in (`{"view":"alice", …}`): the
session's panes are one pool, and each attached client arranges them in
a view of its own; without one, a call acts in the view used last (one
named that is not there is an error). The
methods the session answers (those no service provides) and the
events it publishes, each only made when some service subscribes to its
topic. `imux api` prints the same; `imux call METHOD JSON` calls one from
a shell (all but `command.register` and `bar.set`: a command or a bar
segment is an extension's own, so only an extension makes one).

<!-- api:begin -->
| method | role | parameters | answer | does |
|---|---|---|---|---|
| `pane.list` | viewer | `{}` | `[{"pane", "workspace", "title", "name", "description", "kind", "focused", "shown", "views", "status"}]` | every pane of the session's pool, the title its program set and the name it is shown by (the one given, else `zsh 2`), its description (describe, never shown), the views showing it, its status (a terminal's program, whether it runs a command, exit code) |
| `pane.read` | viewer | `{"pane"?, "scrollback"?}` | `{"pane", "text", "alternate"}` | what a pane shows, as text, with scrollback lines before it; `alternate`: its program has the alternate screen (vim, less), whose text it is, with no scrollback |
| `pane.streams` | viewer | `{"pane"?}` | `{"pane", "terminal", "open": [{"stream", "readers"}]}` | a terminal's number and the streams being read |
| `pane.type` | operator | `{"pane"?, "text"}` | `{"pane"}` | types text into a pane's program |
| `pane.keys` | operator | `{"pane"?, "keys": ["Ctrl+c", "Return"]}` | `{"pane"}` | presses keys in a pane's program, by name |
| `pane.open` | operator | `{"kind"?, "command"?, "cwd"?, "env"?, "name"?, "hold"?, "split"?, "gate"?, "restore_gated"?, "keeper"?, "no_echo"?, "owned"?, "beside"?, "size"?, "room"?}` | `{"pane"}` | opens a pane beside the focused one (or after `beside`, when it is tiled on the workspace showing, without going to it first; refused when `beside` is gone): a terminal (the default; a shell with no `cwd` starts in the focused pane's folder), an `iterm` (a terminal typed into from a box below its output), a `feed` pane an extension draws, or any other kind `:open` names (`chat`, a script's pane); `size` [rows, cols] until it is first drawn; `no_echo`: what is fed to its input not echoed (a program feeding it); `gate`: its program waits until its `gate` stream is written to; `restore_gated`: a gated pane brought back from the session's saved layout waits at its gate still (for a caller that keeps a record and opens or closes it), else it comes back running its program (`keeper`: that caller's name, `gate_keeper` in the pane's status once it is back), and a layout exported never keeps a gate; `cwd` must be a folder; `owned`: the calling service's, closed when its connection ends; one there already (the one chat pane) is answered as no one's own, `"owned": false, "existing": true`; `"room": "tabs"`: with no room for it, it opens as a tab: `beside`'s container becomes tabs (beside none, the focused tiled pane and the new one share its place as tabs, which go again once only that pane is left in them), the focus and a pane shown fullscreen left as they are; refused even so, nothing is changed |
| `pane.popup` | operator | `{"command"?, "cwd"?}` | `{"pane"}` | opens a terminal floating over the tiling |
| `pane.errors` | viewer | `{"pane"?}` | `{"panes": [{"pane", "errors", "notices", "matches", "workspace"}], "total"}` | the panes whose programs failed since they were last cleared (a hooked shell's commands, a program's exit), those a warning or error told about weighs on (its weight in notices, until seen), and those with lines matching the watch (:/ PATTERN) not yet seen: one pane's, when given; total counts the errors |
| `usage.read` | viewer | `{}` | `{"panes": [{"pane", "name", "workspace", "score", "visits", "focus_ms", "keys"}], "keys": [{"name", "score", "uses"}], "commands": [...]}` | how each pane, key chord and command is used, as frecency (a score that halves every four hours unused), the most used first |
| `operator.read` | viewer | `{}` | `{"on", "actions", "last", "next": {"hmm": [{"action", "p"}], "chain": [...]}, "accuracy": {"hmm", "chain"}, "hmm": {"states", "vocabulary", "transitions", "belief"}, "speculation": {"on", "trusted", "told", "right", "shells": {"started", "used", "wasted", "saved_ms", "held_off", "finds_prefetched", "finds", "finds_ms", "finds_ready", "lines_kept", "lines_read"}}, "via", "slow", "misses", "slips", "mouse", "travel", "wait_ms", "mode_ms"}` | what the person's own actions show (keys, the mouse, the menu, the command line; never what is typed into a program): the next action predicted by a hidden Markov model and by a Markov chain, how right each has been, what speculation did early and how it paid off, actions done the slow way, keys bound to nothing, slips, the mouse by target, waits and time in each mode |
| `notice.send` | operator | `{"text", "level"?, "title"?, "pane"?}` | `{"id"}` | posts a notice (level info, warn or error): counted on the bar for every client, a warning or error weighing its pane until seen, told to the desktop when no one is looking |
| `notice.list` | viewer | `{}` | `{"notices": [{"id", "level", "title", "text", "pane", "from", "at_ms", "seen"}], "unseen"}` | the notices kept (the last 200), the oldest first, and how many are not seen |
| `input.history` | operator | `{"text"?, "kind"?, "limit"?}` | `{"entries": [{"id", "at_ms", "terminal", "pane", "kind", "text", "status"?, "took_ms"?}]}` | the input history: what the person typed and pasted into the terminals (passwords typed at a prompt too), the commands their shells ran with how each ended, and their snippets; the newest first holding every word of text, of kind (line, paste, command, snippet) when given, each text once (default 50) |
| `input.read` | viewer | `{}` | `{"on", "kept", "wpm", "backspace_rate", "stats": {"keys", "chars", "backspaces", "typing_ms", "pauses", "pause_ms", "lines", "pastes", "pasted_chars", "commands", "failed", "snippets"}}` | how the person types: words a minute (pauses of two seconds or more left out), the share of keys that are backspaces, pauses, lines, pastes, commands |
| `input.replay` | operator | `{"id", "pane"?}` | `{"pane", "text", "said"}` | puts an input history entry back into a pane that takes a paste (the focused pane by default: a terminal, the chat's line) as `:input paste N` does: a paste, its last line end dropped so it is not run until Enter (copy mode left; the focused pane in INPUT) |
| `input.snippet` | operator | `{"text"}` | `{"id"}` | keeps text in the input history as a snippet |
| `note.list` | viewer | `{"text"?, "limit"?, "whole"?}` | `{"notes": [{"id", "title", "at_ms", "lines"}]}` | the person's notes holding every word of text (case ignored), the newest saved first (default 100); whole: each as note.read gives it, those past 8 MiB in all without their text (read each with note.read) |
| `note.read` | viewer | `{"id"}` | `{"id", "title", "text", "at_ms"}` | a note, whole: its first line is its title |
| `note.save` | operator | `{"text", "id"?}` | `{"id", "title"}` | writes a note whole, a new one when no id is given: its first line is its title |
| `note.delete` | operator | `{"id"}` | `{"id"}` | takes a note away |
| `chat.send` | operator | `{"text", "name"?, "to"?, "me"?}` | `{"id"}` | says text in the chat, to every session sharing chat.* over the mesh: as agent name when given (shown as an agent), else as the session's person; to one person by name (to), or as an action (me) |
| `chat.read` | viewer | `{"limit"?}` | `{"me", "messages": [{"id", "from", "name", "text", "me", "to"?, "at_ms", "agent"}]}` | the chat's newest messages this session has, the oldest of them first (default 50); those for one person (`to`) an operator's to read, left out for a viewer |
| `chat.who` | viewer | `{}` | `{"me", "members": [{"key", "name", "status", "at_ms", "agent"}]}` | who has been in the chat in the last five minutes, by name |
| `pane.clear_errors` | operator | `{"pane"?}` | `{"cleared"}` | clears a pane's errors (every pane's, when none is given): its weight off the tree, as Space e c |
| `pane.focus` | operator | `{"pane"}` | `{"pane"}` | focuses a pane, showing its workspace |
| `pane.resize` | operator | `{"pane", "size"}` | `{"pane", "sized"}` | sizes a terminal pane to `size` [rows, cols] while no client draws it (a remote run's, its watcher's terminal resized); `sized` false when one does: the layout's size holds |
| `pane.close` | operator | `{"pane"}` | `{"pane"}` | closes a pane, ending its program |
| `pane.layout` | operator | `{"pane", "layout"}` | `{"pane"}` | lays a tiled pane out in a container of its own (the one it is alone in, else a new one in its place), as `split v` and `layout LAYOUT` do the focused pane: `cards`, `carousel`, `tabbed`, `stacking`, `splitv` or `splith`; the focus, and a pane shown fullscreen, left as they are; refused, nothing changed, inside a locked group or with no room for it |
| `pane.run` | operator | `{"pane"?, "line"}` | `{"pane", "said"}` | runs one of a terminal pane's commands (`clear`, `scroll`, `paste`) |
| `command.run` | operator | `{"line"}` | `{"said"}` | runs a line of the command line (`split v`, `layout cards`, `workspace 2`) |
| `command.register` | operator | `{"name", "help"?, "method"?}` | `{"command", "method"}` | adds a command to the command line; running it calls `method` (default `command.NAME`, which the extension provides) with `{"args", "cwd"}` (the words after the name, and the folder of the pane it was typed in, when known), its answer said |
| `keys.bind` | operator | `{"keys", "command", "mode"?}` | `{"keys", "command"}` | binds keys (`$mod+g`) to a line of the command line (`a; b` chained) or a registered command, in `mode` (made when there is none) or the default one |
| `bar.set` | operator | `{"segment", "text"}` | `{"segment"}` | keeps `text` as a segment of the bar, which draws none now: tell the person something with `notice.send`; empty text removes it |
| `session.rename` | admin | `{"name"}` | `{"session", "said"}` | renames the session; `said` is what it says of it |
| `session.reload` | admin | `{}` | `{"said"}` | reads the config again |
| `session.metrics` | viewer | `{}` | `{"uptime_s", "frames", "fps", "draw_us", "input_to_frame_us", "bytes_in", "bytes_out", "messages", "clients", "rss_kb", "cpu_ms", "panes": [{"pane", "bytes_in", "parse_us", "epoch"}], "session_id", "session"}` | what the session costs: frames and their draw times, input-to-frame latency (p50, p95, max in µs), bytes, memory, CPU, each pane's counters; `session_id`, the session's random id, kept through renames and restores; `session`, its name now |
| `action.list` | viewer | `{}` | `{"actions": [{"name", "description", "params": {"NAME": "string|number|bool|any, ? after one that may be left out"}, "script"}]}` | the actions the Rune scripts registered (imux::action), each with its parameters' types and the script that registered it |
| `action.trigger` | operator | `{"name", "params"?}` | `{"action", "listeners"}` | triggers a script's action: its parameters checked (each required one given, of its type), action.NAME published with them, the scripts' listeners run; how many listened |
| `progress.list` | viewer | `{}` | `{"tasks": [{"script", "name", "value", "text", "age_ms"}]}` | what the Rune scripts and their programs say is in progress (imux::progress), as the monitor shows it: value 0 to 100, null while busy with no measure |
| `kernel.services` | viewer | `{}` | `{"services": [{"id", "name", "remote", "role", "topics", "methods", "protocol", "capabilities"}], "programs", "extensions": [{"name", "role", "description", "command", "autostart", "running", "log"}], "built_ins": [{"name", "on"}]}` | the kernel's services, the programs kept running, the extensions and the built-ins |
| `fdc3.channels` | viewer | `{}` | `{"channels": [{"id", "name", "colour", "description", "instances", "last"}]}` | FDC3's user channels, as the config defines them (else FDC3's eight) or the session changed them, each with the instances on it (a pane's is its number) and the type of the last context broadcast on it |
| `fdc3.channel.add` | operator | `{"channel", "name"?, "colour"?, "description"?}` | `{"channels"}` | adds a channel, `channel` its id (unique, at most 64 characters), named by its id unless `name`, grey unless `colour` (`#rrggbb`, or red, orange, ... purple), its `description` one line of at most 256 characters; the session's from then, as the channels pane's are |
| `fdc3.channel.edit` | operator | `{"channel", "name"?, "colour"?, "description"?}` | `{"channels"}` | changes a channel's name, colour or description, those given; `channel` by its id or name; a description is one line of at most 256 characters |
| `fdc3.channel.remove` | operator | `{"channel"}` | `{"channels"}` | deletes a channel with its contexts: its panes leave it |
| `fdc3.channel.load` | operator | `{"channels": [{"id", "name", "colour", "description"}]}` | `{"taken"}` | the channels kept (the store gives them as it starts), in place of the config's unless the session changed its own already; `taken`, whether they were |
| `fdc3.channel.reset` | operator | `{}` | `{"channels"}` | the config's channels again (else FDC3's eight), those kept forgotten |
| `fdc3.join` | operator | `{"channel", "pane"?, "terminal"?, "instance"?}` | `{"instance", "channel"}` | puts a pane on a channel, by its id or name: the pane named, else the one running `terminal` (`IMUX_TERMINAL`), else the focused one; it is told the channel's newest context |
| `fdc3.leave` | operator | `{"pane"?, "terminal"?, "instance"?}` | `{"instance", "channel"}` | takes a pane off its channel |
| `fdc3.current` | viewer | `{"pane"?, "terminal"?, "instance"?}` | `{"instance", "channel"}` | the channel a pane is on, null on none; `instance` names the agent's instance, a pane's its number |
| `fdc3.broadcast` | operator | `{"context", "channel"?, "pane"?, "terminal"?}` | `{"channel", "type", "told"}` | broadcasts a context (a JSON object with a `type`, `fdc3.instrument`) on `channel`, else on the pane's: kept as the channel's newest of its type, told to every other pane on it (its `events` stream: `{"event": "fdc3", "kind": "context", ...}`), on `fdc3.context.CHANNEL` and to the desktop-wide agent when one runs; `told`, the instances told |
| `fdc3.context` | viewer | `{"channel"?, "type"?, "pane"?, "terminal"?}` | `{"channel", "context"}` | a channel's newest context (of `type`, when named): `channel`, else the pane's; null when there is none |
| `fdc3.intent.add` | operator | `{"intent", "contexts"?, "app"?, "pane"?, "terminal"?}` | `{"instance", "intent", "listener"}` | declares that a pane (or `app`, a service or script by name, an instance of its own numbered above every pane) handles `intent` for the context types `contexts` (none: any); a pane's go when it closes |
| `fdc3.intent.remove` | operator | `{"intent"?, "app"?, "pane"?, "terminal"?}` | `{"instance", "removed"}` | a handler no longer takes `intent` (any, unnamed): how many went |
| `fdc3.intents` | viewer | `{"intent"?, "type"?}` | `{"handlers": [{"instance", "app", "intent", "contexts"}], "intents"}` | the handlers of `intent` that take context type `type` (either left out: any); with `type`, `intents` lists the intents it can be raised with |
| `fdc3.raise` | operator | `{"intent", "context", "target_pane"?, "target_app"?, "pane"?, "terminal"?}` | `{"id", "intent", "handler", "choosing"?, "launching"?, "pane"?, "desktop"?}` | raises an intent with a context: told to its one handler, or the target named, a pane on its `events` stream (`"kind": "intent"`) and `fdc3.pane.N`, an app on `fdc3.app.NAME`; `id` is a UUID, `handler` `{appId, instanceId}`. Several take it: the person picks one (`choosing`, the apps offered). None does: the config's `intent` block for it runs in a pane beside the raiser (`launching`, and `pane`), the raise held 30 s for it to declare the intent. None in the session, with the desktop-wide agent running: sent there (`desktop`, no handler yet). The result comes by fdc3.result |
| `fdc3.result` | operator | `{"id", "result"?}` | `{"id", "intent"}` | a handler's result for raise `id`, once: a context, `{"context": ...}`, `{"channel": ...}` or null; kept for fdc3.raised and published on `fdc3.result.ID` |
| `fdc3.raised` | viewer | `{"id"}` | `{"id", "intent", "context", "handler", "choosing", "launching", "result", "done", "error", "desktop"?}` | a raise as it stands: its handler, and its result once it came (kept ten minutes); `desktop` for one sent to the desktop-wide agent |

| event | data | when |
|---|---|---|
| `session.ending` | `{"why"}` | the session is ending |
| `session.renamed` | `{"name"}` | the session is renamed: its new name, what `imux -t` reaches it by now; an extension that subscribes to it goes on running, one that does not is started again under the new name |
| `client.attached` | `{"clients"}` | a terminal attached; how many are now |
| `client.detached` | `{"clients"}` | a terminal let go |
| `pane.opened` | `{"pane", "title", "kind"}` | a pane opened |
| `pane.closed` | `{"pane"}` | a pane closed |
| `pane.focused` | `{"pane", "title", "view"}` | the focus moved in a view |
| `pane.title` | `{"pane", "title"}` | a pane's title changed |
| `pane.key` | `{"pane", "key"}` | a key was pressed in a feed pane |
| `metrics.sample` | `{"uptime_s", "frames", "fps", "draw_us", "input_to_frame_us", "bytes_in", "bytes_out", "rss_kb", "cpu_ms", "panes", ...}` | every ten seconds: what session.metrics answers |
| `pane.exited` | `{"pane", "terminal", "program", "code", "signal", "title"}` | a terminal's program ended, with its exit code; ended by a signal, `signal` names it (`Killed`) and `code` is 128 and its number (137), as a shell says it |
| `usage.panes` | `{"panes", "keys", "commands"}` | every ten seconds, while heard and the use changed: what usage.read answers |
| `operator.events` | `{"events": [{"at_ms", "kind", "what", "how", "mode", "ms"}], "next", "accuracy"}` | every ten seconds, while heard and something happened: the person's actions since (kind action, miss, slip, mouse or wait; never what is typed into a program), with the next action predicted; off with operator off |
| `pane.failed` | `{"pane", "terminal", "program", "code", "from", "errors", "workspace"}` | something a pane runs failed: a command its hooked shell said ended non-zero (from shell), or the program it was opened on (from exit); errors is the pane's weight now |
| `input.history` | `{"session", "entries": [{"id", "at_ms", "terminal", "pane", "kind", "text", "status"?, "took_ms"?}]}` | each turn, while heard: the input history's entries added or changed (a command's end fills in its status); passwords typed at a prompt too, so only an operator hears it; none with input-history off |
| `note.saved` | `{"id", "title", "text", "at_ms"}` | a note was saved (in the editor, or by note.save), looked for each second (a store reads every note when it comes: note.list whole) |
| `note.deleted` | `{"id"}` | a note was taken away |
| `chat.say` | `{"id", "from", "name", "text", "me", "to"?, "at_ms", "agent"}` | a message said in the chat here (the pane, :me, :msg, chat.send); share chat.* over the mesh to reach other nodes, whose messages come as mesh.event.chat.say |
| `chat.presence` | `{"key", "name", "status", "at_ms", "agent"}` | this session is in the chat: each minute once it is used there, and at each uname or status |
| `notice.posted` | `{"id", "level", "title", "text", "pane", "pane_title", "from", "at_ms"}` | a notice was posted: by notify (from command), imux notify (cli), a service (service), a script's imux::notice (script), a program's OSC 9 or 777 (osc), or a command of ten seconds or more ending (shell) |
| `action.NAME` | `{"PARAM": value, ...}` | a script's action was triggered (trigger, action.trigger, imux::trigger, a script's program), its parameters checked |
| `perf.spans` | `{"session", "spans": [{"sid", "parent", "node", "parent_node", "path", "detail", "at_us", "took_us", "thread"}], "dropped"}` | the spans timed since the last batch, each few seconds while :instrument is on |
| `fdc3.context.CHANNEL` | `{"kind": "context", "channel", "context", "from"}` | a context was broadcast on a channel (fdc3.broadcast, a table's row picked), `from` the pane that did |
| `fdc3.pane.N` | `{"event": "fdc3", "kind", "pane", ...}` | what pane N is told: a context on its channel (`kind` context: `channel`, `context`, `from`), an intent raised to it (`kind` intent: `id`, `intent`, `context`, `from`) |
| `fdc3.app.NAME` | `{"kind": "intent", "id", "intent", "context", "from"}` | an intent raised to app NAME (a service or script that declared it), answered by fdc3.result |
| `fdc3.result.ID` | `{"id", "intent", "result"}` | the result of raise ID came |
<!-- api:end -->

## Streams

A pane's bytes never go through the kernel: each terminal pane has named
**streams**, each its own connection to the session's socket. The first
frame is

```json
{"Stream": {"pane": 2, "name": "output", "terminal": null, "send": false}}
```

(`pane` null: the focused pane; or `terminal`, the pane's number among the
session's terminals, `$IMUX_TERMINAL` in it). The answer is a frame (a
byte `5`, a length, `{"Ok":{"pane","terminal","stream"}}` or
`{"Err":"why"}`); from then on the connection carries the stream's raw
bytes, each way, until either side closes it or the pane closes.

| stream | carries |
|---|---|
| `output` | what the pane shows: its program's output, raw (read) |
| `input` | bytes for the program, as if typed (write) |
| `events` | JSON lines: `title`, `bell`, `failed` with its `code` and `from` (the hooked shell, a command, the program's exit), `exit` with its `code` (read) |
| `stdout`, `stderr` | a split pane's program's two outputs apart (read) |
| `gate` | a gated pane starts its program once this is written to |
| any other name | a channel of the pane's own: every connection reads what the others write |

`send: true` makes a connection that only writes, and ends when its
writing does; otherwise a channel's connection reads on after its own
writing ends. A reader too far behind (4096 chunks) misses what it was
too slow for; nothing slows the pane. `imux stream [--send] -t S -p N
NAME` connects one from a shell.

A pipeline connects its readers before its producers start: open the
panes with `gate` (and `split` for stdout and stderr apart), connect,
wait until `pane.streams` shows the gates read, then write to each gate.

## Publish and subscribe from a shell

Any program, in a pane or outside, publishes and subscribes to topics
of its own with two commands, without writing a service:

```console
$ imux sub 'room.*'                   # prints each message as it comes
$ imux pub room.lobby hello           # from any pane: its own session
$ make 2>&1 | imux pub build.log      # each line of stdin, a message
$ imux pub --json build.done '{"ok":true,"secs":42}'
$ imux sub --json 'build.*'           # {"topic":"build.done","data":{...}}
$ imux sub -n 1 build.done && notify-send built   # wait for one
```

`imux sub` prints each message's text (JSON compact when it is not
text); `--topic` puts the topic and a space before it, `--json` prints
`{"topic","data"}` lines; `-n N` stops after N; `--ready` says
`ready` on stderr once subscribed, for a script that publishes next
and must not lose the first message. A topic is words with
dots between them; a pattern is `*` (every topic) or a prefix and `.*` (`build.*`), quoted so the shell leaves it alone; any other `*` is refused. The session's own topics
(`session.`, `client.`, `pane.`, `kernel.`, `notice.`, `input.`,
`chat.`, `note.`, `metrics.`, `usage.`, `operator.`, `perf.`: every event it
lists; `mesh.`, what imux mesh says its peers said; and `action.`, a
script's action triggered, its parameters checked) can be subscribed to, but published only by an admin service,
never by `imux pub` or `imux channel` (a program in a pane joins as the
owner: so it cannot pass off a message as the session's). The messages are the kernel's events, so services and
extensions see them too, and they reach them as they reach `imux sub`.

## Feed panes

An extension draws a pane of its own with a **feed pane**:

```console
$ imux call pane.open '{"kind":"feed","name":"dashboard"}'
{"pane":4}
$ printf '\033[1mBUILD OK\033[0m\r\n' | imux stream --send -p 4 feed
$ imux stream -p 4 events
{"event":"key","key":"j"}
{"event":"mouse","kind":"down","col":3,"row":1}
{"event":"resize","cols":80,"rows":20}
```

What is written to its `feed` stream is drawn as a terminal draws its
program's output (text, colours, cursor movement, `\033[2J` to clear);
the keys pressed in it, its mouse and its size come back on its `events`
stream, and keys also as the kernel's `pane.key` event. Its size at any
time is in `pane.list` (`status.rows`, `status.cols`). It closes with
`pane.close`; its streams end with it. One contract for every kind of pane
an extension may want: a dashboard, an agent's view, a fleet's tree.

`examples/extensions/board.py`, run from a pane, draws the session's panes
in a feed pane of its own, and follows them as they open:

![imux: extending, recorded](casts/extending.svg)

## Commands, keys and notices

An extension adds to the command line and the keys, and tells the person
things, through three host methods (each needs an `operator`):

```json
{"provide":{"methods":["command.greet"]}}
{"call":{"id":1,"method":"command.register","params":{"name":"greet","help":"says hello"}}}
{"call":{"id":2,"method":"keys.bind","params":{"keys":"$mod+z","command":"greet from-a-key"}}}
{"call":{"id":3,"method":"notice.send","params":{"level":"info","text":"build: ok"}}}
```

Running `:greet world` (or `imux cmd greet world`, or the key) calls the
extension's `command.greet` (or the `method` it registered) with
`{"args":"world"}`; a string it answers is said on the command line, an
error said as one, and `imux run` ends with it: 1 when the extension
refused. imux's own commands (`reload`, `kill`, `split`, …) cannot be
taken. A key bound to a line of the command line runs it as a key in the
config would. What an extension registered and set goes when it does,
but for the keys it bound: those stay (read again at each reload) until
bound again or the session ends.

## Extensions: manifests and lifecycle

A session starts and keeps running the extensions in
`~/.config/imux/extensions/`, one manifest each, named after it:

```toml
# ~/.config/imux/extensions/builds.toml
description = "Shows the last build on the bar"
command = ["builds-extension", "--interval", "30"]   # or one string
role = "operator"        # viewer, operator (the default), admin
autostart = true         # the default
```

Each is started with `IMUX` (the session's socket), `IMUX_SESSION`,
`IMUX_EXTENSION` (its name) and `IMUX_EXTENSION_TOKEN` (its alone: a
session started from its environment, and every pane's program, gets
neither); joining with the
token (`imux service` sends it) gives it its manifest's role; a token no
extension holds (stale, or made up) gives only a viewer's; any other
program on the owner's socket joins as an admin. The `imux` commands an
extension runs itself (`imux call`, `imux run`, with its token in their
environment) are held to its role too: a viewer's `imux run split v` is
refused ("needs the operator role"), and renaming, reloading or
starting and stopping extensions take an admin. The same holds for its
streams and attaching: below an operator it may read a pane's
`output`, `events`, `stdout` and `stderr` but write none of them, nor
read one waiting (`output:wait`, which holds the pane back), nor use a
channel (a channel's reader writes it too); below an admin it never ends
the session by a command (`imux kill` is refused, said; `pane.close` of
the last pane too, and a line that would close the last panes: `imux
run kill` or `close workspace` when the panes it takes are every pane
the session has; a pane hidden, or shown only in another view, keeps
the session, so that kill is let through as it is for the owner; a
`kill`, `close workspace` or `delete` after other steps of a chain is
refused unless some pane this view shows is out of its reach, as what
it would close is not known before: run the steps as calls of their
own), and it attaches read-only. This guard holds command lines and
calls, not what a shell does: an operator may type into a pane, and a
shell runs whatever it is sent as the owner, so an operator typing
`exit` into the last shell ends the session as the owner typing it
would. Only a viewer, which types into nothing, is truly held. A key it binds below admin
(`keys.bind`) may run a tiling command, not one of imux's own lines
(`:new`, `:run`, a service's start, a `timer` with a line to run, a
pane's own command). So do `set` and
`setting`, which keep a value in the owner's config; and `setting`
writes only a setting, and a value it reads, never another config line.
Roles keep extensions to what their manifests say; they are guardrails,
not a wall between programs of the same user, any of which can reach
the socket. Only the provider a call went to can answer it, and a method
one service provides is not taken over by another (an admin's excepted).
The methods and topics under `store.`, `perf.`, `fleet.`, `agent.`,
`dag.` and `search.` are kept for their own extension: none other below admin provides or
publishes one, so none answers `store.mesh.config` in the store's stead
while it is away. Its stdout and
stderr go to `SESSION+NAME.log` beside the session's socket (moved to
`.log.1` past 4 MiB). One that ends is started again after a wait that
doubles each time (from half a second to a minute), counting afresh once
it has run steadily (30 s); one that ended twice in a row and has not
run steadily since is `failing`. One stopped is sent `SIGTERM`, its
whole process group, and stopped two seconds later
([imux's own extensions](services.md#imuxs-own-extensions) has more).

```console
$ imux ext list                 # manifests, roles, which run
$ imux ext disable builds       # autostart = false, stopped now
$ imux ext enable builds        # started again
$ imux ext logs builds          # what it said
```

A config line `exec-service NAME CMD…` is the one-line form (an admin,
always started). Built-in features can be switched off so an extension
takes their place: `service finder off`, `service panes off`, `service
sessions off`, `service shell-integration off` (shells not hooked to say
how each command ended); `imux services` and `kernel.services` list them,
on or off.
imux's own extensions are switched the same way (`service store off`),
and dag starts switched off (`service dag on` switches it on). A switched
off extension is never started, and the session refuses any program that
joins under its name, telling it why.

## Reserved interfaces

Six method namespaces are kept for the extensions that serve them, so
another can slot in without changes to imux: whoever provides them is the
session's store, fleet, agents, DAG runner or search (providing them
needs an `operator`, and below admin only the extension of that name
may). Calling one while
none is running answers `METHOD: no store extension is running, or it has no such method`.

| namespace | for | e.g. |
|---|---|---|
| `store.*` | history: past runs, an archive of panes' output, notes, chat, typing, metrics | `store.search`, `store.runs`, `store.query` |
| `perf.*` | the store's instrumentation graph | `perf.graph`, `perf.hot`, `perf.compare` |
| `fleet.*` | other machines: nodes, their sessions and panes | `fleet.nodes`, `fleet.run`, `fleet.attach` |
| `agent.*` | AI agents in panes: spawn, watch, answer, collect | `agent.spawn`, `agent.list`, `agent.result` |
| `dag.*` | plans of tasks run in panes, in order | `dag.run`, `dag.task` |
| `search.*` | searching panes' output and history | `search.semantic`, `search.status` |

## Writing one in Python

`examples/extensions/imux.py` is a single-file helper (no dependencies)
for writing extensions in Python; copy it beside yours:

```python
from imux import Kernel

kernel = Kernel("greeter", capabilities=["commands"])

@kernel.method("command.greet")
def greet(params, role):
    return "hello " + params["args"]

kernel.call("command.register", name="greet", help="says hello")
kernel.call("notice.send", level="info", text="greeter: ready")
kernel.on("pane.opened", lambda data: print("opened", data["pane"]))
kernel.run()                      # serve events and calls until the session ends
```

`Kernel.stream(pane, name, send=False)` opens a stream (a socket-like
object of raw bytes), `Kernel.feed_pane(name)` opens a feed pane and
returns its pane number and a stream to draw into.

