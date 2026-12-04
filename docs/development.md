---
title: Development
---

# Development

Built on **ctm**, the component tile manager, in `crates/`:

| crate         | what it is                                                  |
|---------------|-------------------------------------------------------------|
| `ctm-core`    | the tree, commands, keys, vim-grammar keymaps, i3 config    |
| `ctm`         | the manager, the `Component` trait, the chrome              |
| `ctm-app`     | the terminal loop, signals, clipboard                       |
| `ctm-data`    | background feeds and the loop's waker                       |
| `ctm-widgets` | widgets to build panes from                                 |


## Tasks

`make help` lists the tasks: `make check` runs what CI runs (format,
clippy, tests), `make run SESSION=dev` starts a session from a debug
build, `make install` puts a release build in `~/.local/bin`.
`docs/ui-tutorial.rst` builds a small ctm application a step at a time;
`make example NAME=tutorial-1` runs its first step.

## Status

1. [x] Workspace; ctm hooks for terminal panes: raw key passthrough
   (`Component::raw_keys`/`key`), bracketed paste (`paste`), panes that
   end (`ended`, `Manager::reap`), and `pane <line>` to reach the focused
   pane from a `$mod` key.
2. [x] Terminal pane: a PTY and vt100, in process.
3. [x] Server and client: named sessions, attach and detach.
4. [x] Rune: config, commands and keybinds, event hooks, plugin panes.
