# imux

**An i3-style tiling terminal multiplexer.** tmux's sessions, i3's tree:
workspaces, split, tabbed, stacked and carousel layouts, floating panes.
A server keeps every session alive while clients attach and detach, and
programs and AI agents drive it from the outside.

![imux: three terminals tiled](docs/img/hero.svg)

- **Tiling as i3 does it, modal as Neovim.** COMMAND, the default
  mode, holds i3's keys without `$mod`: `Return` opens a terminal,
  `j k l ;` move the focus, `1…0` switch workspaces. `i` types into the
  terminal, which then keeps every key your shell or Neovim uses but
  i3's own `$mod` keys (`Alt+b`, `Alt+f` are the shell's);
  `$mod+Esc` comes back. imux's other keys are one leader's tree,
  `Space` in COMMAND and `$mod+o` from any mode, its keys shown as you
  go. The map (`$mod+g`) yanks, deletes and puts
  panes across workspaces by vim's keys; VISUAL (`v`) reads back the
  scrollback.
- **Sessions that last.** Detach, reattach, survive a crash or a reboot
  with the layout and each pane's directory brought back. Each client
  can have a view of its own.
- **One menu that teaches.** `M` on the bar (or a right-click) has
  every command, and says each one's key and `:command` as you pick it.
- **It shows you where to look.** A command that fails, or a line
  matching `:/ ERROR`, weighs its pane: the borders above it and its
  workspace's number on the bar turn toward red (`2✗3`); `Space e n`
  goes there, `Space e c` clears it. `/` finds any pane by name, program or
  folder, previewed live, and the panes you use most come first:
  `Space n` then `h l j k` walk them by use.
- **Scriptable from anywhere.** `imux send-keys`, `capture`, `open`,
  pane streams, `imux pub` and `imux sub` messages, Rune scripts, and a
  kernel that extensions in any language join.
- **For AI agents.** `imux mcp` is an MCP server: an agent works in
  panes you can watch; `imux-agents` runs several side by side.
- **Pipelines, fleets, a mesh.** `imux-dag` runs a DAG of tasks a pane
  each, `imux-fleet` runs commands across machines, and `imux-mesh`
  links sessions over libp2p with certificates.

<table><tr>
<td><img src="docs/img/menu.svg" alt="The menu, showing each item's key and command"></td>
<td><img src="docs/img/carousel.svg" alt="The carousel layout"></td>
</tr><tr>
<td><img src="docs/img/command.svg" alt="COMMAND mode and the command line"></td>
<td><img src="docs/img/dag.svg" alt="imux-dag running a pipeline"></td>
</tr></table>

## Install

Download an archive for Linux, macOS or Windows from the
[releases](https://github.com/rangertaha/imux/releases), or build it:

```console
$ cargo install --locked --git https://github.com/rangertaha/imux imux
```

## Start

```console
$ imux                     # attach to session 0, starting it if needed
$ imux new -s work         # a session named work
$ imux attach -t work      # back to it after $mod+Shift+e detaches
$ imux ls                  # the sessions
```

Inside, `$mod` is Alt. You start in COMMAND, where `Return` opens a
terminal, `s` splits below and `i` types into the terminal (`$mod+Esc`
back); `?` shows every key, and a click on `M` opens the menu.

## Docs

The docs are on **[the site](https://rangertaha.github.io/imux/)** and
in [`docs/`](docs/index.md):

| | |
|---|---|
| [Install and build](docs/install.md) | releases, checksums, Cargo, `make` |
| [Using imux](docs/usage.md) | sessions, views, keys, layouts, the bar and menu, modes, config |
| [Keys](docs/keys.md) | the pattern, and the conflicts it avoids |
| [Scripting in Rune](docs/scripting.md) | config, commands, hooks, panes |
| [Streams](docs/streams.md) and [extending](docs/extending.md) | programs reading and writing panes; the kernel's protocol and API |
| [The extensions](docs/extensions.md) | imux-dag, imux-fleet, imux-mesh, imux-agents, history, search |
| [AI agents (MCP)](docs/mcp.md) | `imux mcp` and its tools |
| [Systems and terminals](docs/platforms.md) | Linux, macOS, BSDs, Windows; colours; systemd |
| [Performance](docs/performance.md) | what it costs, and the gates CI holds it to |
| [Compared](docs/comparison.md) | imux, tmux, zellij and GNU screen |
| [Development](docs/development.md) | the crates, `make check`, the ctm tutorial |

## License

Either of [Apache License 2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at
your option.
