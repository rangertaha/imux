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

![imux: tiling, recorded](casts/tiling.svg)

A session lives on when you detach: vim, its text, all of it, there when
you attach again.

![imux: sessions, recorded](casts/sessions.svg)

A failing command, or a line matching a watch (`:/ ERROR`), weighs its
pane: the borders above it and its workspace's number turn toward red,
the leader's `e n` goes to it and `e c` clears it. `/` finds any pane, previewed
live, the most used first ([usage](guide/errors.md#errors-and-watches-the-tree-weighed-by-signals)).

Layouts go beyond splits: tabbed, stacked, and a carousel with the open
pane in front and its neighbours behind.

![The carousel layout](img/carousel.svg)

## The book

Seven scopes, the simplest first, each a few sections that open in the
menu:

| scope | for | sections |
|---|---|---|
| **Learn** | getting going | [Get started](start/index.md), [Install](install.md), [Use cases](use-cases/index.md) |
| **Use** | everyday work, in three levels | [Basic](guide/basic.md), [Intermediate](guide/intermediate.md), [Advanced](guide/advanced.md) |
| **Reference** | looking things up | [Keys](keys.md), [Program](reference/cli.md), [Commands](reference/commands.md), [Settings](reference/settings.md) |
| **Automate** | making imux do the work | [Orchestration](orchestration.md), [AI Agents](ai-agents.md), [Extensions](extensions.md), [Context Links](fdc3.md) |
| **Operate** | machines, networks, safety | [Platforms](platforms.md), [Networking](mesh-service.md), [Security](security/index.md) |
| **Build** | programs with imux's UI | [UI tutorial](ui-tutorial.rst), [UI Components](components/index.md), [Crates](crates/index.md) |
| **Background** | how it is built and why | [Architecture](architecture.md), [Performance](performance.md) and more |

The pages read on GitHub too.

```{toctree}
:caption: Learn
:maxdepth: 2

Get started <start/index>
Install <install>
Use cases <use-cases/index>
```

```{toctree}
:caption: Use
:maxdepth: 2

Overview <usage>
Basic <guide/basic>
Intermediate <guide/intermediate>
Advanced <guide/advanced>
```

```{toctree}
:caption: Reference
:maxdepth: 2

Keys <keys>
Program <reference/cli>
Commands <reference/commands>
Settings <reference/settings>
```

```{toctree}
:caption: Automate
:maxdepth: 2

Orchestration <orchestration>
AI Agents <ai-agents>
Extensions <extensions>
Context Links <fdc3>
```

```{toctree}
:caption: Operate
:maxdepth: 2

Platforms <platforms>
Networking <mesh-service>
Security <security/index>
```

```{toctree}
:caption: Build
:maxdepth: 2

UI tutorial <ui-tutorial>
UI Components <components/index>
Crates <crates/index>
```

```{toctree}
:caption: Background
:maxdepth: 2

Architecture <architecture>
Key design <key-design>
Performance <performance>
TUI patterns <tui-patterns>
Development <development>
Comparison <comparison>
Video <video>
```

[Source on GitHub](https://github.com/rangertaha/imux)
