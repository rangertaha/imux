# Why the keys are as they are

Background to [keys](keys.md), which lists every key. Status: built as
below; the owner chose every recommendation (the decisions are at the
end). The one menu is built: `M` on the bar, the
active pane's items first, a right-click on a pane, the command line's
row saying what the item chosen runs and its key, `/` to search it, a
tour, and a hint at start. It audits imux's default keys against the
tools that sit around and inside it (the desktop, the terminal emulator,
shells, Neovim, tmux, i3 and the like) and proposes one pattern: familiar
from those tools, modal and motion-driven like Neovim, and conflict-free
where it matters. It also proposes one menu in place of each pane's.

![imux's own three layers: Alt from any mode, COMMAND's keys, the leader](diagrams/key-layers.svg)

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
| `$mod+1`…`$mod+9`, `$mod+0` | workspaces | GNOME Terminal and Konsole: switch tabs (while there are tabs) |
| `$mod+Esc`, `$mod+Shift+Esc` | leave INPUT; the next key as typed | GNOME: cycle windows (`$mod+i` leaves INPUT too) |
| `$mod+Return` | a new pane | WezTerm, Windows Terminal: fullscreen |
| `$mod+arrows` | focus | Windows Terminal: focus among its own panes |
| `$mod+Shift+arrows`, `$mod+Shift+-`, `$mod+Shift+=` | move; splits | Windows Terminal: resize and split its own panes |
| `$mod+Return`, `$mod+Space`, `$mod+F4` | | Windows' console (`cmd`): fullscreen, the window menu, close (`$mod+o Return` opens a pane; with `os win`, `$mod+t` too) |
| `$mod+Esc` | leave INPUT | Windows: switch windows (`$mod+i` leaves INPUT too) |
| `Ctrl+v`, `$mod+Shift+d` (programs' keys; imux's none) | | Windows Terminal: paste, duplicate the pane (its defaults: unbind them in its settings) |
| `Ctrl+v`, `Ctrl+a`, `Ctrl+f`, `Ctrl+m` (programs' keys) | | Windows' console with its Ctrl shortcuts on (Properties › Options): paste, select all, find, mark |
| the Windows key | | Windows itself: it never reaches a terminal, so `$mod` cannot be it there |
| everything on `$mod` | | i3 or sway with `$mod` set to Alt |
| everything on `$mod` | | macOS, unless the terminal sends Option as Meta (or `option_as_alt on`: Option's characters read as the bound `$mod` keys) |

**Taken from the programs inside:**

| imux key | readline (bash), zsh | fish | others | how bad |
|---|---|---|---|---|
| `$mod+f` fullscreen | forward a word | forward a word | | high |
| `$mod+d` launcher | delete a word | delete a word | | high |
| `$mod+Left/Right` | word left/right (and macOS's Option+arrow habit) | word / prev, next dir | | high |
| `$mod+e` layout | | edit the line in `$EDITOR` | | medium |
| `$mod+s` stacked | | prepend sudo | | medium |
| `$mod+Return` | | insert a newline | | medium |
| `$mod+b` split beside | back a word | back a word | | high, accepted (asked for) |
| `$mod+j`, `$mod+k` focus down, up | | | LazyVim: move a line | medium, accepted |
| `$mod+h`, `$mod+l` focus left, right | run-help, downcase | man page, list dir | | low, accepted |
| `$mod+r`, `$mod+w`, `$mod+a`, `$mod+g` | revert line, copy region, accept-and-hold, glob | | | low |
| `$mod+c`, `$mod+m`, `$mod+n` settings, terminal below, beside | capitalise a word; search history forward (`$mod+n`) | copy the word before (`$mod+m`) | nano: line numbers (`$mod+n`) | medium, accepted (asked for) |
| `$mod+0`…`$mod+9` | numeric argument | | nano: blocks, paragraphs, copy, comment | low |
| `$mod+o` the leader | | | nano: tabs to spaces | low |

**nano** binds some thirty Alt keys (`Alt+u` undoes, `Alt+e` redoes,
`Alt+6` copies, `Alt+a` marks), so the default config says
`passthrough nano`: while it runs in INPUT every `$mod` key is nano's,
the way out (`$mod+Esc`, `$mod+i`) imux's. **vim and Neovim** bind no
Meta key by default; Alt there is only the habit of Alt+key as Esc then
key. **tmux** inside a pane loses only the `M-` keys that follow its
prefix (they reach it after the prefix, in INPUT, as typed). **lynx**
binds none.

Since the `$mod` layer holds i3's keys alone, the rest are the
program's again in INPUT: `Alt+u`, `Alt+t`, `Alt+y`,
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

KEYS, in three layers
├── $mod                i3's keys, the same from every mode
├── COMMAND             i3's keys without $mod, and i v r : ? into the rest
└── the leader          Space in COMMAND, $mod+o from every mode: one tree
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
3. **The `$mod` layer is i3's keys, and only those**, with vim's
   `h j k l` where i3 has `j k l ;`. `$mod+h` focuses left, `$mod+1`
   goes to workspace 1, `$mod+b` splits beside (i3's `$mod+h`), from
   INPUT, VISUAL or RESIZE alike, as in i3. Any other `$mod` key is the
   program's in INPUT (readline's `Alt+f` moves a word on).
   imux's own keys are the leader's (below): `Space` in COMMAND,
   `$mod+o` from every mode, the same tree, one key and back where you
   were, INPUT too. `imux keys --conflicts` lists the `$mod` keys a
   shell, an editor or the desktop binds too.
4. **VISUAL moves on the tree as Neovim moves in text.** Its motions go
   along the nodes; below it, a pane's reading mode (a terminal's
   scrollback). Nodes are copied, taken out and put in the map
   (`$mod+g`), with the same letters.
5. **Familiar first.** Layout keys are i3's, motions and modes Neovim's,
   sessions and copy mode tmux's, the leader and its panel LazyVim's. A
   preset gives tmux's own letters (below).

COMMAND, INPUT and VISUAL are built in; RESIZE is the default config's
own. The default config shows the built-in modes' keys commented out, to
copy into a config and change (a line read later wins for its key): i3tui's,
which imux binds a few over (COMMAND's `]`, `/` and `Shift+e`, which
detaches; VISUAL's `Enter` and `/`), so copy a line rather than a whole
block; `?` shows every key as bound.

### COMMAND: i3's keys, without `$mod`

Every key of COMMAND, with what each is familiar from, is in
[keys](keys.md#command).

Nothing else: imux's other keys are the leader's. `u`, and imux's `]`
and `/`, are the plain keys kept beside i3's.

And the `$mod` layer, i3's keys, the same from every mode. In INPUT
these and INPUT's own are imux's; any other `$mod` key is the
program's. Every one is in [keys](keys.md#the-mod-layer).

### The leader: Space in COMMAND, `$mod+o` from every mode

One tree, LazyVim's way: a panel rises with the keys that can follow,
a group marked `+`; Backspace goes back a level, Esc out. Opened from
INPUT, the key run leaves INPUT as it was: a finder or the command line
without leaving the program for long. `imux keys` lists the whole tree,
and so does [keys](keys.md#the-leader).

### A program that wants `$mod`

`passthrough nvim` gives nvim every `$mod` key while it runs in INPUT
in the focused terminal (`passthrough vim $mod+h $mod+l`: those only);
the way out of INPUT stays imux's. The default config passes nano its
own. For one key, `$mod+Shift+Esc` (or
`$mod+o v`) sends the next key as typed.

### Neovim's windows and imux's panes, the same keys

With the plugin in `contrib/nvim`, `$mod+h`, `$mod+j`, `$mod+k` and
`$mod+l` move between Neovim's windows, and at Neovim's edge, where
there is no window that way, on to the pane beside it, as
vim-tmux-navigator does for tmux. Give Neovim the keys and load the
plugin:

```
passthrough nvim $mod+h $mod+j $mod+k $mod+l
```

```lua
-- ~/.config/nvim/init.lua; the packages install it in /usr/share/imux/nvim,
-- the archives in contrib/nvim
vim.opt.runtimepath:append("/usr/share/imux/nvim")
```

At the edge it runs `imux run focus left` (or down, up, right), not
waited for. The keys are Alt+h, j, k, l in Neovim, imux's default
`$mod`; with another `$mod`, set Neovim's to match before the plugin
loads (`vim.g.imux_navigator_keys = { h = "<C-h>", j = "<C-j>", k =
"<C-k>", l = "<C-l>" }`), or `false` and map `:ImuxNavigate h` (j, k, l)
yourself. Outside imux (no `$IMUX`) the keys only move between Neovim's
windows.

### The map (`$mod+g`): nodes copied, moved and put

The map lists every workspace's tree in a panel that slides up from the
command line, as the leader's does, the node on previewed above it. It
has no search: every key is vim's. The node on is the focused node on
screen; Enter stays there, Esc puts the focus back.

Its keys, with what each is familiar from, are in
[keys](keys.md#the-map).

Nodes are copied, deleted and put here, and only here. A yank keeps the
panes themselves: each put shows the same terminals again, in the same
shape, in places of their own (never a copy). A delete takes the panes themselves:
the first put moves them there (`d`, `G` to a node of workspace 3, `p`),
and leaves them yanked for the next. Panes deleted and never put run on,
hidden, as `Space t -` hides them.

### VISUAL: the tree, and the scrollback below it

Its keys are in [keys](keys.md#visual); the scrollback's, vi's motions
read as Neovim reads a file, in [keys](keys.md#the-scrollback), and
RESIZE's, `h j k l` as the arrows, in [keys](keys.md#resize).

### Presets

The prefix presets (`set $mod Ctrl+b`) and `keys tmux`, which gives
COMMAND tmux's letters, are in [keys](keys.md#presets).

- **Setup notes, in [Systems and terminals](platforms.md#keys-and-your-desktop):** an i3 or sway desktop should keep its
  `$mod` on Super. GNOME users should free Alt+Space (i3's `focus mode_toggle`) or use a prefix preset.
  GNOME Terminal and Konsole users should switch off Alt+digit for tabs.
  macOS users should have the terminal send Option as Meta (iTerm2: Esc+;
  Terminal: Use Option as Meta; kitty: `macos_option_as_alt`; Ghostty:
  `macos-option-as-alt`; Alacritty: `option_as_alt`). Windows Terminal
  users should unbind Alt+Enter, Alt+arrows and Alt+Shift+arrows (Settings ›
  Actions); in Windows' own console, switch off "Enable Ctrl key shortcuts"
  (Properties › Options) and use `$mod+o` where Alt+Space or Alt+Enter is
  taken (`$mod+o Return` opens a pane; `os win` binds `$mod+t` too).

### Later: seamless Neovim splits

`$mod+h j k l` (the focus keys) could pass to Neovim when its window has a neighbour that way
and leave Neovim at its edge, as vim-tmux-navigator does for tmux.
`passthrough nvim $mod+h $mod+j $mod+k $mod+l` gives Neovim
those keys today, always; at its edge is still to come.

## One menu, made to teach

Each pane had its own `MENU`, and the bar a second for the
workspaces. Built: **one menu**, `M` on the bar, opened by a click,
`Space s m` in COMMAND, or `$mod+o s m` from any mode. It always applies to the active pane;
a right-click on a pane focuses it and opens the same menu. The
mark on each pane's title goes, which gives the title its room back.
A left click on another pane focuses it and puts it in INPUT, to type
in at once; a click on the pane already focused keeps its mode.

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
  click M for the menu`, with the keys as they are bound, with `hints on`
  in the config (off by default since 2026-12-07).

## Decisions the owner made

1. The chords that clash with shells and Neovim moved to COMMAND only;
   later (2026-12-05), every i3 key did too, with i3's own letters
   (`j k l ;`), and SCROLL kept vi's.
2. (Superseded by 6.) `$mod+Space` entered COMMAND from TERM.
3. i3's letters are the default in COMMAND (`d` the launcher, `D`
   detaches; later `E`, and `$mod+Shift+d`); tmux's are the `keys tmux` preset.
4. One menu in place of each pane's, a right-click on a pane opening it
   there.
5. The newcomer's hint was on by default; since 2026-12-07 it is off
   (`hints on` asks for it, and for the tips).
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
10. (2026-12-07) Three layers of keys: `$mod` (i3's), COMMAND (i3's
    without `$mod`, the mode keys, `:`, `?`, `u`; imux's `p`, `/`) and
    one leader, `Space` in COMMAND and `$mod+o` from every mode, the
    same tree (`f` find, `l` layout, `n` navigate, `e` errors, `s`
    session, `t` tools, `m` mode). OPEN and NAV went into it, and
    COMMAND's other keys of imux's own (`x`, `c`, `z`, `o`, `Tab`,
    `]`, `[`, `n`, `,`, `\`, `Shift+m` …). `passthrough nano` is in the
    default config; `--conflicts` names nano's keys and the desktop's.
11. (2026-12-12) RESIZE takes `h j k l` as the arrows, not i3's
    `j k l ;`; its panel stays up while it is on. Every key that has
    an arrow twin shows with it on one row in help and the panels
    (`←|h`), and tabs take the letters as they take the arrows.
12. (2026-12-12) A left click on another pane focuses it in INPUT.
13. (2026-12-12) `$mod+c` opens the focused pane's settings, its
    context channel among them, from every mode; `$mod+m` opens a
    terminal below the pane and `$mod+n` one beside it. Each is a
    `bindsym` line any config changes or takes away (`bindsym $mod+m
    nop`).
14. (2026-12-14) COMMAND's `y`, `d`, `p` and `P` yank, delete and put
    the focused node, as the map's do: a pane, or with `a` its
    container and every pane in it. The launcher stays on `$mod+d`, as
    i3 has it; pasting the last copy into a terminal moves from `p` to
    `]`, tmux's paste. With them, Neovim's folds (`zc zo za zM zR`) on
    the containers, its sibling motions (`gg G { }`), tabs (`gt
    gT`), jump list (`Ctrl+o`, `Tab`) and window keys (`Ctrl+w`, then
    one), wherever i3 leaves the key free.
