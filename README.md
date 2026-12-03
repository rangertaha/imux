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
2. [x] Terminal pane: a PTY and vt100, in process.
3. [ ] Server and client: named sessions, attach and detach.
4. [ ] Rune: config, commands and keybinds, event hooks, plugin panes.

## Use

```console
$ cargo run -p imux                 # your shell in the first pane
$ cargo run -p imux -- htop         # a program instead
```

Every key goes to the focused terminal except `$mod` (Alt) keys, which
are i3's:

| keys                   | does                                        |
|------------------------|---------------------------------------------|
| `Alt+Return`           | a new terminal beside the focused one       |
| `Alt+h/j/k/l`          | focus left/down/up/right                    |
| `Alt+Shift+h/j/k/l`    | move the pane                               |
| `Alt+b` / `Alt+v`      | next pane opens to the right / below        |
| `Alt+w` / `Alt+s` / `Alt+e` | tabbed / stacked / split layout       |
| `Alt+f`                | fullscreen                                  |
| `Alt+1`…`Alt+0`        | workspace 1…10                              |
| `Alt+r`                | resize mode                                 |
| `Alt+y`, `Alt+PageUp`  | SCROLL mode: `j/k`, `Ctrl+u/d`, `gg/G`, `q` |
| `Alt+Shift+q`          | close the pane (`Alt+u` undoes)             |
| `Alt+:`                | ctm's command line                          |
| `Alt+Shift+e`          | quit                                        |

The mouse wheel scrolls back too (or sends arrows to a full-screen
program). A pane closes when its program exits; imux ends with the last.
A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix).

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

GPL-3.0-or-later.
