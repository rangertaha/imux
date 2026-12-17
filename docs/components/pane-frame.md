# Pane frame

*Screen · from ctm*

The lines between panes are drawn once and shared: a line parts two
panes, and its joins keep their arms. Around each pane:

- **The grip** in a floating pane's top left corner: a blank chip, the
  focused pane's in the mode's colour. Drag the pane by it to move it;
  double-click it to put the pane back where it was in the tiling. The
  mode itself is on the status line; `mode_chip on` writes its letter in
  every pane's corner too (`C` COMMAND, `I` INPUT, `V` VISUAL, `R`
  RESIZE).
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
| `mode_chip on\|off` | the mode's letter in each pane's corner (off by default; a floating pane shows a blank grip) |
| `name_chip on\|off` | each pane's name on its top line |
| `compact on\|off` | a pane too small to use drawn as its name and description alone, the one holding the focus opened up (on by default) |
| `node_numbers on\|off` | each node's place among its siblings on its title, the digit `$mod` goes to it by |
| `theme NAME` | the palette (`tron` by default); `client.focused #hex`, `client.bar transparent` and the other roles change one colour |

All of them take effect at once from the command line too: `:set
focus_lines double`.
