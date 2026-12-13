---
title: imux
---

# imux

**An i3-style tiling terminal multiplexer.** tmux's sessions, i3's tree:
workspaces, split, tabbed, stacked and carousel layouts, floating panes.
A server keeps every session alive while clients attach and detach;
programs, Rune scripts, extensions and AI agents drive it from outside.

![imux: four terminals tiled, each named](img/hero.svg)

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # running and saved sessions
$ imux attach -t work           # back to one
$ imux kill -t work             # end one
```

Inside you start in COMMAND, where i3's keys work without `$mod`:
`Return` opens a terminal, `h j k l` move the focus, `1…0` switch
workspaces, `i` types into the terminal (`$mod+Esc` back), and from
there i3's `$mod` keys alone are imux's; `$mod+Shift+e` detaches, `?`
shows help, and `M` at the bar's
left end (or a right-click on a pane) opens the menu, which says each
command's key as you pick it.

![The menu: each item's command and key](img/menu.svg)

<div class="cast" data-src="casts/tiling.cast"></div>

A session lives on when you detach: vim, its text, all of it, there when
you attach again.

<div class="cast" data-src="casts/sessions.cast"></div>

A failing command, or a line matching a watch (`:/ ERROR`), weighs its
pane: the borders above it and its workspace's number turn toward red,
the leader's `e n` goes to it and `e c` clears it. `/` finds any pane, previewed
live, the most used first ([usage](usage.md#errors-and-watches-the-tree-weighed-by-signals)).

Layouts go beyond splits: tabbed, stacked, and a carousel with the open
pane in front and its neighbours behind.

![The carousel layout](img/carousel.svg)

## Guide

* [Install and build](install.md): releases, checksums, Cargo, `make`
* [Using imux](usage.md): sessions, views, keys, layouts, finding
  panes, errors and watches, use, the operator (what you do, learned
  and predicted), the bar and the menu, modes, timers, config
* [Keys: the pattern and the conflicts it avoids](keys.md)
* [TUI design patterns](tui-patterns.md): modes, the one bar, overlays,
  teaching, the tiling, terminals, registering, drawing
* [Writing plugins, scripts and services](plugins.md): a step-by-step
  guide with examples, from a one-line script to panes of widgets,
  tasks, services and helper programs
* [Scripting in Rune](scripting.md): config, commands, hooks, panes,
  widgets, tasks, services, progress, calls, actions, timers, programs
* [Streams](streams.md): programs reading and writing a pane, and
  messages with `imux pub` and `imux sub`
* [The table pane](table.md): a table a program fills with JSON lines,
  sorted, its columns arranged, actions with forms, what is done told back
* [The candles and ladder panes](charts.md): a candlestick chart and a
  depth ladder a program fills the same way, orders asked from the ladder
* [FDC3](fdc3.md): context channels and intents between panes and
  programs, `imux fdc3`
* [The nushell pane](nu.md): nushell lines in a box, their values as
  tables, `$env.CONTEXT` and `follow`
* [AI agents (MCP)](mcp.md): `imux mcp` and its tools
* [Systems, terminals and running as a service](platforms.md): symbols
  (`glyphs`), each system's keys (`os`), systemd
* [Performance](performance.md)

## Extending and the extensions

* [Extending imux: the service protocol, host API, streams](extending.md)
* [The kernel and the extensions](extensions.md): imux dag, imux fleet,
  imux mesh, imux agents, imux store, imux search
* [Use cases: what imux is for, each with its diagram](use-cases/index.md)
* [Architecture: the core, the kernel, the extensions](architecture.md)
* [The mesh: design and threat model](mesh.md)
* [The fleet's PKI: certificates, YubiKeys](pki.md)
* [A fleet in 3D: nodes, panes, streams and events, to turn and zoom](fleet-3d.html)

## More

* [imux, tmux, zellij and GNU screen compared](comparison.md)
* [Development: the crates, `make check`, the status](development.md)
* [Building a UI on ctm, step by step](https://github.com/rangertaha/imux/blob/main/docs/ui-tutorial.rst):
  the component tile manager imux is built on
* [The video, storyboarded: a tour, scene by scene](video.md)
* [Source on GitHub](https://github.com/rangertaha/imux)
