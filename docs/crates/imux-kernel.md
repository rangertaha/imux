# imux-kernel

`imux-kernel` is imux's micro-kernel: a router of messages between a
session (the host) and its services. It owns no feature. A service
subscribes to topics and publishes events, provides methods and calls
other services' methods; a method no service provides is the host's.
A service runs in the session's process or in a process of its own, and
the messages are the same either way.

Beside the router, the crate holds what every imux crate needs and must
do one way: a service's client, the supervisor of extension programs,
process groups, folders and private files, reading pipes, a pane's
output as text, and method parameters. i3tui does not use it;
`imux` and each of its extensions do. How the kernel fits into the
program is in [the architecture](../architecture.md); what the session
publishes and answers is in [the kernel and the
extensions](../services.md#kernel-and-services).

![The kernel between the host and its services](../diagrams/crate-imux-kernel-routing.svg)

| module | what it is |
|---|---|
| crate root | the [`Kernel`](#the-kernel), its [messages](#messages), [roles](#roles), [topics](#topics-and-patterns), the [`Service`](#service-link-and-factory) and `Link` traits |
| [`client`](#client-a-service-in-its-own-process) | a Rust extension's way into a session |
| [`wire`](#wire-a-json-object-a-line) | the messages as JSON lines |
| [`supervisor`](#supervisor-programs-kept-running) | extension programs kept running |
| [`process`](#process-process-groups-and-this-program) | process groups, this program's path |
| [`dirs`](#dirs-folders-and-private-files) | folders and private files, found and written one way |
| [`stream`](#stream-a-panes-streams) | a pane's streams, through `imux stream` |
| [`read`](#read-pipes-and-lines) | pipes and lines, read one way |
| [`plain`](#plain-terminal-output-as-text) | a pane's output as text |
| [`params`](#params-a-methods-parameters) | a method's parameters, read one way |
| [`typed`](#typed-and-kept) | the input history's kinds |
| [`kept`](#typed-and-kept) | when a session's records may be deleted |
| `duration` | i3tui-core's reading of a length of time (`90s`, `10m`), re-exported so a config and the kernel agree |

## Messages

Two enums are the whole protocol. A service sends `ToKernel`; the
kernel sends `FromKernel`. Both serialize as JSON, their variant names
in snake case.

| `ToKernel` | fields | what it does |
|---|---|---|
| `Hello` | `name`, `protocol`, `capabilities` | a program's first message: its name, the protocol it speaks, what it can do (words such as `feed-panes`) |
| `Subscribe` | `topics` | sends it the events of these topics (`pane.opened`, `pane.*`, `*`) |
| `Unsubscribe` | `topics` | no longer these |
| `Provide` | `methods`, `roles` | it answers these methods; `roles` gives the least role a caller of each needs (an operator's when not named) |
| `Publish` | `topic`, `data` | an event, for whoever subscribes to `topic` |
| `Call` | `id`, `method`, `params`, `role` | calls `method`; the answer comes back as `FromKernel::Reply` with the same `id`. `role` is at most the service's own: a service acting for someone with less (the mesh, for a peer) gives theirs |
| `Reply` | `id`, `result` | the answer to a `FromKernel::Call` |

| `FromKernel` | fields | what it says |
|---|---|---|
| `Welcome` | `service`, `session`, `protocol`, `role` | it is known: its number, the session's name, the kernel's protocol, its role |
| `Refused` | `message`, `topic` | what it asked was refused, and why. `topic` is set when one publish was refused: one message dropped, and the sender goes on |
| `Event` | `topic`, `data` | an event of a topic it subscribes to |
| `Call` | `id`, `method`, `params`, `role` | a call of a method it provides, with the caller's role, to answer with `ToKernel::Reply` of the same `id` |
| `Reply` | `id`, `result` | the answer to a call it made |

`result` is a `Result<Value, String>`. A call refused (a role too low)
is answered as a `Reply` with an error, by the call's id, never as a
`Refused`: a caller waiting on a call would take a refusal for that call.

The constants that go with them:

| constant | value | what it is |
|---|---|---|
| `PROTOCOL` | `0` | the protocol version; v0 until 1.0, while the messages may still change |
| `HOST` | `0` | the host's own `ServiceId` |
| `BACKLOG` | `1024` | how many messages a service may fall behind; the session lets go of one further behind, and never slows down for it |
| `CALL_WAIT` | 60 s | how long a routed call is waited for; then its caller gets an error and the call is forgotten |

`ServiceId` is a `u64`, the number the kernel gave a service.

## Roles

`Role` is what a service may do. Each role may do everything the one
below may, and more. `Role` orders as written (`Viewer < Operator <
Admin`), parses from its name (`"operator".parse::<Role>()`), and gives
its name back with `Role::name`. Its default is `Admin`.

| role | may |
|---|---|
| `viewer` | subscribe, read, call what only reads |
| `operator` | also type, open and close panes, run commands, publish its own events, provide methods of its own |
| `admin` | also publish the host's events, provide (and so replace) the host's methods, rename and reload the session |

The kernel checks every message against the sender's role:

- A publish under one of the host's topics needs an admin. These are
  `HOST_TOPICS`: `session.`, `client.`, `pane.`, `kernel.`, `notice.`,
  `input.`, `chat.`, `note.`, `metrics.`, `usage.`, `operator.`,
  `perf.`, `mesh.`, `action.` and `fdc3.`. So no service passes off an
  event as the session's, a mesh peer's, or a script action triggered.
- Any other publish needs an operator.
- The `OPERATOR_TOPICS` (`input.history`: what the person typed,
  passwords at a prompt too) are heard by an operator or an admin
  alone: a viewer subscribing to one by name is refused, and one whose
  pattern takes it in (`input.*`, `*`) is never sent it.
- Providing one of the host's methods (`Kernel::set_host_methods`)
  needs an admin; any other method, an operator.
- A method or topic under a prefix kept for another service
  (`Kernel::set_reserved`, such as `store.` for the store) is refused to
  any other service below admin.
- A call needs the role the provider gave the method in `Provide`.

`may_claim(holder, from, role)` is the one rule for a name a service
claims (a method, a command): a name held by one service stays its own,
unless the claimant is that service or an admin.

```rust
use imux_kernel::{may_claim, Role};

assert!(may_claim(None, 2, Role::Viewer));
assert!(may_claim(Some(2), 2, Role::Viewer));
assert!(!may_claim(Some(2), 3, Role::Operator));
assert!(may_claim(Some(2), 3, Role::Admin));
```

## Topics and patterns

A topic is a word with dots between its parts (`build.done`). A pattern
is a topic, `*` alone, or a prefix and `.*`.

| function | what it answers |
|---|---|
| `matches(pattern, topic)` | whether `pattern` names `topic`: the same, `*`, or a prefix and `.*` (`pane.*` names `pane.opened` and `pane.title.set`, not `panes.x`) |
| `valid_pattern(pattern)` | whether `matches` reads it |
| `hears(topic)` | the least role that hears `topic`: an operator for `OPERATOR_TOPICS`, else a viewer |
| `pattern_allowed(pattern)` | `Ok`, or why it is no pattern; asked wherever a pattern is subscribed to (the kernel, `imux channel`, the mesh's channels) |
| `topic_allowed(topic)` | `Ok`, or why it is no topic: never empty, no `*`, no white space |

## The kernel

`Kernel::new(session)` makes a kernel with no service in it. The host
(the session) owns it and drives it.

| method | what it does |
|---|---|
| `add_local(make)` | adds a service in this process, made by `make` (a `Factory`), started with the role it gives. Its number; none when it panicked as it started (it is made again later) |
| `add_remote(name, link, role)` | adds a service in a process of its own, reached by `link`, with role `role`; it is welcomed. Its number |
| `take(id, message)` | takes a `ToKernel` from service `id` (or `HOST`) and delivers what follows |
| `publish(topic, data)` | publishes the host's event |
| `call(id, method, params)` | the host calls `method` as number `id`; false when no service provides it. The answer comes in `take_host_replies` |
| `call_as(id, method, params, role)` | as `call`, with at most `role`: the host acting for a caller who may do less |
| `take_host_calls()` | the calls of methods no service provides, each a `HostCall`, for the host to answer |
| `answer(call, result)` | the host answers a `HostCall` |
| `take_host_replies()` | the answers to the host's own calls, by its number |
| `tick(now)` | answers calls past `CALL_WAIT` with an error, makes failed local services again whose wait is over; when the next one is due |
| `take_faults()` | what went wrong with services since last asked, in words, for the host to log |
| `remove(id)` | service `id` is gone: its subscriptions and methods go, and the calls waiting on it are answered with an error |
| `forget_restart(name)` | a failed local service waiting to be made again is not; whether one waited |
| `rename(session)` | the session is renamed |
| `set_reserved(pairs)` | keeps the methods and topics under each prefix for the service of that name (`("store.", "store")`) |
| `set_host_methods(names)` | the methods the host answers: replacing one takes an admin |
| `provider(method)` | the service providing `method`, if one does |
| `role_of(id)` | service `id`'s role; the host's is admin, one gone a viewer's |
| `heard(topic)` | whether anyone subscribes to `topic`: an event no one hears need not be made |
| `listeners(topic)` | the services subscribed to `topic` |
| `services()` | every service as an `About` |

A call goes to whoever provides the method, or to the host when no
service does:

![A call's way through the kernel](../diagrams/crate-imux-kernel-call.svg)

A local service answers within the delivery of the message it answers.
Two that answer each other's events for ever would hold the session, so
a message 64 answers deep is dropped and counted against its sender
(`Meter::dropped`).

A local service that panics is caught and dropped, and made again from
its factory after a wait: 250 ms, doubling with each fault in a row, to
60 s at most. One that ran 30 s before failing starts its count afresh.
Each failure is told in `take_faults()`: `service NAME failed (WHY);
made again in Ns`.

A host in a test, from the crate's own tests:

```rust
use std::collections::BTreeMap;
use imux_kernel::{FromKernel, Kernel, Role, Service, ToKernel};
use serde_json::Value;

/// Subscribes to `pane.*`, provides `echo`, answers with what it was given.
struct Echo;

impl Service for Echo {
    fn name(&self) -> &str {
        "echo"
    }

    fn start(&mut self) -> Vec<ToKernel> {
        vec![
            ToKernel::Subscribe { topics: vec!["pane.*".to_owned()] },
            ToKernel::Provide { methods: vec!["echo".to_owned()], roles: BTreeMap::new() },
        ]
    }

    fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
        match message {
            FromKernel::Call { id, params, .. } => vec![ToKernel::Reply { id, result: Ok(params) }],
            _ => Vec::new(),
        }
    }
}

let mut kernel = Kernel::new("s");
kernel.add_local(Box::new(|| Box::new(Echo)));
kernel.publish("pane.opened", Value::Null);   // Echo hears it
assert!(kernel.call(1, "echo", Value::from(5)));
assert_eq!(kernel.take_host_replies(), vec![(1, Ok(Value::from(5)))]);
assert_eq!(kernel.services()[0].role, Role::Operator);
```

### Service, Link and Factory

| item | what it is |
|---|---|
| `trait Service` | a service in the session's process: `name()`, `start()` (what it asks as it starts: subscriptions, methods), `receive(message)` (answers with what it tells the kernel), `role()` (an operator's unless it says more) |
| `trait Link` | the way to a service in a process of its own: `send(message)` (false when it is gone), `send_shared` (an event every subscriber shares, one `Arc`), `send_owned` (a message the kernel will not use again), `traffic()` (bytes each way, if the link counts them) |
| `type Factory` | `Box<dyn Fn() -> Box<dyn Service>>`: makes a local service, and makes it again after it fails |
| `struct HostCall` | a call the host answers: `from`, `id`, `method`, `params`, `role` |
| `struct About` | a service as `services()` tells of it: `id`, `name`, `remote`, `topics`, `methods`, `role`, `protocol`, `capabilities`, `meter` |

Being in the session's process gives a service no more than a program
connected from outside would have: a Rune plugin's service is an
operator, held to it as every service is.

### Meter

The kernel measures every service where its messages pass; no service
measures itself. `About::meter` is a `Meter`, and `imux services` and
`kernel.services` show it. See [the services list](../services.md#imuxs-own-extensions)
and [performance](../performance.md).

| field | what it counts |
|---|---|
| `received`, `sent` | messages the kernel sent it, messages it sent the kernel |
| `bytes_received`, `bytes_sent` | bytes on its connection (zero for a service in the session's process) |
| `events`, `published` | events it heard, events it published |
| `calls_made`, `calls_served` | calls it made, calls it answered |
| `call_errors`, `call_timeouts` | of those answered, with an error; calls to it never answered by their deadline |
| `dropped` | messages it sent that were dropped: answers too deep |
| `latency_avg_us`, `latency_max_us`, `latency_last_us` | how long its answers took, in microseconds |
| `per_minute` | messages either way in about the last minute |
| `idle_ms` | milliseconds since it last sent anything; none if it never has |

## client: a service in its own process

`client::Session` is a Rust extension's way into a session. `join` runs
`imux service NAME` (which does the socket's framing and sends the
extension's token) and talks to it in JSON lines. This is how `imux
store`, `imux search` and imux's other extensions join.

```rust
use imux_kernel::client::Session;

let mut session = Session::join(&imux_kernel::client::imux_program(None), None, "mine", &["pane.*"])?;
let panes = session.call("pane.list", serde_json::json!({}))?;
while let Some((topic, data)) = session.event(std::time::Duration::from_secs(1)) {
    println!("{topic}: {data}");
}
```

| item | what it does |
|---|---|
| `imux_program(named)` | the imux program: the one named, else `$IMUX_BIN`, else beside this program, else `imux` on the path |
| `CALL` | 15 s: how long a call may take before it is given up |
| `Session::join(imux, target, name, topics)` | joins session `target` (none: the one this runs in, else `0`) as service `name`, subscribed to `topics`. Fails with the session's words when it is refused, or "is it running? (imux ls)" when no answer comes |
| `send(message)` | sends a `ToKernel` |
| `call(method, params)` | calls and waits for the answer, at most `CALL` |
| `call_later(method, params, role)` | sends a call and returns its id without waiting; its `Reply` comes by `next` |
| `call_as(method, params, role)` | calls with at most `role` (the kernel takes the lower of it and this service's) |
| `publish(topic, data)` | publishes an event |
| `next(wait)` | the next message (an event, a call brought to it), waiting at most `wait` |
| `event(wait)` | the next event, other messages kept for later |
| `gone()` | whether the session went |
| `role`, `name`, `dropped` | the role the kernel gave it, the session's name, how many events were let go past `BACKLOG` while it waited on a reply |

Dropping a `Session` closes its way in: the relay writes what it still
holds and ends, and is stopped only after two seconds. A service's last
messages are not lost with it.

A service written in another language joins the same way, through
`imux service NAME` or the socket; see
[the kernel and services](../services.md#kernel-and-services) and
[extending](../extending.md).

## wire: a JSON object a line

The messages go one JSON object a line, each way. Blank lines between
messages are allowed; a line past `read::MOST_LINE` (16 MiB) is an
error.

| function | what it does |
|---|---|
| `put(out, message)` | writes a message as a line into a `BufWriter`, not flushed: a burst goes out in one write |
| `write(out, message)` | writes a message as a line, flushed |
| `read_to_kernel(input)` | reads one `ToKernel`; none at the end of the stream |
| `read_from_kernel(input)` | reads one `FromKernel`; none at the end |

```text
{"subscribe":{"topics":["pane.*"]}}
{"call":{"id":1,"method":"pane.read","params":{"pane":2}}}
```

## supervisor: programs kept running

`Supervisor` starts services' programs (the config's `exec-service`
lines, imux's own extensions) and starts them again when they end. Each
runs in a process group of its own and is stopped whole. A program
asked to stop gets `SIGTERM` and `GRACE` (2 s) before it is killed, on
a thread of its own, so the session's loop never waits on it. The wait
before a restart starts at 500 ms and doubles with each end in a row, to
60 s; a program that ran steadily for 30 s starts its count afresh.

| item | what it does |
|---|---|
| `add(name, command, env, log)` | keeps `command` running as service `name` from the next poll, `env` added to its environment, its stdout and stderr appended to `log` |
| `poll(now, env)` | starts what is due, with the session's environment as it is now, and notes what ended; what happened, in words |
| `remove(name)` | stops keeping it, ending it |
| `restart_all()` | every program ended and started again at the next poll, with no wait counted (a session renamed) |
| `set_log(name, log)` | its output goes to `log` from its next start |
| `names()` | the programs kept |
| `running(name)` | whether it runs now |
| `stats(name)` | a `Stats` (`pid`, `up`, `ends`) while it runs |
| `waiting(name)` | a `Waiting` (`ends`, `next`, `last`) while it waits to start |
| `failing(name)` | ended `FAILING` (2) times in a row or more, and not run steadily since |
| `older_log(log)` | the rotated log beside it: `NAME.log.1` |
| `LOG_CAP` | 4 MiB: a log this big is moved to `NAME.log.1` |

What the services list shows of these is in
[imux's own extensions](../services.md#imuxs-own-extensions).

## process: process groups and this program

| function | what it does |
|---|---|
| `program_path()` | this program's path, found once and kept; call it first in `main`, before the binary can be replaced under a long-running server |
| `this_program()` | what a child runs to run this program again: `/proc/self/exe` on Linux, else `program_path()` |
| `own_group(command)` | makes `command` start in a process group of its own |
| `stop_group(child)` | stops `child` and its group, and waits for it |
| `end_group(child, grace)` | `SIGTERM` to the group, `grace` to end, then stopped whole; blocks for up to `grace` |
| `end_group_of(leader, grace)` | the same for a group whose leader was already waited for |
| `group_runs(leader)` | whether the group still has a process in it |
| `runs(pid)` | whether a process runs (a zombie has ended); none where this cannot be told |
| `hang_up_group(leader)` | hangs up a pane's program's group, as closing its terminal would |
| `no_core_dump()` | this process leaves no core file, whatever ends it |

## dirs: folders and private files

The folders imux and its extensions keep things in, found one way. A
variable that is empty or not an absolute path is as if unset, as the
XDG Base Directory spec says, so nothing is read from or written to the
folder a program happens to run in. A test (`tests/one_door.rs`) reads
every non-i3tui crate and fails on a folder variable read any other way,
or a folder made or a mode picked at a call site; clippy's
`disallowed-methods` holds the rest.

| function | what it gives |
|---|---|
| `home()` | `$HOME`, else (Windows) `%USERPROFILE%` |
| `config_home()` | `$XDG_CONFIG_HOME`, else `%APPDATA%`, else `~/.config` |
| `state_home()` | `$XDG_STATE_HOME`, else `%LOCALAPPDATA%`, else `~/.local/state` |
| `data_home()` | `$XDG_DATA_HOME`, else `%APPDATA%`, else `~/.local/share` |
| `runtime_dir()` | `$XDG_RUNTIME_DIR` |
| `socket_dir()` | sessions' sockets: `$IMUX_DIR`, else `$XDG_RUNTIME_DIR/imux`, else `/tmp/imux-$USER`; refused unless it is the user's alone |
| `folder_var(name)` | any folder variable, by the same rule |
| `expand_home(path)` | a leading `~` as the home folder; none when there is no home |
| `path_in(path, base)` | a path a person gave: `~` the home, a relative one from `base` (the pane's folder), never from this program's |

| function | what it does |
|---|---|
| `private_dir(dir)` | imux's own folder: made 0700 with those above it; one made by someone else, or a link, is an error |
| `own_dir(dir)` | a folder the person named: made 0700 when missing, refused unless it is theirs alone |
| `private_file(path, how)` | opens a file 0600, a link refused; `how` is `Private::New` (an error when one is there), `Private::Append` (a log) or `Private::Log` (a log begun afresh) |
| `write_whole(path, bytes)` | writes a private record whole or not at all: beside it, then moved over it |
| `edit_theirs(path, change)` | changes the person's own file (a config, a layout) through `change`, written whole; a link is followed, a file over `THEIRS_LARGEST` refused |
| `read_private(path)` | a private file's bytes; `NotFound` told apart from unreadable |
| `read_kept(path)` | a kept record's text; none yet is empty, unreadable is an error |
| `set_unreadable_aside(path)` | a record that does not read, renamed `PATH.unreadable` (`-2`, `-3` when taken) |

## stream: a pane's streams

`stream::Streams` reaches a session's pane streams through `imux
stream`. `Streams::new(imux, target)` names the program and the session.

| method | what it does |
|---|---|
| `command(pane, name, send)` | the `imux stream` command for pane `pane`'s stream `name`, reading it or writing to it |
| `read(pane, name)` | starts a reader: the child and its stdout |
| `send(pane, name, bytes)` | writes `bytes` to the stream and waits for them to be taken |
| `open_gate(pane)` | lets a pane's program, waiting at its gate, start |
| `Streams::wait_for(session, pane, wanted, within)` | waits until every stream in `wanted` has a reader, so a pane opened at its gate loses nothing |

What streams are is in [streams](../streams.md).

## read: pipes and lines

Reads a pipe, a socket or a terminal one way: an interruption (`EINTR`)
is read again, never taken for the end, and the error that ended a read
is given. Clippy refuses `Read::read` outside this module.

| item | what it does |
|---|---|
| `each_chunk(reader, size, each)` | reads to the end a chunk at a time, each given to `each`, which says whether to go on |
| `line(input, line, most)` | the next line into `line`: none at the end, `Some(true)` for a line ended, `Some(false)` for one cut at `most` bytes |
| `MOST_LINE` | 16 MiB: the most a wire line may be |
| `Drained::new(pipe, most)` | reads a pipe on a thread of its own as it is written, at most `most` bytes kept |
| `Drained::text(wait)` | what was read, once the pipe ends or `wait` has passed; an error when it said too much |

## plain: terminal output as text

`plain::Plain` reads the bytes a program wrote as a terminal reads them
(the `vte` state machine) and keeps the text. Escapes are let go however
a read cuts them, and the line being written is kept as a terminal
keeps it: a carriage return, a backspace, an erase or a cursor move acts
on it, so a progress bar is read as it last looked. The store's archive,
the watched lines' scan and an agent's transcript all read through it.

| item | what it does |
|---|---|
| `feed(bytes)` | takes the next bytes a program wrote |
| `feed_at(bytes, now)` | the same, noting when a line begun in them began |
| `ended()` | the lines ended and not yet taken, each with its `\n` |
| `take(len)` | takes away the first `len` bytes of `ended()` |
| `keep_last(most)` | keeps at most the last `most` bytes of `ended()`, from a line's start |
| `unended()` | how many cells the line being written has |
| `unended_since()` | when the line being written began (with `feed_at`) |
| `end_line()` | ends the line being written as it looks now |
| `text()` | all the text: the lines ended, then the line being written |
| `plain(bytes)` | `bytes` as text, in one call |
| `LINE_MOST` | 1000: the furthest a cursor is moved past the line's end |
| `UNENDED_MOST` | 64 Ki cells: a line never ended is ended there |

From its tests:

```rust
use imux_kernel::plain::plain;

assert_eq!(plain(b"\x1b[1;31mFAIL\x1b[0m test\r\n"), "FAIL test\n");
assert_eq!(plain(b"\x1b]0;title\x07after"), "after");
assert_eq!(plain(b"\x1b]8;;https://x\x1b\\link"), "link");
```

## params: a method's parameters

A method's parameters, read one way by the session and every extension.
A value of the wrong type is an error naming the key, never taken for
one not given.

| function | reads |
|---|---|
| `pane(value)` | a pane's number; none when not given; an error for `"2"`, `-1`, `2.5` or past `u32` |
| `given(params, key, what, read)` | any type, through `read`; none when absent or null |
| `text(params, key)` | text |
| `flag(params, key)` | yes or no, no when not given |
| `flag_or(params, key, default)` | yes or no, `default` when not given |
| `maybe(params, key)` | yes or no, none when not given |
| `count(params, key)` | a whole number |
| `limit(params, key, default, most)` | how many results: `default` when not given, an error past `most` |
| `words(params, key)` | a list of text |
| `names(params, key)` | names to text (an environment) |

```rust
use imux_kernel::params::{flag, text, words};
use serde_json::json;

let params = json!({ "name": "web", "split": true, "words": ["ls", "-l"], "hold": "yes" });
assert_eq!(text(&params, "name"), Ok(Some("web".to_owned())));
assert_eq!(text(&params, "missing"), Ok(None));
assert_eq!(flag(&params, "split"), Ok(true));
assert!(flag(&params, "hold").is_err());
assert_eq!(words(&params, "words"), Ok(vec!["ls".to_owned(), "-l".to_owned()]));
```

## typed and kept

`typed` names the input history's kinds one way, for the session's
`input.history` and the store's `store.typed`. `KINDS` is `line`,
`paste`, `command` and `snippet`; `kind(word)` takes one or its plural
(`commands`) and refuses any other word. See [input
history](../guide/input-history.md#input-history-what-you-typed-and-pasted).

`kept` answers when the records a session keeps by its id (of its plan
runs and its agents) may be deleted.
`plainly_an_id(id)`: letters and digits, at most 64.
`may_forget(state, id, held_here)`: the id is plainly one, no live
session holds its lock (`ids/ID.lock`) unless the caller does, and no
saved layout in `state` names it. How old the records are never decides
it.
