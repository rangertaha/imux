# Scrollback, finding and the panes list

![VISUAL in a terminal's scrollback: a search's matches marked, a selection made](../img/scrollback.svg)

A terminal's scrollback, below VISUAL (`Return` in VISUAL, `$mod+Space y`, a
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
Escape goes back up to VISUAL (or to the mode it was entered from). A session keeps 50 paste buffers (`:pane buffers`). Every key of
the scrollback is in [keys](../keys.md#the-scrollback).

`$mod+Space f a` lists every pane with its status: active (focused, shown,
or written to in the last 10 s) or inactive; running a command (the
terminal's foreground program, when it is not the shell) or idle; its
bell, copy mode, workspace, and how long since it wrote. Type to search
it (`inactive`, `running make`, a title); Enter goes to a pane, Tab ticks
several and Enter brings them to the focused pane as a deck of stacked
cards (`$mod+Space t b` brings even one). `imux panes` prints the same.

Every finder and picker (the launcher, help, the menu's search, the
command line, the pane search, `$mod+Space f p`, `:input`, `:notes`)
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

`$mod+Space f p` (`/` in COMMAND) pulls up the pane search over whatever is on screen, as
Telescope's find_files does for files: every pane of the session, on any
workspace or view, in a Results box (the best at the bottom, by the
prompt, matched letters coloured), the prompt below it titled Find Panes
with how many match of how many, and beside them the pane on the row
drawn as it is, colours and all, its program never resized (its last
rows where it is taller than the box). A row says the workspace and the
pane's name (the one given with `:label`, else its program and a number,
`zsh 2`), its program, folder and number at the right; typing searches
them all, and the title its program set (`vim`, `~/src`, `logs`). Enter
goes to the pane, on its workspace; Esc puts the screen back as it was
(`host find panes`).

![/ over three panes: "hist" finds the one named history, drawn beside the results](../img/find.svg)

`$mod+Space f p` is a fuzzy finder over the session's panes, every line of
every terminal's output (scrollback and screen: what its programs wrote
to stdout and stderr alike, as a terminal gets both) and the shell's
history (`$HISTFILE`, zsh's, bash's, fish's), floating in the middle of
the screen as search.nvim does: the results above (the best at the
bottom, by the prompt, matched letters coloured), the prompt below them
with how many were found of how many, tabs below that (All, Panes,
Output, History: Tab and Shift+Tab), and beside them a preview of the
row (a line highlighted among the lines around it, a pane by its last
lines). Help (`$mod+Space ?`, `?` in COMMAND) floats in the middle too. A pane picked takes the
focus; a line of output floats its pane in the middle of the screen, in
copy mode on that line, highlighted, a line the terminal wrapped over
several rows too, at any width the float has (Escape puts it back in the tiling); a
command from the history is typed into the focused terminal.

**Next:** [The iterm: a box below, the output above](iterm.md), or back to [the guide](../usage.md).
