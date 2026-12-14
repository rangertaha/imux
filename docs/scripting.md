# Scripting in Rune

A session runs `~/.config/imux/init.rn`, then `~/.config/imux/plugins/*.rn`
by name, as it starts: each script's `pub fn main()`. Scripts are
[Rune](https://rune-rs.github.io). A script that fails does not stop the
session: what went wrong shows on the command line, and in full in the
session's log (`$XDG_RUNTIME_DIR/imux/NAME.log`). Nor does one that
never returns: scripts run on the session's own thread, so `main` is
stopped after 100 million instructions and a callback (a segment, hook,
command, key, a service's call or event, a listener, a timer, a call's
answer, a program's line) after 10 million, and said so. Every
instruction counts, a closure's that Rune's own functions call back
(`v.sort_by(|a, b| ...)`, `iter().map(|x| ...)`) too, and so does
each step Rune's own functions take for a script: each item an iterator
gives `count`, `nth`, `fold` or `collect` (`(0..).iter().count()`), each
value compared or hashed inside another (a list holding the same list
twice at each of 60 levels is 2^60 of them). A command (`:name`, `imux
run name`) that fails says so each time, and `imux run` fails with it.
See `examples/rune/`.

`:reload` (or `imux reload`) runs the scripts again, as at start but with
`imux::restored()` true (the session has its panes): their commands,
keys, segments, hooks, watches, services, actions, listeners and
timers are what they define now, and what they held before is let go:
their progress rows go, and the programs they started are ended. A
changed config file or `:set` reads the config alone: the scripts go on.
A script pane open stays open, drawn by the pane of its name the scripts define now, or saying none
does. A plugin's service stopped (`imux NAME stop`) stays stopped.

What else is bounded, each failing the script that went past it, said,
never the session:

- **Memory**: the scripts hold 256 MiB at most, all of them together,
  for the session's life: what a call takes while it runs and what the
  scripts keep between calls (a list a closure captured, grown at each
  call) alike. What they let go is given back; `:reload` lets go of all
  the scripts held and makes the 256 MiB whole again (a list holding
  itself is never freed otherwise).
- **What they register**: 1,024 hooks (`on`), output watches
  (`on_output`), commands (`define`), segments, panes and actions at
  most, all the scripts together; one more is refused and said (a hook
  that adds a hook each time it runs stops there). At most 256 errors
  are said at once, the rest counted.
- **Output watched**: at most 64 lines holding one `on_output` text wait
  for the scripts at once, one call each; a program writing more (`yes
  FAILED`) has the rest skipped, counted, and said every few seconds
  (`on_output "FAILED": 12345 lines skipped`).
- **Depth**: comparing (`==`, `<`), hashing, formatting (`{:?}`) and
  writing as JSON follow a value no deeper than 256 levels; a list holding
  itself (`let v = []; v.push(v);`) fails there.
- **JSON**: what crosses to the kernel (a service's answer, what
  `imux::publish` sends) is at most 100,000 values and 16 MiB. A list
  held in several places is written, and counted, in each: `n.push(v);
  n.push(v); v = n;` twenty times over is a million values.

Rune 0.14.2 is patched for these (`vendor/rune`, see `vendor/README.md`),
and for one more: a closure whose block ends in one of its own variables
(`|p| { let v = [1, 2]; v }`) gave back an empty value (`cannot serialize
empty values` as a service's answer); it gives back `v`.

What a script asks of the session (`imux::command`, `open`, `send`,
`notice`, `publish`) is done after it returns, held to the role it ran
as: the session's own in `main`, a hook, a segment, a pane and a bound
key; the caller's when a command line ran it (`imux cmd`, a program's
`command.run`, an agent's tool), and in a service's functions the
service's, an operator's, or its caller's if that is less. A viewer's
call does no more than say something (`imux::notify`) and call the
methods a viewer may (`imux::call`); an operator's runs no admin's
command (`host kill-session`, `host reload`), whenever it is done, a
script calling itself included. What runs later (a call's answer, a
listener, a timer, a program's lines, a hook, an output watch, a command
defined, a segment, a pane's functions) runs held to the role in effect
when it was given: a viewer's command that set a timer sets a viewer's,
and an operator's that hooked `on_output` has its watch run as an
operator's.

| function                              | does                                              |
|---------------------------------------|---------------------------------------------------|
| `imux::command(line)`                 | runs one of ctm's commands (`"split v"`, `"workspace 2"`) |
| `imux::open(["htop"])`, `open([])`    | a terminal running a program, or the shell        |
| `imux::send(text)`                    | types into the focused terminal (`"\n"` is Return) |
| `imux::notify(text)`                  | says it on the command line                       |
| `imux::notice(level, text)`           | posts a notice (`"info"`, `"warn"`, `"error"`), counted on the bar, about no pane, its `from` `script` (an extension's `notice.send` is `service`); an unknown level or empty text is said, not posted |
| `imux::session()`                     | the session's name                                |
| `imux::restored()`                    | whether it came back from a saved layout          |
| `imux::config(line)`                  | a config line, in i3's grammar (while starting)   |
| `imux::bind(keys, \|\| ...)`            | binds keys to a function (while starting)         |
| `imux::define(name, \|args\| ...)`      | a command for the command line: `:name args` (none of imux's own: `reload`, `kill`, `split` and the like are refused) |
| `imux::segment(name, \|pane\| ...)`     | a status-line segment, named in the config's `statusline`: the text it shows for `pane` (`#{ pane, title, component, cwd, focused }`), `()` for none; it runs at every draw and only gives its text: whatever it asks for or changes (`imux::send`, a command, a call, a publish, a timer or its cancel, a program or a write, send, close or kill of one, `imux::progress` and `imux::done`, a listener, hook or other registration) is refused, and said |
| `imux::on(event, \|arg\| ...)`          | `attach`, `detach` (clients left), `focus` (title), `pane-open`, `pane-exit` (program), `rename` (the session's new name; `imux::session()` says it from then on) |
| `imux::on_output(text, \|line, program\| ...)` | a line of any terminal's output holding `text` |
| `imux::pane(#{ name, title, render, key, click, every })` | a pane of its own: `:open name` (not `terminal`, `chat` or `feed`, imux's own); `render` gives text or widgets ([below](#widgets)) |
| `imux::task(#{ name, command, cwd, pane, done })` | runs a task ([below](#tasks)) |
| `imux::service(#{ name, subscribe, provide, event })` | a service of the session's kernel (while starting), an operator: it hears the topics `subscribe` names (`event(topic, data)`), answers the methods `provide` maps to functions (`params` in, the answer out; none of the session's own, nor in its namespaces, an extension's or another plugin's, whichever loads first: `pane.`, `mesh.`, `store.`), and is listed in `:services`; an extension named like a plugin's service or one of its methods' namespaces is left out |
| `imux::publish(topic, data)`          | an event for the topic's subscribers: in a service's functions as that service, elsewhere as the session; never under one of the session's own topics (`pane.*`, `mesh.*` and the like) |
| `imux::progress(name, #{ value, text })`, `imux::done(name)` | something in progress, a row of the monitor ([below](#progress)) |
| `imux::call(method, params, \|answer, error\| ...)` | calls a kernel method, its answer to the function later ([below](#calls)) |
| `imux::action(#{ name, description, params })` | registers an action, a message with parameters ([below](#actions-messages-with-parameters)) |
| `imux::listen(name, f)`, `imux::listen(name, p)` | hears an action's triggers, or a kernel topic's events; a program given hears them on its stdin |
| `imux::trigger(name, params)`         | triggers an action                                |
| `imux::after(ms, f)`, `imux::every(ms, f)`, `imux::cancel(id)` | runs a function later, or every so often ([below](#timers)) |
| `imux::spawn(#{ command, .. })`, `imux::run(command, \|output, code\| ...)` | starts a program beside the session ([below](#programs)) |

Panes a script's `main` opens replace the default shell, so `init.rn`
can lay a session out (guarded by `if !imux::restored()`, so a restored
session keeps its own). A script pane's `render(width, height)` returns
its text; `key(key)` gets each key pressed in it (`"j"`, `"Ctrl+c"`);
`every` redraws it every so many milliseconds. Closures keep state in
objects they capture:

```rust
pub fn main() {
    let state = #{ n: 0 };
    imux::pane(#{
        name: "counter",
        render: |w, h| `count: ${state.n}`,
        key: |key| if key == "j" { state.n += 1 },
    });
    imux::define("run", |args| imux::send(`${args}\n`));
    // Shown where the config's `statusline` names it: `... | venv position`.
    imux::segment("venv", |pane| if pane.cwd.ends_with("imux") { "py3.12" } else { () });
    imux::on_output("FAILED", |line, program| imux::notify(`${program}: ${line}`));
}
```

A plugin's service joins the kernel as a program's would: `imux call`,
`imux subscribe`, other services and AI agents (over MCP) reach it the
same way, and `:services` lists it with what the kernel measured of it
(messages, events, calls and how fast it answers), where Enter stops
and starts it. Its data is JSON, as Rune values (objects, arrays,
numbers, strings); `examples/rune/plugins/panelog.rn` keeps a log of
panes opening and closing:

```rust
pub fn main() {
    let state = #{ opened: 0 };
    imux::service(#{
        name: "panelog",
        subscribe: ["pane.opened"],
        provide: #{ "panelog.count": |params| #{ opened: state.opened } },
        event: |topic, data| {
            state.opened += 1;
            imux::publish("panelog.changed", #{ opened: state.opened });
        },
    });
}
```

```console
$ imux call panelog.count          # {"opened":3}
$ imux subscribe panelog.changed   # each change, as it comes
```

## Widgets

A pane's `render(width, height)` may give widgets in place of text: an
object of ctm-widgets' building blocks, laid out in rows and columns.
`click(id, value)` hears a click on a button (its label) or a list's
line (its number), `id` the part's `id` (else `buttons`, `list`). The
pane is drawn again after a click, a key, a resize, or `every`.

| part | draws |
|------|-------|
| `"text"`, `#{ text, tone }` | lines of text; `tone` `dim`, `bold`, `ok`, `warn`, `danger` or `info` |
| `#{ rows: [..] }`, `#{ cols: [..] }` | parts one under another, or side by side |
| `#{ box: part, title }` | a part in a box |
| `#{ gauge: 42, label, min, max, unit, warn, danger, falling }` | a reading against its range: high readings the bad ones, or low ones with `falling: true` |
| `#{ progress: 40, label }` | a bar to 100; `()` sweeps (busy) |
| `#{ sparkline: [1, 4, 2], label }` | a sparkline |
| `#{ list: [..], selected, id }` | lines, one marked; a click gives its number |
| `#{ table: [[..], ..], headings }` | rows of cells under headings |
| `#{ buttons: ["Run", "Stop"], chosen, id, align }` | buttons; a click gives the label |

Any part may say its `size` in cells. One without takes its own height
in rows (text its lines; a gauge, bar, sparkline or buttons one line),
and the rest share what is left. A part that does not read is drawn as
why, in red.

```rust
pub fn main() {
    let state = #{ runs: 0, log: [] };
    imux::pane(#{
        name: "deploy",
        every: 1000,
        render: |w, h| #{ rows: [
            #{ text: `Deploys: ${state.runs}`, tone: "bold" },
            #{ gauge: 72, label: "disk", unit: "%", warn: 80, danger: 95 },
            #{ box: #{ list: state.log }, title: "Log" },
            #{ buttons: ["Deploy", "Clear"], id: "do" },
        ] },
        click: |id, value| {
            if value == "Deploy" {
                state.runs += 1;
                imux::task(#{ name: "deploy", command: "./deploy.sh",
                    done: |output, code| state.log.push(`exit ${code}`) });
            } else if value == "Clear" {
                state.log.clear();
            }
        },
    });
}
```

The script runs only when the pane is due (a click, a key, a resize,
`every`). Each frame draws what it last gave.

## Tasks

`imux::task(#{ name, command, cwd, pane, done })` runs `command` (a
list, or a line the system's shell runs: `sh -c`, `cmd /C` on Windows)
as a task. By default it runs beside
the session, as `imux::run` does: it has a progress row while it runs,
and a notice when it ends (`task build done`, or `task build failed
(exit 3): ` and its last line). Then `done(output, code)` is told its
output and exit code. `name` is the command when left out, and `cwd` is
taken from the script's folder. With `pane: true` it runs in a terminal
pane of its own instead, in the same folder, to watch and type into;
`done` is not told then, as the pane shows how it ended. `imux::run`'s bounds
hold: a viewer's call starts none, and 32 programs run at most.

```rust
imux::define("build", |args| imux::task(#{ name: "build", command: "cargo build" }));
imux::bind("$mod+F5", || imux::task(#{ command: ["cargo", "test"], pane: true }));
```

## Progress

`imux::progress(name, #{ value, text })` says something is in progress:
`value` from 0 to 100 (held to them), or left out (`()`) while busy with
no measure; `text` what it is doing. Called again with the same name, it
tells the same row. `imux::done(name)` ends it. Each is a row of the
monitor (`:monitor`), under the panes in progress: the script's name as
its chip (`script:name` when the two differ), the text, a bar filled as
far as it has got. `progress.list` lists them (`imux call progress.list`).

A row goes when its script says `done`, when the scripts run again
(`:reload`), when the program that told it ends, and when it is not told
again for 60 seconds: dropped, its script gone quiet (a loop that failed
before its `done`). At most 64 rows at once; past them, a new name is
refused, said once. A name is cut to 64 characters, a text to its first
line and 256 characters.

```rust
imux::progress("build", #{ value: 40, text: "linking" });
imux::progress("fetch", #{ text: "waiting for the mirror" });   // busy
imux::done("build");
```

## Calls

`imux::call(method, params, |answer, error| ...)` calls a kernel method,
the session's own (`pane.list`, `notice.send`) or any service's
(`store.events`, a plugin's), as the role in effect, never more: the
method's least role holds (a viewer's command calls no `pane.close`). The
function runs later, on the session's thread, held to the same role:
with the answer and `None`, or `()` and `Some(why)`. What goes wrong in
it is said as a hook's is. At most 1,024 calls wait at once. A whole
number above Rune's largest integer (2^63 − 1) comes as a float, in an
answer, an event or an action's parameters.

```rust
imux::call("pane.list", #{}, |panes, error| {
    if let Some(why) = error { imux::notify(`no panes: ${why}`); return; }
    imux::notify(`${panes.len()} panes`);
});
```

## Actions: messages with parameters

<div class="cast" data-src="casts/actions.cast"></div>

The recording: `:trigger` completing an action and its parameters, the
example `greet` showing its progress on the monitor, then `deploy`
streamed into deploy.py, a Python program beside the session, whose
progress and `deployed` action come back, and the program in
`:services` (examples/rune/plugins: actions.rn, deploy.rn, deploy.py).

`imux::action(#{ name, description, params })` registers an action: a
name (lowercase words, dots or dashes between them: `deploy`,
`build.release`; none of imux's commands, nor one another script
registered), what it does, and its parameters, each with its type:
`string`, `number`, `bool` or `any`, a `?` after one that may be left
out (`"bool?"`). `imux::listen(name, |params| ...)` runs the function
each time it is triggered, with its parameters as an object; several
may listen (1,024 listeners at most, all the scripts together).

It is triggered by `imux::trigger(name, params)` in a script, `:trigger
NAME key=value …` on the command line (Tab completes the actions' names,
then the parameters not given yet), `imux trigger NAME key=value …` from
a shell, `action.trigger` (`{"name", "params"}`) from an extension or
`imux call`, `trigger_action` from an AI agent (MCP), and a program's
`{"trigger": …}` line. Each time, its parameters are checked: each
required one given, none it does not take, each of its type; a
command line's words read as their types (`force=true` a bool, `n=3` a
number, an `any` as JSON when it is, else text; a value with spaces in
double quotes: `msg="two words"`). One that fails is refused, said, and
its listeners never run. Triggering needs an operator (an action runs
code); listing them (`action.list`, `list_actions`) a viewer.

A listener may trigger again, 8 triggers deep at most: deeper is
refused and said, so a listener triggering what it hears stops. The
depth goes along every way a trigger can come back: a timer made in a
listener (`imux::after`, which then waits at least 50 ms, and each tick
of an `imux::every`), an `imux::call("action.trigger", ...)` and its
answer, `imux::command`, a program started in a listener (its lines,
its `on_line`, `on_exit`, and `imux::run`'s function, however late),
and a program told an action (what it triggers within a second is one
deeper than what it was told), and a topic a script publishes
(`imux::publish`, a program's `publish` line, and a service's
publish): its listeners, and a script service's `event` function, run
one deeper than the publish, so a listener publishing what it hears
stops too, and so do a listener and a service answering each other
(the service's `event` refused 8 deep, and said). A publish the
session refuses (one of its own topics, a caller below an operator, a
topic kept for another extension such as `dag.`) or drops (too many waiting) is never heard, and leaves no mark on the next
event of its topic. The session's own events that a script's
`imux::command`, `imux::call`, `imux::open`, `imux::send`,
`imux::notice` or `imux::trigger` causes (the `pane.focused` after a
`focus right`, the `pane.opened` after a `split` or an `imux::open`,
the `notice.posted` of its notice, the `chat.say` of a `chat` line, the
`action.NAME` of its trigger) are heard one deeper than that command
too, and so are the `imux::on` hooks they set off (`focus`,
`pane-open`), so a listener of `pane.focused` that moves the
focus again stops at 8 deep, said, instead of moving it for ever; the
same events caused by a person start at 0 again. A terminal a script
opened, or typed into, is that script's doing too, however it typed
(`imux::send`, `imux::command("pane send ...")` or `pane key`,
`imux::call("pane.type")` or `pane.keys`, a plugin service's
`pane.type`, a startup script): the terminal keeps what typed into it last. Its
`on_output` watchers, its `pane-exit` hook, its `pane.exited`,
`pane.failed`, notices and `input.history` entries are heard one deeper
than what typed, so a watcher or a listener that types what it hears
stops at 8 deep as well. Where its shell says how its commands run
(imux's hooks, OSC 133), what a running command does is heard in the
chain that started it: text typed while it runs is an answer to it (a
watcher typing `y` at each `overwrite?`), heard no deeper, so an
auto-answer answers every question of one command, up to 64 answers
typed by scripts (counted again from each new command, and from a
person typing to it); past those each answer goes one deeper, so a
watcher typing what it watches for into a shell or REPL the command
runs (`bash`, `ssh`, `python3`) stops at the depth too. What the
command's end makes (its `pane.failed`) is heard in its chain however
long it ran, while nothing was typed after it ended (where the shell
says only ends, no starts, the command is the line typed before its
end, heard in what typed it); its
`input.history` entry is heard in that chain whatever was typed after,
as each entry is heard in what caused it when it was
kept, not in whatever is in effect when it is told. A snippet kept by a
script's `imux::call("input.snippet")` is heard one deeper than the
call, so a listener of `input.history` keeping one for each entry it
hears stops at 8 deep too. Text that starts a new command goes one deeper. A shell that says nothing of its commands
is held to what typed into it in the last second. A key typed into a
feed pane is that typer's doing too: its `pane.key` is heard one
deeper. A program told an action or a topic
keeps the deepest it was told in the last second: something
shallower heard meanwhile never starts its count again. Only what nothing in
a script set off starts at 0: a script's load, a person's or a shell's
trigger, a timer made at load time, a topic published from outside, a
program started at load time saying something on its own. Each of
those begins a chain of its own, and all it sets off carries it. A
timer whose function is refused a trigger for its depth is cancelled,
with the timers it set to run again. A timer that runs again and again
(an `imux::every`, an `imux::after` made by a timer's function) made in
a listener while a shallower one made in a listener of the same chain
runs is refused, and the shallower ones cancelled, and that said: each
of their ticks would make another. Another chain's timers are never
touched, so periodic work goes on for good when made at load time or
by a listener of a person's trigger, whatever other plugins' triggers
make.

Under all that, each listener, hook, service `event` function and
program told events runs 1,000 times at once at most, and 200 times a
second on and on; each `on_output` watcher 4,096 times at once and
2,048 a second. Past that its runs are skipped till it slows, and that
is said (once a minute at most): a loop the depth missed runs no faster.
A function's run counts only if it did something (asked for a
command, a send, a notice, a call, a trigger or a publish, made a
timer, started or wrote to a program): one that only counts or keeps
what it hears cannot loop, and hears every line of
`seq 3000 | imux publish build.log`. A program told events counts each.
A person's typing, the session's own events, and a script's burst (a
trigger for each of a few hundred panes) never come near it. At most
4,096 of what the scripts ask (triggers, commands, calls) wait to be
done, and the session does 1,024 a turn, the rest the next: past that
they are dropped, counted and said; a call dropped is answered all the
same, its function hearing `dropped`.

A trigger also publishes `action.NAME` with the parameters, so an
extension hears it (`imux subscribe action.deploy`); only the session
publishes under `action.`, so none is passed off as triggered.

`imux::listen` takes a kernel topic too, or a pattern (`pane.exited`,
`build.*`, an extension's topic): any name that is no action's. The
function gets `#{ topic, data }` for each event; the session subscribes
for the scripts as a viewer, which hears all a viewer may. Each listener
runs held to the role in effect when it began to listen, and to the
trigger's caller's; a topic's to an operator's at most, as any operator
may publish one, unless only the session publishes it (its own topics:
`pane.`, `session.` …, not `action.`). An action takes no name under
the session's topics, and a topic published under an action's name is
said, not heard: its listeners hear the action's triggers only. A
service takes no name `scripts`: the one that hears the topics.

A program listening (`imux::listen("deploy", p)`) is written a line. What
it asks after cannot be tied to the line, so from the first trigger or
topic it hears from a lesser role (an operator's trigger, a topic any
operator may publish), it acts as that role at most, for the rest of its
run; that is said once.

```rust
imux::action(#{
    name: "greet",
    description: "say hello",
    params: #{ name: "string", times: "number?" },
});
imux::listen("greet", |params| imux::notify(`hello ${params.name}`));
imux::listen("pane.exited", |event| imux::notify(`${event.data.program} ended`));
```

```console
$ imux trigger greet name=Ada times=2      # greet triggered (1 listening)
$ imux trigger greet                       # fails: greet needs name (a string)
$ imux call action.list
```

`examples/rune/plugins/actions.rn` registers one, shows its progress and
calls the session.

## Timers

`imux::after(ms, f)` runs `f` once, `ms` milliseconds on;
`imux::every(ms, f)` every `ms` (50 at the least), the first `ms` on.
Each gives a number, for `imux::cancel(id)`; 0 when refused (a time
below 0, or 256 timers already). They run on the session's thread,
under a callback's budget, held to the role in effect when they were
set; `:reload` takes them all away. One cancelled by another due at the
same time does not run. An `imux::after` made inside a timer's function
waits 50 ms at the least, as `imux::every` does, so a chain of them
never spins. An `imux::every` whose function runs out of its budget is
cancelled, and that said.

```rust
let n = imux::every(5000, || imux::progress("poll", #{ text: "polling" }));
imux::after(60000, || imux::cancel(n));
```

## Programs

`imux::spawn(#{ command, name, cwd, env, on_line, on_error, on_exit,
parse })` starts a program beside the session: in no pane, its stdin,
stdout and stderr pipes, in a process group of its own. It starts in its
script's folder (`plugins/`), or `cwd`, taken from there when relative;
`env` adds to its environment (a name never empty, without `=`; a
folder that is not there is said so, `no such folder: …`); `name` (its first word's file name when
left out) names its progress and its row. It gives a handle `p`:

| on the handle         | does                                                 |
|-----------------------|------------------------------------------------------|
| `p.write(text)`       | writes the text to its stdin                         |
| `p.send(action, params)` | writes one JSON line, `{"action": …, "params": …}` |
| `p.close()`           | closes its stdin, once what was written is written   |
| `p.kill()`            | ends it and its group: `SIGTERM`, then stopped 2 seconds later |
| `p.id()`              | its number (0: it never started)                     |

`imux::listen(name, p)` streams each trigger of action `name` into its
stdin as `p.send` writes it (a topic's events as `{"event": …, "data":
…}`).

Its stdout is read a line at a time. With `parse: "auto"` (the
default), a line that is a JSON object with one of these keys is a
request to imux:

| line                                                  | does |
|-------------------------------------------------------|------|
| `{"progress": 40, "text": "copying", "name"?: "copy"}` | its progress (`null`: busy; `"done"`: done), named as the program when no name is given |
| `{"trigger": "deployed", "params": {…}}`              | triggers an action, its parameters checked |
| `{"publish": "build.done", "data": …}`                 | publishes an event (never under the session's own topics) |
| `{"call": "pane.list", "params": {…}, "id": 7}`        | calls a kernel method; the answer is written back to its stdin as `{"id": 7, "result": …}` or `{"id": 7, "error": "…"}`, its `id` exactly as written (none without an `id`, nor with `"id": null`) |

Any other line is `on_line`'s: its text, or with `parse: "json"` its
JSON value (text when it is none); `parse: "lines"` makes no line a
request. Its stderr lines are `on_error`'s, else the session's log's (20
of them, then counted). `on_exit(code)` is told how it ended once its
output is all read: its exit code, -1 for a signal (ending it, too); the
progress it told goes with it. What it asks, and its functions, are
held to the role in effect when it started.

`imux::run(command, |output, code| ...)` runs a program once, in its
script's folder, its stdin closed (`cat`, `wc -l` read their end at
once), and hands the function its whole output, stdout and stderr (1
MiB at most: nothing after the line that did not fit, `(cut at 1 MiB)`
at its end), and its exit code. One that never starts (no such
program, an empty command, 32 running already) is said, and hands it
why, `imux::run: …`, and -1, at the session's next turn.

What bounds them, so none holds the session:

- **Roles**: a viewer's starts none (`imux::spawn` and `imux::run` are
  refused, said).
- **How many**: 32 at once.
- **Lines**: one longer than 1 MiB is cut there, the rest of it skipped.
  Lines are read on threads of their own and handed to the session's
  thread through a queue of 256: a program writing faster waits, its
  pipe full (reading stops), never the session nor its memory; at most
  256 of a program's lines are heard a turn.
- **Its stdin**: what is written goes through a queue of 256 writes and
  1 MiB (one write alone is taken however long); a program that does
  not read its stdin has what does not fit dropped, counted
  (`:services`), and said once.
- **Their end**: each ends with its group (`SIGTERM`, then stopped 2
  seconds later) on `:reload`, when the session ends, by `p.kill()`, and
  from `:services`, which lists them as rows of their own (`deploy#3`:
  its script, pid, lines read and written, writes dropped), Enter
  stopping one (`services stop deploy#3` says so when it was ended
  already). A program that ends while what it started holds its stdout
  or stderr open (`sh -c 'server & echo started'`) has its group ended 2
  seconds later, as `p.kill()` would; its exit code is its own.
- **A crashed server**: one killed outright (`kill -9`) leaves its
  programs running, their stdin closed: imux cannot end what it started
  once it is gone.

`examples/rune/plugins/deploy.rn` starts `deploy.py` at the first
`deploy`, streams each `deploy` into it, and hears the `deployed` it
triggers back:

```python
for line in sys.stdin:
    message = json.loads(line)
    env = message["params"]["env"]
    print(json.dumps({"progress": 50, "text": f"copying ({env})"}), flush=True)
    print(json.dumps({"trigger": "deployed", "params": {"env": env, "ok": True}}), flush=True)
```
