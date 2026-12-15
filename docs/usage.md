# Using imux

![Four terminals tiled, each named](img/hero.svg)

## Sessions from the shell

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # the running sessions, and the saved ones
$ imux ls --json                # the same as JSON, for a program
$ imux attach -t work           # back to one (alias: a)
$ imux attach -r -t work        # watch it: q or Escape detaches
$ imux rename -t work dev       # rename one
$ imux kill -t work             # end one (no -t: this one), its layout forgotten; returns once it has ended
$ imux kill --keep -t work      # end one, its layout kept for imux new -s work to bring back
$ imux forget work play         # delete saved sessions' layouts (a running one is refused)
```

A session started for a test or a script can be tied to a process:
`imux new -d --die-with PID` ends it, as `imux kill` does (its layout
forgotten), once process PID has ended, however it ended (a crash, a
timeout, `kill -9`). `IMUX_DIE_WITH=PID` in the environment does the
same for every session `imux new`, `imux mcp` or bare `imux` starts, so
a test harness sets it once to its own PID. A process that has already
ended is refused. The session's panes do not inherit the variable.
Unix only.

A shell script drives a session as tmux's commands do (`-t` names it:
by default the one it runs in, else 0; `-p` a pane, else the focused):

```console
$ imux send-keys -t dev 'make test' Enter   # keys by name (C-c, Up, F5) or text
$ imux capture -t dev -S 100                # what a pane shows, 100 lines back
$ imux open -t dev -c ~/src -- htop         # a terminal beside the focus: its number
$ imux panes -t dev [--json]                # the panes
$ imux cmd -t dev layout tabbed             # any line of the command line
$ imux trigger -t dev deploy env=prod       # a script's action (scripting.md), as :trigger
$ imux reload -t dev                        # read the config again
$ imux popup -t dev -- lazygit              # a floating terminal, gone when it ends
$ imux pane -t dev -p 2 clear               # one of a terminal's commands
$ imux sub 'room.*'                         # messages under a topic, as they come
$ imux pub room.lobby hello                 # from any pane; stdin's lines without words
$ imux channel 'room.*'                     # both ways, JSON lines: out what is published, in what to publish
```

On the command line, `:host popup CMD` opens a popup, `:host sessions`
the session chooser, `:host switch NAME` and `:host new-session NAME`
move this client.

## Views: each client its own layout

A session's panes are one pool; each attached client arranges and sees
them in a **view** of its own: its own workspaces, layouts, focus and
floating panes. A view has a name (`imux attach -t work --view alice`;
by default the session's first, its starter's), comes back as it was
when reattached, and is saved with the session. A new view starts with a
shell; the other views' panes are a search away (`$mod+o f a`,
`$mod+o f p`), and bringing one in leaves it in the others too.

| on the command line | does |
|---|---|
| `:view follow NAME` | mirror another view live, read-only (`Escape` or `q` leaves); its people are asked first |
| `:view follow NAME type` | mirror it and type into it: pair work |
| `:view copy NAME` | arrange your own view as theirs |
| `:view leave` | back to your own view |
| `:hide` (`Space t -`) | take the pane out of your view: it runs on, findable |

A pane shown in several views is sized by the view it was last focused
or typed in; the others draw it cropped or padded. A pane no view shows (nor
any place the map put it in) keeps running and is closed after `set $unshown_ttl 24h` (`0`: never),
with a warning first. `imux views` lists the views, who is in each, who
follows whom.

## Sessions and layouts

A session is a server of its own (a socket in `$XDG_RUNTIME_DIR/imux/`,
or `$IMUX_DIR`): its programs run on while no terminal is attached.
Several terminals may attach at once; the session takes the smallest
one's size (a terminal past 1000 columns or 500 rows is drawn at that
much). Programs inside see `IMUX` (the socket), `IMUX_SESSION` (its
name) and `IMUX_SESSION_ID`, which never changes: a program started
before `imux rename` still reaches its session by it, its `imux`
commands (and `imux dag`, `store`, `mesh`, …) going to the session under
its new name, never to another session started since under the old one.
The session writes where its socket is under its id
(`$XDG_STATE_HOME/imux/ids/ID.socket`) as it starts and as it is renamed.
A socket's path has a most it may be (107 bytes on Linux, 103 on
macOS): `imux new` and `imux rename` refuse a name whose socket would
be longer, and say so. A connection has 10 seconds, all told, to send
its first request (what it is for), and 128 may be waiting to at once:
one past them is told "too many connections" and closed. Once it has
said what it is for, a connection (an attached client, a stream, a
service, a gated pane's gate) is not counted against anything, however
many there are and however long they last, so `imux panes`, `imux run`
and `imux kill` are answered with hundreds of them open.

A session's layout is saved as it changes, in `$XDG_STATE_HOME/imux/`
(each terminal's program and directory). A session that was *stopped*
(a signal, the machine going down, a crash), *killed* (`imux kill`,
`:kill-session`) or *quit* (`exit`, Space s q) keeps it: `imux ls` lists
it, and `imux new -s NAME` brings its panes back (`--fresh` forgets it;
`imux forget NAME` deletes it without starting one, and what its
extensions kept for it: dag's runs, agents' record, unless a live
session or another saved layout, a copy of it, still has them).
A session whose last pane closed forgets it: there is nothing to bring
back. A layout that cannot be written (the folder not writable, a full
disk) is said on the bar; `imux kill --keep` then leaves the session
running, why on the bar, and fails rather than end it with its layout
lost (`imux kill` alone ends it). A saved layout that does not read, or
nests containers more than 64 deep or holds more than 4096 nodes, is
set aside as `NAME.json.unreadable`, never brought back.

**Startup scripts.** `startup SCRIPT` gives the focused pane a startup
script, run in it each time it loads: when its session brings it back
(`imux new -s NAME`) or a layout file does (below). SCRIPT is a bash
script's path (`~` your home; a relative one is the pane's folder's,
kept whole when set), run as `bash PATH`, or a line of commands
(`startup cd ~/src/app; npm run dev`, `;` and all), typed into the
pane's program as you would type it. A script of several lines (a
layout file's, a Rune script's) is typed line by line, in order, each
with Enter: each line reaches whatever program is in front by then, so
after `ssh prod` the next lines are the remote shell's. Spaces are kept
as they are; in bash, zsh, sh or dash a tab is typed after Ctrl+V,
so a here-doc keeps its tabs instead of completing (other programs get
the tab as it is). In bash or zsh such a script waits for the line
editor to read, however long your shell's files take (a minute at
most), or for a prompt drawn with editing off (in a shell imux did not
hook, the screen quiet a second after it wrote, the shell itself in
front). What you type meanwhile is never held: it goes in at once, so
your files get the answer to what they ask (a passphrase) and Ctrl+C
stops them; a line you typed before the script runs before it. dash,
`bash --noediting` and `zsh +Z` read lines as the terminal cooks them:
their script is typed at once. Setting
it runs nothing; `startup` alone takes it away. `label` and `describe`
take the rest of the line too.

**Layout files.** `export-layout FILE` writes this view's layout to a
file: every workspace, its splits, tabs and floating panes, and each
pane's program, directory, name (`label`), description (`describe`) and
startup script, none of what using it learned (usage, histories), and
none of the environment variables a pane was opened with (`pane.open`'s
`env`: tokens, keys): a layout file is meant to be passed on. (The
session's own saved layout, private to you, keeps them.) Nor a pane's
gate (`pane.open`'s `gate`): a pane imported runs its program at once. A new file is
yours alone (0600); a file there already is written over only when it
is a layout, never a file of another kind a mistyped path names.
Either command reads only a regular file of at most 4 MiB, and refuses a
layout more than 64 containers deep.
`import-layout FILE` (i3's `append_layout FILE`) adds a layout file's
workspaces to the free ones and shows the first, each pane started again
and its startup script run; what is open stays as it is. A pane the
map shows in more than one place (`y`, then `p`) is kept that way: a
saved session or a layout file brings back one terminal and each place
that shows it. From a shell:
`imux cmd export-layout ~/layouts/dev.json`. A service's command line runs
them only with the admin role: they read and write files as the session.

## Panes and keys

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
elsewhere: [docs/keys.md](keys.md).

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

![One terminal in two places: the editor, put again bottom right](img/places.svg)

## Layouts

**Exploded.** `:explode` (`Space l x`, again or `:implode` to put it
back) draws the tree's structure: every container under the workspace
outlined, its name on its top line (`vsplit (2)`), its children
a cell's gap inside it, and every pane boxed on all four sides, so each
group and what it holds stand apart. The selected group (`a` up to it,
`A` back down, as ever) is outlined in the mode's colour and bold, the
one holding the focus in the accent, the rest faint; a click on a
group's outline (or the gap inside it) selects it, a click in a pane
that pane. It is a way of drawing, not a layout: every command does what
it does, the panes only smaller while it lasts.

![Explode: the tree drawn apart, each container boxed](img/explode.svg)

A container's layout (`layout tabbed`, `layout stacking`, `Space l w`,
`Space l s`) shows its panes as tabs, or as a title row each with the
focused one open; a floating pane (`floating toggle`, `Shift+Space`)
sits over the tiling:

![The right column tabbed](img/tabbed.svg)
![The right column stacked](img/stacked.svg)
![A floating pane over the tiling](img/floating.svg)

The lines show where the focus is: the focused pane's outline in the
accent, a focused container's (`a` in COMMAND climbs to it) round its
whole area in the scope's colour. Every container round the focus is
outlined too, in any mode, each a shade fainter the
farther out, so the tree shows in the lines' colours; where two
outlines meet they are one line, the inner one's colour.

`focus_border box` closes the focused pane on all four sides: the
tiling's outer edges take a line too, on every pane along them, so the
focus's box is whole wherever it sits and no program is resized as the
focus moves (`focus_border lines`, the default, draws only the lines
that part panes). Every line of the focus is its colour. A pane's name
sits at its left edge on its top line: the focused pane's a chip in its
lines' colour (the focus's in COMMAND, INPUT's in INPUT), every other
pane's plain; `name_chip off` (`:set name_chip off`) shows no name. Left of the name, in the top left corner, each pane shows the mode's letter (`C`, `I`, `V`, `R`), the focused pane's a chip in the mode's colour as on the bar. A pane with a top line has it in its corner, a titled one's and one's under tabs or a stack alike; a pane with no top line (the default lines draw only those between panes) has it on the top of the line left of it, or, the leftmost, on its own first cell. `mode_chip off` shows none. The selected row of a menu, a list or a finder is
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

![Ten jobs, compact: a row each, its description its progress bar](img/compact.svg)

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
(`Space l z`).

![The carousel layout](img/carousel.svg)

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

## Scrollback, finding and the panes list

A terminal's scrollback, below VISUAL (`Return` in VISUAL, `$mod+o y`, a
scroll key, or the wheel), is copy mode, as vi's: `hjkl`, `w/b/e`, `0 ^ $`, `H/M/L`,
`Ctrl+u/d/b/f`, `gg/G` move a cursor back through the scrollback; `/` and
`?` search down and up, `n/N` go on. A search is a regular expression, as
Neovim's (`err(or)?:`, `^\s+at `), smart case (a capital matches only its
case); one that is no regular expression is the text itself. Its matches
show as it is typed, and stay marked after it, in copy mode and out (the
live screen too), as Neovim's `hlsearch`: each line that holds one is
tinted, each match yellow, until `:noh` (or the next search); `v` (or Space) and `V`
select, `o` swaps the ends; the mouse selects too: a drag in a terminal
whose program does not read the mouse selects from where it went down
(into copy mode if it was not there, the pane scrolled past its edges),
Shift+click takes the selection to where it is clicked, a click moves
the cursor; `y` (or Return) copies the selection, `Y` the
line, to the clipboard of every terminal attached to that view (never one
that only watches; a copy over 1 MiB goes on no clipboard, and the bar
says so) and a new paste buffer, kept whole; the selection is dropped when
the program switches screens (a full-screen program starts or ends); `s`
keeps the selection (several lines and all) in the input history as a
snippet, copied too, for `:input` to paste again; `p` pastes the last; `E` opens the whole scrollback in your editor (the config's `editor`, else `$VISUAL`, `$EDITOR`); `q` or
Escape goes back up to VISUAL (or to the mode it was entered from). A session keeps 50 paste buffers (`:pane buffers`).

`$mod+o f a` lists every pane with its status: active (focused, shown,
or written to in the last 10 s) or inactive; running a command (the
terminal's foreground program, when it is not the shell) or idle; its
bell, copy mode, workspace, and how long since it wrote. Type to search
it (`inactive`, `running make`, a title); Enter goes to a pane, Tab ticks
several and Enter brings them to the focused pane as a deck of stacked
cards (`$mod+o t b` brings even one). `imux panes` prints the same.

Every finder and picker (the launcher, help, the menu's search, the
command line, the pane search, `$mod+o f p`, `:input`, `:notes`)
matches what you type the same way, as fzf's extended search does. Each
word must match, in any order: its letters in order with anything
between, placed where they score best (runs and the starts of words
first), the letters matched coloured. `'word` matches it as typed,
`^word` at the start, `word$` at the end, `^word$` the whole text,
`!word` only what lacks it (`!^word`, `!word$` too), and `a | b`
either. Smart case, a word at a time: a word with a capital matches
case. On a line longer than 1024 characters a fuzzy word is placed in
its first 1024 (the line shown whole), and the fuzzy words typed are 64
characters at most together: a word past them is matched as typed, as
`'word` is, never left out. `'word`, `^word`, `word$` and `!word` read
the whole line. So a huge line never slows a keystroke.

`/` in COMMAND pulls up the pane search over whatever is on screen, as
Telescope's find_files does for files: every pane of the session, on any
workspace or view, in a Results box (the best at the bottom, by the
prompt, matched letters coloured), the prompt below it titled Find Panes
with how many match of how many, and beside them the pane on the row
drawn as it is, colours and all, its program never resized (its last
rows where it is taller than the box). A row says the workspace and the
pane's title, its program, folder and number at the right; typing
searches them all (`vim`, `~/src`, `logs`). Enter goes to the pane, on
its workspace; Esc puts the screen back as it was (`host find panes`).

`$mod+o f p` is a fuzzy finder over the session's panes, every line of
every terminal's output (scrollback and screen: what its programs wrote
to stdout and stderr alike, as a terminal gets both) and the shell's
history (`$HISTFILE`, zsh's, bash's, fish's), floating in the middle of
the screen as search.nvim does: the results above (the best at the
bottom, by the prompt, matched letters coloured), the prompt below them
with how many were found of how many, tabs below that (All, Panes,
Output, History: Tab and Shift+Tab), and beside them a preview of the
row (a line highlighted among the lines around it, a pane by its last
lines). Help (`?`, `$mod+o ?`) floats in the middle too. A pane picked takes the
focus; a line of output floats its pane in the middle of the screen, in
copy mode on that line, highlighted, a line the terminal wrapped over
several rows too, at any width the float has (Escape puts it back in the tiling); a
command from the history is typed into the focused terminal.

## The iterm: a box below, the output above

An iterm is a terminal pane typed into the way an AI tool's chat is:
what you type goes in an input box at the pane's foot, and what the
shell writes shows above it, one block a command. It is a shell like
any other pane's (the same program, its history, its scrollback), only
shown another way.

```console
❯ cargo test                                  ~/src/imux  ✓ 4.2s
running 412 tests
test result: ok. 412 passed
❯ git status                                  ~/src/imux  ✓ 31ms
On branch main
─ ~/src/imux  ⎇ main  ✓ 31ms ─────────────────────────────────────
❯ █
```

Open one with `open iterm` (`Space t i`), or make every new shell pane
one with `default_pane iterm` in the config (or `:set default_pane
iterm`): `open`, `$mod+Return`, a new workspace's and a new view's first
pane, and the session's first. `open terminal` (`Space t t`) opens a
terminal whichever is the default; `exec` and `popup` always do.
`$mod+Shift+i` (`:pane iterm`, `on` or `off`) shows the focused pane one
way or the other, its shell and what it wrote kept. A saved layout keeps
each pane's way (`"kind": "iterm"`), and `pane.open` takes
`"kind": "iterm"`.

**The box.** It is a line editor of imux's own, its keys readline's
(`Ctrl+a`, `Ctrl+e`, `Ctrl+w`, `Alt+b` …). Enter runs the line, unless it
is not finished: a `\` at its end, or a quote or bracket left open, and
Enter adds a line, as a shell would ask for one. `Shift+Enter` (where
the terminal tells it) or `Ctrl+j` always adds one. The box grows with
its text to ten rows, or a third of the pane, then scrolls inside. A
paste goes in the box and never runs by itself: Enter runs it.

- `Up` and `Down` move between the box's lines, then through the
  commands run before: this pane's first, then the session's, then every
  session's the store keeps (with `imux store` running and the input
  history on; read when `Up` first needs them, again a minute later). What
  is typed picks only the commands beginning with it, as fish's do.
  `Ctrl+r` opens the input-history finder; what you pick goes in the box.
- `Tab` completes the word under the cursor: a command's name from
  `PATH`, else a path (a folder's with its `/`); with several, what they
  share, then `Tab` and `Shift+Tab` step through them, shown above the
  box. With none of its own, the commands run before that begin with the
  line (the same ones `Up` reaches, the newest first); with none of those
  either, the box hands the line to the shell's own completion (git's
  branches, your shell's completions) and takes back what it made.
- `:` on an empty box opens imux's command line on the box's row, its
  completions and history the same as `:` everywhere (`:split v`,
  `:set default_pane iterm`). `::` puts a `:` in the box for the shell,
  as `: ` does.
- `Ctrl+c` drops what is typed (on an empty box it goes to the shell);
  `Ctrl+d` on an empty box ends the shell; `Ctrl+l` clears the output;
  `Page Up` and `Page Down`, and the wheel, read the output back.

**The border** above the box says where the shell is (its folder, the
git branch) and how the last command went (`✓ 4.2s`, `✗ 2`), and what
keys do while something is going on.

**Blocks.** Each command's output comes under a header in place of the
prompt and line the shell drew: the command, then where it ran, how it
ended and how long it took (`✓`, `✗ 2`, `… running 3s`). Click a header
to fold its block. `Ctrl+Up` in the box (or `Space b`) walks the
blocks from the last: `j` and `k` (`]` and `[`) move, `Enter` folds,
`y` copies the block's output, `Y` its command, `r` runs it again, `o`
opens its output in a pager pane, `Esc` goes back to the box.

**Copying.** Drag over the output, headers and all, to choose it as the
iterm shows it: it is highlighted, and copied as you let go (`copied 3
lines` on the border). Dragging past the top or the foot reads the
output back as it goes; `Shift+click` moves the end of what is chosen;
a key, or a click, drops it (`Esc` only that). A program that takes the
mouse has it, as in a terminal. VISUAL's scrollback (`Space y`) reads
the terminal as it is, prompts and all.

Blocks need the marks a hooked shell writes (zsh, bash and fish are
hooked as they start: `service shell-integration`). A shell that writes
none (`sh`, one over ssh) shows its output as it is, and the border says
`no command marks: blocks off`. Each line the box sends it is shown
`❯ ` and the line, in place of the shell's prompt and its echo, and the
prompt it waits at is left out; a line typed to a program reading (no
prompt before it) is shown as it is. Everything else works the same.

**While a command runs**, the box is what you type to it a line at a
time: `↳` before the line, the border naming the program, Enter sending
the line (a `read`, a REPL, a password prompt, which the box hides as
you type while the terminal does not echo). `Ctrl+c`, `Ctrl+d`, `Ctrl+z`
and `Ctrl+\` go to it as a terminal sends them. A program that takes
the whole screen (an editor, a pager: the alternate screen) or reads
keys one at a time (ssh, fzf) has the whole pane, as in a terminal, and
the box comes back when it is done.

**The shell's own editor.** `iterm_editor shell` in the config makes
the box of every iterm opened from then on your shell's line editor
instead of imux's (`pane iterm editor shell`, or `imux`, switches one
pane; `pane iterm editor` the other way). Every key goes to the shell
as in a terminal, so its own bindings, its completion and its `Ctrl+r`
are yours, and the box shows its line as it edits it: the rows from
where its prompt began to its cursor, its prompt and all. While a
command runs the box shows the line the program reads on. The output
above is the same blocks; `Ctrl+Up`, `Page Up` and `Page Down`, the
wheel and a drag are the iterm's still. `:` is the shell's here: imux's
command line is `$mod+Esc` then `:`, as from any terminal.

## Errors and watches: the tree weighed by signals

A command that fails in a pane weighs on the tree until you clear it, so
you can see it from any workspace and follow it down to the pane.

- **What counts.** A command the pane's shell ran that exited non-zero,
  and the program a pane was opened on (`exec`, `popup`, a task of
  imux dag) exiting non-zero. A terminal joins stdin, stdout and stderr
  on one pseudo-terminal and a command's exit status goes to its parent
  (the shell), never through the terminal, so imux asks the shell to say
  it: zsh, bash and fish opened in a pane get a prompt hook that writes
  OSC 133;D;<status> after each command (nothing for an empty line),
  OSC 133;C as one starts and OSC 7 with the folder at each prompt, as
  kitty, WezTerm and VS Code do. It goes in through the environment
  alone (zsh's `ZDOTDIR`, bash's `PROMPT_COMMAND`, fish's
  `XDG_DATA_DIRS`), each put back as the shell starts; your files are
  read as ever and never written. Each mark the hook writes is signed
  with a secret of the pane's own, which the shell reads from a file and
  removes as it starts (never in its environment): in a hooked pane an
  unsigned mark (`cat` of a file holding one, a remote shell's) is a
  program's output, never the shell's word. bash's hook puts itself back first in
  `PROMPT_COMMAND` at each prompt (what your files put before it is
  kept, after it), so it reads the command's status, not another's. A
  bash started from the hooked one (`exec bash`) has no secret to sign
  with: it says once that its prompt is its own, and the pane stops
  waiting on the old shell (not where `PROMPT_COMMAND` is an array, as
  `PROMPT_COMMAND+=(…)` makes one: bash never hands an array on). zsh's mark for a line left unended
  (`PROMPT_SP`, `PROMPT_EOL_MARK`) is drawn by the hook after it says the
  command ended, so it is never taken for output; where your files turn
  `prompt_sp` off, none is drawn. `service shell-integration off` in the
  config leaves shells as they are. In a pane imux did not hook (that
  setting, or a shell it does not know), a prompt that writes OSC 133;D
  itself (yours, or another tool's) is read the same way, though the
  commands it names are not kept in the input history.
- **The weights.** A pane weighs its failures since it was last
  cleared; a container the sum of the panes under it; a workspace the
  sum of its panes, floating ones too.
- **How they show.** The workspace's number on the bar in the weight's
  colour with its count (`2✗3`), from the warning's colour at one
  toward the danger's at four and more; the pane's title with its count
  (`✗2`); and the lines of the pane and of every container above it
  (all but the workspace's root, which the bar's number is) in their
  weights' colours, the heavier outer ones over the inner, so the lines
  join from the workspace's edge down to the pane that failed.
- **Going there, clearing.** `Space e n` goes to the next pane with errors
  or a warning or error told about it not yet seen (switching
  workspace; one weighed in colour is one gone to), `Space e p` to the one
  before; `Space e c` clears the
  focused pane's (`:errors next`, `:errors previous`, `:errors clear`).
- **Watching for a line.** `:/ ERROR` watches every pane's output from
  now on (a regular expression, smart case, as `/` searches; `;` and
  all): a line that matches in a pane weighs on the tree as a failure
  does, in the info colour, `◆` and its count on the workspace's number
  (`3◆2`) and the pane's title, its lines and its containers' coloured
  where no failure is. Looking at the pane (focusing it) sees its
  matches; `Space e m` and `Space e M` go to the next and previous pane
  with unseen ones; `Space e c` clears them with the errors. One watch at a time, a
  new one replacing it; `:/` alone (`:watch off`) stops it
  (`:watch PATTERN` is the same as `:/ PATTERN`).
- **For programs and agents.** `pane.failed` is published as a failure
  is seen (`{pane, code, from: "shell" | "exit", errors, workspace}`),
  and a pane's events stream gets `{"event": "failed", ...}`;
  `pane.errors` lists the panes with errors, unseen notices or unseen matches,
  `pane.clear_errors` clears one or all (`imux call pane.errors`).

## Notices, progress and running commands

A notice tells you something without your having to look: it is
counted on the bar for every client attached, and told to the desktop
when no one is looking.

- **Who posts one.** `:notify [info|warn|error] TEXT`; `imux notify
  [--level warn] [--title T] TEXT` from any shell (from inside a pane,
  the notice is about that pane; `-p N` names another); a script's
  `imux::notice("warn", "disk 90%")`; an extension's `notice.send`; a
  program's own escape, OSC 9 (`printf '\e]9;build done\a'`, as iTerm2
  reads it) or OSC 777 (`\e]777;notify;TITLE;BODY\a`, as urxvt and
  foot do); and a command of ten seconds or more ending in a hooked
  shell ("done after 42s", or an error "failed (2) after 3m 05s").
- **How it shows.** `⚑3` at the bar's right, before the extensions' segments and the clock: the
  notices not yet seen, in the colour of the most urgent. A click there
  (or `:notices`) lists them, the newest first; Enter goes to one's
  pane. A warning or an error about a pane weighs it on the tree as a
  failure does (a warning one, an error four) until it is seen: that
  pane focused, `Space e c` there, or `:notices clear`. A notice about the
  focused pane is seen as it comes. The last 200 are kept, each cut to
  4 KB of text and a 256-character title. A program printing notices
  faster than the session takes them (a loop of OSC 9s) has at most 16
  waiting at a time; the rest are counted and told as one notice,
  "(and N more notices from this pane, not kept)", at the most urgent
  level of those left out. A warning or an error past the 16 takes the
  place of an info one waiting, so its text is kept. The session's own
  notices ("failed (2) after 3m 05s") are never left out.
- **The desktop.** When no client is attached, or no attached
  terminal has the focus (imux asks the terminal to report it), each
  notice goes to the desktop too: `notify-send` (warnings and errors
  as critical), or `osascript` on macOS; at most one each three
  seconds, the next saying how many more there were.
  `desktop-notices off` in the config keeps them on the bar.
- **Progress.** A program that says how far it has got (OSC 9;4, as
  Windows Terminal and ConEmu read it: `\e]9;4;1;42\a` is 42%, `;2` an
  error, `;3` busy, `;4` paused, `;0` done) fills the line just above
  its pane as far as it has got, a solid bar: green going, red stopped by
  an error, amber paused, the whole width blue busy. Below the screen's
  top that is the pane's top line (its name over it as it is); at the top,
  the bar's row over the pane's columns, underlined. It shows on the title too (`42%`) and on its workspace's
  number on the bar (`2·42%`, the least advanced pane's, an error's
  first). A script says it with `imux progress 42` (`busy`, `error 80`,
  `paused 50`, `done`), which writes the escape to the terminal it runs
  in, its own output left alone. `:monitor` shows the **monitor** at the
  tiling's top right: a row for each pane in progress in any workspace
  (its workspace and name a chip, its description filled as far as it
  has got, the percent at its end); a click on a row brings its pane
  into view, and `:monitor` again hides it:

  ```sh
  for i in $(seq 0 10 100); do imux progress "$i"; sleep 1; done
  imux progress done
  ```

  ![The monitor: every pane in progress, in any workspace](img/monitor.svg)
- **Running time.** A hooked shell says when each command starts (OSC
  133;C) as well as how it ended: while the focused pane's runs past
  two seconds, its time shows on the bar just before the clock, with no
  mark (`1m05s 12:14`).
- **The folder.** A hooked shell says its folder at each prompt (OSC
  7), which imux takes over the process's own when it is a folder here
  too: new panes open there, and a shell that `cd`s is followed at once.
- **For programs and agents.** `notice.posted` is published as each is
  posted; `notice.list` gives those kept (`imux call notice.list`).

## Input history: what you typed and pasted

Everything you type or paste into a terminal is kept, so you can find
it again, paste it again, and see how you type. On by default;
`input-history off` in the config keeps nothing.

- **What is kept.** The lines you enter (what you typed up to Enter,
  your backspaces and Ctrl+U applied), your pastes whole (their line
  ends kept as `\n`, however your terminal sent them; what you type
  after a paste of several lines is a line of its own), the commands
  your shell ran in its own words (OSC 133;C's `cmdline_url`, as kitty
  reads it: a line recalled with Up and edited is kept as it ran) with
  how each ended and how long it took, and the snippets you keep. A
  line typed just before its shell says the command is that command,
  kept once. Only your own keys and pastes count: what a script, an
  extension or an agent types into a pane (`send`, `pane.type`) does
  not.
- **Passwords too.** What you type at a prompt that hides it (sudo,
  ssh) is typed like anything else and kept like anything else. The
  store's database is yours alone (`0700`); `input-history off` if that
  is not what you want.
- **The finder.** `:input` (or Space f i) finds it as Telescope finds files: the
  entries in a list, the newest first, the prompt under it with the
  count (`12 / 340`), the one on shown whole beside it (all the lines of
  a paste or snippet) with when, in which pane and how it ended. A fuzzy
  search, as the finder's; Tab goes between All, Commands, Lines, Pastes
  and Snippets. Enter pastes it into the focused terminal and goes to
  INPUT: it is not run until you press Enter there. Several lines go in
  whole only where the program asked for bracketed paste (bash, zsh,
  fish and most editors do); elsewhere (`sh`, a plain `read`) a line's
  end would be Enter, so only the first line is put back and the bar
  says how many were not.
- **Snippets.** In a terminal's scrollback (Enter from VISUAL), select
  with `v` or `V` and press `s`: the selection, several lines and all,
  is kept as a snippet (and copied), for `:input` to paste again.
- **From the shell.** `imux history [-k command] [WORDS]` prints the
  newest entries holding every word, each text once, the newest last
  as a shell's `history` does, control characters written as escapes
  (`\u{1b}`), never sent to your terminal (`--json` for times, panes and exit
  codes); `imux call input.history '{"text":"docker","kind":"paste"}'`;
  an agent's `input_history` tool. `input.replay` pastes an entry into
  a pane again (as a paste: not run until Enter).
- **Kept for longer.** The session keeps the last 5000 entries.
  `imux store` keeps it for 30 days (`--input-days`), searched across
  sessions with `store.typed`. One store holds the database at a time:
  with several sessions, the first to start one keeps; the others' wait
  for it, keeping nothing until then (their `.log` says so).
- **How you type.** `:stats` shows your words a minute (pauses of two
  seconds or more left out), keys, backspaces and pauses, and the
  lines, commands (failed ones too), pastes and snippets you entered;
  `input.read` gives them as figures, with the share of keys that were
  backspaces.

## Notes

Notes you write in your editor, kept and found again.

- **Writing one.** `:note TITLE` (or Space t n) makes a note and opens
  it in your editor in a pane of its own: the config's `editor` (a line
  the shell reads: `editor code --wait`, a path with spaces quoted), else
  `$VISUAL`, else `$EDITOR`, else the first of nvim, vim, vi and nano
  there is. Its first line is its title (a Markdown heading's `#`s left
  out). Each time you save, it is kept: no command, no step of imux's.
- **Where it is kept.** Each note is a file of its own, yours alone, in
  `$XDG_DATA_HOME/imux/notes` (`~/.local/share/imux/notes`): your
  editor writes it as it writes any file. With `imux store` running,
  each save goes to its database too (looked for each second), for full
  text search across them (`store.notes`); a store that comes later is
  given every note.
- **Finding them.** `:notes` (or Space f n) lists their titles, the
  newest saved first, with the note on beside them, as the pane finder
  shows a pane. Typing finds titles fuzzily first, then notes holding
  every word anywhere in them. Enter opens the note in your editor
  again; Alt+Enter makes a new one titled as typed.
- **Taking one away.** `:note delete ID`. (`:note new TITLE` makes one
  whose title starts with `open` or `delete`, as the finder does.)
- **For programs and agents.** `note.list` (every word, anywhere),
  `note.read`, `note.save` (a new note without an id) and `note.delete`;
  an agent's `search_notes`, `read_note` and `save_note` tools;
  `note.saved` and `note.deleted` are published.

## Chat

Operators talking to each other, and agents with them, across the
nodes of a mesh.

- **The pane.** `:chat` (or Space t c) opens the chat's pane, or goes to
  it, in INPUT: the messages over a line to type on, Enter says it,
  PageUp and PageDown scroll back. Lines starting with `/` are commands:
  `/me waves`, `/msg ann are you on prod?`, `/uname james123`,
  `/status busy`, `/who`.
- **From the command line.** The same, as commands: `:uname james123`
  (the name you go by, one word; your login's until you choose),
  `:status busy` (`online`, `busy`, `away` or any word), `:who` (who has
  been heard from in the last five minutes, with their status), `:me
  TEXT`, `:msg NAME TEXT`, and `:chat TEXT` to say something without
  opening the pane. Your name and status are kept in
  `$XDG_STATE_HOME/imux/chat/me.json`, each session changing only what
  it set; a file there that does not read is set aside as
  `me.json.unreadable` (the chat says so) and a new key made.
- **Mentions.** A message naming you (`@james123`), or one for you
  alone (`:msg`), posts a notice: the bar's ⚑ chip, and the desktop when
  no client has the focus.
- **Over the mesh.** Messages are published as `chat.say` and
  presence as `chat.presence`; with [imux mesh](extensions.md#mesh-imux-mesh)
  in the session, share them and take them from your peers:

  ```toml
  # ~/.config/imux/mesh.toml
  subscribe = ["chat.say", "chat.presence"]
  share = ["chat.say", "chat.presence"]

  [peer.laptop]
  id = "12D3KooW…"
  publish = ["chat.say", "chat.presence"]
  ```

  A message for one person (`:msg`) is shown only to them, but it
  travels to every node like any other: it is not secret.
- **Kept.** With `imux store` running, every message, heard here or
  over the mesh, is kept a month (`--chat-days 30`), searched with
  `store.chat`.
- **For programs and agents.** `chat.send` (`name` says it as that
  agent, marked as one; `to`, `me`), `chat.read`, `chat.who`; an agent's
  `chat_send`, `chat_read` and `chat_who` tools.

## Use: panes, keys and commands ranked

imux keeps how much each pane, key chord and command is used, as
frecency: a score that grows with use and halves every four hours
without it (a pane used a lot last week ranks below one used a lot this
hour, as zoxide ranks folders). A pane counts a visit when the focus
stays on it at least half a second (a point, and a point a minute it
stays) and a little for each key typed into it (counted, never what was
typed); a chord a point each press, a command each run. It is kept with
the session (detach, restore) and published every ten seconds as
`usage.panes` for imux store to keep; `imux call usage.read` answers it.

What it does:

- **Navigation.** `Space n l` goes to the pane next more
  used on this workspace, `Space n h` next less used (round from the end); `Space n k`
  and `Space n j` walk the session's ranking, switching
  workspace (`:rank more|less [session]`). Steps that follow each other
  walk the same ranking, so a visit on the way does not reorder it.
- **Search.** The pane search (`/`) lists the most used first with
  nothing typed, and puts the more used first of equal matches; so does
  the finder's Panes.
- **Colours.** An unfocused pane's title is brighter the more it is
  used, of its workspace's panes.
- **Drawing.** A little used pane (under a quarter of its workspace's
  most used) out of focus draws at most ten times a second while output
  pours into it, unless a signal weighs on it.
- **Predicted.** `focus predicted` (`Space n p`), where the model has learned nothing from
  here, goes to the workspace's most used other pane.

In a debug build (or `IMUX_PROFILE=1`, `:instrument on`) every command
run (`ctm.command`), a pane's action (`ctm.act`) and imux's host
commands (`imux.host`) are timed spans with the rest
([performance](performance.md)): `perf.hot` names the slow ones. A span
says a command's action, never its text, and a key's span no key: what
you type, in INPUT a password too, is never in them.

## The operator: what you do, learned

imux learns how you work, to show you where time goes, to tip you to a
key for what you do the slow way, and to predict your next action. It
counts every action you take and how you took it: a key, the mouse, the
menu, the command line (the line as you typed it) or a finder. What you
type into a program, a terminal in INPUT, is never seen. Commands a
script, a host or an extension runs are not yours and do not count. It
is on by default; `operator off` in the config stops it, nothing
learned or published.

From your actions:

- **The next action, two ways.** A Markov chain over your actions (its
  transition probability matrix, counted as one follows another) and a
  hidden Markov model: six hidden states you move through, never named,
  each with a probability of every action, fitted with Baum-Welch to
  your last 400 actions whenever you pause a second after 25 new ones
  (never on a key). Its guess is the forward filter's belief of where
  you are, carried a step through the transition matrix and emitted.
  Before an action is learned, each guess is judged against it, so their
  accuracy shows.
- **Slow paths.** An action done by the menu, the mouse or the command
  line that has a key. After three, a tip names the key on the command
  line (`tip: s is split v (done by menu 3×)`), once for each action and
  at most one every five minutes, with `hints on` in the config (off by default).
- **Slips.** A key bound to nothing, an Esc within two seconds of an
  action, an undo, a mode entered and left without acting in it.
- **Waits.** From the focus landing on a pane to your first action
  there, and from a pane failing to the focus reaching it (medians);
  the time spent in each mode.
- **The mouse.** Clicks, right clicks, wheel turns and drags by what
  they land on (a pane, a tab, a workspace, the menu), and how far it
  travels between clicks.

`:stats` shows it all as charts under the model's levels: the next
action by the hidden Markov model and by the chain, each with its
record, and where time goes. It is kept with the session. Every ten
seconds the actions since are published as `operator.events` (each
one's kind, what, how, mode and milliseconds) for imux store to keep,
and `imux call operator.read` answers the whole report, the model's
transition matrix and belief included, for agents.

### Speculation: your next action's work done early

Once the prediction has earned it (forty guesses judged, and your
action among its first three at least 45% of the time), imux does the
work of what you will likely do next while you pause (150 ms after an
action, never on a key's path), and throws it away when you do
something else. Today that is a shell: when you are likely to open a
terminal (`open`, `workspace new`), one starts in the background, and
the pane that opens takes it, its prompt already drawn, instead of
waiting for your shell's rc files. One at most; let go after a minute
unused, or when the session's environment changed since. When the
early shells keep going unused, none is started for ten minutes.

And `find` (`$mod+o f p`): it lists every pane's output, each line
once, and your shells' history, which it used to read whole each time
it opened. Each pane's lines are now kept while the pane has written
nothing and kept its size, and the history while its files are
unchanged: only what changed is read again (a second open in a quiet
session takes no time at all). When `find` is your likely next action,
what changed is read early: the history on a thread of its own, the
panes one a turn of the loop, so a key never waits for more than one.

And tests after a build: when a build ends well in a pane (`cargo build`
or `check`, `go build`) and that same build has been followed by its
tests at least half of the times it ran (three at least, the input
history's record), the tests are built in the background meanwhile, in
the pane's folder: `cargo test --no-run` with the build's own `-p`,
`--workspace`, `--features` and `--release`, or `go test -run ^$` of the
same packages. It only builds, at a low priority (`nice`), its output
nowhere, one a folder at once; the run you type next finds them built,
in the build tool's own cache. It needs the input history (`input-history
on`, the default).

`operator.read` says how it went (`speculation`: whether it is on and
trusted, how often a guess told was right, and the shells started,
used, wasted and the milliseconds saved; `find` opened, its average
milliseconds, made early, opened with nothing left to read, and the
lines taken as kept against read again; `tests_warmed` and `tests_built`,
the tests built early and how many of those builds went well), and `:stats` charts it.
`speculate off` in the config stops it. For a host, the hook is
`Components::speculate` (the likely actions, each with its chance) and
`Components::settle` (each tick, to let early work go).

## The bar, the command line and the menu

![The menu](img/menu.svg)

The bar at the top is lean and transparent (the terminal's own colour
shows through; `client.bar #rrggbb` paints it): `M` (the menu), the
workspaces, the clock (with the notices not seen before it, while there
are any), and the mode right of the clock by its first letter, in its
colour (`C` COMMAND, `I` INPUT, `V` VISUAL, `R` RESIZE; a config mode's
by its own first letter). Boxes and frames have rounded corners
(`lines`, below).

A pane can have a status line on its last row, as lualine draws
Neovim's; none is shown by default (`statusbars focused` shows the
focused pane's, `all` every pane's), on no colour of its own: the focused pane's shows the mode by its first
letter (`C`, `I`, `V`, `R`; `V › S` in the scrollback) and how far down
its history it is (`42%`); every other pane's row stays blank. Every pane
keeps the row, so the focus moving never resizes a program. More can be
shown: the git branch of the pane's directory with its changes (`+1 ~4
-2`: files added, changed, deleted), the directory, what the pane says of
itself, the keys likely next, the program, its host when it is another,
and where the cursor is (`42% 120:4`, its line counted from the
scrollback's first).

The status line is the command line too: `:` types over it, a message
shows on it, keys pending show on it, and Esc gives the status back. With
no status line (`statusbars off`) the command line is the screen's last
row, shown only while in use.

The config chooses what it shows (`default.config` has these commented
out):

```
statusline mode | percent # the default; all of them:
                          # mode git path status | keys program host position percent
statusbars off            # all, focused (the others' rows blank) or off
node_numbers off          # on: a node's place on its title, tab and corner
lines rounded             # panes', finders' and floats' lines: rounded (the
                          # default), box drawing with rounded corners; middle,
                          # box drawing with square ones; edge, on their cells'
                          # edge (a top line on its row's top, a bottom line on
                          # its bottom, a side line on its inner side, no corners)
focus_border lines        # box: the focused pane closed on all four sides
focus_lines heavy         # the focus's lines: heavy (thicker), thin or double
name_chip on              # off: no pane's name on its top line
mode_chip on              # off: no mode letter in a pane's top left corner
os nix                    # win, mac: the system you type on, for a client
                          # that cannot tell (over SSH; IMUX_OS says it);
                          # none written, the system imux runs on (WSL: win)
glyphs unicode            # basic: the symbols of Windows' console fonts;
                          # ascii; for a terminal that does not say its own
                          # (IMUX_GLYPHS); none written, os win's is basic
option_as_alt off         # on: on a Mac, Option's characters (˙) read as the
                          # Alt keys pressed, when that key is bound
```

### Each system's keys

`:set os nix|win|mac` (Tab lists them) says which system you type on;
none written, it is the system imux runs on (WSL counts as Windows).
Keys of a system's own go in an `os` block, read after the rest of the
config: for the same key, the block's binding wins over the others, and
setting another system takes them away again. A key bound while imux
runs (`imux call keys.bind`, a script's line) wins over a block's.
imux's own lines (`exec-service`, `service`, `set $scrollback`) work in
a block too, read when the config is.

```
os win {
    bindsym $mod+t open          # Alt+Enter is the terminal's fullscreen
    bindsym $mod+Shift+q kill
}
os mac {
    mode "command" {
        bindsym x kill
    }
}
```

The default config has one: `os win` binds `$mod+t` to open a pane. On
`mac`, with `option_as_alt on` (off by default), the characters Option
types (`˙` for Option+h, `¡` for Option+1, the US layout's) are read as
the Alt keys pressed, so `$mod` keys work in Terminal.app and iTerm2
without Option as Meta; only a key bound in the mode you are in, though:
a character whose key is not bound is typed, so `ß`, `ø`, `ç` or `•`
reach the program still. Off, every one is typed: set the terminal to
send Option as Meta instead. Option+e, i, n, u and the backtick type an
accent that waits for the next key: the letters they make (`Ó`, `Á`) are
typed, never keys, and the key then Space is read as Option and that key,
so Option+i then Space leaves INPUT (as does `$mod+Esc`). A client on Windows or macOS knows its system;
over SSH it takes the config's `os`, unless `IMUX_OS=mac` says it.

With `rounded` or `middle`, where the tiled panes' lines meet they are
joined (`├`, `┤`, `┬`, `┴`, `┼`); a program's own box drawing beside them
is left as it drew it.

A segment the config names that is none of these is a plugin's
(`imux::segment`, [scripting](scripting.md)).

`Shift+n` (VISUAL, the leader's `t N`, or `:numbers [on|off]`) shows the focused
terminal's line numbers in a gutter on its left, as Neovim's `number`
with `relativenumber`: the cursor's line by its number in the scrollback,
every other by how far it is from it, for a count in copy mode (`12k`).
`numbers on` in the config numbers every pane from the start.

Every finder looks and moves alike, as Telescope's do: the launcher
(`d`), help (`?`), the menu's search, and every
component's chooser (find, the input history, notes). The results sit in
one box and the prompt in another, titled by what is searched, with
`shown / all` at its right. The tabs are under them, and the row on is
previewed beside them when there is room. Ranked results run up from the
prompt, the best by it, so Up goes to the next. A list in its own order
(help's keys) runs down from a prompt on top. A click
on a row picks it (ticks it, in a chooser that picks several), a click
elsewhere in the finder does nothing, and one outside it is Esc. What you pick in a finder ranks higher there next
time (frecency, kept with the session): first with nothing typed (but
in a list in its own order, help's), and ahead of an equal
match. The preview shows the pane itself for a pane
(the launcher's open panes), and what a row is and runs
otherwise.

Every line typed in (the command line, each finder's query, the help
and menu searches, the explorer's filter, a label, the chat, copy mode's
search) edits as readline's does, with a cursor:

| key                              | does                                   |
|----------------------------------|----------------------------------------|
| Left, Right                      | a character back, on                   |
| `Ctrl+Left`, `Ctrl+Right`, `Alt+b`, `Alt+f` | a word back, on             |
| Home, End, `Ctrl+a`, `Ctrl+e`    | the start, the end                     |
| Backspace (`Ctrl+h`), Delete     | erase the character before, after      |
| `Ctrl+w`                         | erase back to the space before         |
| `Alt+Backspace`, `Alt+d`         | erase the word before, after           |
| `Ctrl+u`                         | erase back to the start                |
| `Ctrl+Up`, `Ctrl+Down`           | a finder's queries before (those beginning with what is typed), kept with the session |

Up and Down step through the lines typed before where there is no list
to move: a pane's command box, and copy mode's search (one history for
every pane, as vim's `/`). On the command line they do on an empty line
(and go on through the history once stepped to); with something typed
they step its completions, as Tab and Shift+Tab do. Its menu is as
narrow as Neovim's, from where the typing starts, what begins with what
is typed first: two columns, each name as typed (`term`, `chat`,
`search [regex]`) and what it does in a few words beside it (a command
of ctm's, its key; a setting, its value and choices; `noh` `= nohl`),
as wide as they need, nothing cut. Up and Down move a finder's
list, as `Ctrl+n`/`Ctrl+p` and
`Ctrl+j`/`Ctrl+k` do, PageUp and PageDown a page. In the explorer's
list, as in settings, `j`/`k`, `gg`/`G`, `Ctrl+d`/`Ctrl+u` (half a page)
and `Ctrl+f`/`Ctrl+b` move. Backspace on an empty line gives it up: the
command line, a pane's command box, the explorer's filter, copy mode's
search. Ctrl+c is Esc in every overlay (a finder, the menu, settings, the
command line, a pane's command box) and in copy mode's search. In the
menu Backspace goes back a level, as in the leader's panel; `q` closes
settings, as it does the explorer and copy mode. In the launcher, Left at the start of the query
and Right at its end turn the tab, as Tab does.

### A pane's own keys and commands

A kind of pane can have keys and commands of its own, in the config by
its component's name (`default.config` has this commented out):

```
pane "terminal" {
    bindsym ctrl+g pane send lazygit\n
    command gs pane send git status\n
}
```

Its keys come before COMMAND's while such a pane has the focus (a `$mod`
key works from any mode, a plain one in COMMAND); its commands run as
`:gs`, offered first among the command line's completions. A pane's own
command comes before ctm's of the same name (one named `q` runs, not the
quitting `q`), from the command line, the pane's box and a call alike. One pane can
have its own while it runs: `:bind ctrl+g pane send make\n`, `:unbind
ctrl+g`, `:define t pane send cargo test\n` (a script: `imux::command`
with the same lines). The KEYS menu lists them under "This pane's own".

`:` (COMMAND) types a command on the command line, as Neovim's
does: Tab and Shift+Tab step through the completions, Up and
Down recall the commands run before (those beginning with what is typed),
`Ctrl+c` or Esc cancels. Neovim's
names work: `:q` closes the pane (the session ends with the last), `:qa`
ends it all, `:sp` and `:vs` open a pane below and beside, `:bn` and `:bp`
go to the next and previous pane, `:tabnew`, `:tabn`, `:tabp`, `:tabc`
make, cycle and close workspaces, `:term` opens a terminal, `:h` help,
`:ls` the panes. `:!make test` (or `exec make test`) runs a line where
the focused pane runs: on its host over `ssh -t` when it is on another,
else in its directory, in a pane of its own. As in vim, all of a `:!`
line is the shell's, `;`s and all: `:!make; exit` runs `make; exit` in
that pane, never imux's `exit` after it. The leader's panel (Space in COMMAND)
slides up from the foot, the same on every pane.

The `M` at the bar's left end opens the menu, the one there is
(`Space s m`, `$mod+o s m`, or a right-click on a pane, which focuses it first):
PANE, the active pane's keys, modes and commands (split, float, send to
a workspace, its VIEW); WORKSPACES; MODES: every mode with the key that
enters it, COMMAND (Esc), INPUT (`i`), VISUAL (`v`, a terminal's
scrollback under it: `VISUAL › SCROLL`), RESIZE (`r`) and the config's
own modes; the one on is marked; KEYS, every key by mode; and
SESSION: Detach, Sessions, Services (`:services`: start and stop extensions here, their measurements beside them), and Kill session, which ends every program in it (as
`imux kill -t NAME` does from outside); and HELP. The item chosen says
on the bottom row what it runs (`:split v`) and its key, so the menu
teaches both. `/` searches the whole menu, as a command palette: `spl`
finds the splits wherever they are, by label, place, command or key;
Enter runs the one on, Esc goes back.

New to it? Until a first `$mod` key, the bottom row says the keys to
begin with, with `hints on` in the config (off by default), and `:tour` (HELP ›
Learn) walks through five steps a key at a time: open a terminal, split,
move the focus, go to a workspace, INPUT.

A click in a pane focuses it and puts it in INPUT, to type in at once
(in VISUAL, a click in its own pane moves the selection instead). The
mouse goes to a program that asked for it (vim, htop, less with
`--mouse`), the pane in INPUT all the same; hold Shift for imux's own
(focus, tabs). Otherwise the wheel
scrolls back, or sends arrows to a full-screen program. A copy (OSC 52)
reaches the clipboard of every terminal attached to the copier's view,
never a read-only watcher's. A pane closes when its program exits; the session ends with the last.

## Modes, timers and chained commands

![COMMAND mode and the command line](img/command.svg)

COMMAND, INPUT and VISUAL are built in; RESIZE is the default config's
own, and a config defines more. The default config shows the built-in
modes' keys commented out, as ctm has them (imux binds COMMAND's `p`,
`/` and `Shift+e`, which detaches, and VISUAL's `Enter` and `/` over
them): copy a line, not a whole block, into your config, inside its
`mode` block (`mode "command"`, `mode "input"`, `mode "visual"`), and
change it; `?` shows every key as bound. A mode stays as the focus moves, but INPUT, which ends: the
pane the focus comes to starts in COMMAND.

```
bindsym $mod+x mode "layout"
mode "layout" {
    bindsym c layout cards; mode "default"
    bindsym t layout tabbed; mode "default"
    bindsym b exec "make build; make test"; mode "default"
    bindsym Escape mode "default"
}
```

A mode can end by itself and colour the bar: `mode "launch" --timeout
3s --colour #e0a030 {` leaves for the default mode when no key comes for
three seconds, its chip amber meanwhile.

`:timer +10m ./script.sh` counts up to ten minutes, `:timer -10m
./script.sh` down from ten (`1h30m`, `90s`; a number alone is minutes).
It takes the whole screen in big digits, with how far along it is (and
the config's `text` under them, none by default), and
holds every key and click, `$mod`'s too, until it is done; then the line
runs where the focused pane runs (`:!`'s way). `$mod+Ctrl+u` stops it
early, its line not run (`unlock none` in the config takes that away);
so does `imux cmd timer cancel` from outside. Its defaults are the
config's `timer` block; the default config's runs nothing at the end
(`exec none`) and has no colour of its own. A block of your own, for
example:

```
timer {
    duration -25m           # what :timer alone runs (the default)
    exec "notify-send 'time is up'"   # none (the default): nothing run
    unlock $mod+Ctrl+u       # the one key that stops it early (the default); none: no key
    colour #e0a030          # its digits; the theme's when left out
    text "deep work"        # under them; "" (the default) for none
}
```

Commands chain with `;`, as in i3. A `;` in double quotes is the
command's own, and in them `\"` is a quote of the string's, as i3 reads
it: `exec "sh -c \"echo a; echo b\""` is one command. A `\` outside
quotes takes the character after it too (`exec find . -exec rm {} \;`
is one command). Single quotes keep no `;`, as in i3:
`exec sh -c 'a; b'` is cut after `a`; write `exec sh -c "a; b"`.
A command that takes text takes the rest of the line,
`;`s and all: `msg`, `me`, `status`, `uname`, `note`, `rename-session`
and ctm's `notify`, `/` and `bind` (`msg bob ok; q` sends all of it), so
one goes last in a chain (so does a `:!` line). `exec LINE` runs the line in a pane of its own, as i3's
opens a window. An extension binds keys in a mode of its own with
`keys.bind {keys, command, mode}`, the mode made when there is none.

## Config

A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix; `set $scrollback 5000` for
more than the 2000 lines a terminal keeps by default). The first time
imux starts with no file there, it writes one: every setting there is
at its default, commented out, with what each does (ctm's keys, modes,
bar and panes, imux's keys and own settings, the themes). Read as it
is, it changes nothing; uncomment a line and change it to change that
setting. A file there already, even an empty one, is never written
over. imux also writes to it when you `:set` a setting (below).
A session reads it again when it
changes, or on `:reload` (which runs the [Rune scripts](scripting.md)
again too; a changed file or `:set` reads the config alone, the scripts'
programs, timers and progress going on): everything in it applies at once, but
`$scrollback`, which terminals opened from then on keep, and workspace
names: a workspace renamed while the session runs keeps its name until
its own `workspace N NAME` line changes.

`:set NAME VALUE` changes a setting at once and keeps it in that file:
its own line at the top level (outside every `os`, `mode`, `bar`,
`timer` and `pane` block, indented or not) changed in place, or one
added at the end; the file's byte-order mark and CRLF line ends, if
it has them, are kept. A file over 4 MiB, or one that is no file (a
device, a FIFO), is refused and left alone. A line read after it that
sets the same name (in an `os` block, or a file included) is named:
`kept in …, but read over by FILE line N`. `:set NAME` says its value now and what it takes; `:set` alone
opens the command line on `set `, whose completions list every setting
with its value now (`set hints   off · on|off`), and once a name is
typed, each value it takes (`now` beside the one it has). The settings:
`theme`, `statusbars`, `lines`, `focus_wrapping`, `focus_border`, `name_chip`, `mode_chip`, `os`, `glyphs`, `option_as_alt`,
`compact`, `numbers`, `node_numbers`, `hints`, `operator`, `speculate`, `desktop-notices`,
`input-history`, `default_pane`, `iterm_editor`, `min_width`, `min_height`, `timeoutlen` and `editor`. A value the config would
refuse is refused, and nothing is written; so is one holding a newline
or another control character (a value is one line).

`include PATH` reads another file in its place, as i3's does: its lines
where the `include` line is, so a `$variable` set before it is known in
it and a later line still wins. A path is the including file's folder's
unless it starts with `/` or `~`; a `*` or `?` in its last part reads
every file that fits, in name order (`include conf.d/*.conf`), none
fitting said, nothing read. A file is read once, so files that include
each other end; an error in one names that file and its line. A session
reads its config again when the file itself changes or on `:reload`;
after changing only an included file, `:reload`. A config is at most
4 MiB, the files it includes counted in: a bigger one is an error, and
nothing of it read.

The first time imux starts it makes `themes/` beside the config, a file
a theme: `tron`, `amber`, `mono` and `light` (the built-in palettes, to
change) and `ocean`, `ember` and `forest`, each `theme BASE` and the
`client.<role>` colours over it. They are listed in the config
commented out (the config it writes holds the list; one of your own
has it added once at its end):

```
# include themes/tron
# include themes/ocean
...
```

Uncomment one; a `client.<role>` line after it changes any colour. The
folder is made once: a theme changed or taken away stays as you left it.

A `#` starts a comment at a line's start, or standing alone as a word
after one (`statusbars focused  # all, focused or off`), outside quotes:
a colour (`#00e5ff`) or a `#` in quotes (`exec sh -c 'echo # hi'`,
`A="x # y"`, `A='x # y'`) is the line's. Quotes are read as the shell
reads them: in `"`, `\"` does not end it (`"a \" # b"`); `'it''s # x'`
is two strings side by side; a `'` in a word (`don't`) is an
apostrophe. Double quotes and `\` are read here as a chain's `;` is
(above). Lines a call or a script binds (`keys.bind`,
`imux::config`) are read whole: their `#` is the command's.

A `set $name value` line makes a variable, put in where `$name` is
written after it. A line with its variables put in is at most 64 KiB
(`set $a $a$a` over and over stops there, an error); an error quotes at
most 200 characters of its line.

A `bindsym` can bind a sequence of keys, as Neovim maps them: the keys
are the words before the first that begins a command (`bindsym
bracketright e errors next` is `]` then `e`). A key that begins a
sequence and has its own binding too (`bindsym bracketright focus pane
next` beside the one above) waits
`timeoutlen` (400 ms) for the rest, and runs its own when another key
or none comes.

`map COMPONENT.MODE KEYS ACTION` binds a component's action, its keys
written as a sequence is (`map list.normal Ctrl+d Enter page-down`, or
characters run together: `map list.normal gg top`). `leader KEYS COMMAND`
binds a key under Space; a key is a plain one, or a letter with Shift
(`leader W …` or `leader Shift+w …`, the same key; a sign is written as
the character it is, `leader < …`). Esc and Backspace are the panel's
own, and so is Tab as a first key (it turns the panel's tabs). `nop` takes a key
away wherever it is bound, a default one too: `bindsym $mod+q nop`,
`leader q nop` (and a group of the leader left with no key with it).
