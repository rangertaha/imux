# Panes and keys

Opening, moving, naming and closing panes, and the keys that do it.

A pane's top line carries a name only when you give it one (the menu's
PANE › Rename, or `label NAME`); otherwise the line runs unbroken: no
program's name (`zsh`), only the mode's letter in its corner
(`mode_chip`, below), never the title a program sets (a shell's `user@host:~/dir`). With
`node_numbers on` its place comes first (`2 · build logs`, `2`). Its
tab, card or row in a finder still names it (`zsh 2`).

Lines only part panes, and are thin in every mode, but the focused
pane's, a little heavier (`focus_lines heavy`, the default; `thin` as
the others, or `double`): a pane at the
screen's top has no top line (the bar is above it) unless it has a name
to show, and one at its right edge no right line, so a pane alone has
none at all and its program the whole screen below the bar. The
focused pane's lines take the mode's colour, as the bar's letter does
(the accent in COMMAND, INPUT's in INPUT). A pane can
also be described (`describe TEXT`; `describe` alone takes it away):
the description is kept with the session, read by tools
(`pane.list`, MCP's `list_panes`), and shown when the pane is compact
or on the monitor. Keys are read in one of four
modes, the bar showing the one you are in by its first letter:

```
MODES
├── COMMAND (default)   Esc
├── INPUT               i
├── VISUAL              v
└── RESIZE              r
```

A pane starts in **COMMAND**, which holds every i3 key without `$mod`,
with vim's `h j k l` where i3 has `j k l ;`: `h j k l` move the focus
(`$mod+h` is `h`), `Shift` with them moves the pane, digits are workspaces, `Return` opens a pane. A terminal's
program sees no key in COMMAND. **INPUT** (`i`) hands it every key but
the `$mod` layer's, Escape included; `$mod+Esc` comes back (`$mod+i` too, for a
terminal that sends `$mod+Esc` as two Escapes), and so does moving the
focus. **VISUAL** (`v`) moves along the tree as Neovim moves along text,
copies, deletes and puts its nodes, and goes into a terminal's
scrollback. **RESIZE** (`r`) grows and shrinks the focused node, past
a pane's least size too (a terminal's 40 cells across, `min_width`):
your size wins, down to a cell, and a pane you made smaller than its
least size keeps that size as its least from then on, so a split or a
pane opened beside it does not undo it (a step with nothing left to shrink
is refused: "Nothing to resize that way"). The mouse resizes as RESIZE
does, from any mode: drag any of a pane's lines, up, down, left or
right, with either button (its name on the top line too) and the panes
either side share their place where you let go; a floating pane's edges
and corners size it the same way. Only its mode's letter in the top
left corner (`C`, `I`) moves a pane: dragged with the left button, a
tiled pane lifts out of the tiling, floating, and follows the mouse, a
floating one moves; let go where you pressed and it is a click. A
floating pane's lines, letter and name are drawn as a tiled pane's are,
heavy when it has the focus (`focus_lines`). Escape,
Return or `r` again leave RESIZE, `i` to INPUT, as VISUAL is left. The
`$mod` layer is i3's keys (`$mod+h`, `$mod+1`, `$mod+Shift+q`; `$mod+b`
splits beside, as i3's `$mod+h`), the same from any mode, as in i3; in
INPUT any other `$mod` key is the program's (a shell's `Alt+f`). imux's own keys are the **leader**'s:
`Space` in COMMAND, `$mod+o` from every mode, the same tree, one key
and back where you were, INPUT too. Three layers, then: `$mod`'s,
COMMAND's, the leader's. A mode of the config's own shows its keys
after a pause. `$mod` is Alt unless the config says otherwise
(`set $mod Ctrl+a` makes it a prefix); the bar and help show the key it
is. Why each key is where it is, and what it would clash with
elsewhere: [why the keys are as they are](../key-design.md).

Every key of COMMAND is in [keys](../keys.md#command), and the
explorer's (`Space t e`, `:Ex`: the files under the pane's directory as
a tree) in [keys](../keys.md#the-explorer).

A focus key (`h j k l`, the arrows, with `$mod` or without) with no
pane that way lights that edge of the pane in the accent while the key
is held (a moment past its last repeat), and the focus stays: imux's
default is `focus_wrapping no`; `focus_wrapping yes` in the config
goes round to the far side, as i3's default does.

A pane shown fullscreen is the one with the focus: what the focus is
on is what is seen. Focus keys (`h j k l`, `Space n ]`) are refused while
it is; going to another pane on purpose (the finder, a click, a notice)
ends fullscreen and shows that pane. A pane you open (`Return`, the
launcher, the command line) ends it too and takes the focus; one an
agent, a script, an extension or the mesh opens goes behind it and
waits. A popup floats over the fullscreen pane with the focus, and
closing it gives the focus back.

Every key of the `$mod` layer is in [keys](../keys.md#the-mod-layer),
and the leader's tree in [keys](../keys.md#the-leader).

A program that wants `$mod` keys has them while it runs in INPUT:
`passthrough nvim` in the config (every one; `passthrough vim $mod+h
$mod+l` those only), the way out of INPUT kept. The default config has
`passthrough nano`: nano binds some thirty Alt keys. `imux keys` lists every
mode's keys; `imux keys --conflicts` the keys the config binds twice and
the `$mod` keys a shell or an editor binds too. A key bound twice in your
config is said when it is read.

VISUAL's keys are in [keys](../keys.md#visual), and the map's
(`$mod+g`) in [keys](../keys.md#the-map).

The map slides up from the command line, a divider on its top with
its marks, a status line of its keys below (as many as fit: on a narrow
screen the least needed are left out, the send keys first). Above it, in place of the
workspace, the node on is drawn: each pane under it boxed and named, its
screen inside, the focused one in the accent. Containers are named by
their layout (`hsplit · 2`, `vsplit · 3`, `tabbed · 2`). It has no search. Nodes are copied, deleted and put there, and only
there. A yank keeps which panes, never a copy: every put shows those
very panes again, in the same shape, as pointers to them. One terminal
is then seen from several places (another workspace, beside another
pane), typed into from any of them, and named as itself. Its program
takes the size of the biggest place showing it; a smaller place shows
its last rows, cut at the right, and the wheel sideways (or with Shift)
pans along. Closing a place (`Q`, `$mod+Shift+q`) closes that place
alone; the terminal ends with the last place showing it, in any view
(one another view shows runs on there). A delete takes
the panes themselves: the first put moves them (`d`, then `G` to a node
of workspace 3 and `p`), and leaves them yanked for the next. Deleted
panes never put run on, hidden, as `Space t -` hides them.

![One terminal in two places: the editor, put again bottom right](../img/places.svg)

**Next:** [Layouts](layouts.md), or back to [the guide](../usage.md).
