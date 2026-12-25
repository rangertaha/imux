# Your first session

imux is a terminal multiplexer: many terminals in one window, arranged
as tiles, kept running when you close the window. This chapter gets you
from nothing to a running session and back.

## Install

With Rust installed:

```console
$ cargo install --locked imux
```

Releases with ready-built programs for Linux, macOS and Windows are on
[GitHub](https://github.com/rangertaha/imux/releases);
[Install and build](../install.md) has every way.

## Start it

```console
$ imux
```

You are in session `0`, with one terminal filling the screen under a
thin bar. The bar shows, from the left: `≡` (the menu), the workspaces
(`1`) and the clock. The line at the foot says, at its right end,
the pane's program, where in it you are, and the mode: `Input`.

![imux with four terminals tiled](../img/hero.svg)

## Type, and arrange

What you type goes to the terminal, as in any terminal: type `ls` and
Enter. imux's own keys all hold `$mod`, which is Alt unless your config
says otherwise, so they never get in the way of what you type:

| key | does |
|---|---|
| `$mod+Space` | the menu: every action, with its key |
| `$mod+Return` | a new pane |
| `$mod+arrows` | to the pane that way |
| `$mod+x` | close the pane (it asks: `y`, or `n` to keep it) |
| `$mod+z` | zoom: the pane over the whole screen, and back |

That is the whole trick. Forget a key and `$mod+Space` shows them all,
each with its own key beside it, so you learn them as you go. With
`hints on` in your [config](config.md), the line at the foot lists
these until you have used each a few times.

## Leave, and come back

`$mod+Shift+e` detaches. The window closes but the session keeps
running, with everything in it. Run `imux` again and you are back where
you were:

![One server keeps the sessions; terminals attach and detach](../diagrams/sessions.svg)

![imux: sessions, recorded](../casts/sessions.svg)

Coming from i3, or used to modes? `keys i3` in your config gives you
i3's keys and modes instead: [keys](../keys.md) has both.

## Learn by doing

`imux tutor` opens a session with a tutor beside a terminal. Each lesson
says what to press, with the keys as your config has them, and the next
one comes once you have done it. In a session already, `:tutor` opens
it on a free workspace. `n` skips a lesson, `b` goes back, and
`:tutor stop` closes it.

Next: [more terminals, side by side](panes.md).
