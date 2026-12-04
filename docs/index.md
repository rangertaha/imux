---
title: imux
---

# imux

An i3-style tiling terminal multiplexer: tmux's sessions, i3's tree.
Workspaces, split, tabbed and stacked containers and floating panes hold
terminals. A server keeps each session alive while clients attach and
detach, Rune scripts configure and extend it, and `imux mcp` lets an AI
agent work in a session you can watch.

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # running and saved sessions
$ imux attach -t work           # back to one
$ imux kill -t work             # end one
```

Inside: `$mod+Return` opens a terminal, `$mod+h/j/k/l` moves the focus,
`$mod+1…0` switches workspaces, `$mod+Shift+d` detaches, `$mod+?` shows
help, and `IMUX` at the bar's left end (or a right-click on a pane)
opens the menu.

<div class="cast" data-src="casts/tiling.cast"></div>

A session lives on when you detach: vim, its text, all of it, there when
you attach again.

<div class="cast" data-src="casts/sessions.cast"></div>

## Pages

* [Use cases: what imux is for, each with its diagram](use-cases/index.md)
* [Architecture: the core, the kernel, the extensions](architecture.md)
* [The video, storyboarded: a tour, scene by scene](video.md)
* [A fleet in 3D: nodes, panes, streams and events, to turn and zoom](fleet-3d.html)
* [imux, tmux, zellij and GNU screen compared](comparison.md)
* [Extending imux: the service protocol, host API, streams](extending.md)
* [The mesh: design and threat model](mesh.md)
* [The fleet's PKI: certificates, YubiKeys](pki.md)
* [Keys: conflicts and a pattern (proposal)](keys.md)
* [Building a UI on ctm, step by step](https://github.com/rangertaha/imux/blob/main/docs/ui-tutorial.rst):
  the component tile manager imux is built on
* [README](https://github.com/rangertaha/imux#readme): keys, config,
  Rune API, MCP tools, performance

## Install

Download a release's archive for your platform from
[GitHub releases](https://github.com/rangertaha/imux/releases) (Linux,
macOS, Windows; the core for FreeBSD) and put its programs on your
`PATH`, or build from the source:

```console
$ cargo install --locked --git https://github.com/rangertaha/imux imux
$ git clone https://github.com/rangertaha/imux && cd imux
$ make install        # a release build in ~/.local/bin
$ make help           # every task
```
