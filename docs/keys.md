# Keys

Every key imux binds by default, mode by mode and place by place: the
`$mod` layer, COMMAND, INPUT, the leader, the map, VISUAL and its
scrollback, RESIZE, and the keys of lines, finders, the menu and each
kind of pane. Why each key is where it is: [why the keys are as they
are](key-design.md).

## The keys you start with

imux starts with `keys simple`: there is no mode to learn first. What
you type goes to the program in the focused pane, and keeps going to
whichever pane you move to. Every action is a `$mod` key, and
`$mod+Space` opens a menu of them all, each with its key, so the menu
teaches the keys as you use it:

| Key | Does |
|---|---|
| `$mod+Space` | the menu: every action, with its key |
| `$mod+Return` | a new pane |
| `$mod+arrows` | to the pane that way |
| `$mod+Shift+arrows` | move the pane that way |
| `$mod+x` | close the pane (it asks: `y`, or `n`/Esc to keep it) |
| `$mod+z` | zoom: the pane over the whole screen, and back |
| `$mod+1` … `9` | a workspace |
| `$mod+Shift+1` … `9` | send the pane to a workspace |
| `$mod+Shift+f` | float the pane, or put it back where it was |

With `hints on` in the config, the command line's row lists these keys
(`Alt+Space menu · Alt+Return new pane · …`), each until you have
pressed it three times; imux remembers what you have learned. Like every
hint, it is off by default.

The shell's own Alt keys (`Alt+b`, `Alt+f`, `Alt+d`: back, forward and
delete a word) are left to it. RESIZE (`$mod+r`) and VISUAL end back in
typing. With `keys i3` in your config, imux is i3's instead: the four
modes below, COMMAND first, i3's keys without `$mod` in COMMAND and with
it everywhere. The rest of this page describes those.

## i3's keys

`$mod` is Alt unless the config says otherwise (`set $mod Ctrl+a` makes
it a prefix); the bar and help show the key it is. Keys are read in one
of four modes, the bar showing the one you are in by its first letter:

```
MODES
├── COMMAND (default)   Esc
├── INPUT               i
├── VISUAL              v
└── RESIZE              r     ($mod+r)

KEYS, in three layers
├── $mod                i3's keys, the same from every mode
├── COMMAND             i3's keys without $mod, and i v r : ? into the rest
└── the leader          Space in COMMAND, $mod+o from every mode: one tree
```

![Help: every key of the mode, a row for each thing it does](img/help.svg)

`imux keys` lists every mode's keys as bound, and `?` shows them in
imux. Help and a mode's panel give one row for each thing a key does,
its keys joined, an arrow first: `←|h  focus left`, `Alt+←|Alt+h  focus
left`. `imux keys --conflicts` lists the keys the config binds twice
and the `$mod` keys a shell, an editor or the desktop binds too. Any key
here can be bound again or taken away in the config (`bindsym KEY nop`,
[config](guide/config.md)).

## COMMAND

Where a pane starts, and where the focus coming to a pane puts it: every
i3 key without `$mod`, with vim's `h j k l` where i3 has `j k l ;`. A
terminal's program sees no key here; a key COMMAND leaves free goes to
the pane's own keymap (a terminal's `gt`), never typed.

| keys | does | familiar from |
|---|---|---|
| `i`, `v`, `r` | INPUT, VISUAL, RESIZE | Neovim |
| `h j k l`, arrows | focus left, down, up, right | vim, i3 |
| `H J K L`, Shift+arrows | move the pane; a floating one a step across the screen (or drag it by its mode's letter) | vim, i3 |
| `1`…`0` | workspace 1…10 (the one showing: it stays, as i3's default) | i3 |
| `Shift+1`…`0` | send the pane there (a floating one floats there; a locked one stays) | i3 |
| `b`, `s` | the next pane opens beside (to the right), below | i3's `h` |
| `w`, `S`, `e` | tabbed, stacked, toggle split (`layout tabbed top\|left\|bottom\|right` puts tabs on any side) | i3 |
| `f` | fullscreen (zoom, no border) and back | i3 |
| `Shift+Space` | floating | i3 |
| `a`, `A` | focus parent, child | i3 |
| `y`, `d` | yank the focused node (a pane; after `a`, its container with its panes); delete it, its panes running on | Neovim |
| `p`, `P` | put what was yanked or deleted after the focused node, before it, on any workspace (a yank: the same panes again, never copies) | Neovim |
| `x` | delete, as `d` | Neovim |
| `zc`, `zo`, `za` | fold the focused pane's split into tabs, unfold it, either | Neovim folds |
| `zM`, `zR` | fold every container of the workspace, unfold them all | Neovim folds |
| `gg`, `G`, `{`, `}` | the first sibling, the last, the one before, the one after | Neovim |
| `gt`, `gT`, `zS` | the next tab, the one before; the pane's status bar pinned shown or hidden | Neovim's tab pages |
| `Ctrl+o`, `Tab` | back and forward through the panes focused | Neovim's jump list |
| `o` | a new pane below | Neovim |
| `~` | turn the split's way (beside ↔ below) | Neovim |
| `Ctrl+w` then `h j k l`, `H J K L`, `s v n`, `c q`, `o`, `w W p`, `= + - > <` | vim's window keys: focus, move, split, new, close, only (fullscreen), next, previous, last, sizes | Neovim |
| `Return` | a new pane beside the focused one | i3 |
| `Q` | close the pane | i3 |
| `E` | detach (i3's exit: here the session runs on) | i3 |
| `u` | undo the last close | Neovim |
| `:` | the command line | Neovim |
| `/` | find a pane, as Telescope's find_files finds files | Neovim's search, Telescope |
| `?` | help | |
| `Space` | the leader and its panel | LazyVim |
| `]` | paste the last copy into the terminal | tmux |

Nothing else: imux's other keys are the leader's.

A focus key (`h j k l`, the arrows, with `$mod` or without) with no
pane that way lights that edge of the pane in the accent while the key
is held, and the focus stays (`focus_wrapping no`, the default). While a
pane is fullscreen, focus keys (`h j k l`, `Space n ]`) are refused.

## The $mod layer

i3's keys, the same from every mode. In INPUT these and INPUT's own are
imux's; any other `$mod` key is the program's (a shell's `Alt+f`).

| keys | does | familiar from |
|---|---|---|
| `$mod+Return` | a new pane | i3 |
| `$mod+h j k l`, `$mod+arrows` | focus left, down, up, right | vim, i3 |
| `$mod+Shift+h j k l`, `$mod+Shift+arrows` | move | vim, i3 |
| `$mod+1`…`0`, `$mod+Shift+1`…`0` | workspace; send the node there | i3 |
| `$mod+1 2 3 4` | down the tree to the node whose id is `1234`: workspace 1, its child 2, that one's 3, that one's 4 (each digit within a second of the last). A node's label, on a pane's title or at the right end of a container's top line, is its last step (`4`) | |
| `$mod+b`, `$mod+v` | the next pane opens beside, below (`split h`, `split v`; no pane opened) | i3's `$mod+h` |
| `$mod+f` | fullscreen | i3 |
| `$mod+s`, `$mod+w`, `$mod+e` | stacked, tabbed, toggle split | i3 |
| `$mod+Shift+Space`, `$mod+Space` | floating; focus between floating and tiled (Shift+Space told from Space where the terminal speaks kitty's keyboard protocol: kitty, foot, WezTerm, Ghostty, Alacritty, iTerm2) | i3 |
| `$mod+a` | focus parent | i3 |
| `$mod+m`, `$mod+n` | a terminal below, beside the focused pane (`split v; open terminal`, `split h; open terminal`) | |
| `$mod+c` | the focused pane's settings: label, context channel, line numbers, status bar | |
| `$mod+d` | the launcher | i3 (dmenu) |
| `$mod+Shift+q` | close | i3 |
| `$mod+Shift+c` | read the config again | i3 |
| `$mod+Shift+e` | detach (i3's exit; the session runs on) | i3 |
| `$mod+r` | RESIZE | i3 |
| `$mod+Esc` (or `$mod+i`) | back to COMMAND from INPUT; `$mod+i` into INPUT from the others | Esc out, as from every mode |
| `$mod+g` | the map | |
| `$mod+Shift+i` | the pane an iterm, or a terminal again ([the iterm](guide/iterm.md#the-iterm-a-box-below-the-output-above)) | |
| `$mod+o` | the leader, from every mode: one key, then back | |
| `$mod+Shift+Esc` | the next key to the program as typed, a `$mod` key too | vim's `Ctrl+v` |
| `$mod+PageUp` | the scrollback (VISUAL) | tmux copy mode |
| `$mod+Ctrl+u` | stop a running `:timer` early, its line not run (the `timer` block's `unlock`) | |

## INPUT

Every key goes to the pane's program, Escape included, but the `$mod`
layer's (above). Pasting is typing: it goes in in INPUT.

| keys | does |
|---|---|
| `$mod+Esc` | back to COMMAND |
| `Esc` `Esc` | the same, the two within 0.3 s: the program has the first. With `keys simple`, where INPUT is home, both are the program's |
| `$mod+i` | back to COMMAND, for a terminal that sends `$mod+Esc` as two Escapes (one within 1.5 s of INPUT ending by itself is taken as that leave, not as `i`) |
| `$mod+Shift+Esc`, `$mod+o v` | the next key to the program as typed, a `$mod` key too |
| `$mod+o` | the leader: one key run, then back in INPUT |
| any other key | the program's |

Moving the focus leaves INPUT too. `passthrough PROGRAM [KEYS]` in the
config gives a program `$mod` keys while it runs in INPUT
(`passthrough nvim`, every one; `passthrough vim $mod+h $mod+l`, those
only), the way out of INPUT kept imux's. The default config has
`passthrough nano`.

## The leader

`Space` in COMMAND, `$mod+o` from every mode: one tree, LazyVim's way. A
panel rises with the keys that can follow, a group marked `+`. Opened
from INPUT, the key run leaves INPUT as it was.

| keys | does |
|---|---|
| `Space`, `p`, `:`, `?` | the launcher; the commands; the command line; help |
| `Return` | a new pane, as `$mod+Return` (where the terminal takes Alt+Enter: Windows' console, Windows Terminal) |
| `g`, `v` | the map; the next key to the program as typed |
| `y`, `/` | the scrollback; a search in it, upward |
| `b` | an iterm's blocks, walked from the last |
| `f` find | `f` launch, `o` open, `c` commands, `i` what was typed, `n` the notes, `p` find (panes, every pane's output, shell history), `a` the panes and their status, `b` a paste buffer |
| `l` layout | `v`, `b` split below, beside; `e` toggle split; `s` stacked, `w` tabbed, `t` tabs at the left; `c` stacked cards (one open, the rest's titles above and below), `z` the carousel; `f`, `u` collapse, expand; `x` explode, implode |
| `n` navigate | `h`, `l` the pane next less, more used on this workspace (frecency); `j`, `k` down, up the session's ranking, switching workspace; `o`, `O` focus back, forward; `p`, `P` focus predicted, workspace predicted; `w`, `b` the next workspace, the one before; `]`, `[` the next pane, the one before |
| `e` errors | `n`, `p` the next pane with errors, the one before, on any workspace; `c` clear the focused pane's (and matches); `m`, `M` the next, previous pane with unseen matches of the watch (`:/ PATTERN`) |
| `s` session | `s` stats; `m` the menu; `w` the workspaces; `,` the focused node's settings; `S` the sessions (switch, or type a new name and Alt+Enter); `d` detach; `q` end the session |
| `t` tools | `l` label the pane; `x` lock the focused node; `N` line numbers; `n` a new note; `c` the chat; `e` the explorer; `-` hide the pane from this view; `b` bring panes here, as stacked cards; `i` a new iterm; `t` a new terminal |
| `m` mode | `i`, `v`, `r`: INPUT, VISUAL, RESIZE |
| `Backspace`; `Esc`, a key it lacks | back a level; out |

`leader KEYS COMMAND` in the config binds a key under it
([config](guide/config.md)).

## The map

`$mod+g` (or the leader's `g`): every workspace's tree in a panel, the
node on previewed above it. It has no search: every key is vim's.

| keys | does | familiar from |
|---|---|---|
| `j`, `k` (or Down, Up) | the next row, the one before | Neovim |
| `h`, `l` (or Left, Right) | the parent, the first child | Neovim |
| `gg`, `G`; `Ctrl+d`, `Ctrl+u` | the first row, the last; half a page | Neovim |
| `Shift+h j k l` | mark the nodes passed over (back over one takes the mark off) | Neovim's visual line |
| `y` | yank the marked nodes, or the one on (a container with its panes) | Neovim |
| `d`, `x` | delete them: out of the tree into the register, their panes running on | Neovim |
| `p`, `P` | put what the register holds after the node on, before it, on any workspace: yanked panes shown again (the same terminal, never a copy), deleted ones moved | Neovim |
| `$mod+h j k l` | move the node on, as on screen (and `$mod+Shift+…`, `$mod+Shift+1…0`) | Neovim's `Alt+j`/`Alt+k` |
| `u` | undo the last close | Neovim |
| `Return`; `Esc`, `q` | stay on the node; marks off, then back | |

How yanks, deletes and puts behave: [panes and keys](guide/panes.md).

## VISUAL

The tree's motions, Neovim's in text; a terminal's scrollback below it.

| keys | does | familiar from |
|---|---|---|
| `h`, `l` (or Left, Right) | the parent, the child | Neovim |
| `j`, `k` (or Down, Up) | the next sibling, the one before | Neovim |
| `g`, `G` | the first sibling, the last | Neovim's `gg`, `G` |
| `w`, `b` | the next pane, the one before, across the tree | Neovim's words |
| `1`…`9` | that child | |
| `u` | undo the last close | Neovim |
| `Shift+n` | line numbers in the pane, on and off | |
| `Ctrl+u`, `Ctrl+d`, `Ctrl+b`, `Ctrl+f`, PageUp, PageDown, `Ctrl+y`, `Ctrl+e` | scroll the terminal's history: into its scrollback | Neovim |
| `Return`, `/` | into the scrollback; searching it | tmux copy mode |
| `i` | INPUT | Neovim |
| `v`, `Esc` | back to COMMAND | Neovim |

## The scrollback

A terminal's copy mode, below VISUAL: `Return` in VISUAL, a scroll key,
the wheel, `$mod+PageUp`, `$mod+o y` or `$mod+o /` take a terminal there
from any mode, and back where it was from when it leaves. vi's motions
read it as Neovim reads a file, a count before one (`12k`).

| keys | does |
|---|---|
| `h j k l`, `w b e`, `0 ^ $`, `H M L` | move the cursor |
| `Ctrl+u`, `Ctrl+d`; `Ctrl+b`, `Ctrl+f`; `gg`, `G` | half a page up, down; a page up, down; the top, the foot |
| `/`, `?`; `n`, `N` | search down, up (a regular expression, smart case); the next match, the one before |
| `v` (or Space), `V` | select; select lines |
| `o` | swap the selection's ends |
| `y` (or Return), `Y` | copy the selection, the line: to the clipboard and a new paste buffer |
| `s` | keep the selection in the input history as a snippet, copied too (`:input` finds it) |
| `p` | paste the last copy |
| `E` | the whole scrollback in your editor (the config's `editor`, else `$VISUAL`, `$EDITOR`) |
| `q`, `Esc` | back up to VISUAL (or to the mode it was entered from) |

A drag selects, Shift+click takes the selection to where it is clicked,
a click moves the cursor. `:noh` takes a search's marks off. How it
works: [scrollback](guide/scrollback.md).

## RESIZE

The default config's own mode. Its keys show in a panel after
`timeoutlen`, and the panel stays up while RESIZE is on.

| keys | does |
|---|---|
| `h`, `←` | narrower |
| `l`, `→` | wider |
| `j`, `↓` | taller |
| `k`, `↑` | shorter |
| `=` | sizes even |
| `Esc`, `Return`, `r` | back to COMMAND |
| `i` | INPUT |

## Tabs and the carousel

In a tabbed container the letters do as the arrows do. Tabs along the
top or the bottom: `h`/`←`, `l`/`→` the tab before, the next; `k`/`↑`,
`j`/`↓` move the focus up, down. Tabs at the left or the right: `k`/`↑`,
`j`/`↓` the tab before, the next; `h`/`←`, `l`/`→` the focus left, right.
In COMMAND `gt` and `gT` go tab to tab from anywhere. In a carousel
(`Space l z`), `h`/`l` (or a click on a card) turn it.

## Lines typed

Every line typed in (the command line, each finder's query, the help
and menu searches, the explorer's filter, a label, the chat, copy mode's
search, an iterm's box) edits as readline's does, with a cursor:

| key | does |
|---|---|
| Left, Right | a character back, on |
| `Ctrl+Left`, `Ctrl+Right`, `Alt+b`, `Alt+f` | a word back, on |
| Home, End, `Ctrl+a`, `Ctrl+e` | the start, the end |
| Backspace (`Ctrl+h`), Delete | erase the character before, after |
| `Ctrl+w` | erase back to the space before |
| `Alt+Backspace`, `Alt+d` | erase the word before, after |
| `Ctrl+u` | erase back to the start |
| `Ctrl+Up`, `Ctrl+Down` | a finder's queries before (those beginning with what is typed), kept with the session |
| Backspace on an empty line | give it up: the command line, a pane's command box, the explorer's filter, copy mode's search |
| `Ctrl+c` | Esc, in every overlay (a finder, the menu, settings, the command line, a pane's command box) and in copy mode's search |

## The command line

`:` in COMMAND (the leader's `:` from every mode).

| keys | does |
|---|---|
| `Tab`, `Shift+Tab` | step through the completions |
| Up, Down | on an empty line, the commands run before (and on through them once stepped to); with something typed, the completions |
| Return | run it |
| `Esc`, `Ctrl+c` | cancel |

Up and Down step through the lines typed before in a pane's command box
and copy mode's search too (one history for every pane, as vim's `/`).
Neovim's names (`:q`, `:sp`, `:vs`, `:bn`, …): [the bar, the command
line and the menu](guide/bar.md#a-panes-own-keys-and-commands).

## Finders

The launcher (`$mod+d`), help (`?`), the menu's search, the pane search
(`/`), the leader's `f` finders, `:input`, `:notes` and every
component's chooser.

| keys | does |
|---|---|
| Up, Down, `Ctrl+n`, `Ctrl+p`, `Ctrl+j`, `Ctrl+k` | move the list |
| PageUp, PageDown | a page |
| `Tab`, `Shift+Tab` | the tabs (find's All, Panes, Output, History; the input history's All, Commands, Lines, Pastes, Snippets) |
| Left at the query's start, Right at its end | the launcher's tab, as Tab |
| `Tab` | in the panes list (`$mod+o f a`): tick several, Enter brings them here |
| Return | pick the row (a pane: go there; a line of input history: paste it and INPUT) |
| `Alt+Enter` | in `:notes`, a new note titled as typed; in the sessions chooser, a new session so named |
| `Esc`, `Ctrl+c`, a click outside | out |
| a click on a row | pick it (tick it, in a chooser that picks several) |

What a typed query matches: [scrollback, finding and the panes
list](guide/scrollback.md).

## The explorer

`Space t e` or `:Ex`: the files under the pane's directory as a tree.

| keys | does |
|---|---|
| `j`, `k`, `gg`, `G`, `Ctrl+d`, `Ctrl+u`, `Ctrl+f`, `Ctrl+b` | move: a row, the first, the last, half a page, a page |
| `l`, `h` | open, close |
| `-` | up a folder |
| `/` | filter |
| Return (on a file) | offers its name, its path (from here, from home), its URI, typed into the terminal |
| `q` | close |

Settings (`$mod+c`, `Space s ,`) move with the same keys, and `q`
closes them.

## The menu

`≡` at the bar's left end, `Space s m`, `$mod+o s m`, or a right-click
on a pane.

| keys | does |
|---|---|
| an item's letter | jump to it |
| Return | run the item on |
| `/` | search every item, as a command palette (Esc back to the menu) |
| Backspace | back a level |
| `Esc`, `Ctrl+c` | out |

## The iterm

The box's keys are readline's ([Lines typed](#lines-typed)), and these:

| keys | does |
|---|---|
| Return | run the line; a line not finished (a `\` at its end, a quote or bracket open) adds a line |
| `Shift+Enter`, `Ctrl+j` | add a line |
| Up, Down | the box's lines, then the commands run before, beginning with what is typed |
| `Ctrl+r` | the input-history finder |
| `Tab`, `Shift+Tab` | complete the word under the cursor, then step through the choices |
| `:` on an empty box | imux's command line; `::` puts a `:` in the box |
| `Ctrl+c` | drop what is typed (on an empty box, to the shell) |
| `Ctrl+d` on an empty box | end the shell |
| `Ctrl+l` | clear the output |
| PageUp, PageDown, the wheel | read the output back |
| `Ctrl+Up` (or `Space b`) | walk the blocks from the last |

Walking the blocks: `j`, `k` (`]`, `[`) move, Return folds, `y` copies
the block's output, `Y` its command, `r` runs it again, `o` opens its
output in a pager pane, `Esc` back to the box. While a command runs,
`Ctrl+c`, `Ctrl+d`, `Ctrl+z` and `Ctrl+\` go to it as a terminal sends
them. With `iterm_editor shell` every key is the shell's, and imux's
command line is `$mod+Esc` then `:`. How it works: [the
iterm](guide/iterm.md).

## A kind of pane's own keys

Some panes read keys of their own, in INPUT, or in COMMAND where
COMMAND leaves the key free:

- **A table:** [the table pane's keys](table.md#keys).
- **Candles and the ladder:** [candles](charts.md#candles),
  [ladder](charts.md#ladder).
- **The chat:** Return says the line, PageUp and PageDown scroll back
  ([chat](guide/notes-and-chat.md#chat)).
- **A read-only attach** (`imux attach -r`) and **a view followed**
  (`:view follow NAME`): `q` or `Esc` leaves.

A config gives a kind of pane keys and commands of its own in a `pane`
block, and `:bind` gives one pane its own while it runs: [a pane's own
keys and commands](guide/bar.md#a-panes-own-keys-and-commands).

## Each system's keys

On Windows (`os win`), the default config binds `$mod+t` to open a
pane, as Alt+Enter is the terminal's fullscreen; the leader's `Return`
does too. On a Mac, `option_as_alt on` reads Option's characters as the
bound Alt keys. An `os` block's keys win over the rest for that system:
[each system's keys](guide/bar.md#each-systems-keys), and the setup on
each desktop and terminal in [Systems and
terminals](platforms.md#keys-and-your-desktop).

## Presets

- **`keys simple`** (the default) and **`keys i3`**: above.

- **Prefix (`set $mod Ctrl+b`, `Ctrl+a`, `Ctrl+Space`):** the prefix makes
  the next key a `$mod` key, as tmux does: from INPUT, `Ctrl+b j` is
  COMMAND's `j`.
  For Emacs, Helix, zellij and Alt-on-the-desktop users.
- **`keys tmux`:** `keys i3`, COMMAND first, and COMMAND takes tmux's
  letters in place of i3's where they differ: `%` and `"` split, `c` new pane, `x` close, `z` zoom, `[` copy
  mode, `]` paste, `d` detach, `s` sessions, `,` rename, `n`/`p` next and
  previous workspace, `o` next pane, `;` last pane, `{`/`}` swap.

**Next:** [why the keys are as they are](key-design.md), [config](guide/config.md), or back to [the guide](usage.md).
