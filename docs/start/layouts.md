# Layouts

Panes sit in containers, as in i3. A container can show its panes in
other ways than side by side. With the focus in it, in COMMAND:

![The tree behind the screen: a workspace, its splits, its panes](../diagrams/tree.svg)

![One container, five ways to show it](../diagrams/layouts.svg)

## Tabbed: `w`

One pane at a time, a tab for each.

![A column tabbed](../img/tabbed.svg)

## Stacked: `S`

A title row for each, the focused one open.

![A column stacked](../img/stacked.svg)

`e` goes back to a split, and toggles it between beside and below.

## Floating: `Shift+Space`

A pane over the tiling, moved with `H J K L` or dragged by its top.

![A floating pane](../img/floating.svg)

## Carousel: `Space l z`

The open pane in front, its neighbours behind it; `h` and `l` turn it.

![The carousel](../img/carousel.svg)

## Seeing the tree: `Space l x`

Explode draws every container boxed and named, so you can see how the
panes are grouped. Press it again to put it back.

![The tree, exploded](../img/explode.svg)

`Space` is the **leader**: it opens a short menu of imux's own keys, and
`l` in it holds the layouts. Next: [more room, with workspaces and
sessions](workspaces.md).
