# Overlays

What opens over the panes and takes the keys until it closes: the
leader, help, the picker, the map, the menu, the command line, the
settings, the explorer, the timer and choosers. While one is open it is
handed every key; `Escape` closes each.

## The leader

`Space` in COMMAND, `$mod+o` in every mode: a which-key panel slides up
above the command line and lists the keys that can follow. A group is
marked `+`; `Backspace` goes back a level. Each key runs one command and
puts you back where you were. The keys most likely to follow the last
one come first.

![the leader's which-key panel](../../img/ctm/leader.svg)

![the leader's layout group, after Space l](../../img/ctm/leader-layout.svg)

The config's `leader` lines make the tree, a key or a group at a time:

```
leader l +layout
leader l c layout cards
leader l f collapse
```

`timeoutlen 400` is how long keys pending in a pane wait before their
own which-key panel shows, as Neovim's.

## Help

`?`: every key and command, read from the keymaps and the config as
they are, so it is never out of date. Its tabs: This pane (the focused
component's keys, its current mode first), Motions, Tree (`$mod`,
VISUAL, RESIZE), Leader, Commands, All. Typing finds across every tab;
`Enter` on a command runs it.

![help: every key and command](../../img/ctm/help.svg)

## The picker

`$mod+d`, or `Space Space`: everything there is to go to, open or run,
in tabs: Start (restoring the last session), Open (the panes), one tab
per group of the program's components (one, Launch, unless the program
groups them) and Commands. Typing finds in every tab; the tab showing
changes to the first with a match. `Space p` opens it on Commands.

![the picker](../../img/ctm/picker.svg)

![the picker's commands](../../img/ctm/commands.svg)

## The map

`$mod+g`, or `Space g`: the trees of every workspace as one list, in a
panel that slides up from the command line, the node the cursor is on
previewed above it as `explode` draws it.

![the map of every workspace's tree](../../img/ctm/map.svg)

| keys | do |
|---|---|
| `h j k l` | move along the tree |
| `H J K L` | mark nodes |
| `y` | yank the marked nodes, or the one on |
| `d`, `x` | delete them: out of the tree, their panes running on |
| `p`, `P` | put what was yanked or deleted after the node on, before it, on any workspace |
| `$mod+h j k l` | move the node |
| `$mod+Shift+1`…`0` | send it to a workspace |
| `u` | undo |
| `Enter` | stay there; `Escape` goes back |

A yank keeps which panes, never a copy: a put shows the same terminals
again in another place. In COMMAND, `y`, `d`, `p` and `P` do the same
on the focused node without opening the map ([keys](../../keys.md)).

## The menu

A click on `MENU` at the bar's left end, `Space s m`, `menu`, or a
right-click on a pane: a bar of menus over the main bar (the pane's
keys and commands, the workspaces, the modes, the keys, help). An item
drops its submenu below it, and a deeper one cascades sideways; each
item shows its key. Typing `/` searches every item.

![the menu, the pane's open](../../img/ctm/menu.svg)

## The command line

`:` types a command, as Neovim's command line does, on the focused
pane's status line (else the screen's last row), with completions in a
menu above it: the commands beginning with what is typed first, then
what the focused pane completes the line to. With nothing typed they
come in the order of what usually follows the last command. `Tab` and
`Shift+Tab` (and `Down` and `Up` once something is typed) put the next
completion in the line; on an empty line `Up` and `Down` go through the
lines run before.

![the command line and its completions](../../img/ctm/cmdline.svg)

Every key in ctm runs one of these commands, so anything a key does can
be typed. A component can add its own (`Component::commands`), and the
program its own, which the command line hands it as they are typed.

A pane can also have its command line inside it, on its last row
(`pane-cmdline`, or `Outcome::CommandLine` from a component): the same
completions and history, its own commands first. `Tab` takes the
completion shown, `Shift+Tab` the one before.

## Settings

`Space s ,`: two tabs. Node: the focused node's settings (a pane's
label, context channel, line numbers and status bar; a container's
layout, label and size). Colours: every role with a swatch, its hex and
its contrast, changed with the result shown at once. `Tab` changes tab.

![the settings of the focused pane](../../img/ctm/settings.svg)

![the settings' colours](../../img/ctm/colours.svg)

On Colours, `Enter` edits a role's hex, `t` goes through the named
themes and `r` puts a role back to its theme's colour. Nothing is kept
until `Ctrl+s`, which keeps the colours for the session.

## The explorer

`Space t e`: the files under the pane's directory as a tree in a
floating box, the filter on its first line, guides and line numbers
relative to the row on, as snacks.nvim draws its explorer. A file picked
opens a list of what to put in the pane (its name, its path from here or
from home, as a URI…), and that is typed into the pane it was opened
from.

## The timer

`:timer +10m ./script.sh` counts up to ten minutes, `:timer -10m` counts
down, over the whole screen, then runs its line where the focused pane
runs: a pause that takes every key and click until it is done. The
config's `timer { }` block gives its defaults; its `unlock` key, if set,
stops it early, as does `:timer cancel`.

## Since you were away

When the last session is restored: a card with a line a workspace of
what needs attention on it, counted from each pane's own badge (new
rows, rules matched), filled in as the panes read. `Enter` on a line
goes to that workspace; `Escape` dismisses it.

## Choosers

A component asks for one with `Outcome::Choose`: a screen-wide
searchable list whose rows its source gives (`ChooserSource`). imux's
finders are choosers (`/`, the input history, the notes). The keys are
the same in every one: typing searches, `Up` and `Down` (or `Ctrl+p`
and `Ctrl+n`) move, `Enter` picks, `Escape` closes.

## One way to find

Help, the picker, the menu's search, the command line, the map and every
chooser draw in one look, as Telescope draws its finders (results, the
prompt below them, tabs, and a preview beside when there is room), and
match in one way, as fzf's extended search reads a query: each word must
match, in any order.

| a word | matches |
|---|---|
| `word` | its letters in order, anything between (a fuzzy match) |
| `'word` | the word as typed, a run |
| `^word` | text starting with it |
| `word$` | text ending with it |
| `^x$` | the text `x`, whole |
| `!word` | text without it (`!^x`, `!x$` too) |
| `a \| b` | either |

Smart case, a word at a time: one with a capital matches case, one
without ignores it.
