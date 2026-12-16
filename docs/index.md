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

Eleven parts. **First steps** gets you working in a few minutes and
teaches as it goes. **Guide** shows how to do a task: a topic a page,
then whole workflows. **Orchestration** runs tasks in order, in
parallel and across machines. **UI Components** is every part of the screen and
every widget, a page each. **Context Links** (FDC3) is how panes share what they show
and ask each other for work. **Networking** is everything across the network: sessions on other
machines, files and ports between them, and the fleet.
**Extensions** is Rune, scripts, plugins and services of your own.
**AI Agents** is agents driving imux, and imux running agents.
**Security** is who may reach a session and what each may do, the
PKI and the threat model.
**Reference** lists what there is: keys, commands, settings, the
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
UI tutorial <ui-tutorial>
```

```{toctree}
:caption: Guide
:maxdepth: 2

Using imux <usage>
Use cases <use-cases/index>
Tables <table>
Charts <charts>
Nushell <nushell>
```

```{toctree}
:caption: Orchestration
:maxdepth: 2

Overview <orchestration>
DAG <dag>
Streams <streams>
```

```{toctree}
:caption: UI Components
:maxdepth: 2

Overview <components/index>
Screen <components/screen-parts>
Overlays <components/overlays>
Lists <components/lists>
Inputs <components/inputs-group>
Trees & text <components/trees-and-text>
Charts <components/charts>
Activity <components/activity>
Dialogs <components/dialogs>
Media <components/media>
```

```{toctree}
:caption: Context Links
:maxdepth: 2

Overview <fdc3>
Channels <fdc3-channels>
Intents <fdc3-intents>
In panes <fdc3-panes>
Reference <fdc3-reference>
```

```{toctree}
:caption: Networking
:maxdepth: 2

Overview <mesh-service>
Networks <mesh-network>
Files <mesh-files>
Ports <mesh-ports>
Fleet <fleet>
Records <mesh-records>
```

A [fleet in 3D](fleet-3d.html): nodes, panes, streams and events, to
turn and zoom.

```{toctree}
:caption: Extensions
:maxdepth: 2

Overview <extensions>
Tutorial <rune-tutorial>
Rune <rune>
Scripts <scripts>
Plugins <plugins>
Actions <rune-actions>
Services <services>
Any language <extending>
```

```{toctree}
:caption: AI Agents
:maxdepth: 2

Overview <ai-agents>
MCP server <mcp>
Agents <agents>
Crews <agent-crews>
MCP tools <reference/mcp-tools>
```

```{toctree}
:caption: Security
:maxdepth: 2

Overview <security/index>
Authentication <security/authentication>
Authorization <security/authorization>
Roles <security/roles>
Permissions <security/permissions>
PKI <pki>
Threat model <mesh>
```

```{toctree}
:caption: Reference
:maxdepth: 2

Keys <keys>
Commands <reference/commands>
Settings <reference/settings>
Store <store>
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
