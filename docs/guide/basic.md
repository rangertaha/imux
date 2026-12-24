# Basic

What you need on the first day: a session that outlives its terminal,
panes, the layouts they make, scrolling back, and the bar that tells
you where you are. With these, imux already does what tmux or i3 does
for you.

| page | you learn |
|---|---|
| [Sessions](sessions.md) | start, detach, attach again; several views of one session |
| [Backup](backup.md) | everything imux keeps in one sealed file, and back |
| [Panes](panes.md) | open, move, close and name panes; the keys |
| [Layouts](layouts.md) | splits, tabs, stacks, the carousel, floating |
| [Scrollback](scrollback.md) | back through output, find, copy; the panes list |
| [The bar](bar.md) | the bar, the command line and the menu |

## The keys at this level

What you type goes to the terminal; imux's keys hold `$mod` (Alt), and
these few are all the first day needs:

| key | does |
|---|---|
| `$mod+Space` | the menu: every action, with its key |
| `$mod+Return` | a new pane |
| `$mod+arrows` / `$mod+Shift+arrows` | to the pane that way / move it there |
| `$mod+x` | close the pane (it asks) |
| `$mod+z` | zoom, and back |
| `$mod+1` … `9` / `$mod+Shift+1` … `9` | a workspace / send the pane there |
| `$mod+Shift+e` | detach |

Next: [Intermediate](intermediate.md).

```{toctree}
:hidden:

Sessions <sessions>
Backup <backup>
Panes <panes>
Layouts <layouts>
Scrollback <scrollback>
The bar <bar>
```
