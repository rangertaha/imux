# imux

An i3-style tiling terminal multiplexer: tmux's sessions, i3's tree.
Workspaces, split/tabbed/stacked containers and floating panes hold
terminals; a server keeps a session alive while clients attach and
detach; Rune scripts configure it and add commands, hooks and panes.

Built on **ctm**, the component tile manager (from gnstui), in `crates/`:

| crate         | what it is                                                  |
|---------------|-------------------------------------------------------------|
| `ctm-core`    | the tree, commands, keys, vim-grammar keymaps, i3 config    |
| `ctm`         | the manager, the `Component` trait, the chrome              |
| `ctm-app`     | the terminal loop, signals, clipboard                       |
| `ctm-data`    | background feeds and the loop's waker                       |
| `ctm-widgets` | widgets to build panes from                                 |

## Status

1. [x] Workspace; ctm hooks for terminal panes: raw key passthrough
   (`Component::raw_keys`/`key`), bracketed paste (`paste`), panes that
   end (`ended`, `Manager::reap`), and `pane <line>` to reach the focused
   pane from a `$mod` key.
2. [ ] Terminal pane: a PTY and vt100, in process.
3. [ ] Server and client: named sessions, attach and detach.
4. [ ] Rune: config, commands and keybinds, event hooks, plugin panes.

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

GPL-3.0-or-later.
