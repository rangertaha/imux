# Scrolling and copying

Output that has scrolled off the top of a pane is still there: each
terminal keeps its last 2000 lines (more with `set $scrollback 5000` in
the config). Reading and copying it works as Neovim's visual mode does.

## Into the scrollback

From any mode, the mouse wheel or `$mod+PageUp` takes the focused pane
into its scrollback. From COMMAND, `v` is VISUAL, then `Return` goes
into the scrollback (`/` goes in and searches at once).

There a cursor moves back through the lines:

| keys | do |
|---|---|
| `j` `k`, `Ctrl+u` `Ctrl+d` | a line, half a screen |
| `gg` `G` | the oldest line, the newest |
| `w` `b` `e`, `0` `$` | words, the line's ends |
| `/` `?` then `n` `N` | search down, up, next, previous |

A search is a regular expression (`err(or)?:`), and its matches stay
marked until `:noh`.

![VISUAL in a terminal's scrollback: a search's matches marked, a selection made](../img/scrollback.svg)

## Copying

`v` starts a selection, `V` one of whole lines; move to its other end
and `y` copies it to the clipboard of the terminal you are attached
from. `Y` copies the line under the cursor. A drag with
the mouse selects as well.

`p` pastes the last copy into the pane, and `s` keeps the selection as a
snippet in your input history, for `:input` to find again later.

`q` or `Esc` leaves the scrollback, back to the mode you came from.

Next: [your config](config.md).
