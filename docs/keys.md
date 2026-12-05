# Keys: conflicts and a pattern

Status: built as below; the owner chose every recommendation (the
decisions are at the end). The one menu is built: `IMUX` on the bar, the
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
| `$mod+Tab`, `$mod+Shift+Tab` | focus / workspace predicted | the window switcher on GNOME, KDE, Windows and most desktops |
| `$mod+Space` | focus mode_toggle | the window menu on GNOME and Windows |
| ``$mod+` `` | the cards (now COMMAND's `` ` ``, the carousel layout) | GNOME: switch between one app's windows |
| `$mod+1`…`$mod+9` | workspaces | GNOME Terminal and Konsole: switch tabs |
| `$mod+Return` | a new pane | WezTerm, Windows Terminal: fullscreen |
| `$mod+arrows` | focus | Windows Terminal: focus among its own panes |
| everything on `$mod` | | i3 or sway with `$mod` set to Alt |
| everything on `$mod` | | macOS, unless the terminal sends Option as Meta |

**Taken from the programs inside:**

| imux key | readline (bash), zsh | fish | others | how bad |
|---|---|---|---|---|
| `$mod+b` split | back a word | back a word | | high |
| `$mod+f` fullscreen | forward a word | forward a word | | high |
| `$mod+d` launcher | delete a word | delete a word | | high |
| `$mod+.` leader | last argument | last token | | high |
| `$mod+c` collapse | capitalise a word | capitalise | fzf: cd widget | high |
| `$mod+Left/Right` | word left/right (and macOS's Option+arrow habit) | word / prev, next dir | | high |
| `$mod+u` undo | upcase a word | upcase | | medium |
| `$mod+e` layout | | edit the line in `$EDITOR` | | medium |
| `$mod+s` stacking | | prepend sudo | | medium |
| `$mod+p` paste, `$mod+n` label | history search (zsh) | pager, | | medium |
| `$mod+x` cards | execute named command (zsh) | | Emacs: M-x | medium |
| `$mod+Return` | | insert a newline | | medium |
| `$mod+j`, `$mod+k` focus | | | LazyVim: move a line | medium, accepted |
| `$mod+h`, `$mod+l` focus | run-help, downcase | man page, list dir | | low, accepted |
| `$mod+t`, `$mod+y`, `$mod+r`, `$mod+w`, `$mod+a`, `$mod+g` | transpose, yank-pop, revert line, copy region, accept-and-hold, glob | | | low |
| `$mod+0`…`$mod+9` | numeric argument | | | low |
| `$mod+/`, `$mod+?`, `$mod+-` | complete file name, list completions, negative argument | | | low |

**Tools that live on Alt** are unusable under any Alt `$mod`: Emacs in a
terminal, Helix, Kakoune, Midnight Commander, and zellij (its own Alt+n,
Alt+hjkl, Alt+f, Alt+[ ]). Their users need `$mod` on a prefix.

**Free of conflict:** plain Ctrl keys (imux binds only `$mod+Ctrl+u`),
which leaves readline's Ctrl keys, Neovim's Ctrl+w, Ctrl+o/i and the
like, and a nested tmux's Ctrl+b alone. Escape in TERM goes to the
program, as Neovim needs. Shifted Alt keys (`$mod+Shift+…`) are almost
unused by the programs inside.

## The pattern

Four rules:

1. **TERM, the default, is the program's.** Every key goes to the program
   except a small, safe set of `$mod` chords. "Safe" means no outer layer
   takes it and no shell uses it for editing.
2. **COMMAND mode is `$mod` held down.** `$mod+Space` (or `$mod+;`, where
   the desktop takes Alt+Space) latches `$mod`. Every imux key then works
   bare: `$mod+v` is `v`, `$mod+Shift+q` is `Q`. Esc, or `i` as in Neovim,
   goes back to TERM. A chord removed from TERM for a conflict stays one
   key away, so nothing is lost.
3. **Keys mean the same everywhere.** In COMMAND and MOVE, i3's
   `j k l ;` and the arrows go left, down, up and right; with Shift (or in
   MOVE) they move the pane. RESIZE uses the same four keys. Digits are
   workspaces (TREE's, a child). Esc always goes back to TERM. Enter
   accepts and goes back. SCROLL keeps vi's motions: it reads a
   terminal's scrollback as Neovim reads a file.
4. **Familiar first.** Layout keys are i3's, motions and modes Neovim's,
   sessions and copy mode tmux's, the leader and its panel LazyVim's. A
   preset gives tmux's own letters (below).

### TERM: the safe chords

TERM holds no i3 key but two: `$mod+h` and `$mod+v` open a terminal
beside or below. Every key for moving the focus, moving panes,
workspaces and layouts is in COMMAND, without `$mod`.

| keys | does | familiar from |
|---|---|---|
| `$mod+Space`, `$mod+;` | COMMAND mode | |
| `$mod+:` | the command line | Neovim `:`, tmux `prefix :` |
| `$mod+h`, `$mod+v` | a new terminal beside, below (`split h; open`) | i3's splits |
| `$mod+y`, `$mod+PageUp`, `$mod+/` | SCROLL (copy) mode, searching up | tmux copy mode |
| `$mod+-` | hide the pane from this view | sway's scratchpad |
| `$mod+\` | the explorer | |
| `$mod+g` | the map | |
| `$mod+?` | help | tmux `prefix ?` |
| `$mod+Shift+d`, `$mod+Shift+s` | detach; sessions | tmux `prefix d`, `prefix s` |
| `$mod+Shift+f`, `$mod+Shift+i`, `$mod+Shift+b` | find; panes; bring panes | |
| `$mod+Shift+p` | choose a buffer to paste | tmux `prefix =` |
| `$mod+Shift+m`, `$mod+Shift+x`, `$mod+Shift+c` | menu, lock, expand | |

In COMMAND only: every i3 key (`$mod+Return`, `$mod+j/k/l/;` and the
arrows, `$mod+Shift+…` to move, `$mod+1`…`0` and `$mod+Shift+1`…`0`,
`$mod+f/s/w/e`, `$mod+a`, `$mod+Shift+space`,
`$mod+Shift+q`, `$mod+Shift+e`, `$mod+r`, `$mod+d`), and imux's own that
clashed with the shells: `$mod+b`, `$mod+.`, `$mod+c`, `$mod+u`,
`$mod+p`, `$mod+n`, `$mod+x`, `$mod+z`, `$mod+,`, `$mod+o`, `$mod+i`,
`$mod+m`, `$mod+t`, `$mod+Tab`, `$mod+Shift+Tab`, ``$mod+` ``.

### COMMAND: `$mod` held down, with Neovim's grammar

| keys | does | familiar from |
|---|---|---|
| `j k l ;`, arrows | focus left, down, up, right | i3 |
| `J K L`, Shift+arrows | move the pane (right is Shift+Right: a terminal sends Shift+`;` as `:`) | i3 |
| `1`…`0`, `Shift+1`…`0` | workspace; send the pane there | i3 |
| `Tab`, `Shift+Tab` | focus predicted, workspace predicted (no desktop takes them here) | |
| `o`, `O`, `Ctrl+o` | focus back, forward, back | Neovim's jump list |
| `h`, `v`, `b` | split: right, below, right | i3 (`b` imux's) |
| `\|`, `-` | split: right, below (as they look) | common tmux configs |
| `w`, `s`, `e`, `W` | tabbed, stacked, toggle split, tabs left | i3 |
| `x`, `Z` and `` ` `` | stacked cards; the carousel: the open pane live, its neighbours as cards behind it | |
| `z`, `f` | zoom (fullscreen) | tmux `z`, i3 `f` |
| `Shift+Space` | floating | i3 |
| `c`, `C` | collapse, expand | |
| `a`, `A` | focus parent, child | i3 |
| `d` | the launcher | i3 (dmenu) |
| `Return` | a new terminal, back to TERM | i3 |
| `Q` | close the pane | i3 |
| `E` | detach (i3's exit; the session runs on) | i3 |
| `u` | undo the last close | Neovim |
| `n` | rename the pane | |
| `r`, `m`, `t`, `y` | RESIZE, MOVE, TREE, SCROLL | |
| `:` | the command line | Neovim |
| `/` | find in panes, output, history | Neovim's search |
| `?` | help | |
| `Space` | the leader and its panel | LazyVim |
| `p`, `P` | paste the last copy; choose a buffer | Neovim, tmux `]` |
| `D`, `S` | detach, sessions | tmux |
| `g`, `\` | the map, the explorer | |
| `i`, `Esc` | back to TERM | Neovim |

The sub-modes: RESIZE `j k l ;`, the arrows and `=`; MOVE `j k l ;`,
the arrows and digits; TREE `hjkl`, `g`/`G` and digits; SCROLL vi's
motions, unchanged. Esc leaves each for TERM; `Enter` leaves too.

### The leader: Space in COMMAND

Groups by mnemonic, as LazyVim's, each named in the panel that rises:
`f` find (files, output, commands), `l` layout, `m` modes, `w`
workspaces, `p` panes (status, bring, hide), `s` session (detach,
sessions, rename), `?` help. `Space Space` launches.

### Presets

- **Prefix (`set $mod Ctrl+b`, `Ctrl+a`, `Ctrl+Space`):** the prefix enters
  COMMAND for one key, then returns, as tmux does; `$mod $mod` latches it.
  For Emacs, Helix, zellij and Alt-on-the-desktop users.
- **`keys tmux`:** COMMAND takes tmux's letters in place of i3's where they
  differ: `%` and `"` split, `c` new pane, `x` close, `z` zoom, `[` copy
  mode, `]` paste, `d` detach, `s` sessions, `,` rename, `n`/`p` next and
  previous workspace, `o` next pane, `;` last pane, `{`/`}` swap.
- **Setup notes, in [Systems and terminals](platforms.md#keys-and-your-desktop):** an i3 or sway desktop should keep its
  `$mod` on Super. GNOME users should free Alt+Space or use `$mod+;`.
  GNOME Terminal and Konsole users should switch off Alt+digit for tabs.
  macOS users should have the terminal send Option as Meta (iTerm2: Esc+;
  Terminal: Use Option as Meta; kitty: `macos_option_as_alt`; Ghostty:
  `macos-option-as-alt`; Alacritty: `option_as_alt`). Windows Terminal
  users should unbind Alt+Enter and Alt+arrows.

### Later: seamless Neovim splits

`$mod+hjkl` could pass to Neovim when its window has a neighbour that way
and leave Neovim at its edge, as vim-tmux-navigator does for tmux. With
the pattern above, this is an extension, not a key change.

## One menu, made to teach

Each pane had its own `MENU`, and the bar a second for the
workspaces. Built: **one menu**, `IMUX` on the bar, opened by a click,
`$mod+Shift+m`, or `M` in COMMAND. It always applies to the active pane;
a right-click on a pane focuses it and opens the same menu. The
mark on each pane's title goes, which gives the title its room back.

It is made to help someone who knows none of the keys:

- **Every item shows its key and its command:** `Split below   $mod+v
  :split v`. Using the menu teaches the key and the command line at once.
- **Type to search,** as a command palette: `/` in the menu (or HELP's
  "Find in this menu"), then `spl` narrows to the splits, `detach` finds
  Detach. It searches every item at any depth, by its label, where it is
  (`PANE › Layout`), its command and its key; Enter runs the one on, Esc
  goes back to the menu. (The menu's own letters still jump to an item,
  so search starts with `/` rather than at the first letter typed.)
- **Ordered by task,** each heading a question:
  - **This pane:** split, zoom, float, rename, close, send to a
    workspace, copy mode, its own keys and modes (a terminal's TERM and
    SCROLL, a table's NORMAL and INPUT).
  - **Panes:** focus, move, layouts (tabbed, stacked, cards, carousel),
    find, bring, hide.
  - **Workspaces:** each one, new, rename, close, save and load layouts.
  - **Modes:** every mode and the key into it; a sub-mode under the
    mode it is entered from (`COMMAND › RESIZE`).
  - **Keys:** every key there is, made from the config: COMMAND's by
    task (Focus, Move, Workspaces, Layout, Panes, Modes, Tools,
    Session) with its sub-modes MOVE, RESIZE, TREE and the leader
    inside it, TERM's `$mod` keys, and the pane's own modes (SCROLL).
  - **Session:** detach, sessions, kill.
  - **Help:** "Learn: a five-minute tour" (`:tour`), "Keys and
    commands" (every key, by tab), "Search commands" (the picker),
    "Command line", "COMMAND mode", the leader's keys, and "Find in this
    menu".
- **A tour:** `:tour` puts five steps on the command line's row, one at
  a time, each with the key as it is bound and the command it runs:
  open a terminal, split, move the focus, go to a workspace, COMMAND
  mode. A step moves on when its kind of command runs, however it was
  run; `:tour stop` ends it.
- **A hint for newcomers:** until a first `$mod` key or the menu, the
  command line's row says, at start, `$mod+Space commands · $mod+? help ·
  click IMUX for the menu`, with the keys as they are bound. `hints off`
  in the config silences it.

## Decisions the owner made

1. The chords that clash with shells and Neovim moved to COMMAND only;
   later (2026-12-05), every i3 key did too, with i3's own letters
   (`j k l ;`), and SCROLL kept vi's.
2. `$mod+Space` enters COMMAND, with `$mod+;` beside it for desktops
   that take `$mod+Space`; Esc or `i` goes back to TERM.
3. i3's letters are the default in COMMAND (`d` the launcher, `D`
   detaches); tmux's are the `keys tmux` preset.
4. One menu in place of each pane's, a right-click on a pane opening it
   there.
5. The newcomer's hint is on by default (`hints off` to silence it).
