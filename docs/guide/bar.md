# The bar, the command line and the menu

The bar along the bottom, the `:` command line and the menu: where every command can be found and run.

![The menu](../img/menu.svg)

The bar at the top is lean and transparent (the terminal's own colour
shows through; `client.bar #rrggbb` paints it): `≡` (the menu), the
workspaces, the clock (with the notices not seen before it, while there
are any). Boxes and frames have square corners (`lines`, below).

The screen's last row is the command line and the status in one. At the
left is the prompt, `>`, where `:` types (a click there opens it too).
At the right end are the focused pane's program and position, then the
mode in its colour, written whole on a wide screen (`Command`,
`Input`, `Visual`, `Resize`) and by its first letter on a narrow one.
`pane` in `statusline` adds where the focused pane is in the tiling
(`1>1>3`: its workspace, then its place at each level down).
`statusbars screen` puts the status on a row of its own above the command
line, as Neovim's `laststatus=3`. With `statusbars off` the mode goes back to the bar, right of the clock,
by its first letter.

A pane can instead have a status line on its last row, as lualine draws
Neovim's (`statusbars focused` shows the focused pane's, `all` every
pane's), on no colour of its own: the focused pane's shows the mode by its first
letter (`C`, `I`, `V`, `R`; `V › S` in the scrollback) and how far down
its history it is (`42%`); every other pane's row stays blank. Every pane
keeps the row, so the focus moving never resizes a program. More can be
shown: the git branch of the pane's directory with its changes (`+1 ~4
-2`: files added, changed, deleted), the directory, what the pane says of
itself, the keys likely next, the program, its host when it is another,
and where the cursor is (`42% 120:4`, its line counted from the
scrollback's first).

What `:` types and what imux says go at the left of the row, the status
staying at the right. A pane's status line is the command line too: `:`
types over it, a message shows on it, keys pending show on it, and Esc
gives the status back. With no status line (`statusbars off`) the
command line is the screen's last row, shown only while in use.

The config chooses what it shows (`default.config` has these commented
out):

```
statusline | program position mode # the default; all of them:
                          # mode git path pane status | keys program host position percent
statusbars line           # line (on the command line's row), screen (one, on
                          # a row above it), all, focused (the others' rows
                          # blank) or off
node_numbers off          # on: a node's place on its title, tab and corner
lines middle              # panes', finders' and floats' lines: middle (the
                          # default), box drawing with square corners; rounded,
                          # box drawing with rounded ones; edge, on their cells'
                          # edge (a top line on its row's top, a bottom line on
                          # its bottom, a side line on its inner side, no corners)
focus_border box          # every pane closed on all four sides (the default);
                          # lines: only the lines between panes, two rows and
                          # two columns more for programs
focus_lines heavy         # the focus's lines: heavy (thicker), thin or double
name_chip on              # off: no pane's name on its top line
mode_chip off             # on: the mode's letter in each pane's top left corner
os nix                    # win, mac: the system you type on, for a client
                          # that cannot tell (over SSH; IMUX_OS says it);
                          # none written, the system imux runs on (WSL: win)
glyphs unicode            # basic: the symbols of Windows' console fonts;
                          # ascii; for a terminal that does not say its own
                          # (IMUX_GLYPHS); none written, os win's is basic
option_as_alt off         # on: on a Mac, Option's characters (˙) read as the
                          # Alt keys pressed, when that key is bound
```

## Each system's keys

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

`Ctrl+]` opens the leader panel from any pane, before any binding of
yours: to bind it, move that first (`app_key Ctrl+backslash`, or
`app_key none`).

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
(`imux::segment`, [scripting](../rune.md)).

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
search) edits as readline's does, with a cursor: its keys are in
[keys](../keys.md#lines-typed).

Up and Down step through the lines typed before where there is no list
to move: a pane's command box, and copy mode's search (one history for
every pane, as vim's `/`). On the command line they do on an empty line
(and go on through the history once stepped to); with something typed
they step its completions, as Tab and Shift+Tab do. Its menu is as
narrow as Neovim's, from where the typing starts, what begins with what
is typed first: two columns, each name as typed (`term`, `chat`,
`search [regex]`) and what it does in a few words beside it (a command
of i3tui's, its key; a setting, its value and choices; `noh` `= nohl`),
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
and Right at its end turn the tab, as Tab does. Every key of the
finders, the command line, the explorer and the menu is in
[keys](../keys.md#finders).

## A pane's own keys and commands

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
command comes before i3tui's of the same name (one named `q` runs, not the
quitting `q`), from the command line, the pane's box and a call alike. One pane can
have its own while it runs: `:bind ctrl+g pane send make\n`, `:unbind
ctrl+g`, `:define t pane send cargo test\n` (a script: `imux::command`
with the same lines). The KEYS menu lists them under "This pane's own".

`$mod+Space :` (`:` in COMMAND) types a command on the command line, as Neovim's
does: Tab and Shift+Tab step through the completions, Up and
Down recall the commands run before (those beginning with what is typed),
`Ctrl+c` or Esc cancels. Neovim's
names work: `:q` closes the pane (the session ends with the last), `:qa`
leaves the session running, `:sp` and `:vs` open a pane below and beside, `:bn` and `:bp`
go to the next and previous pane, `:tabnew`, `:tabn`, `:tabp`, `:tabc`
make, cycle and close workspaces, `:term` opens a terminal, `:h` help,
`:ls` the panes. `:!make test` (or `exec make test`) runs a line where
the focused pane runs: on its host over `ssh -t` when it is on another,
else in its directory, in a pane of its own. As in vim, all of a `:!`
line is the shell's, `;`s and all: `:!make; exit` runs `make; exit` in
that pane, never imux's `exit` after it. The leader's panel (`$mod+Space`; Space in COMMAND)
slides up from the foot, the same on every pane.

The `≡` at the bar's left end opens the menu, the one there is
(`$mod+Space s m`, or a right-click on a pane, which focuses it first):
PANE, the active pane's keys, modes and commands (split, float, send to
a workspace, its VIEW); WORKSPACES; MODES: every mode with the key that
enters it, COMMAND (Esc), INPUT (`i`, `$mod+i`), VISUAL (`v`, a terminal's
scrollback under it: `VISUAL › SCROLL`), RESIZE (`r`, `$mod+r`) and the config's
own modes; the one on is marked; KEYS, every key by mode; and
SESSION: Detach, Sessions, Services (`:services`: start and stop extensions here, their measurements beside them), and Kill session, which ends every program in it (as
`imux kill -t NAME` does from outside); and HELP. The item chosen says
on the bottom row what it runs (`:split v`) and its key, so the menu
teaches both. `/` searches the whole menu, as a command palette: `spl`
finds the splits wherever they are, by label, place, command or key;
Enter runs the one on, Esc goes back.

New to it? With `hints on` in the config (off by default), the bottom
row lists the first keys to learn, each until you have pressed it three
times, and `:tour` (HELP ›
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

**Next:** [Modes, timers and chained commands](modes.md), or back to [the guide](../usage.md).
