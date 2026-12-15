# The screen

Everything ctm draws that is not a pane's content: the bar, each pane's
frame and status line, the lines between panes, and the layouts. A
component draws its inside and nothing else; one place in ctm draws
around every pane, so they all look and behave the same, floating ones
too.

![the bar, three panes, each with its frame and status line](../../img/ctm/screen.svg)

## The bar

One line, at the top by default. From the left: `MENU`, which opens the
[menu](overlays.md#the-menu) when clicked; the workspaces, the one
showing marked, each clickable; then, near the right end, the time (or
the notices not yet seen, while there are any), and the mode in its
colour.

A pane can put a progress bar, a clock or a dot on its workspace's chip
(`Component::progress`, `running`, `badge`), so work on a workspace not
showing still shows.

```
bar {
    position bottom     # the line above the command line; top by default
}
```

## A pane's frame

The lines between panes are drawn once and shared: a line parts two
panes, and its joins keep their arms. Around each pane:

- **The mode's letter** in its top left corner: `C` for COMMAND, `I`
  INPUT, `V` VISUAL, `R` RESIZE, the focused pane's a chip in the mode's
  colour. Drag a pane by it to move it; double-click it on a floating
  pane to put the pane back where it was in the tiling. `mode_chip off`
  takes the letters away.
- **The name** on the pane's top line, the focused pane's as a chip
  (`name_chip off` hides them).
- **The focus's lines**: the focused pane's outline is drawn heavier
  than the rest (`━ ┃`), in the mode's colour.
- **Any line** of a pane, top, bottom, left or right, drags to size it,
  with either mouse button.

| setting | does |
|---|---|
| `lines rounded\|middle\|edge` | how lines are drawn: through the cells' middles with round corners (the default) or square ones, or along the cells' edges |
| `focus_lines heavy\|thin\|double` | the focused pane's lines: heavier (the default), as the others, or doubled |
| `focus_border lines\|box` | only the lines that part panes (the default), or a box all round the focused pane, the screen's edges too |
| `mode_chip on\|off` | the mode's letter in each pane's corner |
| `name_chip on\|off` | each pane's name on its top line |
| `compact on\|off` | a pane too small to use drawn as its name and description alone, the one holding the focus opened up (on by default) |
| `node_numbers on\|off` | each node's place among its siblings on its title, the digit `$mod` goes to it by |
| `theme NAME` | the palette (`tron` by default); `client.focused #hex`, `client.bar transparent` and the other roles change one colour |

All of them take effect at once from the command line too: `:set
focus_lines double`.

## The status line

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
one, else on the screen's last row ([Overlays](overlays.md#the-command-line)).

## Layouts

Containers lay out their children as i3's do: split beside (`b`, then a
new pane) or below (`s`), tabbed (`w`), stacking (`S`), and `e` turns a
split's way. ctm adds two of its own, and folds:

![a tabbed container](../../img/ctm/tabbed.svg)

![a stacking container](../../img/ctm/stacked.svg)

| command | layout |
|---|---|
| `layout splith`, `layout splitv` | side by side, one under another |
| `layout tabbed`, `layout tabbed v` | one child shown, the others as tabs across the top, or down the side |
| `layout stacking` | one child shown, the others' titles stacked above it |
| `layout cards` | ctm's: each child a card |
| `layout carousel` | ctm's: one child at a time, turned through |
| `collapse`, `expand` (`zc`, `zo`, `za`) | a split folded into tabs and back, as a fold in Neovim |
| `collapse all`, `expand all` (`zM`, `zR`) | every container of the workspace folded, or unfolded |
| `explode toggle` | every pane of the workspace shown at once, each container boxed and named, to see the tree's shape |

![explode: the tree's shape shown](../../img/ctm/explode.svg)

[Layouts](../../start/layouts.md) walks through them with the keys.

## The floating layer

`floating toggle` (`Shift+Space` in COMMAND, `$mod+Shift+Space` in every
mode) lifts the focused pane out of the tiling: it floats over the
panes, drawn as a tiled pane is (its letter, its name, the focus's
lines). Drag it by its mode's letter to move it, by any of its lines to
size it; `$mod+Shift+h j k l` moves it from the keyboard and RESIZE
sizes it. Toggled back, or its letter double-clicked, it goes back
where it was in the tree.

![a floating pane over the tiling](../../img/ctm/floating.svg)

## The mouse

| on | press | does |
|---|---|---|
| a pane | click | focuses it, into INPUT (the click goes to a program that reads the mouse) |
| a pane's mode letter | drag | moves the pane: a tiled one lifts out, floating |
| a floating pane's mode letter | double-click | puts it back in the tiling |
| any line of a pane | drag, either button | sizes it |
| a pane, elsewhere | right-click | its menu |
| a tab, a workspace on the bar | click | goes there |
| `MENU` | click | the menu |
| a pane | wheel | scrolls its history |

## The picture tool

The pictures in this section are drawn by ctm itself, at a fixed size,
from the gallery's widgets:

```
make ctm-shots
```

writes `docs/img/ctm/*.svg` and each widget's key table
(`crates/ctm-app/examples/docshots.rs`). Run it after changing how
anything is drawn.
