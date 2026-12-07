# Keys: conflicts and a pattern

Status: built as below; the owner chose every recommendation (the
decisions are at the end). The one menu is built: `M` on the bar, the
active pane's items first, a right-click on a pane, the command line's
row saying what the item chosen runs and its key, `/` to search it, a
tour, and a hint at start. It audits imux's default keys against the
tools that sit around and inside it (the desktop, the terminal emulator,
shells, Neovim, tmux, i3 and the like) and proposes one pattern: familiar
from those tools, modal and motion-driven like Neovim, and conflict-free
where it matters. It also proposes one menu in place of each pane's.

## Who gets a key first

A key passes through four layers. The first to bind it wins, and imux
never sees what an outer layer took.

```
desktop / window manager  →  terminal emulator  →  imux  →  the program in the pane
(GNOME, KDE, i3, Windows)    (GNOME Terminal,       ($mod      (shell, Neovim, tmux,
                              WezTerm, Windows       chords,    htop, lazygit, fzf…)
                              Terminal, iTerm2…)     modes)
```

So imux must avoid two kinds of keys:

- **Keys an outer layer takes:** imux can't use them, whatever it binds.
- **Keys the programs inside need:** imux takes them away from the program.

## The conflicts today

`$mod` is Alt. A terminal sends Alt+x as Meta-x (ESC x). Shells use Meta
for word editing, and some editors and tools use it everywhere.

**Taken by an outer layer (imux never receives them):**

| imux key | imux does | taken by |
|---|---|---|
| `$mod+Space` | focus between floating and tiled (i3's) | the window menu on GNOME and Windows |
| `$mod+1`…`$mod+9` | workspaces | GNOME Terminal and Konsole: switch tabs |
| `$mod+Return` | a new pane | WezTerm, Windows Terminal: fullscreen |
| `$mod+arrows` | focus | Windows Terminal: focus among its own panes |
| everything on `$mod` | | i3 or sway with `$mod` set to Alt |
| everything on `$mod` | | macOS, unless the terminal sends Option as Meta |

**Taken from the programs inside:**

| imux key | readline (bash), zsh | fish | others | how bad |
|---|---|---|---|---|
| `$mod+f` fullscreen | forward a word | forward a word | | high |
| `$mod+d` launcher | delete a word | delete a word | | high |
| `$mod+Left/Right` | word left/right (and macOS's Option+arrow habit) | word / prev, next dir | | high |
| `$mod+e` layout | | edit the line in `$EDITOR` | | medium |
| `$mod+s` stacked | | prepend sudo | | medium |
| `$mod+n` NAV | history search (zsh) | | | medium |
| `$mod+Return` | | insert a newline | | medium |
| `$mod+j`, `$mod+k` focus left, down | | | LazyVim: move a line | medium, accepted |
| `$mod+h` split, `$mod+l` focus up | run-help, downcase | man page, list dir | | low, accepted |
| `$mod+r`, `$mod+w`, `$mod+a`, `$mod+g` | revert line, copy region, accept-and-hold, glob | | | low |
| `$mod+0`…`$mod+9` | numeric argument | | | low |

Since the `$mod` layer holds i3's keys alone, the rest are the
program's again in INPUT: `Alt+b`, `Alt+c`, `Alt+u`, `Alt+t`, `Alt+y`,
`Alt+x`, `Alt+p`, `Alt+/`, `Alt+-`, `Alt+Tab`. `imux keys --conflicts`
lists those still taken, by your config; `passthrough` gives a program
the rest.

**Tools that live on Alt** are unusable under any Alt `$mod`: Emacs in a
terminal, Helix, Kakoune, Midnight Commander, and zellij (its own Alt+n,
Alt+hjkl, Alt+f, Alt+[ ]). Their users need `$mod` on a prefix.

**Free of conflict:** plain Ctrl keys (imux binds only the timer's
`$mod+Ctrl+u`; GNOME, Ubuntu, Xfce and KDE lock the screen on
Ctrl+Alt+l),
which leaves readline's Ctrl keys, Neovim's Ctrl+w, Ctrl+o/i and the
like, and a nested tmux's Ctrl+b alone. Escape in INPUT goes to the
program, as Neovim needs. Shifted Alt keys (`$mod+Shift+…`) are almost
unused by the programs inside.

## The pattern

Four modes, the bar's chip naming the one you are in:

```
MODES
├── COMMAND (default)   Esc
├── INPUT               i
├── VISUAL              v
└── RESIZE              r     ($mod+r)
    and the default config's own, to keep $mod's keys few:
    OPEN                $mod+o, one key and back
    NAV                 $mod+n
```

1. **COMMAND, the default, is imux's.** Every i3 key, without `$mod`:
   focus, move, workspaces, splits, layouts, fullscreen, floating, kill.
   A pane starts in it, and so does a pane the focus comes to. A
   terminal's program sees no key here, so no key of imux's is ever
   taken from a shell; a key COMMAND leaves free goes to the pane's own
   keymap (a terminal's `gt`), never typed.
2. **INPUT is the program's.** `i` hands every key but the `$mod`
   layer's to the pane, Esc included (Neovim needs it). `$mod+Esc` goes
   back to COMMAND, and so does moving the focus. `$mod+i` does too:
   many terminals send `$mod+Esc` as two Escapes, which read as one
   plain Esc, the program's, and `$mod+i` reaches imux in every
   terminal. Pasting is typing: it goes in in INPUT.
3. **The `$mod` layer is i3's keys, and only those.** `$mod+j` focuses
   left, `$mod+1` goes to workspace 1, `$mod+h` splits, from INPUT,
   VISUAL or RESIZE alike, as in i3. Any other `$mod` key is the
   program's in INPUT (readline's `Alt+b` and `Alt+f` move by words).
   imux's own keys are COMMAND's plain keys, or a mode's: OPEN
   (`$mod+o`, one key and back where you were), NAV (`$mod+n`); a
   mode of the config's own shows its keys after a pause.
   `imux keys --conflicts` lists the `$mod` keys a shell or an editor
   binds too.
4. **VISUAL moves on the tree as Neovim moves in text.** Its motions go
   along the nodes; below it, a pane's reading mode (a terminal's
   scrollback). Nodes are copied, taken out and put in the map
   (`$mod+g`), with the same letters.
5. **Familiar first.** Layout keys are i3's, motions and modes Neovim's,
   sessions and copy mode tmux's, the leader and its panel LazyVim's. A
   preset gives tmux's own letters (below).

COMMAND, INPUT and VISUAL are built in; RESIZE is the default config's
own. The default config shows the built-in modes' keys commented out, to
copy into a config and change (a line read later wins for its key): ctm's,
which imux binds a few over (COMMAND's `p`, `/` and `Shift+e`, which
detaches; VISUAL's `Enter` and `/`), so copy a line rather than a whole
block; `?` shows every key as bound.

### COMMAND: i3's keys, without `$mod`

| keys | does | familiar from |
|---|---|---|
| `i`, `v`, `r` | INPUT, VISUAL, RESIZE | Neovim |
| `j k l ;`, arrows | focus left, down, up, right | i3 |
| `J K L`, Shift+arrows | move the pane (right is Shift+Right: a terminal sends Shift+`;` as `:`) | i3 |
| `1`…`0`, `Shift+1`…`0` | workspace; send the pane there | i3 |
| `Tab`, `Shift+Tab` | focus predicted, workspace predicted (no desktop takes them here) | |
| `o`, `O`, `Ctrl+o` | focus back, forward, back | Neovim's jump list |
| `]`, `[` | focus the next, previous pane | |
| `]e`, `[e` | the next, previous pane with errors, on any workspace | nvim's diagnostics |
| `Shift+c` | clear the focused pane's errors and matches | |
| `]m`, `[m` | the next, previous pane with unseen matches of the watch (`:/ PATTERN`) | |
| `h`, `s` | split: beside, below | i3's `h` |
| `b`, `\|`, `-` | split: beside, beside, below (as they look) | common tmux configs |
| `w`, `S`, `e`, `W` | tabbed, stacked, toggle split, tabs left | i3 |
| `x`, `Z` and `` ` `` | stacked cards; the carousel: the open pane live, its neighbours as cards behind it | |
| `f` | fullscreen | i3 |
| `Shift+Space` | floating | i3 |
| `c`, `z` | collapse, expand | |
| `Shift+x` | lock the focused node | |
| `\\` | the explorer | |
| `Shift+m` | the menu | |
| `a`, `A` | focus parent, child | i3 |
| `d` | the launcher | i3 (dmenu) |
| `Return` | a new pane | i3 |
| `Q` | close the pane | i3 |
| `E` | detach (i3's exit; the session runs on) | i3 |
| `u` | undo the last close | Neovim |
| `n` | rename the pane | |
| `Shift+n` | line numbers in the pane, on and off | Neovim's `:set number` |
| `:` | the command line | Neovim |
| `/` | find a pane (Telescope's find_files over panes) | Neovim's search, Telescope |
| `?` | help | |
| `Space` | the leader and its panel | LazyVim |
| `p` | paste the last copy into the terminal | Neovim, tmux `]` |
| `,` | settings of the focused node | |

And the `$mod` layer, i3's keys, the same from every mode. In INPUT
these and INPUT's own are imux's; any other `$mod` key is the
program's.

| keys | does | familiar from |
|---|---|---|
| `$mod+Return` | a new pane | i3 |
| `$mod+j k l ;`, `$mod+arrows` | focus left, down, up, right | i3 |
| `$mod+Shift+j k l`, `$mod+:`, `$mod+Shift+arrows` | move (`$mod+:` is i3's `$mod+Shift+;` as a terminal sends it) | i3 |
| `$mod+1`…`0`, `$mod+Shift+1`…`0` | workspace; send the node there | i3 |
| `$mod+h`, `$mod+v` | the next pane opens beside, below (`split h`, `split v`) | i3 |
| `$mod+f` | fullscreen | i3 |
| `$mod+s`, `$mod+w`, `$mod+e` | stacked, tabbed, toggle split | i3 |
| `$mod+Shift+Space`, `$mod+Space` | floating; focus between floating and tiled | i3 |
| `$mod+a` | focus parent | i3 |
| `$mod+d` | the launcher | i3 (dmenu) |
| `$mod+Shift+q` | close | i3 |
| `$mod+Shift+c` | read the config again | i3 |
| `$mod+Shift+e` | detach (i3's exit; the session runs on) | i3 |
| `$mod+r` | RESIZE | i3 |
| `$mod+Esc` (or `$mod+i`) | back to COMMAND from INPUT; `$mod+i` into INPUT from the others | Esc out, as from every mode |
| `$mod+g` | the map | |
| `$mod+o` | OPEN, for one key | |
| `$mod+n` | NAV | |
| `$mod+Shift+Esc` | the next key to the program as typed, a `$mod` key too | vim's `Ctrl+v` |
| `$mod+PageUp` | the scrollback (VISUAL) | tmux copy mode |

### OPEN (`$mod+o`): one key, then back

Entered from INPUT, it goes back to INPUT after its key: a finder or
the command line without leaving the program for long. Escape, or a key
it lacks, only goes back. Its keys show after a pause.

| keys | does |
|---|---|
| `o`, `d` (`Space`), `c` | open a pane, the launcher, the commands |
| `:` | the command line |
| `g`, `e`, `m`, `w` | the map, the explorer, the menu, the workspaces |
| `s`, `?` | stats, help |
| `v` | the next key to the program as typed |
| `y`, `/` | the scrollback, a search in it |
| `f`, `i`, `b` | find; the panes; bring panes |
| `Shift+s`, `p` | the sessions; a paste buffer |
| `h`, `n`, `t` | what was typed, the notes, the chat |
| `-` | hide the pane from this view |
| `Shift+d` | detach |

### NAV (`$mod+n`): going about, until Escape

| keys | does | familiar from |
|---|---|---|
| `h`, `l` | the pane next less, more used on this workspace | zoxide's frecency |
| `j`, `k` | down, up the session's ranking by use | |
| `o`, `O` | focus back, forward | Neovim's jump list |
| `Tab`, `Shift+Tab` | focus predicted, workspace predicted | |
| `w`, `b` | the next, previous workspace | |
| `]`, `[`, `]e`, `[e`, `]m`, `[m` | panes in turn; with errors; with matches | |
| `i`, `Esc`, `Return`, `n` | INPUT; back to COMMAND | |

### A program that wants `$mod`

`passthrough nvim` gives nvim every `$mod` key while it runs in INPUT
in the focused terminal (`passthrough vim $mod+h $mod+l`: those only);
the way out of INPUT stays imux's. For one key, `$mod+Shift+Esc` (or
`$mod+o v`) sends the next key as typed.

### The map (`$mod+g`): nodes copied, moved and put

The map lists every workspace's tree in a panel that slides up from the
command line, as the leader's does, the node on previewed above it. It
has no search: every key is vim's. The node on is the focused node on
screen; Enter stays there, Esc puts the focus back.

| keys | does | familiar from |
|---|---|---|
| `j`, `k` (or Down, Up) | the next row, the one before | Neovim |
| `h`, `l` (or Left, Right) | the parent, the first child | Neovim |
| `gg`, `G`; `Ctrl+d`, `Ctrl+u` | the first row, the last; half a page | Neovim |
| `Shift+h j k l` | mark the nodes passed over (back over one takes the mark off) | Neovim's visual line |
| `y` | yank the marked nodes, or the one on (a container with its panes) | Neovim |
| `d`, `x` | delete them: out of the tree into the register, their panes running on | Neovim |
| `p`, `P` | put what the register holds after the node on, before it, on any workspace | Neovim |
| `$mod+h j k l` | move the node on, as on screen (and `$mod+Shift+…`, `$mod+Shift+1…0`) | Neovim's `Alt+j`/`Alt+k` |
| `u` | undo the last close | Neovim |
| `Return`; `Esc`, `q` | stay on the node; marks off, then back | |

Nodes are copied, deleted and put here, and only here. A yank keeps how
to make each pane again: each put opens new ones, in the same shape,
with the same programs and folders. A delete takes the panes themselves:
the first put moves them there (`d`, `G` to a node of workspace 3, `p`),
and leaves them yanked for the next. Panes deleted and never put run on,
hidden, as `$mod+o -` hides them.

### VISUAL: the tree, and the scrollback below it

| keys | does | familiar from |
|---|---|---|
| `h`, `l` (or Left, Right) | the parent, the child | Neovim |
| `j`, `k` (or Down, Up) | the next sibling, the one before | Neovim |
| `g`, `G` | the first sibling, the last | Neovim's `gg`, `G` |
| `w`, `b` | the next pane, the one before, across the tree | Neovim's words |
| `1`…`9` | that child | |
| `u` | undo the last close | Neovim |
| `Shift+n` | line numbers in the pane, on and off | |
| `Ctrl+u`, `Ctrl+d`, `Ctrl+b`, `Ctrl+f`, PageUp, PageDown, `Ctrl+y`, `Ctrl+e` | scroll the pane's history: into the scrollback | Neovim |
| `Return`, `/` | into the scrollback; searching it | tmux copy mode |
| `i` | INPUT | Neovim |
| `v`, `Esc` | back to COMMAND | Neovim |

In the scrollback, vi's motions read it as Neovim reads a file (`j k`,
`w b e`, `gg G`, `/ ? n N`), `v`/`V` select, `y` copies, `s` keeps the
selection in the input history as a snippet (`:input` finds it), `p`
pastes the last copy; `q` or Esc go back up to VISUAL. The wheel,
`$mod+PageUp`, `$mod+o y` or `$mod+o /` take a terminal there from any
mode, and back where it was from when it leaves.

RESIZE: `j k l ;`, the arrows and `=`; Esc, Enter or `r` back to
COMMAND, `i` to INPUT.

### The leader: Space in COMMAND

Groups by mnemonic, as LazyVim's, each named in the panel that rises:
`f` find (launch, open, commands, input history, notes, the finder), `l`
layout (splits, layouts, save, saved layouts), `m` modes, `?` help.
Alone: `Space Space` launches, `n` a new note, `c` the chat, `g` the
map, `:` the command line, `s` stats, `W` the workspace menu, `M` the
menu, `q` ends the session.

### Presets

- **Prefix (`set $mod Ctrl+b`, `Ctrl+a`, `Ctrl+Space`):** the prefix makes
  the next key a `$mod` key, as tmux does: from INPUT, `Ctrl+b j` is
  COMMAND's `j`.
  For Emacs, Helix, zellij and Alt-on-the-desktop users.
- **`keys tmux`:** COMMAND takes tmux's letters in place of i3's where they
  differ: `%` and `"` split, `c` new pane, `x` close, `z` zoom, `[` copy
  mode, `]` paste, `d` detach, `s` sessions, `,` rename, `n`/`p` next and
  previous workspace, `o` next pane, `;` last pane, `{`/`}` swap.
- **Setup notes, in [Systems and terminals](platforms.md#keys-and-your-desktop):** an i3 or sway desktop should keep its
  `$mod` on Super. GNOME users should free Alt+Space (the leader) or use a prefix preset.
  GNOME Terminal and Konsole users should switch off Alt+digit for tabs.
  macOS users should have the terminal send Option as Meta (iTerm2: Esc+;
  Terminal: Use Option as Meta; kitty: `macos_option_as_alt`; Ghostty:
  `macos-option-as-alt`; Alacritty: `option_as_alt`). Windows Terminal
  users should unbind Alt+Enter and Alt+arrows.

### Later: seamless Neovim splits

`$mod+j k l ;` (the focus keys) could pass to Neovim when its window has a neighbour that way
and leave Neovim at its edge, as vim-tmux-navigator does for tmux.
`passthrough nvim $mod+j $mod+k $mod+l $mod+semicolon` gives Neovim
those keys today, always; at its edge is still to come.

## One menu, made to teach

Each pane had its own `MENU`, and the bar a second for the
workspaces. Built: **one menu**, `M` on the bar, opened by a click,
`Shift+m` or `Space M` in COMMAND, or `$mod+o m`. It always applies to the active pane;
a right-click on a pane focuses it and opens the same menu. The
mark on each pane's title goes, which gives the title its room back.

It is made to help someone who knows none of the keys:

- **Every item shows its key, and the item on says its command** on
  the command line's row: `:split v   key: $mod+v`. Using the menu
  teaches the key and the command line at once.
- **Type to search,** as a command palette: `/` in the menu (or HELP's
  "Find in this menu"), then `spl` narrows to the splits, `detach` finds
  Detach. It searches every item at any depth, by its label, where it is
  (`PANE › Layout`), its command and its key; Enter runs the one on, Esc
  goes back to the menu. (The menu's own letters still jump to an item,
  so search starts with `/` rather than at the first letter typed.)
- **Ordered by task,** each heading a question:
  - **PANE** (when a pane has the focus): split, rename, lock,
    float, fullscreen, its layout (tabbed, stacked, cards, carousel),
    send to a workspace, close, copy mode, its own keys and modes (a
    terminal's SCROLL, a table's NORMAL and INPUT).
  - **WORKSPACES:** each one (`●` the one showing), new, rename,
    close, save and load layouts, the map, the explorer, the timer.
  - **MODES:** COMMAND, INPUT, VISUAL (the pane's reading mode under
    it: `VISUAL › SCROLL`), RESIZE, each with the key into it.
  - **KEYS:** every key there is, made from the config, mode by mode:
    COMMAND's by task (Focus, Move, Workspaces, Layout, Panes, Modes,
    Tools, Session) with the leader inside it, INPUT's, VISUAL's with
    the pane's scrollback inside it, RESIZE's, then the pane's own.
  - **SESSION** (imux's own): detach, sessions, kill.
  - **HELP:** "Learn: a five-minute tour" (`:tour`), "Keys and
    commands" (every key, by tab), "Search commands" (the picker),
    "Command line", INPUT and VISUAL, the leader's keys, and "Find in
    this menu".
- **A tour:** `:tour` puts five steps on the command line's row, one at
  a time, each with the key as it is bound and the command it runs:
  open a terminal, split, move the focus, go to a workspace, INPUT. A step moves on when its kind of command runs, however it was
  run; `:tour stop` ends it.
- **A hint for newcomers:** until a first `$mod` key or the menu, the
  command line's row says, at start, `i types into the pane · ? help ·
  click M for the menu`, with the keys as they are bound. `hints off`
  in the config silences it.

## Decisions the owner made

1. The chords that clash with shells and Neovim moved to COMMAND only;
   later (2026-12-05), every i3 key did too, with i3's own letters
   (`j k l ;`), and SCROLL kept vi's.
2. (Superseded by 6.) `$mod+Space` entered COMMAND from TERM.
3. i3's letters are the default in COMMAND (`d` the launcher, `D`
   detaches; later `E`, and `$mod+Shift+d`); tmux's are the `keys tmux` preset.
4. One menu in place of each pane's, a right-click on a pane opening it
   there.
5. The newcomer's hint is on by default (`hints off` to silence it).
6. (2026-12-05) Four modes: COMMAND (the default, where a pane starts),
   INPUT (`i`, left by `$mod+Esc`), VISUAL (`v`: the tree's motions,
   `y`/`d`/`p` on nodes across workspaces, the scrollback below it) and
   RESIZE (`r`, the config's own). TERM, SCROLL, MOVE and TREE went:
   MOVE's keys were COMMAND's already, TREE's are VISUAL's. Split below
   moved to `s`, stacked to `S`. The built-in modes' keys are in the
   default config, commented out, for overrides.
7. (2026-12-05) `$mod+i` leaves INPUT, as `i` enters it. `$mod+Esc`
   stays bound, but most terminals (and tmux) send it as two Escapes,
   which read as one plain Esc and go to the program; no keyboard
   protocol is asked of the terminal for it. A `$mod+i` pressed within
   1.5 s of INPUT ending by itself (a pane opened and took the focus)
   is taken as the leave it was meant to be, not as `i`.
8. (2026-12-06) `$mod+Esc` is the key named for leaving INPUT, Esc's
   way back as from every other mode; `$mod+i` stays bound for the
   terminals that send `$mod+Esc` as two Escapes.
9. (2026-12-07) The `$mod` layer is i3's default config's keys alone,
   the seven that differed made i3's (`$mod+h` splits, `$mod+s`
   stacks, `$mod+Space` focus mode_toggle, `$mod+Shift+c` reloads,
   `$mod+:` moves right; `$mod+Shift+e` detaches, as before). Any
   other `$mod` key is the program's in INPUT. imux's own keys are
   COMMAND's plain keys, or OPEN's (`$mod+o`, one key and back:
   `mode --once`) and NAV's (`$mod+n`), modes of the default config's
   as RESIZE is; a config mode's keys show after a pause.
   `passthrough PROGRAM [KEYS]` gives a program `$mod` keys, `pass`
   (`$mod+Shift+Esc`) the next key, and `imux keys --conflicts` lists
   keys bound twice and the `$mod` keys shells and editors use.
