# Map

*Overlays · from ctm*

`$mod+g`, or `Space g`: the trees of every workspace as one list, in a
panel that slides up from the command line, the node the cursor is on
previewed above it as `explode` draws it.

![the map of every workspace's tree](../img/ctm/map.svg)

| keys | do |
|---|---|
| `h j k l` | move along the tree |
| `H J K L` | mark nodes |
| `y` | yank the marked nodes, or the one on |
| `d`, `x` | delete them: out of the tree, their panes running on |
| `p`, `P` | put what was yanked or deleted after the node on, before it, on any workspace |
| `$mod+h j k l` | move the node |
| `$mod+Shift+1`…`0` | send it to a workspace |
| `u` | undo |
| `Enter` | stay there; `Escape` goes back |

A yank keeps which panes, never a copy: a put shows the same terminals
again in another place. In COMMAND, `y`, `d`, `p` and `P` do the same
on the focused node without opening the map ([keys](../keys.md)).
