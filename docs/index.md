# imux

**An i3-style tiling terminal multiplexer.** tmux's sessions, i3's tree:
workspaces, split, tabbed, stacked and carousel layouts, floating panes.
A server keeps every session alive while clients attach and detach;
programs, Rune scripts, extensions and AI agents drive it from outside.

![imux at a glance: a server of sessions; you, scripts, programs and agents drive it](diagrams/overview.svg)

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
live, the most used first ([usage](guide/errors.md#errors-and-watches-the-tree-weighed-by-signals)).

Layouts go beyond splits: tabbed, stacked, and a carousel with the open
pane in front and its neighbours behind.

![The carousel layout](img/carousel.svg)

## The book

It starts from nothing and goes deeper a part at a time: **First steps**
gets you working in a few minutes; the parts after it are the full
guide, scripting and extending, the mesh, whole workflows, and how imux
is built. The pages read on GitHub too.

```{toctree}
:caption: First steps
:maxdepth: 1

start/first-session
start/panes
start/layouts
start/workspaces
start/finding-your-way
start/scrolling
start/config
start/next
```

```{toctree}
:caption: Using imux
:maxdepth: 2

install
usage
keys
platforms
table
charts
nu
streams
fdc3
```

```{toctree}
:caption: Scripting and extending
:maxdepth: 2

plugins
scripting
extending
extensions
mcp
nushell
ui-tutorial
```

```{toctree}
:caption: Across machines
:maxdepth: 2

mesh
pki
```

A [fleet in 3D](fleet-3d.html): nodes, panes, streams and events, to
turn and zoom.

```{toctree}
:caption: The crates
:maxdepth: 2

crates/index
```

```{toctree}
:caption: Use cases
:maxdepth: 2

use-cases/index
```

```{toctree}
:caption: Under the hood
:maxdepth: 2

architecture
tui-patterns
performance
development
comparison
video
```

[Source on GitHub](https://github.com/rangertaha/imux)
