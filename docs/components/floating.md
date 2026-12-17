# Floating layer

*Screen · from ctm*

`floating toggle` (`Shift+Space` in COMMAND, `$mod+Shift+Space` in every
mode) lifts the focused pane out of the tiling: it floats over the
panes, drawn as a tiled pane is (its letter, its name, the focus's
lines). Drag it by its mode's letter to move it, by any of its lines to
size it; `$mod+Shift+h j k l` moves it from the keyboard and RESIZE
sizes it. `floating toggle` again tiles it as i3 does, beside the focused
pane. `floating back` (`$mod+Shift+f` in every mode), or its letter
double-clicked, puts it back where it was in the tree, beside the node it
floated from; on a tiled pane `$mod+Shift+f` floats it. It is the key to
use in a terminal that sends `$mod+Shift+Space` as `$mod+Space`
(qterminal, Konsole).

![a floating pane over the tiling](../img/ctm/floating.svg)
