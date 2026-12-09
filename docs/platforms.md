---
title: Systems, terminals and running as a service
---

# Systems, terminals and running as a service

## Systems

imux runs on Linux, macOS, the BSDs and Windows (10 and later, ConPTY):
CI tests it on Linux, macOS and Windows and checks that it compiles for
FreeBSD and NetBSD. A session's socket is a Unix socket; on Windows it is a port on
the loopback, its number and a secret in the socket's file, which only
its owner can read. A pane's working directory is saved from `/proc` on
Linux, from `lsof` (every 30 s at most) on macOS and the BSDs; on Windows
a pane comes back where it started. On Windows the shell is `%COMSPEC%`,
`cmd /C` runs popups, the config is `%APPDATA%\imux\config` and the
saved layouts are in `%LOCALAPPDATA%\imux`.

## Terminals

Each attached terminal gets frames it can show: colours are brought down
to 256 or 16 where it lacks 24-bit colour, and lines drawn in ASCII on a
console without box drawing (the Linux and BSD consoles, a VT100). The
client tells from `COLORTERM`, `TERM` and `TERM_PROGRAM` (kitty, WezTerm,
Alacritty, foot, Ghostty, iTerm2, Konsole and VS Code are 24-bit; Apple's
Terminal 256); `IMUX_COLORS=truecolor|256|16|none` and `IMUX_ASCII=1`
say it outright. Programs inside see `TERM=xterm-256color`, which every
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
  `macos-option-as-alt`; Alacritty: `option_as_alt`).
- Windows Terminal: unbind Alt+Enter and Alt+arrows.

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
