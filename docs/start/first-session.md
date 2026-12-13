# Your first session

imux is a terminal multiplexer: many terminals in one window, arranged
as tiles, kept running when you close the window. This chapter gets you
from nothing to a running session and back.

## Install

With Rust installed:

```console
$ cargo install --locked --git https://github.com/rangertaha/imux imux
```

Releases with ready-built programs for Linux, macOS and Windows are on
[GitHub](https://github.com/rangertaha/imux/releases);
[Install and build](../install.md) has every way.

## Start it

```console
$ imux
```

You are in session `0`, with one terminal filling the screen under a
thin bar. The bar shows, from the left: `M` (the menu), the workspaces
(`1`), the clock, and a letter for the mode you are in: `C`.

![imux with four terminals tiled](../img/hero.svg)

## Two modes to start with

imux reads keys in modes. You start in **COMMAND** (`C`): keys move
around and arrange terminals, and nothing you press reaches the shell.

- Press `i` for **INPUT** (`I`): now every key goes to the terminal.
  Type `ls` and Enter, as in any shell.
- Press `Alt+Esc` to come back to COMMAND.

That is the whole trick: `i` to type, `Alt+Esc` to arrange.

![The four modes: COMMAND in the middle, i to INPUT, v to VISUAL, r to RESIZE](../diagrams/modes.svg)

VISUAL and RESIZE come later; for now, `i` and `Alt+Esc` are enough.

## Leave, and come back

In COMMAND, press `E` to detach. The window closes but the session keeps
running, with everything in it. Run `imux` again and you are back where
you were:

![One server keeps the sessions; terminals attach and detach](../diagrams/sessions.svg)

<div class="cast" data-src="../casts/sessions.cast"></div>

Next: more terminals, side by side.
