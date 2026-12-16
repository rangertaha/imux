# Extensions: Rune, scripts, plugins and services

imux is a small core you add to. There are three ways, from a few lines
of your own setup to a program of its own, and all of them reach the
session the same way: through its kernel, held to a [role](security/roles.md).

![What a plugin plugs into: commands, panes, tasks, watches, services](diagrams/plugin.svg)

Scripts and plugins are written in **Rune**, a small language that runs
inside imux: no build step, no process of its own, reloaded with
`:reload`. Services are programs in any language.

## Scripts

`~/.config/imux/init.rn` is your own setup, in
[Rune](https://rune-rs.github.io), run as a session starts: config
lines, a layout, keys bound to functions, commands of your own.

```rust
// ~/.config/imux/init.rn
pub fn main() {
    imux::bind("$mod+t", || imux::command("layout tabbed"));
    imux::define("run", |args| imux::send(`${args}\n`));
}
```

## Plugins

Each `~/.config/imux/plugins/*.rn` is a plugin: a Rune file that does
one thing, shared by copying it. A plugin can add commands, keys,
panes drawn from widgets, tasks with progress, watches on output, and
services of the kernel. `:reload` runs them again without restarting
the session. A script that loops for ever is stopped, and one that
fails says why on the command line; neither stops the session.

## Services

A service is a program, in any language, that joins a session's kernel:
it hears the session's events, calls its methods, provides methods of
its own, reads and writes panes' streams, and draws panes and bar
segments. It joins over the session's socket with JSON lines, or as a
manifest in `~/.config/imux/extensions/` that the session keeps
running:

```toml
# ~/.config/imux/extensions/builds.toml
command = ["builds-extension", "--interval", "30"]
role = "operator"
```

imux's own extensions are services too, compiled into the `imux`
program and off until you switch them on: the [DAG](dag.md),
[agents](agents.md), the [fleet](fleet.md), the [store](store.md),
search and the [mesh](mesh-service.md).

```sh
imux mesh enable        # with every session from now
imux services           # what the kernel runs, and what it measured of each
```

## Which to use

| you want | use |
|---|---|
| your own keys, layout and commands | a script: `init.rn` |
| one feature to keep or share | a plugin: `plugins/NAME.rn` |
| a pane drawn from widgets, a task with progress | a plugin |
| a program in Python, Go, Rust or a shell | a service |
| to watch or drive a session from outside it | a service, or `imux call` and `imux stream` |
| work that keeps running on its own | a service with a manifest |

## Where next

- [Tutorial](rune-tutorial.md): plugins, scripts and services, step by step.
- [Rune](rune.md): every Rune function imux gives.
- [Scripts](scripts.md): your own setup, `init.rn`.
- [Plugins](plugins.md): one feature a file, and what a plugin can add.
- [Actions](rune-actions.md): messages with parameters, from keys, menus and scripts.
- [Services](services.md): the kernel and imux's own extensions.
- [Any language](extending.md): the contract a service is written to.

```{toctree}
:hidden:

Tutorial <rune-tutorial>
Scripts <scripts>
Plugins <plugins>
Rune <rune>
Actions <rune-actions>
Services <services>
Store <store>
Any language <extending>
```
