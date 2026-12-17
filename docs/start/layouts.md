# Layouts

Panes sit in containers, as in i3. A container can show its panes in
other ways than side by side. With the focus in it:

![The tree behind the screen: a workspace, its splits, its panes](../diagrams/tree.svg)

![One container, five ways to show it](../diagrams/layouts.svg)

## Tabbed: `$mod+w`

One pane at a time, a tab for each.

![A column tabbed](../img/tabbed.svg)

## Stacked: `$mod+s`

A title row for each, the focused one open.

![A column stacked](../img/stacked.svg)

`$mod+e` goes back to a split, and toggles it between beside and below.

## Floating: `$mod+Shift+f`

A pane over the tiling, moved with `$mod+Shift+arrows` or dragged by its
top-left corner. The same key puts it back where it was in the tiling.

![A floating pane](../img/floating.svg)

## Carousel: `$mod+Space l z`

The open pane in front, its neighbours behind it; `$mod+Left` and
`$mod+Right` turn it.

![The carousel](../img/carousel.svg)

## Seeing the tree: `$mod+Space l x`

Explode draws every container boxed and named, so you can see how the
panes are grouped. Press it again to put it back.

![The tree, exploded](../img/explode.svg)

`$mod+Space` opens the menu of every action, and `l` in it holds the
layouts. Next: [more room, with workspaces and
sessions](workspaces.md).
