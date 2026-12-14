---
title: Systems, terminals and running as a service
---

# Systems, terminals and running as a service

## Systems

imux runs on Linux, the BSDs and Windows (10 and later, ConPTY): CI
tests it on Linux and Windows and checks that it compiles for FreeBSD,
NetBSD and macOS. macOS is not supported for now: it builds, but is
neither tested nor released, and some of what imux learns of a pane's
program (whether its shell was replaced with `exec`) is read from
`/proc`, which macOS lacks. A session's socket is a Unix socket; on Windows it is a port on
the loopback, its number and a secret in the socket's file, which only
its owner can read. A pane's working directory is saved from `/proc` on
Linux, from `lsof` (every 30 s at most) on macOS and the BSDs; on Windows
a pane comes back where it started. On Windows the shell is `%COMSPEC%`,
`cmd /C` runs popups, the config is `%APPDATA%\imux\config` and the
saved layouts are in `%LOCALAPPDATA%\imux`.

## Terminals

Each attached terminal gets frames it can show: colours are brought down
to 256 or 16 where it lacks 24-bit colour, and symbols its font lacks
given a stand-in it has. The client tells from `COLORTERM`, `TERM` and
`TERM_PROGRAM` (kitty, WezTerm, Alacritty, foot, Ghostty, iTerm2, Konsole
and VS Code are 24-bit; Apple's Terminal 256);
`IMUX_COLORS=truecolor|256|16|none` says it outright. A non-empty
`NO_COLOR` ([no-color.org](https://no-color.org)) means none, unless
`IMUX_COLORS` says otherwise.

The symbols come in three sets, each client its own:

- `unicode`: every one, as drawn: the default.
- `basic`: those Windows' console fonts have (Consolas, Lucida Console:
  the console `cmd` and PowerShell run in, and an `ssh` from them). Lines
  stay, their corners square and heavy ones light; `▸` is `►`, `✓` `√`,
  `⚑` `!`, `⇄` `↔`. imux on Windows, in that console, takes it itself.
- `ascii`: `+ - | > * #` alone: the Linux and BSD consoles and a VT100
  take it themselves. Latin-1 (`°`, `×`, `·`, `«`, `»`), which the Linux
  console shows, stays.

A client says its own with `IMUX_GLYPHS=unicode|basic|ascii`
(`IMUX_ASCII=1` is `ascii`); one that does not gets the config's
`glyphs` (`:set glyphs basic`, Tab listing them), else its system's
(`basic` for `os win`, `unicode` for the others). From `cmd` on Windows,
over SSH:

```console
> ssh -t host IMUX_GLYPHS=basic imux attach
```

The program in a pane is sent the same stand-ins (a prompt's `➜ ✗` is
`→ x`), since that font could not show it either. Windows Terminal
(`wt`, in Windows 11) has every symbol in its font, Cascadia Mono, and
needs none of this; WSL in that console takes `basic`, in Windows
Terminal every symbol. An emoji's form (`✔️`, a variation selector
after it) gets the same stand-in as the symbol alone. Programs inside see `TERM=xterm-256color`, which every
system's terminfo has.

### Keys and your desktop

`$mod` is Alt by default. A few desktops and terminals take Alt keys
before imux sees them:

- An i3 or sway desktop should keep its own `$mod` on Super.
- GNOME takes Alt+Space, i3's `focus mode_toggle`: free it, or run
  `:focus mode_toggle`.
- GNOME Terminal and Konsole: switch off Alt+digit for their tabs.
- macOS: have the terminal send Option as Meta (iTerm2: Esc+; Terminal:
  Use Option as Meta; kitty: `macos_option_as_alt`; Ghostty:
  `macos-option-as-alt`; Alacritty: `option_as_alt`). Without it,
  `option_as_alt on` has a client on macOS (`os mac`, or `:set os mac`
  over SSH from a Mac) read the characters Option types as the Alt keys
  pressed, when that key is bound: `˙` is `$mod+h`. Off (the default),
  they are typed: `ß`, `ø`, `ç` are letters of other layouts.
- Windows Terminal: unbind Alt+Enter and Alt+arrows. Where Alt+Enter
  stays taken (Windows' own console, `cmd`), `$mod+o Return` opens a pane
  (and `$mod+t`, the default config's `os win` block),
  and `$mod+i` leaves INPUT (Windows takes Alt+Esc to switch windows).
  Windows Terminal's own Ctrl+V (paste) and Alt+Shift+D (duplicate a
  pane) are taken too: defaults you can unbind in its settings.
- `:set os win` or `os mac` (over SSH, where imux cannot tell): that
  system's keys and symbols, and an `os win { ... }` block of your own
  keys that win over the rest ([Each system's keys](usage.md#each-systems-keys)).
  Not over SSH, it is the system imux runs on: WSL counts as Windows.

Or set `$mod` to a prefix key (`set $mod Ctrl+a`), as tmux does.

## As a service

`imux server -s NAME` runs a session's server in the foreground, for a
service manager. With systemd, `contrib/systemd/imux@.service` is a user
unit for any session (`make systemd` installs it):

```console
$ systemctl --user enable --now imux@work    # session work, started at login
$ loginctl enable-linger "$USER"             # and kept while logged out
$ imux attach -t work
$ journalctl --user -u imux@work             # what its server said
```

Stopping the unit keeps the session's layout, brought back at the next
start; ending the session from inside stops the unit without a restart.
