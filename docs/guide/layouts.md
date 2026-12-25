# Layouts

How panes are laid out: splits, tabbed, stacked, the carousel, floating panes, and the views that show more at once.

**Exploded.** `:explode` (`$mod+Space l x`, again or `:implode` to put it
back) draws the tree's structure: every container under the workspace
outlined, its name on its top line (`vsplit (2)`), its children
a cell's gap inside it, and every pane boxed on all four sides, so each
group and what it holds stand apart. The selected group (`a` up to it,
`A` back down, as ever) is outlined in the mode's colour and bold, the
one holding the focus in the accent, the rest faint; a click on a
group's outline (or the gap inside it) selects it, a click in a pane
that pane. It is a way of drawing, not a layout: every command does what
it does, the panes only smaller while it lasts.

![Explode: the tree drawn apart, each container boxed](../img/explode.svg)

A container's layout (`layout tabbed`, `layout stacking`, `$mod+Space l w`,
`$mod+Space l s`) shows its panes as tabs, or as a title row each with the
focused one open; a floating pane (`floating toggle`, `$mod+Shift+f`)
sits over the tiling, and `$mod+Shift+f` puts it back where it was:

![The right column tabbed](../img/tabbed.svg)
![The right column stacked](../img/stacked.svg)
![A floating pane over the tiling](../img/floating.svg)

The lines show where the focus is: the focused pane's outline in the
accent, a focused container's (`$mod+a`, or `a` in COMMAND, climbs to it) round its
whole area in the scope's colour. Every container round the focus is
outlined too, in any mode, each a shade fainter the
farther out, so the tree shows in the lines' colours; where two
outlines meet they are one line, the inner one's colour.

Every pane is a box (`focus_border box`, the default): the tiling's
outer edges take a line too, on every pane along them, so the focus's
box is whole wherever it sits and no program is resized as the focus
moves. `focus_border lines` draws only the lines that part panes, which
leaves programs two rows and two columns more. Every line of the focus is its colour. A pane's name
sits at its left edge on its top line: the focused pane's a chip in its
lines' colour (the focus's in COMMAND, INPUT's in INPUT), every other
pane's plain; `name_chip off` (`:set name_chip off`) shows no name. The mode is on the status line; a floating pane's top left corner is a blank chip, the focused one's in the mode's colour, to drag it by. With `mode_chip on`, left of the name, in the top left corner, each pane shows the mode's letter (`C`, `I`, `V`, `R`), the focused pane's a chip in the mode's colour as on the bar. A pane with a top line has it in its corner, a titled one's and one's under tabs or a stack alike; a pane with no top line (`focus_border lines` draws only those between panes) has it on the top of the line left of it, or, the leftmost, on its own first cell. The selected row of a menu, a list or a finder is
`client.selected`'s colour, `client.focused`'s unless the config sets it.

**Compact panes.** A pane too small to use (under 16 columns or 4 rows,
lines and all) is drawn compact, not its program: its program keeps the
size it last had, and is drawn whole again once the pane has room. As
small as it gets, a compact pane is:

- a **mini pane** (two rows or more): its row, and under it the last
  lines its program wrote;
- a **row**: its name a chip, then its strip: its description
  (`describe TEXT`), else its program's title. The strip is its progress
  bar too, filled as far as it has got in its state's colour, the
  percent at its end;
- a **tile** (under 12 columns): its name and a square in its state's
  colour.

![Ten jobs, compact: a row each, its description its progress bar](../img/compact.svg)

The state's colour is its progress's (green going, red stopped by an
error, amber paused, blue busy), else its failures' or notices' weight,
else green while a command runs, else faint. The pane that holds the
focus opens up: in each split it is in, its part is raised to 24 columns
and 6 rows at least, taken from its siblings, so moving the focus onto
a compact pane (or clicking it) opens it and compacts another.
`compact off` (`:set compact off`) draws every pane whole however small.

A container is split (horizontal or vertical), tabbed, stacked, or a
**carousel**: the open pane in front, the two before and after it as
cards behind it, smaller the farther; a click on a card turns it
(`$mod+Space l z`).

![The carousel layout](../img/carousel.svg)

The tree behaves as i3's does, rule for rule:

* **A workspace is always a split.** `layout tabbed` (or stacking) on a
  pane of the workspace puts the workspace's panes in a tabbed
  container of their own; on an empty workspace the next pane opens in
  one. `layout` always lays out the focused node's container: with a
  container focused, the one it is in.
* **Focus stops at the edge** (`focus_wrapping no`, the default). With
  `focus_wrapping yes`, past the edge `focus left|right|up|down` goes to the
  far end of the innermost container running that way, and always lands
  on a pane (from a focused container too). On a floating pane left and
  right go round the floating panes. `focus next|prev` is right or down
  as the focused node's container runs, wrapping as those do;
  `focus next sibling` stops at
  the last sibling. `focus pane next|prev` (the leader's `n ]`, `n [`) steps the panes in
  tree order, round the end.
* **Move** swaps with a pane beside it, goes into a container beside it
  down to its nearest edge, or leaves its container for the nearest one
  running that way; with none, the workspace's panes go into a
  container and the workspace turns. A pane shown fullscreen does not
  move.
* **New panes** open in the focused node's container, after its focused
  child: beside a focused container, not inside it; behind a pane shown
  fullscreen, which keeps the focus.
* **Split** on the workspace (focused by `focus parent`) puts its panes
  in a container first, whichever way.
* **Workspaces**: `workspace N` on N stays (`workspace back_and_forth`
  goes back); an empty workspace goes when left, named or not, and is
  made again, with its name, when gone to. Unlike i3, a workspace made by
  going to it (`$mod+3`, `workspace 3`, `workspace new`) starts with a
  terminal, focused: never an empty screen; one made by sending a pane
  there holds that pane alone. `move container to
  workspace N` puts the node after the pane focused there; with the
  workspace focused it sends all of it, floating panes too.
* **Resize** gives a node ten points of its container from its
  siblings (`10 ppt`).
* **Nesting** is bounded, as i3's is not: containers go ten deep in
  containers below the workspace at most, and a split, layout, move or
  put that would go deeper is refused, everything as it was: the tree,
  the register, no pane or place left over. A session restored is as it
  was saved, however deep (an older build's, say).

**Next:** [Scrollback, finding and the panes list](scrollback.md), or back to [the guide](../usage.md).
