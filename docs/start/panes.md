# Panes

Every terminal is a **pane**. In COMMAND:

| key | does |
|-----|------|
| `Return` | open a new pane beside the focused one |
| `h` `j` `k` `l` | move the focus left, down, up, right (the arrows work too) |
| `H` `J` `K` `L` | move the focused pane that way |
| `b` / `s` | the next pane opens to the right / below |
| `f` | fullscreen the pane, and back |
| `Q` | close the pane |
| `u` | undo the last close |

Try it: `Return` three times, then `h` and `l` to walk along them. `s`,
then `Return`, opens one below instead of beside.

![b: the next pane opens to the right; s: below](../diagrams/splits.svg)

![h j k l move the focus; with Shift they move the pane](../diagrams/focus.svg)

![Four panes, tiled](../img/hero.svg)

The focused pane's border takes the mode's colour. Drag the line
between two panes with the mouse to share their space differently, or
press `r` for RESIZE and use `h j k l` (`Esc` when done).

`$mod` (Alt unless your config says otherwise) works as i3's: `$mod+h`
is the same as `h` in COMMAND, and works from any mode, INPUT included. So you can move between panes
without leaving INPUT.

![imux: tiling, recorded](../casts/tiling.svg)

Next: [other ways to arrange them](layouts.md).
