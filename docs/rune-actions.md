# Actions: messages with parameters

![imux: actions, recorded](casts/actions.svg)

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
for the scripts as an operator: what was typed (`input.history`) is heard too. Each listener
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
