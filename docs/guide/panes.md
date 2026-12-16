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
elsewhere: [docs/keys.md](../keys.md).

| in COMMAND             | does                                        |
|------------------------|---------------------------------------------|
| `i`, `v`, `r`           | INPUT, VISUAL, RESIZE                       |
| `Return`                | a new pane beside the focused one           |
| `h j k l`, arrows       | focus left/down/up/right                    |
| `H J K L`, Shift+arrows | move the pane; a floating one a step across the screen (or drag it by its mode's letter) |
| `1`…`0`                 | workspace 1…10 (the one showing: it stays, as i3's default); with Shift, send the pane there (a floating one floats there; a locked one stays) |
| `a`, `A`                | focus parent, child                         |
| `b` / `s`               | the next pane opens to the right / below    |
| `f`                     | fullscreen (zoom, no border) and back       |
| `w`, `S`, `e`           | tabbed; stacked; toggle split (`layout tabbed top\|left\|bottom\|right` puts tabs on any side) |
| `Space l z`             | a carousel: one pane open and live in the middle, the two before and after it as cards behind it, smaller and fainter the farther; `h`/`l` (or a click on a card) turn it |
| `Space t e`, `:Ex`      | the explorer: the files under the pane's directory as a tree (as snacks.nvim's); `j`/`k`, `l` opens, `h` closes, `-` goes up, `/` filters; Enter on a file offers its name, its path (from here, from home), its URI, typed into the terminal |
| `Shift+Space`           | floating                                    |
| `Q`                     | close the pane                              |
| `E`                     | detach (i3's exit: here the session runs on) |
| `d`                     | the launcher                                |
| `u`                     | undo the last close                         |
| `p`                     | paste the last copy into the terminal       |
| `/`                     | find a pane, as Telescope finds files       |
| `Space`, `:`, `?`       | the leader; the command line; help          |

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

| the `$mod` layer, any mode | does                                     |
|------------------------|---------------------------------------------|
| `$mod+Return`, `$mod+Shift+q` | a new pane; close                    |
| `$mod+h j k l`, arrows | focus; with Shift, move                     |
| `$mod+1`…`0`, with Shift | workspace; send the node there            |
| `$mod+b`, `$mod+v`      | the next pane opens beside, below (no pane opened) |
| `$mod+f`, `$mod+s`, `$mod+w`, `$mod+e` | fullscreen; stacked, tabbed, toggle split |
| `$mod+Shift+Space`, `$mod+Space` | floating; focus between floating and tiled (Shift+Space told from Space where the terminal speaks kitty's keyboard protocol: kitty, foot, WezTerm, Ghostty, Alacritty, iTerm2) |
| `$mod+a`, `$mod+d`, `$mod+r` | focus parent; the launcher; RESIZE    |
| `$mod+Shift+c`, `$mod+Shift+e` | read the config again; detach       |
| `$mod+Esc`, `$mod+i`    | back to COMMAND from INPUT; `$mod+i` into INPUT from the others |
| `$mod+g`                | the map                                     |
| `$mod+o`                | the leader, from any mode: one key, then back |
| `$mod+Shift+Esc`        | the next key to the program as typed, a `$mod` key too |
| `$mod+PageUp`           | the scrollback (VISUAL), below              |
| `$mod+1 2 3 4`          | down the tree to the node whose id is `1234`: workspace 1, its child 2, that one's 3, that one's 4 (each digit within a second of the last). A node's label, on a pane's title or at the right end of a container's top line, is its last step (`4`) |

| the leader: `Space` in COMMAND, `$mod+o` anywhere | does   |
|------------------------|---------------------------------------------|
| `Space`, `p`, `:`, `?`  | the launcher; the commands; the command line; help |
| `Return`               | a new pane, as `$mod+Return` (where the terminal takes Alt+Enter: Windows' console, Windows Terminal) |
| `g`, `v`; `y`, `/`      | the map; the next key to the program as typed; the scrollback, searching up |
| `f` find               | `f` launch, `o` open, `c` commands, `i` what was typed, `n` the notes, `p` find (panes, every pane's output, shell history), `a` the panes and their status, `b` a paste buffer |
| `l` layout             | `v`, `b` split below, beside; `e` toggle split; `s` stacked, `w` tabbed, `t` tabs at the left; `c` stacked cards (one open, the rest's titles above and below), `z` the carousel; `f`, `u` collapse, expand; `x` explode, implode |
| `n` navigate           | `h`, `l` the pane next less, more used on this workspace (frecency); `j`, `k` down, up the session's ranking, switching workspace; `o`, `O` focus back, forward; `p`, `P` focus predicted, workspace predicted; `w`, `b` the next workspace, the one before; `]`, `[` the next pane, the one before |
| `e` errors             | `n`, `p` the next pane with errors, the one before, on any workspace; `c` clear the focused pane's (and matches); `m`, `M` the next, previous pane with unseen matches of the watch |
| `s` session            | `s` stats; `m` the menu; `w` the workspaces; `,` the focused node's settings; `S` the sessions (switch, or type a new name and Alt+Enter); `d` detach; `q` end the session |
| `t` tools              | `l` label the pane; `x` lock the focused node; `N` line numbers; `n` a new note; `c` the chat; `e` the explorer; `-` hide the pane from this view; `b` bring panes here, as stacked cards |
| `m` mode               | `i`, `v`, `r`: INPUT, VISUAL, RESIZE        |
| `Backspace`; `Esc`, a key it lacks | back a level; out             |

A program that wants `$mod` keys has them while it runs in INPUT:
`passthrough nvim` in the config (every one; `passthrough vim $mod+h
$mod+l` those only), the way out of INPUT kept. The default config has
`passthrough nano`: nano binds some thirty Alt keys. `imux keys` lists every
mode's keys; `imux keys --conflicts` the keys the config binds twice and
the `$mod` keys a shell or an editor binds too. A key bound twice in your
config is said when it is read.

| in VISUAL              | does                                        |
|------------------------|---------------------------------------------|
| `h`, `l`                | the parent, the child                       |
| `j`, `k`                | the next sibling, the one before            |
| `g`, `G`                | the first sibling, the last                 |
| `w`, `b`                | the next pane, the one before               |
| `1`…`9`                 | that child                                  |
| `Ctrl+u/d/b/f`, PageUp/PageDown, `Ctrl+y/e` | scroll the terminal's history: into its scrollback |
| `Return`, `/`           | into the scrollback; searching it           |
| `u`                     | undo the last close                         |
| `i`; `v`, `Escape`      | INPUT; back to COMMAND                      |

| in the map (`$mod+g`)   | does                                        |
|------------------------|---------------------------------------------|
| `j`, `k`; `h`, `l`      | the next row, the one before; the parent, the first child |
| `gg`, `G`               | the first row, the last                     |
| `Shift+h j k l`         | mark the nodes passed over                  |
| `y`; `d`, `x`           | yank the marked nodes (or the one on); delete them, their panes running on |
| `p`, `P`                | put after the node on, before it, on any workspace (a yank: the same panes again, not copies) |
| `$mod+h j k l`          | move the node on, as on screen              |
| `Return`; `Esc`, `q`    | stay there; marks off, then back            |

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
