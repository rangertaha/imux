# Keys: conflicts and a pattern

Status: the keys are built as below (the owner chose every
recommendation). The one menu is built: `IMUX` on the bar, the active
pane's items first, a right-click on a pane, and the command line's row
saying what the item chosen runs and its key. Type-to-search, the
cheat sheet, the tour and the start hint are still to come. It audits imux's default keys against the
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
3. **Keys mean the same everywhere.** hjkl move the focus in TERM (with
   `$mod`), in COMMAND, TREE and the menu; with Shift they move the pane.
   Digits are workspaces (TREE's, a child). Esc always goes
   back to TERM. Enter accepts and goes back.
4. **Familiar first.** Layout keys are i3's, motions and modes Neovim's,
   sessions and copy mode tmux's, the leader and its panel LazyVim's. A
   preset gives tmux's own letters (below).

### TERM: the safe chords

| keys | does | familiar from |
|---|---|---|
| `$mod+Space`, `$mod+;` | COMMAND mode | |
| `$mod+:` | the command line | Neovim `:`, tmux `prefix :` |
| `$mod+h/j/k/l` | focus | i3, sway |
| `$mod+Shift+h/j/k/l` | move the pane | i3, sway |
| `$mod+Return` | a new terminal | i3 |
| `$mod+1`…`$mod+0`, `$mod+Shift+1`…`0` | workspace; send the pane there | i3 |
| `$mod+v` | split: the next pane opens below | i3 |
| `$mod+w`, `$mod+Shift+w` | tabbed, tabs at the left | i3 |
| `$mod+z` | zoom: fullscreen and back | tmux `prefix z` |
| `$mod+Shift+space` | floating | i3 |
| `$mod+Shift+q` | close the pane | i3 |
| `$mod+o`, `$mod+i` | focus back, forward | Neovim's jump list |
| `$mod+a`, `$mod+Shift+a` | focus parent, child | i3 |
| `$mod+r`, `$mod+m`, `$mod+t` | RESIZE, MOVE, TREE | i3 (`$mod+r`) |
| `$mod+y`, `$mod+PageUp`, `$mod+/` | SCROLL (copy) mode, searching up | tmux copy mode |
| `$mod+-` | hide the pane from this view | sway's scratchpad |
| `$mod+\` | the explorer | |
| `$mod+g` | the map | |
| `$mod+?` | help | tmux `prefix ?` |
| `$mod+Shift+d`, `$mod+Shift+s` | detach; sessions | tmux `prefix d`, `prefix s` |
| `$mod+Shift+f`, `$mod+Shift+i`, `$mod+Shift+b` | find; panes; bring panes | |
| `$mod+Shift+m`, `$mod+Shift+x`, `$mod+Shift+c`, `$mod+Shift+e` | menu, lock, expand, exit (imux: detach) | |

Moved to COMMAND only, for the conflicts above: `$mod+b`, `$mod+f`
(`$mod+z` zooms instead), `$mod+d`, `$mod+.`, `$mod+c`, `$mod+u`,
`$mod+e`, `$mod+s`, `$mod+p`, `$mod+n`, `$mod+x`, `$mod+,`,
`$mod+Left/Right/Up/Down`, `$mod+Tab`, `$mod+Shift+Tab`, ``$mod+` ``.

### COMMAND: `$mod` held down, with Neovim's grammar

| keys | does | familiar from |
|---|---|---|
| `h j k l`, arrows | focus | Neovim |
| `H J K L` | move the pane | i3 with Shift |
| `1`…`0` | workspace | i3 |
| `Tab`, `Shift+Tab` | focus predicted, workspace predicted (no desktop takes them here) | |
| `Ctrl+o` | focus back (forward is `$mod+i`: a terminal sends Ctrl+i as Tab) | Neovim's jump list |
| `v`, `b` | split: below, right | i3 |
| `\|`, `-` | split: right, below (as they look) | common tmux configs |
| `w`, `s`, `e`, `W` | tabbed, stacked, toggle split, tabs left | i3 |
| `x`, `Z` and `` ` `` | stacked cards; the carousel: the open pane live, its neighbours as cards behind it | |
| `z`, `f` | zoom (fullscreen) | tmux `z`, i3 `f` |
| `c`, `C` | collapse, expand | |
| `a`, `A` | focus parent, child | i3 |
| `d` | the launcher | i3 (dmenu) |
| `Return` | a new terminal, back to TERM | i3 |
| `Q` | close the pane | i3 |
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

The sub-modes keep their keys: RESIZE `hjkl` and `=`, MOVE `hjkl` and
digits, TREE `hjkl`, `g`/`G` and digits, SCROLL vi's motions. Esc leaves
each for TERM; `Enter` leaves too.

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
- **Type to search,** as a command palette: `spl` narrows to the splits,
  `detach` finds Detach. It searches the commands too, not only the
  labels, so `:` lines can be found by meaning.
- **Ordered by task,** each heading a question:
  - **This pane:** split, zoom, float, rename, close, send to a
    workspace, copy mode, its own keys and modes (a terminal's TERM and
    SCROLL, a table's NORMAL and INPUT).
  - **Panes:** focus, move, layouts (tabbed, stacked, cards, carousel),
    find, bring, hide.
  - **Workspaces:** each one, new, rename, close, save and load layouts.
  - **Modes:** every mode and the key into it (as now).
  - **Session:** detach, sessions, kill.
  - **Help:** "Keys at a glance" (a one-page cheat sheet of the
    pattern), "Learn: your first five minutes" (a short guided tour:
    open, split, move, workspace, detach), "Search commands" (the
    palette), and "Key conflicts?" (the setup notes above).
- **A hint for newcomers:** while no key has been pressed with `$mod`
  yet, the command line row shows once, at start: `$mod+Space commands ·
  $mod+? help · click IMUX for the menu`; `:set hints off` silences it.

## Decisions for the owner

1. Move the conflicting chords to COMMAND only (the list above), or keep
   some on TERM for i3 habit (`$mod+d`, `$mod+f`, `$mod+b`)?
2. `$mod+Space` for COMMAND (the desktop takes it on GNOME and Windows),
   with `$mod+;` beside it: or `$mod+;` alone?
3. In COMMAND, `d` is i3's launcher and `D` detaches; the tmux preset
   swaps them. Is i3 the right default, or tmux?
4. One menu in place of each pane's: yes or no; and the right-click.
5. The newcomer's hint at start: on by default?
