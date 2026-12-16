# Status line

*Screen · from ctm*

As lualine draws Neovim's: lean by default, the mode's first letter at
the left end and how far down its history the pane shows at the right.
The config names the segments and their order, left `|` right:

```
statusline mode git path | program position
statusbars focused      # all, focused, or off (the default)
```

| segment | shows |
|---|---|
| `mode` | the mode in its colour: `COMMAND`, `INPUT`, `VISUAL › SCROLL` |
| `git` | the branch of the pane's directory and its changes (`+1 ~4 -2`) |
| `path` | the pane's directory, home as `~` |
| `status` | what the pane says of itself (a list's rows, a search's matches) |
| `keys` | the keys likely next, as the pane names its main actions |
| `program` | the pane's program or title |
| `host` | the host its program is on, when not this one |
| `position` | where in it the cursor is: `12:4`, `42%` |
| `percent` | how far down its history it shows: `42%` |
| any other name | a segment the program or a plugin gives (imux's scripts: `imux::segment("clock", …)`) |

`statusbars` says which panes show the line: every one, only the
focused one (the others keep the row, so the focus moving never resizes
a program), or none but those pinned with `zS`.

The command line opens on the focused pane's status line when it has
one, else on the screen's last row ([Overlays](command-line.md)).
