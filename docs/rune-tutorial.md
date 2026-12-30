# Rune, step by step: plugins, scripts and services

This page builds up from a one-line script to a plugin with its own
pane, tasks, a service other programs call, and a helper program in
Python. Each step is a whole file you can copy. The full reference is
[Scripting in Rune](rune.md). Ready-made examples are in
`examples/rune/`.

![What a plugin plugs into: commands, panes, tasks, watches, services](diagrams/plugin.svg)

There are three ways to add to imux:

| way | written in | runs | good for |
|-----|-----------|------|----------|
| **script / plugin** | [Rune](https://rune-rs.github.io) | inside the session | commands, keys, panes, widgets, tasks, hooks |
| **service** | Rune (a plugin's `imux::service`) | inside the session, on the kernel | methods other programs call, events they hear |
| **extension** | any language | its own process | long-running work, other libraries, other machines |

Start with a script. Move to an extension only when you need another
language or a process of your own.

## 1. Your first script

imux runs `~/.config/imux/init.rn` as a session starts. Then it runs
every `~/.config/imux/plugins/*.rn`, by name. Each one's `pub fn main()`
runs once.

```rust
// ~/.config/imux/init.rn
pub fn main() {
    imux::notify(`hello from session ${imux::session()}`);
}
```

Start a session, or run `:reload` in one: the line shows on the command
line. A script that fails says why there, and in full in the session's
log (`$XDG_RUNTIME_DIR/imux/NAME.log`).

`init.rn` is your own setup. Files in `plugins/` are plugins: each does
one thing, and you can share it by copying the file.

## 2. A command

`imux::define` adds a command to the `:` line.

```rust
// ~/.config/imux/plugins/run.rn
pub fn main() {
    // `:run make test` types the line into the focused terminal.
    imux::define("run", |args| imux::send(`${args}\n`));
    // `:top` opens htop in a new pane.
    imux::define("top", |args| imux::open(["htop"]));
}
```

Tab completes it like imux's own commands. `imux run run make test`
runs it from a shell.

## 3. A key

`imux::bind` binds keys to a function, while the scripts start.

```rust
pub fn main() {
    let tabbed = #{ on: false };
    imux::bind("$mod+p", || {
        tabbed.on = !tabbed.on;
        imux::command(if tabbed.on { "layout tabbed" } else { "layout toggle split" });
    });
}
```

Alt+`t`, and Alt+`b f d u l c y .` and Backspace, stay the shell's while
you type in one, bound or not: pick another key.

`imux::command` runs any of imux's commands: `split v`, `workspace 3`,
`focus left`, `floating toggle`.

Closures keep their state in an object they capture (`tabbed` here).
The object lives as long as the session, until `:reload`.

## 4. A layout at start

Panes opened in `main` replace the default shell, so `init.rn` can lay
the session out. Check `imux::restored()` so that a session coming back
from its saved layout keeps it.

```rust
pub fn main() {
    if !imux::restored() {
        imux::open([]);                 // a shell
        imux::open(["htop"]);
        imux::command("split v");
        imux::open(["tail", "-f", "/var/log/syslog"]);
        imux::command("focus left");
    }
}
```

## 5. Reacting to what happens

Hooks run a function when something happens in the session.

```rust
// ~/.config/imux/plugins/watch.rn
pub fn main() {
    // A line in any terminal holding FAILED.
    imux::on_output("FAILED", |line, program| imux::notice("error", `${program}: ${line}`));
    // A pane's program ended.
    imux::on("pane-exit", |program| imux::notify(`${program} ended`));
    // A client attached.
    imux::on("attach", |clients| if clients == "1" { imux::notify("welcome back") });
}
```

The events are `attach`, `detach`, `focus`, `pane-open`, `pane-exit` and
`rename`. `imux::notice` posts a notice that is counted on the bar.
`imux::notify` only says it on the command line.

## 6. A status-line segment

A segment is text on the status line. List it in the config's
`statusline`. It runs at every draw, so keep it quick. It can only
return text: whatever it asks of the session is refused.

```rust
pub fn main() {
    imux::segment("venv", |pane| if pane.cwd.ends_with("imux") { "py3.12" } else { () });
}
```

## 7. A pane of text

`imux::pane` defines a kind of pane: `:open NAME` opens one. `render`
returns its text; `key` gets each key pressed in it; `every` redraws it
every so many milliseconds.

```rust
// ~/.config/imux/plugins/counter.rn
pub fn main() {
    let state = #{ n: 0 };
    imux::pane(#{
        name: "counter",
        title: "Counter",
        render: |w, h| `count: ${state.n}\n(j up, k down)`,
        key: |key| {
            if key == "j" { state.n += 1; }
            if key == "k" { state.n -= 1; }
        },
    });
}
```

## 8. A pane of widgets

`render` may return widgets instead of text. These are imux's own
building blocks: rows and columns, text, boxes, gauges, progress bars,
sparklines, lists, tables and buttons. `click(id, value)` hears a click
on a button (its label) or a list line (its number).

```rust
// ~/.config/imux/plugins/system.rn
pub fn main() {
    let state = #{ load: [1, 3, 2, 5, 4, 6, 3], picked: 0 };
    imux::pane(#{
        name: "system",
        title: "System",
        every: 2000,
        render: |w, h| #{ rows: [
            #{ text: "System", tone: "bold" },
            #{ gauge: 72, label: "disk", unit: "%", warn: 80, danger: 95 },
            #{ gauge: 38, label: "memory", unit: "%", warn: 80, danger: 95 },
            #{ sparkline: state.load, label: "load" },
            #{ cols: [
                #{ box: #{ list: ["web", "db", "cache"], selected: state.picked, id: "hosts" },
                   title: "Hosts", size: 16 },
                #{ box: #{ table: [["web", "up"], ["db", "up"], ["cache", "down"]],
                           headings: ["host", "state"] }, title: "State" },
            ] },
            #{ buttons: ["Refresh"], id: "do", align: "right" },
        ] },
        click: |id, value| {
            if id == "hosts" { state.picked = value; }
            else if value == "Refresh" { state.load.push(state.load[0]); state.load.remove(0); }
        },
    });
}
```

Parts without a `size` take their own height (text its lines; a gauge,
bar, sparkline or buttons one line), and the rest share what is left.
All the parts are listed under [Widgets](rune.md#widgets).

The script runs only when the pane is due: after a click, a key, a
resize, or each `every`. Each frame just draws what it last returned.

## 9. Tasks

`imux::task` runs a command as a task. It gets a progress row while it
runs and a notice when it ends, and then `done(output, code)` is told
how it went.

```rust
pub fn main() {
    imux::define("build", |args| imux::task(#{
        name: "build",
        command: "cargo build",                  // a line for sh -c, or a list
        done: |output, code| if code == 0 { imux::notify("built") },
    }));
    // In a terminal of its own, to watch and type into.
    imux::bind("$mod+F5", || imux::task(#{ command: ["cargo", "test"], pane: true }));
}
```

`examples/rune/plugins/tasks.rn` puts the two together: a pane listing
tasks, a table of the last runs, a gauge of how many passed, and Run, In
a pane and Clear buttons. Copy it to `~/.config/imux/plugins/` and
`:open tasks`.

## 10. Timers and progress

```rust
pub fn main() {
    // Every 5 seconds, until cancelled a minute later.
    let poll = imux::every(5000, || imux::progress("poll", #{ text: "polling" }));
    imux::after(60000, || { imux::cancel(poll); imux::done("poll"); });

    // A bar that fills: value 0 to 100, or () while busy with no measure.
    imux::progress("import", #{ value: 40, text: "importing" });
}
```

`:monitor` shows each progress row.

## 11. Calling the session

`imux::call` calls any of the session's methods, the same ones `imux
call` and AI agents use. The answer comes later, to the function.

```rust
pub fn main() {
    imux::define("count", |args| imux::call("pane.list", #{}, |panes, error| {
        match error {
            Some(why) => imux::notify(`pane.list: ${why}`),
            None => imux::notify(`${panes.len()} panes`),
        }
    }));
}
```

`imux call method.list` lists every method.

## 12. Actions: messages with parameters

An action is a named message with typed parameters. Anything can
trigger one: a script, `:trigger`, `imux trigger`, a program, an agent.
Every function listening to it hears it.

```rust
// ~/.config/imux/plugins/greet.rn
pub fn main() {
    imux::action(#{
        name: "greet",
        description: "say hello",
        params: #{ name: "string", times: "number?" },   // ? marks optional
    });
    imux::listen("greet", |params| {
        for n in 0..params.get("times").unwrap_or(1) {
            imux::notify(`hello ${params.name}`);
        }
    });
}
```

```console
$ imux trigger greet name=Ada times=2
$ imux subscribe action.greet          # each trigger, as it comes
```

`imux::listen` also hears the session's topics (`pane.failed`,
`pane.opened`), each as `#{ topic, data }`.

## 13. A service

A service joins the session's kernel. It answers methods (`provide`),
hears topics (`subscribe`), and publishes its own events. Other
scripts, programs (`imux call`), extensions and AI agents reach it the
same way, and `:services` lists it.

```rust
// ~/.config/imux/plugins/panelog.rn
pub fn main() {
    let state = #{ opened: 0, closed: 0 };
    imux::service(#{
        name: "panelog",
        subscribe: ["pane.opened", "pane.closed"],
        provide: #{
            "panelog.count": |params| #{ opened: state.opened, closed: state.closed },
            "panelog.reset": |params| { state.opened = 0; state.closed = 0; #{ ok: true } },
        },
        event: |topic, data| {
            if topic == "pane.opened" { state.opened += 1; } else { state.closed += 1; }
            imux::publish("panelog.changed", #{ opened: state.opened, closed: state.closed });
        },
    });
}
```

```console
$ imux call panelog.count          # {"closed":0,"opened":3}
$ imux subscribe panelog.changed   # each change
```

Enter on its row in `:services` stops and starts it. Its methods cannot use the session's
own namespaces (`pane.`, `mesh.`, `store.`).

## 14. A helper program

`imux::spawn` starts a program beside the session. Its stdout lines
come back to the script. A JSON line with `progress`, `trigger`,
`publish` or `call` is a request to imux.

```rust
// ~/.config/imux/plugins/deploy.rn
pub fn main() {
    imux::action(#{ name: "deploy", description: "deploy", params: #{ env: "string" } });
    let p = imux::spawn(#{
        name: "deploy",
        command: ["python3", "deploy.py"],        // next to this file
        on_line: |line| imux::notify(`deploy.py: ${line}`),
        on_exit: |code| imux::notify(`deploy.py ended (${code})`),
    });
    imux::listen("deploy", |params| p.send("deploy", params));
}
```

```python
# ~/.config/imux/plugins/deploy.py
import json, sys
for line in sys.stdin:
    env = json.loads(line)["params"]["env"]
    print(json.dumps({"progress": 50, "text": f"copying to {env}"}), flush=True)
    print(json.dumps({"progress": "done"}), flush=True)
    print(f"deployed to {env}", flush=True)
```

`imux::run(command, |output, code| ...)` runs a program once and hands
its whole output back.

## 15. Outside imux: programs and extensions

A program in any language can drive imux without a script:

* **A table, chart or ladder pane:** write JSON lines to the pane's
  `feed` stream, and read what the person does from its `events` stream
  ([the table pane](table.md), [charts](charts.md)).

  ```console
  $ pane=$(imux call pane.open '{"kind": "table"}' | jq .pane)
  $ ./prices.py | imux stream --send -p "$pane" feed
  ```

* **Calls and events from a shell:** `imux call pane.list`, `imux
  subscribe pane.opened`, `imux pub build.done '{"ok": true}'`
  ([streams](streams.md)).
* **An extension:** a program of its own that joins the kernel with a
  manifest, provides methods and hears topics, as a Rune service does
  ([extending imux](extending.md), with a Python example).

## Tips

* `:reload` runs the scripts again: commands, keys, panes, services and
  timers become what they define now, and the programs they started end.
* Scripts run on the session's thread, so a loop that never ends is
  stopped (after 10 million instructions in a callback) and said. Keep
  slow work in `imux::task`, `imux::run` or `imux::spawn`. Those run
  beside the session.
* A script pane only runs its `render` when due, so heavy work there
  slows only that pane's redraws. Prefer `every` of a second or more.
* The limits (memory, how many hooks and programs) are listed in
  [Scripting in Rune](rune.md).
