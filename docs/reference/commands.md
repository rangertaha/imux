# Commands

Every command of imux's own: typed after `:` on the command line,
bound to a key (`bindsym $mod+f fullscreen toggle`), chained with
`;` or `,`, or sent from outside (`imux cmd …`). Scripts and extensions add
their own, listed by `:` and Tab. How the command line works is in
[the bar](../guide/bar.md).

<!-- Made from i3tui's page: make i3tui-reference -->

| command | does |
|---|---|
| `focus left\|right\|up\|down`, `focus parent\|child`, `focus child N`, `focus sibling next\|prev\|first\|last`, `focus next\|prev`, `focus pane next\|prev`, `focus mode_toggle\|floating\|tiling`, `focus back\|forward`, `focus predicted` | The focus moved that way, up or down the tree, to a sibling, between the tiling and the floating layer, along the jump list (vim's Ctrl+o, Ctrl+i), or to the pane likeliest next. |
| `move left\|right\|up\|down` | Moves the focused node. |
| `timer [[+\|-]TIME] [LINE]`, `timer cancel` | A timer over the whole screen, taking every key until it is done, then `LINE` run where the focused pane runs (what is left out, the config's); `cancel` stops it, its line not run. |
| `move container to workspace N` | Sends the focused node there. `move window to` and `move to` work too, as in i3. |
| `workspace N`, `workspace back_and_forth\|predicted\|next\|prev\|new` | To workspace 1 to 10, the one shown before, the likeliest next, the next or the one before round the numbers, or the first free one (the empty one showing when the rest are in use). |
| `rename workspace to NAME` | Names the workspace showing. |
| `split h\|v` (`horizontal`, `vertical`) | Where the next pane opens, beside the focused one or below it. |
| `layout default\|toggle split\|splith\|splitv\|stacked\|cards\|carousel`, `layout tabbed [top\|left\|bottom\|right]` | The focused container's layout, its tabs on the side named. `stacking`, i3's name, works too. `cards` is a deck, one child open with the titles of those before it above and of those after it below. |
| `kill` | Closes the focused node. |
| `resize grow\|shrink width\|height` | The focused node made bigger or smaller that way. i3's amounts after it (`10 px or 10 ppt`) are read, the step imux's own. i3's `left\|right` is the width, `up\|down` the height. |
| `resize even` | The focused container's children given the same size. |
| `floating toggle` | The focused pane floated over the tiling, or put back in it. |
| `floating back` | A floating pane put back in the tiling where it floated from (beside the node it was next to), or a tiled one floated. imux's own: i3's `floating toggle` tiles a pane beside the focused one instead. |
| `fullscreen toggle` | The focused node over the whole screen, no border, or back. |
| `mode NAME` | Enters a binding mode; `default` leaves it. |
| `mode --once NAME` | Enters a binding mode for one key, then goes back to the mode it was entered from (INPUT, say): a key of its runs, any other key or Escape only goes back. |
| `pass` | The next key goes to the focused terminal's program as it was typed, a `$mod` key too (as vim's Ctrl+v takes the next key verbatim). |
| `open [COMPONENT]` (`term`, `terminal`) | A new pane, of the default component when none is named; `term` and `terminal` open a terminal. |
| `program NAME` | A new pane running program `NAME` from the program folders (a `bin/` beside the app, and each config `bin` line). |
| `collapse` | Folds the focused pane's split into tabs. |
| `expand` | Unfolds it. |
| `fold toggle` | Folds the focused pane's split, or unfolds the folded container above it (vim's `za`). |
| `collapse all` (true), `expand all` | Every container of the workspace folded, or unfolded (vim's `zM`, `zR`). |
| `undo` | Brings back what the last `kill` closed. |
| `yank` | Copies the focused node (a pane, or a container with its panes) into the register, for `put` to show elsewhere too. |
| `delete` | Takes the focused node out of the tree into the register, its panes running on, for `put` to place elsewhere. |
| `scroll up\|down [N\|half\|page]` | The focused pane's history, as the wheel scrolls it (a terminal's scrollback, in its reading mode); a line when no amount is given. |
| `put [before]` | Places what the register holds after the focused node (before it), on any workspace: the panes `delete` took, or the panes `yank` copied, the same ones running shown here too. |
| `restore` | Restores the last session. |
| `label [TEXT]` | Names the focused node, asking for the name when none is given. |
| `describe [TEXT]` | Gives the focused pane a description, never shown on the screen (`pane.list`, MCP's `list_panes` read it); without text, takes it away. |
| `startup [SCRIPT]` | Gives the focused pane a startup script, run in it each time it loads (its session or a layout bringing it back): a bash script's path, or a line of commands; without one, takes it away. |
| `picker [TAB]` | Opens the picker. |
| `map` | Opens the map of every workspace. |
| `settings` | Opens the settings of the focused node. |
| `config issues` (`config`) | Lists each line of the config read that is not used as written, its number and why: one that does not read, one read and not used, a key bound twice. |
| `explode`, `implode`, `explode toggle` (none) | The tree drawn exploded, each container outlined with a gap inside it and each pane boxed, or back as it was. |
| `set [NAME [VALUE]]` | A setting of the config set for this session and kept in the config file (as vim's `:set`); `set NAME` says its value, `set` alone offers them all. |
| `help` | Lists the keys. |
| `tour` | A short guided tour of the keys, a step at a time on the command line; `tour stop` ends it. |
| `stats` | Opens the model in a floating pane. |
| `metrics` | Opens the debug metrics in a floating pane, recording while it is open; again, closes it. |
| `monitor` | Shows the monitor, a row for each pane in progress in any workspace, at the tiling's top right; again, hides it. |
| `leader` | Opens the which-key panel. |
| `cmdline [text]` | Starts typing a command on the global command line, `text` (and a space) typed already: `cmdline layout save`. |
| `menu` | Opens the menu, the one there is, on the focused pane (as a right-click on it). |
| `menu workspace` | Opens the same menu, as a click on its name at the bar's left end does; kept for configs that name it. |
| `close workspace` | Closes every pane of the workspace showing. By hand it asks first (`confirm_kill`). |
| `tab next` / `tab previous` | The next or the previous tab of the nearest tabbed container (`gt` `gT`). |
| `statusbar` | The focused pane's status bar, pinned shown or hidden (`zS`). |
| `numbers [on\|off]` | The focused pane's line numbers (a terminal's, absolute on the cursor's row, relative on the others), the other way from how they show, or as said. |
| `errors next\|previous\|clear` | The panes whose programs failed since they were last cleared, the tree weighed by them: to the next or the one before (on whichever workspace), or the focused pane's cleared. |
| `watch <pattern>` (`:/ <pattern>` on the command line) | Every pane's output watched for it from now on, a line matching on a pane out of sight weighing the tree as a failure does, in its own colour; `watch off` (`:/` alone): nothing watched. |
| `notify [info\|warn\|error] <text>` | A notice posted, counted on the bar for every client, its level weighing the focused pane. |
| `notices`, `notices clear`, `notices go <n>` | The notices listed (the newest first), every one marked seen, or notice `n` seen with the focus on its pane. |
| `matches next\|previous` | To the next pane with matches of the watch not yet seen, or the one before (`]m`, `[m`). |
| `rank more\|less [session]` | To the pane used next more (or less) than the focused one, by frecency: on this workspace, or in the whole session (the menu's `n l`, `n h`; `n k`, `n j`). |
| `bind <key> <command>` | A key of the focused pane's own, before COMMAND's (a `$mod` key from any mode), while it has the focus. |
| `unbind <key>` | The focused pane's own key let go. |
| `define <name> <command>` | A command of the focused pane's own, `:name` while it has the focus. |
| `lock` | Locks what the scope is on, or unlocks it: an item stays in its place, a tiled pane stays in its place (others jump over it), a container moves and closes as one, its inside kept. In a locked group, unlocks the group. |
| `host <text>`, `exec <line>`, `ls` (`buffers`, `files`) | Hands `text` to the host as its own command, as a command line it does not know would (`host layouts`); `exec` runs a shell line there, and `ls` is `host panes`, the list of panes. |
| `pane-cmdline [text]` | Starts typing one of the focused pane's commands in its own box, `text` typed already (a query to change); the global command line for a pane with none. |
| `pane <line>` | Runs `line` in the focused pane's component, as its command box would (a `$mod` key that reaches a terminal pane). |
| `exit` | Asks the host to end. |
| `nop` | Nothing, to unbind a key. |
| `explore` | The files under the focused pane's directory, as a tree, a path picked typed into the pane (`:Ex`, as Neovim's). |
| `a; b`, `a, b` | Commands run one after another, as i3 chains them (`layout tabbed; mode "default"`, `exec a, focus left`). A `;` or `,` inside double quotes is the command's own. In a quoted name or text, `\"` is a quote and `\\` a backslash (`rename workspace to "say \"hi\""`). |

Vim's names work too, as their vim command does: `:q`, `:qa`, `:sp`,
`:vs`, `:tabnew`, `:tabnext`, `:bn`, `:Ex` and the rest.

**Next:** [settings](settings.md), or the [keys](../keys.md).
