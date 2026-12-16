# Plugins: one feature, one file

Each `~/.config/imux/plugins/*.rn` is a plugin, run by name after
`init.rn` as a session starts. A plugin does one thing and is shared by
copying the file. It is [Rune](rune.md), like a script, and can add:

| what | how | example |
|---|---|---|
| a command | `imux::define("name", \|args\| …)` | `:task build` |
| a pane drawn from widgets | `imux::pane(#{ name, render, key, click, every })` | `examples/rune/plugins/tasks.rn` |
| a pane of text | `imux::pane` giving text | `examples/rune/plugins/clock.rn` |
| a task with progress | `imux::task(#{ name, command, done })` | `examples/rune/plugins/tasks.rn` |
| a watch on output | `imux::on_output("FAILED", \|line, program\| …)` | `examples/rune/plugins/watch.rn` |
| an action with parameters | `imux::action` and `:trigger` | `examples/rune/plugins/actions.rn` |
| a program beside the session | a program it starts and talks to in JSON lines | `examples/rune/plugins/deploy.rn` |
| a service of the kernel | `imux::service(#{ name, subscribe, provide })` | `examples/rune/plugins/panelog.rn` |

![examples/rune/plugins/tasks.rn: a list, a table of runs, a gauge](img/tasks.svg)

To try one, copy it in and reload:

```sh
mkdir -p ~/.config/imux/plugins
cp examples/rune/plugins/tasks.rn ~/.config/imux/plugins/
imux reload              # or :reload in imux
```

then `:open tasks`.

## Safe to run

A plugin runs inside the session, so imux keeps it from harming it: one
that loops is stopped after a set number of instructions, one that
fails says why on the command line, and neither stops the session. A
plugin's service is held to its [role](security/roles.md), and one
named like one of imux's own extensions is left out.

The [tutorial](rune-tutorial.md) builds plugins step by step; every
function is in [Rune](rune.md).
