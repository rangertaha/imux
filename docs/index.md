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

Seven parts. **First steps** gets you working in a few minutes and
teaches as it goes. **Guide** shows how to do a task: a topic a page,
then whole workflows. **UI Components** is every part of the screen and
every widget, a page each. **FDC3** is how panes share what they show
and ask each other for work. **Mesh** is sessions on other machines.
**Reference** lists what there is: keys, Rune, the services, MCP, the
crates. **Background** is how imux is built and why. The pages read on GitHub too.

```{toctree}
:caption: First steps
:maxdepth: 1

First session <start/first-session>
Panes <start/panes>
Layouts <start/layouts>
Workspaces <start/workspaces>
Finding things <start/finding-your-way>
Scrolling <start/scrolling>
Your config <start/config>
Next steps <start/next>
Install <install>
Rune tutorial <rune-tutorial>
UI tutorial <ui-tutorial>
```

```{toctree}
:caption: Guide
:maxdepth: 2

Using imux <usage>
Use cases <use-cases/index>
Tables <table>
Charts <charts>
Streams <streams>
Nushell <nushell>
Extensions <extending>
```

```{toctree}
:caption: UI Components
:maxdepth: 1

Overview <components/index>
Bar <components/bar>
Pane frame <components/pane-frame>
Status line <components/status-line>
Layouts <components/layouts>
Floating layer <components/floating>
Leader <components/leader>
Help <components/help>
Picker <components/picker>
Map <components/map>
Menu <components/menu>
Command line <components/command-line>
Settings <components/settings>
Explorer <components/explorer>
Timer <components/timer>
Away <components/away>
Choosers <components/choosers>
List <components/list>
Fields <components/fields>
Inspector <components/inspector>
Table <components/table>
Choices <components/choices>
Form <components/form>
Inputs <components/inputs>
Textarea <components/textarea>
Date <components/date>
Range <components/range>
Buttons <components/buttons>
Tree <components/tree>
Browser <components/browser>
Reader <components/reader>
Log <components/log>
Chart <components/chart>
Candles <components/candles>
Ladder <components/ladder>
Gauge <components/gauge>
Sparks <components/sparks>
Timeline <components/timeline>
Tasks <components/tasks>
Progress <components/progress>
Spinner <components/spinner>
Clock <components/clock>
Toasts <components/toasts>
Dialog <components/dialog>
Login <components/login>
Image <components/image>
Spec <components/spec>
```

```{toctree}
:caption: FDC3
:maxdepth: 2

Overview <fdc3>
Channels <fdc3-channels>
Intents <fdc3-intents>
In panes <fdc3-panes>
Reference <fdc3-reference>
```

```{toctree}
:caption: Mesh
:maxdepth: 2

Overview <mesh-service>
Networks <mesh-network>
PKI <pki>
Records <mesh-records>
Design <mesh>
```

A [fleet in 3D](fleet-3d.html): nodes, panes, streams and events, to
turn and zoom.

```{toctree}
:caption: Reference
:maxdepth: 2

Keys <keys>
Commands <reference/commands>
Settings <reference/settings>
Rune <rune>
Actions <rune-actions>
Services <services>
DAG <dag>
Fleet <fleet>
Agents <agents>
Store <store>
MCP <mcp>
MCP tools <reference/mcp-tools>
Platforms <platforms>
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
