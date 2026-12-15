# Changelog

What changed in each release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions
follow [Semantic Versioning](https://semver.org/) (before 1.0, a minor
version may break things).

## [Unreleased]

### Added

- Token budgets for agents: `token_budget` for each agent and
  `total_token_budget` for all of them, counted from Claude Code's own
  session files. `agent.list` shows each agent's tokens (#27).
- Packages beyond the release: a Scoop bucket (`rangertaha/scoop-imux`),
  a Nix flake, winget manifests and an AUR `imux-bin` PKGBUILD in
  `contrib/packaging` (#30).
- A Neovim plugin (`contrib/nvim`) moves between Neovim's windows and
  imux's panes with the same keys, as vim-tmux-navigator does (#28).
- `imux fleet add`, `tag`, `untag`, `remove` and `reset` change the
  fleet's inventory. The store keeps it from the first change and every
  session uses it; only an admin can change it (#26).
- The performance gate types with 24 panes printing and checks key to
  frame at p99, and checks memory per pane of each kind and that it
  doesn't grow (#19).

## [0.0.2] - 2026-12-15

### Added

- One `imux` program: the extensions (dag, agents, fleet, store, search,
  mesh) are compiled in, started and stopped by name, and shown on the
  bar's `:services` chips.
- Pane kinds: the `iterm` (a terminal typed into from a box below its
  output, with OSC 133 command blocks), `nu` (nushell lines), `table`,
  `candles` and `ladder` panes filled by a source writing JSON lines.
- ctm-widgets: a reusable table (sorting, filters, actions, alerts and a
  trading-desk colour code), candlestick chart, depth ladder, buttons,
  more form inputs, and widget specs that Rune scripts can draw.
- FDC3: context channels on panes, a desktop agent routing intents, the
  chooser and the channels pane, channels kept in the store.
- Rune scripting: progress, actions, timers, programs, widgets and
  tasks.
- The store moved to SQLite through SeaORM: runs, output archive,
  metrics, audit log, input history, notes and chat.
- Startup scripts per pane, layout export and import with scripts,
  titles and descriptions; compact panes; pointer panes (one terminal in
  several places).
- `min_width` and `min_height` in the config, per pane kind; terminals
  and tables get at least 40 cells across by default.
- `pane.layout` for extensions, and `pane.open`'s `"room": "tabs"`:
  both act on the panes named, never moving the focus.
- imux-nu, a Nushell plugin (`nu_plugin_imux`) that drives sessions from
  nu, published to crates.io and carried in each release archive.
- `imux list --json`.
- On macOS, `ps` and `pgrep` tell what Linux reads from `/proc`: whether
  a shell was replaced by `exec`, the CPU time a program used, and
  whether a shell runs a program of its own.
- The first run writes a full example config, every default commented.
- `make demo`: a walk through imux in one session, watched live.
- The docs are a book, built with Sphinx and published on GitHub Pages
  and Read the Docs.
- The library crates publish to crates.io on a version tag; `ctm` is
  published as `imux-ctm`.
- Releases carry `.deb` and `.rpm` packages for x86_64 and aarch64,
  each installed and removed in a fresh Debian, Ubuntu and Fedora
  container before the release goes out.
- Mesh: `imux mesh invite` and `accept` to pair two machines; servers
  enroll with an issuing CA by one-time codes and renew on their own;
  the node key is kept in the store, sealed to a YubiKey; a person's key
  and chain can live on a YubiKey (`key new --yubikey`).
- Mouse: every pane line, floating panes too, drags to resize; the mode
  letter in a pane's corner moves it, lifting a tiled pane out floating,
  and a double-click puts it back.
- The focused pane's lines are heavy (`focus_lines heavy|thin|double`).
- FDC3: an `intent` block in the config starts a handler when no pane
  or app takes a raise, and the raise waits for it.
- FDC3 in the MCP server; a remote pane follows its terminal's size;
  test warmup after builds; a docs section for each crate.
- macOS is supported again.

### Changed

- Four modes only, COMMAND, INPUT, VISUAL and RESIZE, with imux's other
  keys in one leader tree (`Space`, `$mod+o`).
- Tiling follows i3 exactly; imux's extras never change an i3 command.
- RESIZE goes past a pane's least size, down to a cell.
- A left click on another pane focuses it and puts it in INPUT.
- Drawing a frame is about a sixth faster.

### Fixed

- Undoing a kill keeps the workspace's split around a lone container.
- A startup script never holds back what is typed while it waits, so a
  passphrase gets its answer and Ctrl+C stops slow shell files.
- MCP: cancels inside a batch, a cancelled call's slot given back at
  once, long command lines pasted whole, and a shell without hooks done
  only once its prompt is back.
- Session records a saved layout names, or a live session holds, are
  never swept.
- Many fixes across the iterm, store, mesh permissions, mouse, feeds,
  dag runs, widgets and Windows support.

## [0.0.1] - 2026-12-04

The first release: i3-style tiling of terminal panes in sessions kept by
a server, Rune scripting, the MCP server, per-client views, copy mode,
the fuzzy finder, extensions (dag, agents, fleet, store, search) and the
mesh between sessions.

[Unreleased]: https://github.com/rangertaha/imux/compare/v0.0.2...develop
[0.0.2]: https://github.com/rangertaha/imux/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/rangertaha/imux/releases/tag/v0.0.1
