# imux

[![CI](https://github.com/rangertaha/imux/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/rangertaha/imux/actions/workflows/ci.yml)
[![Docs](https://readthedocs.org/projects/imux/badge/?version=latest)](https://imux.readthedocs.io/en/latest/)
[![Release](https://img.shields.io/github/v/release/rangertaha/imux)](https://github.com/rangertaha/imux/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)

**An i3-style tiling terminal multiplexer.** tmux's sessions, i3's tree:
workspaces, split, tabbed, stacked and carousel layouts, floating panes.
A server keeps every session alive while clients attach and detach, and
programs and AI agents drive it from the outside.

![imux in use: panes tiled and named, tabbed and stacked, a floating pane, a plan of tasks, the scrollback searched, the pane search, the tree exploded](docs/casts/tour.svg)

A minute of imux: tiling and naming
panes, a column as tabs then stacked, a floating pane, `imux dag` running
a plan a pane a task, a terminal's scrollback searched and selected, the
pane search, the tree exploded.

- **Tiling as i3 does it, modal as Neovim.** COMMAND, the default
  mode, holds i3's keys without `$mod`: `Return` opens a terminal,
  `h j k l` move the focus, `1…0` switch workspaces. `i` types into the
  terminal, which then keeps every key your shell or Neovim uses but
  imux's own `$mod` keys (`Alt+f` is the shell's);
  `$mod+Esc` comes back. imux's other keys are one leader's tree,
  `Space` in COMMAND and `$mod+o` from any mode, its keys shown as you
  go. The map (`$mod+g`) yanks, deletes and puts
  panes across workspaces by vim's keys; VISUAL (`v`) reads back the
  scrollback.
- **Sessions that last.** Detach, reattach, survive a crash or a reboot
  with the layout and each pane's directory brought back. Each client
  can have a view of its own.
- **One menu that teaches.** `M` on the bar (or a right-click) has
  every command, and says each one's key and `:command` as you pick it.
- **It shows you where to look.** A command that fails, or a line
  matching `:/ ERROR`, weighs its pane: the borders above it and its
  workspace's number on the bar turn toward red (`2✗3`); `Space e n`
  goes there, `Space e c` clears it. `/` finds any pane by name, program or
  folder, previewed live, and the panes you use most come first:
  `Space n` then `h l j k` walk them by use.
- **Scriptable from anywhere.** `imux send-keys`, `capture`, `open`,
  pane streams, `imux pub` and `imux sub` messages, Rune scripts, and a
  kernel that extensions in any language join.
- **For AI agents.** `imux mcp` is an MCP server: an agent works in
  panes you can watch; `imux agents` runs several side by side.
- **Pipelines, fleets, a mesh.** `imux dag` runs a DAG of tasks a pane
  each, `imux fleet` runs commands across machines, and `imux mesh`
  links sessions over libp2p with certificates.

### Layouts

<table><tr>
<td><img src="docs/img/tabbed.svg" alt="A column tabbed: a tab each"><br><sub><b>Tabbed</b>: a column's panes as tabs (<code>layout tabbed</code>, <code>Space l w</code>)</sub></td>
<td><img src="docs/img/stacked.svg" alt="A column stacked: a title row each"><br><sub><b>Stacked</b>: a title row each, the focused one open (<code>layout stacking</code>, <code>Space l s</code>)</sub></td>
</tr><tr>
<td><img src="docs/img/floating.svg" alt="A floating pane over the tiling"><br><sub><b>Floating</b>: a pane over the tiling (<code>floating toggle</code>, <code>Shift+Space</code>)</sub></td>
<td><img src="docs/img/explode.svg" alt="The tree drawn apart, each container boxed"><br><sub><b>Explode</b>: the tree drawn apart, each container boxed and named (<code>explode</code>, <code>Space l x</code>)</sub></td>
</tr><tr>
<td><img src="docs/img/carousel.svg" alt="The carousel layout"><br><sub><b>Carousel</b>: the pane in front, its neighbours behind (<code>layout carousel</code>, <code>Space l z</code>)</sub></td>
<td><img src="docs/img/places.svg" alt="One terminal in two places"><br><sub><b>One terminal, two places</b>: the map's <code>y</code>, then <code>p</code>; never a copy</sub></td>
</tr><tr>
<td><img src="docs/img/compact.svg" alt="Ten jobs, compact, each its progress bar"><br><sub><b>Compact panes</b>: too small to use, a row each, its description its progress bar</sub></td>
<td><img src="docs/img/monitor.svg" alt="The monitor listing every pane in progress"><br><sub><b>Monitor</b>: every pane in progress, in any workspace (<code>:monitor</code>)</sub></td>
</tr></table>

<table><tr>
<td><img src="docs/img/menu.svg" alt="The menu, showing each item's key and command"><br><sub><b>One menu</b>: each item's key and <code>:command</code></sub></td>
<td><img src="docs/img/dag.svg" alt="imux dag running a pipeline"><br><sub><b>imux dag</b>: a pipeline, a pane a task</sub></td>
</tr></table>

## Install

Download an archive for Linux, macOS or Windows from the
[releases](https://github.com/rangertaha/imux/releases), or build it:

```console
$ cargo install --locked imux
$ cargo install --locked --git https://github.com/rangertaha/imux imux   # the latest
```

## Start

```console
$ imux                     # attach to session 0, starting it if needed
$ imux new -s work         # a session named work
$ imux attach -t work      # back to it after $mod+Shift+e detaches
$ imux ls                  # the sessions
```

Inside, `$mod` is Alt. You start in COMMAND, where `Return` opens a
terminal, `s` splits below and `i` types into the terminal (`$mod+Esc`
back); `?` shows every key, and a click on `M` opens the menu.

## Docs

The docs are on **[the site](https://rangertaha.github.io/imux/)**, on
[Read the Docs](https://imux.readthedocs.io/) and in [`docs/`](docs/index.md):

| | |
|---|---|
| [Install and build](docs/install.md) | releases, checksums, Cargo, `make` |
| [Using imux](docs/usage.md) | sessions, views, keys, layouts, the bar and menu, modes, config |
| [Keys](docs/keys.md) | every key, mode by mode |
| [Why the keys are as they are](docs/key-design.md) | the pattern, and the conflicts it avoids |
| [Scripting in Rune](docs/rune.md) | config, commands, hooks, panes, services, [actions](docs/rune-actions.md), timers, programs |
| [Streams](docs/streams.md) and [extending](docs/extending.md) | programs reading and writing panes; the kernel's protocol and API |
| [The extensions](docs/services.md) | [imux dag](docs/dag.md), [fleet](docs/fleet.md), [mesh](docs/mesh-service.md), [agents](docs/agents.md), [history and search](docs/store.md) |
| [AI agents (MCP)](docs/mcp.md) | `imux mcp` and its tools |
| [Nushell](docs/nushell.md) | `nu_plugin_imux`: sessions and panes as nu tables, messages as a stream |
| [Systems and terminals](docs/platforms.md) | Linux, macOS, BSDs, Windows; colours and symbols; each system's keys; systemd |
| [Performance](docs/performance.md) | what it costs, and the gates CI holds it to |
| [Compared](docs/comparison.md) | imux, tmux, zellij and GNU screen |
| [Development](docs/development.md) | the crates, `make check`, the ctm tutorial |

## License

Copyright (C) 2026 Rangertaha

imux is free software: you can redistribute it and/or modify it under
the terms of the [GNU General Public License](LICENSE) as published by
the Free Software Foundation, either version 3 of the License, or (at
your option) any later version. It is distributed in the hope that it
will be useful, but WITHOUT ANY WARRANTY; without even the implied
warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.

Releases before 0.0.3 were published under the MIT license. The crates
in `vendor/` keep their own licenses (MIT, or MIT OR Apache-2.0 for
rune).
