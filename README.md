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
3. [x] Server and client: named sessions, attach and detach.
4. [ ] Rune: config, commands and keybinds, event hooks, plugin panes.

## Use

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # the running sessions
$ imux attach -t work           # back to one (alias: a)
$ imux kill -t work             # end one, every program in it
```

A session is a server of its own (a socket in `$XDG_RUNTIME_DIR/imux/`,
or `$IMUX_DIR`): its programs run on while no terminal is attached.
Several terminals may attach at once; the session takes the smallest
one's size. Programs inside see `IMUX` (the socket) and `IMUX_SESSION`.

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
| `Alt+Shift+d`, `Alt+Shift+e` | detach                                |

The mouse wheel scrolls back too (or sends arrows to a full-screen
program). A pane closes when its program exits; the session ends with the last.
A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix).

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

GPL-3.0-or-later.
