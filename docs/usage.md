---
title: Using imux
---

# Using imux

![Three terminals tiled](img/hero.svg)

## Sessions from the shell

```console
$ imux                          # attach to session 0, starting it if needed
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started detached, running htop
$ imux ls                       # the running sessions
$ imux attach -t work           # back to one (alias: a)
$ imux attach -r -t work        # watch it: q or Escape detaches
$ imux rename -t work dev       # rename one
$ imux kill -t work             # end one, every program in it
```

A shell script drives a session as tmux's commands do (`-t` names it:
by default the one it runs in, else 0; `-p` a pane, else the focused):

```console
$ imux send-keys -t dev 'make test' Enter   # keys by name (C-c, Up, F5) or text
$ imux capture -t dev -S 100                # what a pane shows, 100 lines back
$ imux open -t dev -c ~/src -- htop         # a terminal beside the focus: its number
$ imux panes -t dev [--json]                # the panes
$ imux cmd -t dev layout tabbed             # any line of the command line
$ imux reload -t dev                        # read the config again
$ imux popup -t dev -- lazygit              # a floating terminal, gone when it ends
$ imux pane -t dev -p 2 clear               # one of a terminal's commands
$ imux sub 'chat.*'                         # messages under a topic, as they come
$ imux pub chat.room hello                  # from any pane; stdin's lines without words
$ imux channel 'chat.*'                     # both ways, JSON lines: out what is published, in what to publish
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
shell; the other views' panes are a search away (`$mod+Shift+i`,
`$mod+Shift+f`), and bringing one in leaves it in the others too.

| on the command line | does |
|---|---|
| `:view follow NAME` | mirror another view live, read-only (`Escape` or `q` leaves); its people are asked first |
| `:view follow NAME type` | mirror it and type into it: pair work |
| `:view copy NAME` | arrange your own view as theirs |
| `:view leave` | back to your own view |
| `:hide` (`$mod+-`) | take the pane out of your view: it runs on, findable |

A pane shown in several views is sized by the view it was last focused
or typed in; the others draw it cropped or padded. A pane no view shows
keeps running and is closed after `set $unshown_ttl 24h` (`0`: never),
with a warning first. `imux views` lists the views, who is in each, who
follows whom.

## Sessions and layouts

A session is a server of its own (a socket in `$XDG_RUNTIME_DIR/imux/`,
or `$IMUX_DIR`): its programs run on while no terminal is attached.
Several terminals may attach at once; the session takes the smallest
one's size. Programs inside see `IMUX` (the socket) and `IMUX_SESSION`.

A session's layout is saved as it changes, in `$XDG_STATE_HOME/imux/`
(each terminal's program and directory). A session that was *stopped*
(a signal, the machine going down, a crash) keeps it: `imux ls` lists
it, and `imux new -s NAME` brings its panes back (`--fresh` forgets it).
A session that *ended* (`imux kill`, `:kill-session`, its last pane
closed) forgets it.

## Panes and keys

A pane is titled by its number; a name follows it once it is given one
(the menu's PANE › Rename, or `label NAME`: `2 · build logs`). Every key
goes to the focused terminal (TERM, the default mode) except a few
`$mod` keys, none of them i3's; none is a key a shell edits its line
with (Alt+b, Alt+f, Alt+d, Alt+. stay the shell's) or one a desktop
takes. `$mod+Space` (or `$mod+;`) enters **COMMAND mode**, which holds
every i3 key without `$mod`: `j k l ;` move the focus (i3's `$mod+j` is
`j`), `Shift` with them moves the pane, digits are workspaces, `Return`
opens a terminal. A TERM `$mod` key works there without `$mod` too.
Escape or `i` goes back to TERM. `$mod` is Alt unless the config says
otherwise (`set $mod Ctrl+a` makes it a prefix); the bar and help show
the key it is. Why each key is where it is, and what it would clash
with elsewhere: [docs/keys.md](keys.md).

| in TERM                | does                                        |
|------------------------|---------------------------------------------|
| `$mod+Space`, `$mod+;`  | COMMAND mode (below); Escape or `i` back    |
| `$mod+h`, `$mod+v`      | a new terminal beside (to the right), below  |
| `$mod+\`, `:Ex`         | the explorer: the files under the pane's directory as a tree (as snacks.nvim's); `j`/`k`, `l` opens, `h` closes, `-` goes up, `/` filters; Enter on a file offers its name, its path (from here, from home), its URI, typed into the terminal |
| `$mod+y`, `$mod+PageUp`  | SCROLL (copy) mode, below                   |
| `$mod+/`                | copy mode, searching up                     |
| `$mod+Shift+p`          | choose a paste buffer                       |
| `$mod+:`                | the command line                            |
| `$mod+?`                | help                                        |
| `$mod+g`                | the map                                     |
| `$mod+Shift+d`          | detach                                      |
| `$mod+Shift+s`          | the sessions: switch to one, or name a new one |
| `$mod+Shift+f`          | find: panes, every pane's output, shell history |
| `$mod+Shift+i`          | the panes and their status: go to one, or bring some here |
| `$mod+Shift+b`          | bring panes here, as stacked cards          |
| `$mod+-`                | hide the pane from this view                |
| `$mod+Shift+m`, `$mod+Shift+x`, `$mod+Shift+c` | the menu; lock; expand |

| in COMMAND             | does                                        |
|------------------------|---------------------------------------------|
| `Return`                | a new terminal beside the focused one, back to TERM |
| `j k l ;`, arrows       | focus left/down/up/right                    |
| `J K L`, Shift+arrows   | move the pane (right is Shift+Right: a terminal sends Shift+`;` as `:`); a floating one a step across the screen (or drag it by its top border) |
| `1`…`0`                 | workspace 1…10; with Shift, send the pane there |
| `1 2 3 4`               | down the tree to the node whose id is `1234`: workspace 1, its child 2, that one's 3, that one's 4 (each digit within a second of the last). A node's label, on a pane's title or at the right end of a container's top line, is its last step (`4`); the focus keys are the usual way, this one a jump |
| `a`, `A`                | focus parent, child                         |
| `h`, `b`, `\|` / `v`, `-` | the next pane opens to the right / below  |
| `f`, `z`                | fullscreen (zoom) and back                  |
| `w`, `W`, `s`, `e`      | tabbed; tabs at the left; stacked; toggle split (`layout tabbed top\|left\|bottom\|right` puts tabs on any side) |
| `x`                     | stacked cards: one open, the rest's titles above and below |
| `Shift+z`, `` ` ``      | a carousel: one pane open and live in the middle, the two before and after it as cards behind it, smaller and fainter the farther; `j`/`;` (or a click on a card) turn it |
| `c`, `C`                | collapse; expand                            |
| `Shift+Space`           | floating                                    |
| `Q`                     | close the pane                              |
| `E`, `D`                | detach (i3's exit: here the session runs on) |
| `r`, `m`, `t`           | RESIZE (`j k l ;`), MOVE (`j k l ;`, digits), TREE (`h`/`l` up to the parent and down to a child, `j`/`k` the next and previous sibling, `g`/`G` the first and last, a digit the child of that number) |
| `o`, `O`, `Ctrl+o`      | focus back, forward, back                   |
| `d`                     | the launcher                                |
| `u`                     | undo the last close                         |
| `n`, `,`                | rename the pane; its settings               |
| `p`                     | paste the last copy                         |
| `/`                     | find, as `$mod+Shift+f`                     |
| `Tab`, `Shift+Tab`      | focus predicted; workspace predicted        |
| `Space`, `:`, `?`       | the leader; the command line; help          |
| `Escape`, `i`           | back to TERM                                |

## Layouts

The lines show where the focus is: the focused pane's outline in the
accent, a focused container's (`a` in COMMAND climbs to it) round its
whole area in the scope's colour. Every container round the focus is
outlined too, in any mode, each a shade fainter the
farther out, so the tree shows in the lines' colours; where two
outlines meet they are one line, the inner one's colour.

A container is split (horizontal or vertical), tabbed, stacked, or a
**carousel**: the open pane in front, the two before and after it as
cards behind it, smaller the farther; a click on a card turns it
(`` ` `` in COMMAND mode).

![The carousel layout](img/carousel.svg)

## Scrollback, finding and the panes list

SCROLL mode, TERM's sub-mode, is copy mode, as vi's: `hjkl`, `w/b/e`, `0 ^ $`, `H/M/L`,
`Ctrl+u/d/b/f`, `gg/G` move a cursor back through the scrollback; `/` and
`?` search down and up (smart case), `n/N` go on; `v` (or Space) and `V`
select, `o` swaps the ends; `y` (or Return) copies the selection, `Y` the
line, to every attached terminal's clipboard and a new paste buffer; `p`
pastes the last; `E` opens the whole scrollback in `$EDITOR`; `q` or
Escape goes back. A session keeps 50 paste buffers (`:pane buffers`).

`$mod+Shift+i` lists every pane with its status: active (focused, shown,
or written to in the last 10 s) or inactive; running a command (the
terminal's foreground program, when it is not the shell) or idle; its
bell, copy mode, workspace, and how long since it wrote. Type to search
it (`inactive`, `running make`, a title); Enter goes to a pane, Tab ticks
several and Enter brings them to the focused pane as a deck of stacked
cards (`$mod+Shift+b` brings even one). `imux panes` prints the same.

`$mod+Shift+f` is a fuzzy finder over the session's panes, every line of
every terminal's output (scrollback and screen: what its programs wrote
to stdout and stderr alike, as a terminal gets both) and the shell's
history (`$HISTFILE`, zsh's, bash's, fish's), floating in the middle of
the screen as search.nvim does: the results above (the best at the
bottom, by the prompt, matched letters coloured), the prompt below them
with how many were found of how many, tabs below that (All, Panes,
Output, History: Tab and Shift+Tab), and beside them a preview of the
row (a line highlighted among the lines around it, a pane by its last
lines). Help (`$mod+?`) floats in the middle too. A pane picked takes the
focus; a line of output floats its pane in the middle of the screen, in
copy mode on that line, highlighted (Escape puts it back in the tiling); a
command from the history is typed into the focused terminal.

## The bar, the command line and the menu

![The menu](img/menu.svg)

The bar at the top holds `IMUX` (the workspace menu), the workspaces,
the mode the focused pane is in (`TERM`, `COMMAND › RESIZE`), and at its
right end the extensions' segments and the clock. The command line shows
over the screen's last row only while it is in use: typing a command, a
message, keys pending. There is no status line; an extension may draw
one later.

`:` (COMMAND mode) types a command on the command line, as Neovim's
does: Tab and Shift+Tab step through the completions, Up and
Down recall the commands run before (those beginning with what is typed),
`Ctrl+w` cuts a word, `Ctrl+u` the line, `Ctrl+c` or Esc cancels. Neovim's
names work: `:q` closes the pane (the session ends with the last), `:qa`
ends it all, `:sp` and `:vs` open a pane below and beside, `:bn` and `:bp`
go to the next and previous pane, `:tabnew`, `:tabn`, `:tabp`, `:tabc`
make, cycle and close workspaces, `:term` opens a terminal, `:h` help,
`:ls` the panes. `:!make test` (or `exec make test`) runs a line where
the focused pane runs: on its host over `ssh -t` when it is on another,
else in its directory, in a pane of its own. The leader's panel (Space, or `$mod+Space Space` in a terminal)
slides up from the foot, the same on every pane.

The `IMUX` at the bar's left end opens the menu, the one there is
(`$mod+Shift+m`, or a right-click on a pane, which focuses it first):
PANE, the active pane's keys, modes and commands (split, float, send to
a workspace, its VIEW); WORKSPACES; MODES: every mode with the key that enters it, the
active pane's own (TERM, SCROLL), COMMAND (`$mod+Space`), MOVE (`$mod+m`),
RESIZE (`$mod+r`), TREE (`$mod+t`) and the config's own modes (the
bar reads `COMMAND › RESIZE` in one); the one on is marked; and
SESSION: Detach, and Kill session, which ends every program in it (as
`imux kill -t NAME` does from outside); and HELP. The item chosen says
on the bottom row what it runs (`:split v`) and its key, so the menu
teaches both. `/` searches the whole menu, as a command palette: `spl`
finds the splits wherever they are, by label, place, command or key;
Enter runs the one on, Esc goes back.

New to it? Until a first `$mod` key, the bottom row says the keys to
begin with (`hints off` in the config silences it), and `:tour` (HELP ›
Learn) walks through five steps a key at a time: open a terminal, split,
move the focus, go to a workspace, COMMAND mode.

The mouse goes to a program that asked for it (vim, htop, less with
`--mouse`); hold Shift for imux's own (focus, tabs). Otherwise the wheel
scrolls back, or sends arrows to a full-screen program. A copy (OSC 52)
reaches every attached terminal's clipboard. A pane closes when its program exits; the session ends with the last.

## Modes, timers and chained commands

![COMMAND mode and the command line](img/command.svg)

A terminal pane is in TERM, the default mode (every key typed goes to
its program), or SCROLL, TERM's sub-mode (`$mod+y`): the terminal's history
scrolled with vi's keys and searched with `/` (down) and `?` (up). The
command modes are i3's, COMMAND's sub-modes: `r` is RESIZE (`j k l ;` resize, Escape leaves),
`m` MOVE, `t` TREE, and a config defines its own. Each pane has its own mode:
leave a pane in RESIZE for another and that one is in its own mode, the
first back in RESIZE when the focus returns. A mode's own keys that move
the focus (TREE's `h`/`l`) take the mode along.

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
so does `imux cmd timer cancel` from outside. Its defaults are the config's:

```
timer {
    duration -25m           # what :timer alone runs
    exec "notify-send 'time is up'"
    unlock $mod+Ctrl+u       # the one key that stops it early (the default); none: no key
    colour #e0a030          # its digits
    text "deep work"        # under them; "" (the default) for none
}
```

Commands chain with `;`, as in i3 (a `;` in double quotes is the
command's own). `exec LINE` runs the line in a pane of its own, as i3's
opens a window. An extension binds keys in a mode of its own with
`keys.bind {keys, command, mode}`, the mode made when there is none.

## Config

A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix; `set $scrollback 5000` for
more than the 2000 lines a terminal keeps by default). imux does not write
one: without it, the defaults apply. A session reads it again when it
changes, or on `:reload`.
