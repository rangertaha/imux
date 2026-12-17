# Status line

*Screen · from ctm*

As Neovim draws its global status line (`laststatus=3`): one line across
the foot of the screen, right above the `:` command line, on the bar's
band. The mode at the left end, written whole on a wide screen
(`Command`, `Input`) and by its first letter on a narrow one (`C`); then
where the focused pane is in the tiling, its workspace and its place at
each level down (`1>1>3`); its program and position at the right. The
config names the segments and their order, left `|` right:

```
statusline mode pane | program position   # the default
statusbars screen      # screen (the default), all, focused, or off
```

| segment | shows |
|---|---|
| `mode` | the mode in its colour: `COMMAND`, `INPUT`, `VISUAL › SCROLL` |
| `git` | the branch of the pane's directory and its changes (`+1 ~4 -2`) |
| `path` | the pane's directory, home as `~` |
| `pane` | where the pane is in the tiling: `1>1>3` (workspace, then its place at each level); a floating one `2>f4` |
| `status` | what the pane says of itself (a list's rows, a search's matches) |
| `keys` | the keys likely next, as the pane names its main actions |
| `program` | the pane's program or title |
| `host` | the host its program is on, when not this one |
| `position` | where in it the cursor is: `12:4`, `42%` |
| `percent` | how far down its history it shows: `42%` |
| any other name | a segment the program or a plugin gives (imux's scripts: `imux::segment("clock", …)`) |

`statusbars` says where the line is: one for the screen (`screen`, the
default), every pane's own last row (`all`), only the focused pane's
(`focused`: the others keep the row, so the focus moving never resizes a
program), or none but those pinned with `zS` (`off`, the mode then on
the bar). With `screen`, the bar at the top keeps no mode of its own,
except on a screen under 5 rows, which has no room for the line.

With `screen` the command line has the row below the status line. With
pane status lines it opens on the focused pane's, else on the screen's
last row ([Overlays](command-line.md)).
