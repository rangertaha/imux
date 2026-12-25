# TUI design patterns

The patterns imux's screen is built from, each with the reason it is that
way and where it lives in the code. They hold for every part of i3tui (the
TUI library imux is built on): a new part follows them, or this page says
why it does not. The keys' own pattern, and the conflicts it avoids, are
in [why the keys are as they are](key-design.md).

## Modes

**Four modes, one chip.** COMMAND (the default: i3's keys without
`$mod`), INPUT (`i`: every key the pane's), VISUAL (`v`: vim's motions on
the tree) and RESIZE (`r`, the config's own). The bar's chip, each
pane's top left corner (`mode_chip`) and the focused pane's status line
show the mode by its first letter (C, I, V, R) in its colour: COMMAND in the
accent, INPUT (and PREFIX, PROMPT) in the indicator, the rest in their
own (`mode "x" --colour`). *Why:* a key means one thing in one mode, and
the screen always says which. i3tui-core's `modes.config`,
`chrome/bar.rs::mode_style`.

**Esc comes back.** Esc leaves every mode for COMMAND; `$mod+Esc` leaves
INPUT, where Esc is the program's (`$mod+i` too, for the terminals that
send `$mod+Esc` as two Escapes). *Why:* one way back from anywhere.

**The `$mod` layer is i3's, and no more.** COMMAND's `$mod` keys (i3's
default config's) work from every mode, unless the mode binds the key
itself (`Config::mode_binding`); any other `$mod` key is the program's
in INPUT. imux's own keys are COMMAND's plain keys and the leader's tree
(`Space` in COMMAND, `$mod+o` from every mode). *Why:* the tree is always
one chord away while typing, and a shell keeps its Alt keys.

**A pane's mode lives under i3tui's.** A pane in a mode of its own that is
not text (a terminal's scrollback) is under VISUAL: the chip says `VISUAL
› SCROLL`, the pane's keys first, VISUAL's for what it leaves free; out
of VISUAL, the pane leaves its mode too. A pane taking text (a field)
names its own mode instead. *Why:* nested modes read as a path, never
as two unrelated states.

**New panes start in COMMAND.** The focus moving ends INPUT. *Why:* no
key typed into a pane the person did not mean to type into.

## The status line and the command line

**One bar.** Each pane's status line is on its last row, as lualine draws
nvim's: the mode, the git branch and changes, the directory, what the
pane says; the keys likely next, the program, its host and the cursor's
place at the right end. It is the command line too: `:` types over it
(its completions above it), a message and keys pending show on it, Esc
gives the status back. With no status line the command line is the
screen's last row, shown only while in use. `chrome/statusline.rs`,
`render.rs` (the `Screen::line` the focused bar becomes).

**One row for the command line and the status.** By default
(`statusbars line`, the owner's choice of 2026-12-24) the screen's last
row has the `:` line at the left, a dim `>` its prompt, and the status at
the right. `statusbars screen` gives the status a row of its own above
it, as Neovim's `laststatus=3`. At the right end are the focused pane's program and position, then the mode, written whole
when the screen is wide (`WHOLE_MODE` columns; the mode moved from the
left and the pane's path left out on 2026-12-24, the owner's choice). The
bar then keeps no mode of its own. *Why:* the owner's taste (2026-12-17), from Neovim:
the mode and where one is read in one place, the command line never
covering them; on one row since, for the row it gives the panes.

**Pane lines: shown when focused, blank when not, lean.** With
`statusbars focused`, the focused pane's line
shows the mode's first letter and how far down its history it is, on no
colour of its own; every other pane's row is blank. *Why:* the owner's
taste: where the focus is reads at a glance without chrome competing
with what the panes hold.

**Every pane a box, its corners bright.** `focus_border box` and `lines
middle` are imux's defaults. *Why:* the owner's choice (2026-12-24):
panes look as i3tui's components do, and one alone on the screen has
corners too; the lean lines are a setting away.

**A row held never moves.** With status lines on, every pane keeps its
status line's row, focused or not (`Bars::holds` ignores the focus). *Why:* the focus
moving must never resize a program; a terminal's program would redraw
(SIGWINCH) on every focus change. The same holds for the line numbers'
gutter, sized for the most lines there can be so it never widens as the
scrollback fills.

**Segments are named, so anyone can add one.** The config orders them
(`statusline mode pane | program position` by default; `git path status | keys host percent`
there too); a name
that is none of i3tui's is the host's or a plugin's (`Components::segment`,
`imux::segment`). What does not fit gives way from the right's first
segment, the mode last. *Why:* customisable by config and by plugins
like everything else, with no fixed layout to fight.

**Slow facts off the frame.** The git counts come from `git status` on a
thread of their own every few seconds; a frame reads what was last
counted (`git.rs`). *Why:* a frame never waits on a process.

## Overlays

**The State pattern.** Every overlay that takes keys (picker, help, map,
menu, settings, chooser, the command line, the timer) implements
`Overlay`: while open it is handed every key, and its `Flow` says
whether it stays, closes, or closes and has the manager do something.
The way out (`$mod+Shift+e`: i3tui's exit, imux's detach) works from any
of them but the timer, which locks every key but its unlock.
`chrome/mod.rs`.

**One list, one matcher.** Every overlay's list draws the same way (a
label left, a note right, one row selected, cut to fit: `chrome/list.rs`)
and finds the same way (`chrome/fuzzy.rs`: each word a run of letters,
best at a word's start, else its letters in order). *Why:* learn
searching once.

**Searching is pulled up, never a view.** A search floats over the
screen as it is, as Telescope's find_files: a Results box (the best at
the bottom, by the prompt; help, read as a list, runs down from the
top), the prompt box under it (`> `, how many
match of how many), the preview beside them, each a rounded box titled
on its top line; Esc and the screen is as it was. The pane search (`/`)
previews a pane by drawing it: i3tui draws the row's pane into a buffer
of its own just before the overlay draws (`Overlay::preview_pane`,
`ChooserSource::preview_pane`), at the size it was drawn at, never
sizing it. *Why:* searching is a moment, not a place to go; the preview
is the pane itself, so what is picked is never a surprise.
`chrome/chooser.rs`, `render.rs::pane_shot`, `imux/src/find.rs`.

**Centred to choose, risen to continue.** What is chosen from floats in
the middle (the picker, help, the finder with its preview beside); what
continues a key rises from the command line (the which-key panel, the
completions). *Why:* the eye goes where the next key's answer is.

**Typing finds, in every finder.** In every finder (the launcher, help,
the choosers, the menu's `/`) a printable key types into its
search; ↑/↓ (Ctrl+p/n) move, Enter picks, Esc leaves, Tab changes tab or
ticks a row (never steps one). Settings, the menu, the away card and the
explorer are moved through, not typed into. The menu's `/` searches the whole menu as a command palette.

**The selection is the focus.** In the map, the node selected is the
focused node on screen behind it, on whichever workspace. *Why:* no
separate preview to keep in step; Enter just closes.

**Full-screen when it holds every key.** The timer covers the screen and
takes every key but its unlock. *Why:* a mode that blocks should look
like one.

## Teaching

**The menu teaches.** The item chosen says on the command line what it
runs and its key; every key is listed under its mode (the leader inside
COMMAND, the reading modes inside VISUAL, a pane's own keys last), from the
keymaps and the config as they are, so it is never out of date.
`chrome/menu.rs`, `chrome/menu/keys.rs`, `chrome/help.rs`.

**Likeliest first.** The completions with nothing typed, the which-key
panel's keys and the status line's hints are ordered by what usually
follows (the model's chain of commands and keys), each with how likely.
The chain of commands is the person's alone (a key, the mouse, the
command line; never a script's or a client's) and holds the 256 most
counted, the least counted forgotten.

**A first run greets.** With `hints on` (off by default), the command
line names the keys to begin with (`i types into the pane · ? help ·
click ≡ for the menu`) until a first `$mod` key; `:tour` walks five steps, each the key as it is bound. `imux tutor` goes through more of them in a pane beside a terminal, a lesson done seen from the session itself, so the menu or the mouse does it too.

## The tiling

**The focus outlined, the rest faint.** Only the focused pane's outline
is in the accent; others' lines are faint, their titles kept. A pane's name sits at its left edge
on its top line, the focused one's a chip in its lines' colour, after
the mode's letter in the corner.

**Containers shown as what they are.** Tabs take a line (top, bottom,
left or right), a stack a line a pane, a carousel shows one card between
its neighbours' titles. A click on a tab, a title or a card goes there.

**Weights on the lines.** A signal weighs on the tree: failures until
they are cleared, matches of the watch (`:/ ERROR`) until the pane is
seen; a pane its own, a container and a workspace the sum under them.
The weight colours the lines of the pane and of each container above it
(the heavier outer ones over the inner, so they join from the
workspace's edge to the pane), the workspace's number on the bar, and
the pane's title, each kind its own colour and mark with its count
(`✗2`, `◆3`), never by colour alone, failures over matches where they
meet; `Space e n` and `Space e m` follow them, `Space e c` clears. The component only
counts (`Component::failures`, `Component::matches`); i3tui owns the
weights and the cleared and seen marks. *Why:* attention that leads to
its cause from anywhere, without stealing the focus.
`manager/weights.rs`, `render.rs::draw_weights`.

**Use ranks.** Panes, chords and commands are ranked by frecency
(`i3tui_core::usage`); the ranking moves the focus (`rank more|less`),
orders the pane search, brightens titles, paces the drawing of little
used panes and answers `focus predicted` (the leader's `n p`) where
nothing is learned. A walk keeps its
ranking while its steps follow each other. *Why:* the screen leans
toward what the person actually uses, and says so.
`manager/usage.rs`.

**Sequences as Neovim's.** A config key can be a sequence (`]e`); a
key that begins one and has its own binding waits `timeoutlen`, then
runs its own (`Config::sequence`, `Manager::sequence_key`). *Why:* a
family of keys under one prefix, with the prefix still a key.

**Badges for the unseen.** A pane not focused shows what needs attention
(new rows, a rule matched, 🔔) on its title; a workspace with such a pane
gets a dot on the bar. *Why:* attention without a toast that steals the
focus.

**Nodes are values.** The map's (`$mod+g`) `y`, `d` and `p` copy, take
out and put whole nodes (a pane or a container with all it holds) on any workspace;
a taken-out pane runs on until it is put. *Why:* the tree is edited as
text is, with a register.

## Terminals

**Copy mode is vi's.** `hjkl`, `w/b/e`, `gg/G`, `v/V`, `y`; Esc back up
to VISUAL.

**Searches are nvim's.** A regular expression, smart case (a capital
matches only its case), the text itself when it is no regex; matches
shown as typed (incsearch) and kept marked after, in copy mode and on the
live screen (hlsearch): each line holding one tinted, each match yellow,
until `:noh`. One `Pattern` does every search (`imux/src/copy.rs`).

**Numbers as nvim's `number` with `relativenumber`.** The cursor's line
by its number in the scrollback, every other by its distance from it,
for counts (`12k`). `Shift+n` toggles.

## Registering

**Everything a person can bind, a pane can own.** Keys and commands for a
kind of pane in the config (`pane "terminal" { bindsym ...; command ...
}`) and for one pane while it runs (`:bind`, `:unbind`, `:define`). A
pane's own key comes before COMMAND's while it has the focus (a `$mod`
one from any mode); its commands are `:name`, offered first among the
completions; the KEYS menu lists them under "This pane's own".

**Defaults shown, commented out.** `default.config` shows the built-in
modes' keys, the status line's segments and a pane block commented out,
ready to copy and change; a test keeps the comment equal to what i3tui
reads. *Why:* the config documents itself, and never drifts.

## Drawing

**One place draws around a pane.** A component draws its content and
nothing else; i3tui draws its border, title, badge, status line and gutter
around it (`chrome/frame.rs`, `chrome/statusline.rs`). *Why:* every pane
looks the same, and no component can get it wrong.

**Kept draws.** A pane whose inputs did not change (its area, focus,
name, mode, theme, its component's own key) keeps its cells rather than
drawing (`render.rs::KeptKey`). *Why:* a frame costs what changed.

**A pane sized by one view.** A pane shown in several views is sized by
one; elsewhere it is drawn as it is, cropped or padded (`PaneView::sizes`).
*Why:* two clients never fight over a program's size.
