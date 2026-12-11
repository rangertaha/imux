---
title: Scripting in Rune
---

# Scripting in Rune

A session runs `~/.config/imux/init.rn`, then `~/.config/imux/plugins/*.rn`
by name, as it starts: each script's `pub fn main()`. Scripts are
[Rune](https://rune-rs.github.io). A script that fails does not stop the
session: what went wrong shows on the command line, and in full in the
session's log (`$XDG_RUNTIME_DIR/imux/NAME.log`). Nor does one that
never returns: scripts run on the session's own thread, so `main` is
stopped after 100 million instructions and a callback (a segment, hook,
command, key, or a service's call or event) after 10 million, and said
so. Every instruction counts, a closure's that Rune's own functions call
back (`v.sort_by(|a, b| ...)`, `iter().map(|x| ...)`) too, and so does
each step Rune's own functions take for a script: each item an iterator
gives `count`, `nth`, `fold` or `collect` (`(0..).iter().count()`), each
value compared or hashed inside another (a list holding the same list
twice at each of 60 levels is 2^60 of them). A command (`:name`, `imux
run name`) that fails says so each time, and `imux run` fails with it.
See `examples/rune/`.

`:reload` runs the scripts again, as at start but with
`imux::restored()` true (the session has its panes): their commands,
keys, segments, hooks, watches and services are what they define now,
and what they held before is let go. A script pane open stays open,
drawn by the pane of its name the scripts define now, or saying none
does. A plugin's service stopped (`imux NAME stop`) stays stopped.

What else is bounded, each failing the script that went past it, said,
never the session:

- **Memory**: the scripts hold 256 MiB at most, all of them together,
  for the session's life: what a call takes while it runs and what the
  scripts keep between calls (a list a closure captured, grown at each
  call) alike. What they let go is given back; `:reload` lets go of all
  the scripts held and makes the 256 MiB whole again (a list holding
  itself is never freed otherwise).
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
call does no more than say something (`imux::notify`); an operator's
runs no admin's command (`host kill-session`, `host reload`), whenever
it is done, a script calling itself included.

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
| `imux::segment(name, \|pane\| ...)`     | a status-line segment, named in the config's `statusline`: the text it shows for `pane` (`#{ pane, title, component, cwd, focused }`), `()` for none |
| `imux::on(event, \|arg\| ...)`          | `attach`, `detach` (clients left), `focus` (title), `pane-open`, `pane-exit` (program), `rename` (the session's new name; `imux::session()` says it from then on) |
| `imux::on_output(text, \|line, program\| ...)` | a line of any terminal's output holding `text` |
| `imux::pane(#{ name, title, render, key, every })` | a pane of its own: `:open name` (not `terminal`, `chat` or `feed`, imux's own) |
| `imux::service(#{ name, subscribe, provide, event })` | a service of the session's kernel (while starting), an operator: it hears the topics `subscribe` names (`event(topic, data)`), answers the methods `provide` maps to functions (`params` in, the answer out; none of the session's own, nor in its namespaces, an extension's or another plugin's, whichever loads first: `pane.`, `mesh.`, `store.`), and is listed in `:services`; an extension named like a plugin's service or one of its methods' namespaces is left out |
| `imux::publish(topic, data)`          | an event for the topic's subscribers: in a service's functions as that service, elsewhere as the session; never under one of the session's own topics (`pane.*`, `mesh.*` and the like) |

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
