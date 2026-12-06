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
(the menu's PANE › Rename, or `label NAME`: `2 · build logs`). Keys are
read in one of four modes, the bar naming the one you are in:

```
MODES
├── COMMAND (default)   Esc
├── INPUT               i
├── VISUAL              v
└── RESIZE              r
```

A pane starts in **COMMAND**, which holds every i3 key without `$mod`:
`j k l ;` move the focus (i3's `$mod+j` is `j`), `Shift` with them moves
the pane, digits are workspaces, `Return` opens a pane. A terminal's
program sees no key in COMMAND. **INPUT** (`i`) hands it every key but
`$mod`'s, Escape included; `$mod+i` comes back (`$mod+Esc` too, in a
terminal that sends it as itself), and so does moving the
focus. **VISUAL** (`v`) moves along the tree as Neovim moves along text,
copies, deletes and puts its nodes, and goes into a terminal's
scrollback. **RESIZE** (`r`) grows and shrinks the focused node. Any
`$mod` key is COMMAND's key without `$mod`, from any mode (`$mod+j`,
`$mod+1`), as in i3. `$mod` is Alt unless the config says otherwise
(`set $mod Ctrl+a` makes it a prefix); the bar and help show the key it
is. Why each key is where it is, and what it would clash with
elsewhere: [docs/keys.md](keys.md).

| in COMMAND             | does                                        |
|------------------------|---------------------------------------------|
| `i`, `v`, `r`           | INPUT, VISUAL, RESIZE                       |
| `Return`                | a new pane beside the focused one           |
| `j k l ;`, arrows       | focus left/down/up/right                    |
| `J K L`, Shift+arrows   | move the pane (right is Shift+Right: a terminal sends Shift+`;` as `:`); a floating one a step across the screen (or drag it by its top border) |
| `1`…`0`                 | workspace 1…10; with Shift, send the pane there |
| `a`, `A`                | focus parent, child                         |
| `h`, `b`, `\|` / `s`, `-` | the next pane opens to the right / below  |
| `f`                     | fullscreen (zoom) and back                  |
| `w`, `W`, `S`, `e`      | tabbed; tabs at the left; stacked; toggle split (`layout tabbed top\|left\|bottom\|right` puts tabs on any side) |
| `x`                     | stacked cards: one open, the rest's titles above and below |
| `Shift+z`, `` ` ``      | a carousel: one pane open and live in the middle, the two before and after it as cards behind it, smaller and fainter the farther; `j`/`;` (or a click on a card) turn it |
| `c`                     | collapse                                    |
| `Shift+Space`           | floating                                    |
| `Q`                     | close the pane                              |
| `E`                     | detach (i3's exit: here the session runs on) |
| `o`, `O`, `Ctrl+o`      | focus back, forward, back                   |
| `]`, `[`                | the next pane, the one before               |
| `]e`, `[e`              | the next pane with errors, the one before, on any workspace |
| `Shift+c`               | clear the focused pane's errors (and matches) |
| `]m`, `[m`              | the next pane with unseen matches of the watch, the one before |
| `$mod+Ctrl+h`, `$mod+Ctrl+l` | the pane next less, more used on this workspace (frecency) |
| `$mod+Ctrl+j`, `$mod+Ctrl+k` | down, up the whole session's ranking by use, switching workspace |
| `d`                     | the launcher                                |
| `u`                     | undo the last close                         |
| `n`, `,`                | rename the pane; its settings               |
| `p`                     | paste the last copy into the terminal       |
| `/`                     | find a pane, as Telescope finds files       |
| `Tab`, `Shift+Tab`      | focus predicted; workspace predicted        |
| `Space`, `:`, `?`       | the leader; the command line; help          |

| `$mod` keys, any mode  | does                                        |
|------------------------|---------------------------------------------|
| `$mod+i`, `$mod+Esc`    | back to COMMAND from INPUT                  |
| `$mod+h`, `$mod+v`      | a new terminal beside (to the right), below  |
| `$mod+\`, `:Ex`         | the explorer: the files under the pane's directory as a tree (as snacks.nvim's); `j`/`k`, `l` opens, `h` closes, `-` goes up, `/` filters; Enter on a file offers its name, its path (from here, from home), its URI, typed into the terminal |
| `$mod+y`, `$mod+PageUp`  | the scrollback (VISUAL), below              |
| `$mod+/`                | the scrollback, searching up                |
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
| `$mod+1 2 3 4`          | down the tree to the node whose id is `1234`: workspace 1, its child 2, that one's 3, that one's 4 (each digit within a second of the last). A node's label, on a pane's title or at the right end of a container's top line, is its last step (`4`) |
| `$mod+` any other key   | COMMAND's key without `$mod`                |

| in VISUAL              | does                                        |
|------------------------|---------------------------------------------|
| `h`, `l`                | the parent, the child                       |
| `j`, `k`                | the next sibling, the one before            |
| `g`, `G`                | the first sibling, the last                 |
| `w`, `b`                | the next pane, the one before               |
| `1`…`9`                 | that child                                  |
| `y`                     | yank the focused node (a pane, or a container with its panes) |
| `d`, `x`                | delete it: out of the tree into the register, its panes running on |
| `p`, `P`                | put it after the focused node, before it, on any workspace (`$mod+3 p`) |
| `Ctrl+u/d/b/f`, PageUp/PageDown, `Ctrl+y/e` | scroll the terminal's history: into its scrollback |
| `Return`, `/`           | into the scrollback; searching it           |
| `u`                     | undo the last close                         |
| `i`; `v`, `Escape`      | INPUT; back to COMMAND                      |

A yank keeps how to make each pane again: every put opens new panes in
the same shape, with the same programs in the same folders. A delete
takes the panes themselves: the first put moves them (`v d $mod+3 p`
moves a pane to workspace 3), and leaves them yanked for the next.
Deleted panes never put run on, hidden, as `$mod+-` hides them.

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
(`` ` `` in COMMAND).

![The carousel layout](img/carousel.svg)

## Scrollback, finding and the panes list

A terminal's scrollback, below VISUAL (`Return` in VISUAL, `$mod+y`, a
scroll key, or the wheel), is copy mode, as vi's: `hjkl`, `w/b/e`, `0 ^ $`, `H/M/L`,
`Ctrl+u/d/b/f`, `gg/G` move a cursor back through the scrollback; `/` and
`?` search down and up, `n/N` go on. A search is a regular expression, as
Neovim's (`err(or)?:`, `^\s+at `), smart case (a capital matches only its
case); one that is no regular expression is the text itself. Its matches
show as it is typed, and stay marked after it, in copy mode and out (the
live screen too), as Neovim's `hlsearch`: each line that holds one is
tinted, each match yellow, until `:noh` (or the next search); `v` (or Space) and `V`
select, `o` swaps the ends; `y` (or Return) copies the selection, `Y` the
line, to every attached terminal's clipboard and a new paste buffer; `p`
pastes the last; `E` opens the whole scrollback in `$EDITOR`; `q` or
Escape goes back up to VISUAL (or to the mode it was entered from). A session keeps 50 paste buffers (`:pane buffers`).

`$mod+Shift+i` lists every pane with its status: active (focused, shown,
or written to in the last 10 s) or inactive; running a command (the
terminal's foreground program, when it is not the shell) or idle; its
bell, copy mode, workspace, and how long since it wrote. Type to search
it (`inactive`, `running make`, a title); Enter goes to a pane, Tab ticks
several and Enter brings them to the focused pane as a deck of stacked
cards (`$mod+Shift+b` brings even one). `imux panes` prints the same.

`/` in COMMAND pulls up the pane search over whatever is on screen, as
Telescope's find_files does for files: every pane of the session, on any
workspace or view, in a Results box (the best at the bottom, by the
prompt, matched letters coloured), the prompt below it titled Find Panes
with how many match of how many, and beside them the pane on the row
drawn as it is, colours and all, its program never resized (its last
rows where it is taller than the box). A row says the workspace and the
pane's title, its program, folder and number at the right; typing
searches them all (`vim`, `~/src`, `logs`). Enter goes to the pane, on
its workspace; Esc puts the screen back as it was (`host find panes`).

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

## Errors and watches: the tree weighed by signals

A command that fails in a pane weighs on the tree until you clear it, so
you can see it from any workspace and follow it down to the pane.

- **What counts.** A command the pane's shell ran that exited non-zero,
  and the program a pane was opened on (`exec`, `popup`, a task of
  imux-dag) exiting non-zero. A terminal joins stdin, stdout and stderr
  on one pseudo-terminal and a command's exit status goes to its parent
  (the shell), never through the terminal, so imux asks the shell to say
  it: zsh, bash and fish opened in a pane get a prompt hook that writes
  OSC 133;D;<status> after each command (nothing for an empty line), as
  kitty, WezTerm and VS Code do. It goes in through the environment
  alone (zsh's `ZDOTDIR`, bash's `PROMPT_COMMAND`, fish's
  `XDG_DATA_DIRS`), each put back as the shell starts; your files are
  read as ever and never written. `service shell-integration off` in the
  config leaves shells as they are. A prompt that already writes OSC
  133;D (yours, or another tool's) is read the same way.
- **The weights.** A pane weighs its failures since it was last
  cleared; a container the sum of the panes under it; a workspace the
  sum of its panes, floating ones too.
- **How they show.** The workspace's number on the bar in the weight's
  colour with its count (`2✗3`), from the warning's colour at one
  toward the danger's at four and more; the pane's title with its count
  (`✗2`); and the lines of the pane and of every container above it
  (all but the workspace's root, which the bar's number is) in their
  weights' colours, the heavier outer ones over the inner, so the lines
  join from the workspace's edge down to the pane that failed.
- **Going there, clearing.** `]e` goes to the next pane with errors
  (switching workspace), `[e` to the one before; `Shift+c` clears the
  focused pane's (`:errors next`, `:errors previous`, `:errors clear`).
- **Watching for a line.** `:/ ERROR` watches every pane's output from
  now on (a regular expression, smart case, as `/` searches; `;` and
  all): a line that matches in a pane weighs on the tree as a failure
  does, in the info colour, `◆` and its count on the workspace's number
  (`3◆2`) and the pane's title, its lines and its containers' coloured
  where no failure is. Looking at the pane (focusing it) sees its
  matches; `]m` and `[m` go to the next and previous pane with unseen
  ones; `Shift+c` clears them with the errors. One watch at a time, a
  new one replacing it; `:/` alone (`:watch off`) stops it
  (`:watch PATTERN` is the same as `:/ PATTERN`).
- **For programs and agents.** `pane.failed` is published as a failure
  is seen (`{pane, code, from: "shell" | "exit", errors, workspace}`),
  and a pane's events stream gets `{"event": "failed", ...}`;
  `pane.errors` lists the panes with errors or unseen matches,
  `pane.clear_errors` clears one or all (`imux call pane.errors`).

## Use: panes, keys and commands ranked

imux keeps how much each pane, key chord and command is used, as
frecency: a score that grows with use and halves every four hours
without it (a pane used a lot last week ranks below one used a lot this
hour, as zoxide ranks folders). A pane counts a visit when the focus
stays on it at least half a second (a point, and a point a minute it
stays) and a little for each key typed into it (counted, never what was
typed); a chord a point each press, a command each run. It is kept with
the session (detach, restore) and published every ten seconds as
`usage.panes` for imux-store to keep; `imux call usage.read` answers it.

What it does:

- **Navigation.** `$mod+Ctrl+l` goes to the pane next more used on this
  workspace, `$mod+Ctrl+h` next less used (round from the end);
  `$mod+Ctrl+k` and `$mod+Ctrl+j` walk the session's ranking, switching
  workspace (`:rank more|less [session]`). Steps that follow each other
  walk the same ranking, so a visit on the way does not reorder it.
- **Search.** The pane search (`/`) lists the most used first with
  nothing typed, and puts the more used first of equal matches; so does
  the finder's Panes.
- **Colours.** An unfocused pane's title is brighter the more it is
  used, of its workspace's panes.
- **Drawing.** A little used pane (under a quarter of its workspace's
  most used) out of focus draws at most ten times a second while output
  pours into it, unless a signal weighs on it.
- **Tab.** `focus predicted`, where the model has learned nothing from
  here, goes to the workspace's most used other pane.

In a debug build (or `IMUX_PROFILE=1`, `:instrument on`) every command
run (`ctm.command`), a pane's action (`ctm.act`) and imux's host
commands (`imux.host`) are timed spans with the rest
([performance](performance.md)): `perf.hot` names the slow ones.

## The operator: what you do, learned

imux learns how you work, to show you where time goes, to tip you to a
key for what you do the slow way, and to predict your next action. It
counts every action you take and how you took it: a key, the mouse, the
menu, the command line (the line as you typed it) or a finder. What you
type into a program, a terminal in INPUT, is never seen. Commands a
script, a host or an extension runs are not yours and do not count. It
is on by default; `operator off` in the config stops it, nothing
learned or published.

From your actions:

- **The next action, two ways.** A Markov chain over your actions (its
  transition probability matrix, counted as one follows another) and a
  hidden Markov model: six hidden states you move through, never named,
  each with a probability of every action, fitted with Baum-Welch to
  your last 400 actions whenever you pause a second after 25 new ones
  (never on a key). Its guess is the forward filter's belief of where
  you are, carried a step through the transition matrix and emitted.
  Before an action is learned, each guess is judged against it, so their
  accuracy shows.
- **Slow paths.** An action done by the menu, the mouse or the command
  line that has a key. After three, a tip names the key on the command
  line (`tip: s is split v (done by menu 3×)`), once for each action and
  at most one every five minutes; `hints off` silences tips.
- **Slips.** A key bound to nothing, an Esc within two seconds of an
  action, an undo, a mode entered and left without acting in it.
- **Waits.** From the focus landing on a pane to your first action
  there, and from a pane failing to the focus reaching it (medians);
  the time spent in each mode.
- **The mouse.** Clicks, right clicks, wheel turns and drags by what
  they land on (a pane, a tab, a workspace, the menu), and how far it
  travels between clicks.

`:stats` shows it all as charts under the model's levels: the next
action by the hidden Markov model and by the chain, each with its
record, and where time goes. It is kept with the session. Every ten
seconds the actions since are published as `operator.events` (each
one's kind, what, how, mode and milliseconds) for imux-store to keep,
and `imux call operator.read` answers the whole report, the model's
transition matrix and belief included, for agents.

## The bar, the command line and the menu

![The menu](img/menu.svg)

The bar at the top holds `IMUX` (the workspace menu), the workspaces,
the mode you are in (`COMMAND`, `INPUT`, `VISUAL › SCROLL`), and at its
right end the extensions' segments and the clock.

Each pane has a status line on its last row, as lualine draws Neovim's:
the focused pane's whole, every other pane's faint (its directory). Every
pane keeps the row, so the focus moving never resizes a program. Left to
right it shows the mode, the git branch of the pane's directory with its
changes (`+1 ~4 -2`: files added, changed, deleted), the directory, what
the pane says of itself; at the right end the keys likely next, the
program, its host when it is another, and where the cursor is (`42%
120:4`, its line counted from the scrollback's first).

The status line is the command line too: `:` types over it, a message
shows on it, keys pending show on it, and Esc gives the status back. With
no status line (`statusbars off`) the command line is the screen's last
row, shown only while in use.

The config chooses what it shows (`default.config` has these commented
out):

```
statusline mode git path status | keys program host position
statusbars focused        # all, focused or off
```

A segment the config names that is none of these is a plugin's
(`imux::segment`, [scripting](scripting.md)).

`Shift+n` (COMMAND and VISUAL, or `:numbers [on|off]`) shows the focused
terminal's line numbers in a gutter on its left, as Neovim's `number`
with `relativenumber`: the cursor's line by its number in the scrollback,
every other by how far it is from it, for a count in copy mode (`12k`).
`numbers on` in the config numbers every pane from the start.

### A pane's own keys and commands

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
`:gs`, offered first among the command line's completions. One pane can
have its own while it runs: `:bind ctrl+g pane send make\n`, `:unbind
ctrl+g`, `:define t pane send cargo test\n` (a script: `imux::command`
with the same lines). The KEYS menu lists them under "This pane's own".

`:` (COMMAND) types a command on the command line, as Neovim's
does: Tab and Shift+Tab step through the completions, Up and
Down recall the commands run before (those beginning with what is typed),
`Ctrl+w` cuts a word, `Ctrl+u` the line, `Ctrl+c` or Esc cancels. Neovim's
names work: `:q` closes the pane (the session ends with the last), `:qa`
ends it all, `:sp` and `:vs` open a pane below and beside, `:bn` and `:bp`
go to the next and previous pane, `:tabnew`, `:tabn`, `:tabp`, `:tabc`
make, cycle and close workspaces, `:term` opens a terminal, `:h` help,
`:ls` the panes. `:!make test` (or `exec make test`) runs a line where
the focused pane runs: on its host over `ssh -t` when it is on another,
else in its directory, in a pane of its own. The leader's panel (Space in COMMAND, `$mod+Space` from any mode)
slides up from the foot, the same on every pane.

The `IMUX` at the bar's left end opens the menu, the one there is
(`$mod+Shift+m`, or a right-click on a pane, which focuses it first):
PANE, the active pane's keys, modes and commands (split, float, send to
a workspace, its VIEW); WORKSPACES; MODES: every mode with the key that
enters it, COMMAND (Esc), INPUT (`i`), VISUAL (`v`, a terminal's
scrollback under it: `VISUAL › SCROLL`), RESIZE (`r`) and the config's
own modes; the one on is marked; KEYS, every key by mode; and
SESSION: Detach, and Kill session, which ends every program in it (as
`imux kill -t NAME` does from outside); and HELP. The item chosen says
on the bottom row what it runs (`:split v`) and its key, so the menu
teaches both. `/` searches the whole menu, as a command palette: `spl`
finds the splits wherever they are, by label, place, command or key;
Enter runs the one on, Esc goes back.

New to it? Until a first `$mod` key, the bottom row says the keys to
begin with (`hints off` in the config silences it), and `:tour` (HELP ›
Learn) walks through five steps a key at a time: open a terminal, split,
move the focus, go to a workspace, INPUT.

The mouse goes to a program that asked for it (vim, htop, less with
`--mouse`); hold Shift for imux's own (focus, tabs). Otherwise the wheel
scrolls back, or sends arrows to a full-screen program. A copy (OSC 52)
reaches every attached terminal's clipboard. A pane closes when its program exits; the session ends with the last.

## Modes, timers and chained commands

![COMMAND mode and the command line](img/command.svg)

COMMAND, INPUT and VISUAL are built in; RESIZE is the default config's
own, and a config defines more. The default config shows the built-in
modes' keys commented out: copy a line into your config, inside its
`mode` block (`mode "command"`, `mode "input"`, `mode "visual"`), and
change it. A mode stays as the focus moves, but INPUT, which ends: the
pane the focus comes to starts in COMMAND.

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

A `bindsym` can bind a sequence of keys, as Neovim maps them: the keys
are the words before the first that begins a command (`bindsym
bracketright e errors next` is `]` then `e`). A key that begins a
sequence and has its own binding too (`]`, focus next) waits
`timeoutlen` (400 ms) for the rest, and runs its own when another key
or none comes.
