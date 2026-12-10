---
title: imux, tmux, zellij and GNU screen compared
---

# imux, tmux, zellij and GNU screen, side by side

As of December 2026. The tmux, zellij and screen columns come from each
project's documentation, man pages, release notes and repositories (the
numbers in brackets are the [sources](#sources)). Anything that could not be
confirmed is marked *unverified*. The imux column describes this
repository's `main` branch.

Versions compared: **imux 0.0.2**, **tmux 3.8** (2026-09-09)
[1], **zellij 0.46.1** (2026-11-24) [11] and **GNU screen 5.0.3**
(2026-11-24) [21][24].

* [In short](#in-short)
* [Basics and sessions](#basics-and-sessions)
* [Layout, keys and configuration](#layout-keys-and-configuration)
* [Scripting, control and automation](#scripting-control-and-automation)
* [Terminal emulation, copy and scrollback](#terminal-emulation-copy-and-scrollback)
* [Interface, sharing and maturity](#interface-sharing-and-maturity)
* [Performance](#performance)
* [Which to choose](#which-to-choose)

## In short

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Model** | i3's tree: workspaces, nested split, tabbed and stacked containers, floating panes | Sessions, windows, panes in splits; floating panes since 3.7 | Sessions, tabs, tiled, floating and stacked panes | Sessions, windows, display regions |
| **Keys** | One modifier (`Alt`, as i3's `$mod`), no prefix by default; a prefix with `set $mod Ctrl+a` | Prefix (`C-b`) | Modes (pane, tab, resize…) or locked-first preset | Prefix (`C-a`) |
| **Extending it** | Rune scripts: commands, binds, hooks, panes; extensions in any language over the kernel's JSON lines | Command language, hooks, formats, shell plugins (TPM) | WASM plugins | screenrc commands |
| **For AI agents** | Built-in MCP server (`imux mcp`) | Many third-party MCP servers | A few third-party MCP servers | One third-party |
| **Survives a reboot** | Yes, built in (layout, commands, cwds) | With tmux-resurrect / continuum | Yes, built in | No |

## Basics and sessions

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Language, license** | Rust, MIT | C, ISC [1] | Rust, MIT [11] | C, GPL-3.0-or-later [25] |
| **Platforms** | Linux, macOS, the BSDs, Windows 10+ (ConPTY; a loopback port with a secret for the socket); CI tests Linux, macOS and Windows | OpenBSD, FreeBSD, NetBSD, Linux, macOS, Solaris; no native Windows [5][2] | Linux, macOS, native Windows since 0.44 [11][13] | Unix-like systems [25] |
| **Processes** | One server per session; the client is a thin relay | One server holding many sessions [3] | One server per session; protobuf IPC that survives upgrades since 0.44 [11][13] | One process per session [26] |
| **Socket** | `$XDG_RUNTIME_DIR/imux/NAME.sock` (or `$IMUX_DIR`), in a folder only its owner can open | `$TMUX_TMPDIR` or `/tmp`, `tmux-UID/default`; `-L`, `-S` [3] | `$XDG_RUNTIME_DIR/zellij/…`; `ZELLIJ_SOCKET_DIR` [13] | `$SCREENDIR` or a compile-time folder [22] |
| **Detach and attach** | `$mod+Shift+e`, the menu's SESSION; `imux attach -t NAME` | Yes [3] | Yes; read-only `zellij watch` [11][19] | `-d`, `-r`, `-x`, `-RR` [22] |
| **Several clients** | Each view (`attach --view NAME`) is as large as its smallest client; a larger one shows it top-left | `window-size`: latest, largest, smallest, manual [3][4] | Each client its own focus; a tab sized to the clients viewing it (0.45) [11][13] | `-x`; no automatic resize, `fit` by hand [22] |
| **Naming, listing** | `new -s`, `ls` (running and saved), `rename`, `kill -t`; a chooser to switch sessions or start one (`$mod+o s S`); nesting refused | `new -s`, `ls`, `rename-session`, `choose-tree` [3] | `-s`, `zellij ls`, session manager with previews [12][13] | `-S`, `-ls` [22] |
| **After a server stop or reboot** | Built in: the layout and each terminal's command and working directory are saved every 2 s while they change; `imux new -s NAME` restores them, `--fresh` forgets them. Programs start again; they are not resumed | Plugins: tmux-resurrect, tmux-continuum [9][10] | Built in: layout and commands every 60 s; restored commands wait for Enter [14] | No [22] |

## Layout, keys and configuration

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Layout** | i3's: ten workspaces; containers split horizontally or vertically, tabbed, stacked or stacked cards (one open, the others' edges above and below in order), nested freely; floating panes and popups (`imux popup`); fullscreen | Splits; presets (even-*, main-*, tiled); zoom; popups; floating and modal panes (3.7, 3.8) [2][3] | Tiled, floating (pinnable), stacked; swap layouts by pane count [11][13] | Regions split by hand [22] |
| **Saved layouts** | The session's own, as above; layout files (`export-layout FILE`, `import-layout FILE`, i3's `append_layout`) | Layout strings (JSON subset in 3.8) [2] | KDL layout files [13] | `layout save`, for the session's life [22] |
| **Keys** | Modal: COMMAND (the default) holds i3's keys without `$mod`: `Return` a terminal, `h j k l` focus, Shift to move, `1…0` workspaces; in INPUT (`i`) every key but i3's `$mod` keys reaches the program (`passthrough nvim` gives it those too); imux's other keys under one leader (`Space`, or `$mod+o` from every mode); the map (`$mod+g`) yanks, deletes and puts panes as Neovim does text. `set $mod Ctrl+a` for a prefix-like modifier | Prefix, key tables, repeatable keys [3][4] | Modal; `default` and `unlock-first` presets [13] | Prefix, `bindkey` [22] |
| **Pane status list** | Built in (`$mod+o f a`): every pane active or inactive, running what or idle, bell, last output; search it, go to a pane, or bring several here as stacked cards | `choose-tree` (panes, a preview) | Session manager | `windowlist` |
| **Fuzzy finder** | Built in: `/` finds a pane as Telescope finds files, the pane itself drawn beside; `$mod+o f p` panes, every pane's output, shell history, a line found floating its pane centred on it | `choose-tree` filters panes; output search with plugins (tmux-fzf) | Session manager, plugins | No |
| **Copy, scroll mode** | vi-style copy mode (`$mod+PageUp`, `$mod+o y`): a cursor, word motions, search (`/`, `?`, smart case), character and line selection; 50 paste buffers; the scrollback in your editor | vi or emacs copy mode, regex search [2][4] | Scroll and search modes; edit scrollback in `$EDITOR` [13] | Copy mode with search [22] |
| **Config** | `~/.config/imux/config` in i3's grammar, read when a session starts; no file is written for you | `~/.tmux.conf` of tmux commands [3] | KDL `config.kdl` [15] | `.screenrc` [22] |
| **Reload while running** | Automatic (the file is watched), or `imux reload`, `:reload` | `source-file` [3] | Automatic, file watched [15] | `source` (*unverified*) |

## Scripting, control and automation

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Scripting** | [Rune](https://rune-rs.github.io): `init.rn` and `plugins/*.rn` run as the session starts | Commands and `#{…}` formats [2][3] | Actions in KDL and on the CLI [13][19] | screenrc commands [22] |
| **Commands, binds** | Scripts define commands for the command line and bind keys to Rune functions | `bind`, `command-prompt` [3] | Keybinding actions [13] | `bind` [22] |
| **Hooks, events** | `attach`, `detach`, `focus`, `pane-open`, `pane-exit`, and output lines matching a pattern | `set-hook`; events with payloads, monitor hooks, OSC 133 (3.8) [2] | Plugin events; `zellij events` streams JSON [11][19] | None [22] |
| **Plugins** | Rune panes: a script draws a pane and takes its keys; extensions (any language) draw feed panes | TPM (shell scripts) [8] | WASM, permission-gated; the UI itself is plugins [11][17] | None |
| **External control** | `imux send-keys`, `capture -S`, `open`, `panes --json`, `cmd`, `rename`, `reload`; the same requests behind `imux mcp` | `send-keys`, `capture-pane`, `list-*`, `pipe-pane`, `wait-for`; control mode `-CC` [2][3][6] | `zellij action`, `dump-screen`, `list-panes --json`, `subscribe`, `pipe` [19] | `-X stuff`, `-X hardcopy`, `-Q` [22] |
| **DAG orchestration** | `imux dag`: tasks in panes by dependency, parallel, retries, timeouts, failure policy, held panes with exit codes | No (scripts over `wait-for`) | No | No |
| **Streams for programs** | Every pane: `output`, `input`, `events` (JSON lines) and named channels, over the session socket (`imux stream`); topics published and subscribed to from any shell (`imux pub`, `imux sub`) | `pipe-pane` (output, one command a pane), control mode | `zellij pipe` (to plugins), `subscribe` | `logfile` |
| **MCP for AI agents** | Built in: `imux mcp`, tools for sessions, panes, reading with scrollback, typing, keys by name, waiting for text or quiet, the command line, agents and performance. The agent's sessions are yours: `imux attach` watches it work | Third-party: nickgnd/tmux-mcp, bnomei/tmux-mcp, libtmux-mcp [28][29][30] | Third-party: zellij-mcp-server [31] (*unverified* maturity); an "attention inbox" for agents (0.46) [12] | Third-party: screen-manager [32] (*unverified* maturity) |

## Terminal emulation, copy and scrollback

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Emulator** | The [vt100](https://crates.io/crates/vt100) crate, patched (`vendor/`) | Its own | Its own | Its own |
| **TERM** | `xterm-256color`, `COLORTERM=truecolor` | `tmux-256color` or `screen` family [2][3] | Inherited (*unverified*) | `screen.$TERM` family [22] |
| **True colour** | Yes; brought down to 256 or 16 colours, and lines to ASCII, for each client whose terminal lacks them | Yes [2][3] | Yes [13] | Off by default (5.0) [22][23] |
| **Mouse** | Programs that ask get it (X10, UTF-8, SGR); Shift keeps it for imux; the wheel scrolls back | On by default (3.8) [2] | On by default [16] | Mode 1000 only [22] |
| **OSC 52 clipboard** | A copy reaches every attached client | `set-clipboard` [2][4] | Copy on by default [11][16] | Not documented [22] |
| **OSC 8 links, graphics** | No | OSC 8; sixel (build option) [2] | OSC 8; sixel and kitty graphics [11] | No [22] |
| **Bracketed paste** | Yes, when the program asks | Yes [2] | *unverified* | Not documented [22] |
| **Extended keys** | No: xterm's legacy encodings | `extended-keys` (modifyOtherKeys, CSI u) [2][3] | Kitty keyboard protocol [16] | No |
| **Scrollback** | 2000 lines by default (`set $scrollback N`), searched in copy mode | `history-limit` 2000 [4] | 10000 lines [16] | 100 lines [22] |

## Interface, sharing and maturity

| | imux | tmux | zellij | GNU screen |
|---|---|---|---|---|
| **Bar, discoverability** | A transparent bar of the menu, the workspaces, the clock and the mode; the command line over the last row (or on a pane's status line, off by default); a which-key panel (Space in it); help (`?`); a config mode's keys after a pause; one menu (`M` on the bar, a right-click on a pane) that shows each item's command and key | A formattable status line, menus, `C-b ?` [2][3] | Tab and status bars with key hints, menus, settings screen [11][12] | `hardstatus`, `caption` [22] |
| **Sharing** | One user per session (the socket folder is 0700); several of your own clients, read-only ones too (`attach -r`); other people through the [mesh](mesh.md), by role and certificate ([PKI](pki.md)) | `server-access` ACLs, read-only [2] | Several clients; web client with tokens, read-only sharing [11] | `multiuser`, per-window ACLs [22] |
| **First release, community** | 2026; new | 2007 (1.0 in 2009); ~50.8k★ [1][2] | 2021; ~36.5k★ [11] | 1987; on Savannah [25] |

## Performance

There is no common benchmark for all four, so treat numbers from
different sources as rough.

**imux against tmux, measured the same way** on one machine (4 cores),
each with a client attached at 200×50, so drawing counts. tmux here is
3.5a, the version installed there. `make bench` reproduces imux's side.

| output into one pane | imux: wall / server CPU | tmux 3.5a: wall / server CPU |
|----------------------|-------------------------|------------------------------|
| `seq 1 2000000`      | 2.1 s / 2.2 s           | 1.8 s / 1.5 s                |
| 50 MB of base64      | 1.7 s / 1.8 s           | 2.7 s / 2.1 s                |
| 200k coloured words  | 1.4 s / 0.7 s           | 1.7 s / 0.8 s                |

The imux server's memory: 12 MB with one pane, 15 MB with 24 idle panes,
about 50 MB with 24 panes flooding (scrollback is stored at 32 bytes a
cell). Idle, a session takes no CPU. 24 panes printing 100 lines a second
each take 14% of a core, and the server answers a request in under 3 ms
meanwhile. tmux's server was 8 to 11 MB in the same runs.

**Published elsewhere:**

* tmux: `cat` of 32 MiB in 2.47 s on 3.8 (6.00 s on 3.4); about 1.8 MB
  server memory; 10.6 MB for a 10,000-line scrollback; 29 ms to start [26].
* zellij: one noisy run under heavy load measured 59 MB for the server,
  23 MB a pane with 10,000 lines of history, and 13 ms median key latency
  [27]. A single run, so take it loosely.
* screen 4.9.1: `cat` of 32 MiB in 5.15 s; 10 ms to start; 10 sessions of
  4 shells in 11.6 MB [26].

## Which to choose

* **tmux** is the most scriptable and the most widely deployed: a full
  command language, hooks, control mode for iTerm2, and the largest
  ecosystem of plugins and MCP servers. It is also the lightest. Its keys
  are hard to discover, and it needs plugins to survive a reboot.
* **zellij** has the most built in: key hints on screen, floating and
  stacked panes, session resurrection, a web client for sharing, WASM
  plugins, native Windows, and the kitty keyboard and graphics protocols.
  It costs more memory, and its modes can clash with programs' own keys.
* **GNU screen** is everywhere, cheap per session, and unique as a serial
  and telnet console with per-window access control. Its defaults are
  minimal and its development is mostly maintenance.
* **imux** is for people who already think in i3: one modifier and no
  prefix, workspaces and a tree of tabbed, stacked and floating containers,
  scripting in Rune, layouts that survive a reboot, and a built-in MCP
  server so an agent can work in a session you watch. It is new: no OSC 8, no graphics, no extended
  keys, and other users only through the mesh.

## Sources

1. tmux releases: <https://github.com/tmux/tmux/releases>
2. tmux CHANGES: <https://raw.githubusercontent.com/tmux/tmux/master/CHANGES>
3. tmux(1): <https://man.openbsd.org/tmux.1>
4. tmux option defaults: <https://github.com/tmux/tmux/blob/master/options-table.c>
5. tmux README: <https://github.com/tmux/tmux/blob/master/README>
6. tmux control mode: <https://github.com/tmux/tmux/wiki/Control-Mode>
7. tmux wiki: <https://github.com/tmux/tmux/wiki>
8. TPM: <https://github.com/tmux-plugins/tpm>
9. tmux-resurrect: <https://github.com/tmux-plugins/tmux-resurrect>
10. tmux-continuum: <https://github.com/tmux-plugins/tmux-continuum>
11. zellij releases: <https://github.com/zellij-org/zellij/releases>
12. zellij 0.46: <https://zellij.dev/news/terminal-inbox-session-previews/>
13. zellij documentation: <https://zellij.dev/documentation/print.html>
14. zellij session resurrection: <https://zellij.dev/documentation/session-resurrection.html>
15. zellij configuration: <https://zellij.dev/documentation/configuration.html>
16. zellij options: <https://zellij.dev/documentation/options.html>
17. zellij plugins: <https://zellij.dev/documentation/plugins.html>
18. zellij plugin pipes: <https://zellij.dev/documentation/plugin-pipes.html>
19. zellij CLI control: <https://zellij.dev/documentation/controlling-zellij-through-cli.html>
20. FreshPorts, zellij: <https://www.freshports.org/sysutils/zellij/>
21. GNU screen releases: <https://ftp.gnu.org/gnu/screen/>
22. screen(1), 5.0.3: <https://man.archlinux.org/man/screen.1>
23. GNU screen 5.0.0 announcement: <https://lists.gnu.org/archive/html/info-gnu/2024-08/msg00004.html>
24. screen 5.0.3 security release: <https://openwall.com/lists/oss-security/2026/11/25/2>
25. GNU Screen (Wikipedia): <https://en.wikipedia.org/wiki/GNU_Screen>
26. tmux.app benchmark, tmux 3.8 and 3.4 against screen 4.9.1 (independent of tmux): <https://tmux.app/alternatives/screen-vs-tmux/>
27. fux benchmark against tmux and zellij (one noisy run): <https://github.com/gold-silver-copper/fux/pull/83>
28. nickgnd/tmux-mcp: <https://github.com/nickgnd/tmux-mcp>
29. tmux-python/libtmux-mcp: <https://github.com/tmux-python/libtmux-mcp>
30. bnomei/tmux-mcp: <https://github.com/bnomei/tmux-mcp>
31. zellij-mcp-server: <https://pypi.org/project/zellij-mcp-server/>
32. screen-manager: <https://pypi.org/project/screen-manager/>
