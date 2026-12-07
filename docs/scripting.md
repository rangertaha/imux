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
command or key) after 10 million, and said so. One limit Rune 0.14 does
not keep: a closure its own functions call back (`iter().map(|x| ...)`)
runs unbudgeted, so an endless loop in one still holds the session. See
`examples/rune/`.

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
