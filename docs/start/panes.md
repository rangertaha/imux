# Panes

Every terminal is a **pane**. From anywhere, while you type:

| key | does |
|-----|------|
| `$mod+Return` | open a new pane beside the focused one |
| `$mod+m` / `$mod+n` | open one below / to the right |
| `$mod+arrows` | move the focus left, down, up, right |
| `$mod+Shift+arrows` | move the focused pane that way |
| `$mod+v` | the next pane opens below |
| `$mod+z` | zoom the pane over the whole screen, and back |
| `$mod+x` | close the pane (it asks first) |
| `$mod+Space w u` | undo the last close |

Try it: `$mod+Return` three times, then `$mod+Left` and `$mod+Right` to
walk along them. `$mod+m` opens one below instead of beside.

![Four panes, tiled](../img/hero.svg)

Drag the line between two panes with the mouse to share their space
differently, or press `$mod+r` for RESIZE and use the arrows (`Esc` when
done, back to typing).

![imux: tiling, recorded](../casts/tiling.svg)

Next: [other ways to arrange them](layouts.md).
