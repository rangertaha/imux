# ctm-core

ctm-core is the pure core of ctm: the tree of workspaces, containers
and panes and the commands that change it, keys and keymaps read with
vim's grammar, the config in i3's grammar, and a model of what follows
what. It depends on `serde` and `slotmap` only, with no terminal and no
runtime, so every change of state is a function tested without a
screen. Most applications use it through the `ctm` crate, which
re-exports its modules and adds the terminal, the chrome and the
`Component` trait; [ctm-app](ctm-app.md) runs such an application.

![ctm-core's modules by what they are about; ctm re-exports them](../diagrams/crate-ctm-core-modules.svg)

| module | what it holds |
|---|---|
| [`tree`](#tree-workspaces-containers-panes) | `Tree`, its nodes, layouts, directions, the invariants |
| [`ops`, `moves`, `floating`, `scope`](#changing-the-tree) | the methods that change the tree, one a command |
| [`note`](#note-what-a-command-did) | `Note`: what a command on the tree did, or why it did nothing |
| [`command`](#command-everything-by-name) | `Command`: every command, read from its text and written back |
| [`keys`](#keys-chords-and-mod) | `Key`, `Chord`, `ModKey` |
| [`keymap`](#keymap-a-component-s-modes-and-keys) | a component's modes and keys, and the `Reader` that reads them |
| [`line`](#line-a-line-being-typed) | `LineEdit`, `Recall` |
| [`config`](#config-i3-s-grammar) | `Config`: keys, modes, the leader, settings, colours |
| [`include`](#include-files-read-in-place) | `include` lines, files read in place |
| [`duration`](#duration-a-length-of-time) | a length of time as a person writes one |
| [`model`, `hmm`, `operator`, `usage`](#what-you-do-model-hmm-operator-usage) | what follows what, learned as you work |
| [`trace`](#trace-spans) | spans, timed and linked, switched on at run time |

The crate's own example, the start of every use of it:

```rust
use ctm_core::command::Command;
use ctm_core::config::Config;
use ctm_core::tree::{Layout, Tree};

// Two panes side by side, the second split to put a third below it.
let mut tree = Tree::new();
let first = tree.new_pane();
tree.insert_pane(first);
let second = tree.new_pane();
tree.insert_pane(second);
tree.split(Layout::SplitV);
let third = tree.new_pane();
tree.insert_pane(third);
assert_eq!(tree.panes().len(), 3);
assert_eq!(tree.focused(), Some(third));

// A command by its text, and a config by i3's grammar.
let command: Command = "focus left".parse().unwrap();
assert_eq!(command.to_string(), "focus left");
let config = Config::parse("bindsym $mod+Return open\nbindsym $mod+q kill");
assert!(config.is_ok());
assert!(Config::parse("bindsym $mod+Return no-such-command").is_err());
```

## tree: workspaces, containers, panes

`Tree` is a composite over an arena (a `slotmap::SlotMap`), as i3 keeps
its windows. A workspace has a root container. A container lays its
children out as a split, as tabs, as a stack, as cards or as a
carousel, and remembers which child was last focused. A leaf holds one
pane. A pane can instead float over its workspace's tiling. Nothing in
the tree knows what a pane shows or how big the screen is: direction
needs no geometry, only the tree.

![A Tree: workspaces, each a root container; containers hold nodes; leaves hold panes; floats sit beside](../diagrams/crate-ctm-core-tree.svg)

| type | what it is |
|---|---|
| `Tree` | every workspace's nodes in one arena, which workspace shows, the focus history, the locked panes |
| `NodeId` | a node: a container, or the leaf of a tiled pane. Generational, so an id kept after its node went names nothing |
| `PaneId` | a pane, numbered from 1; `get()` gives the number |
| `NodePath` | a node's place by number: its workspace, then its place (from 1) at each level. Written out (`1234`) it is the digits typed in COMMAND to go to it; `label()` is its last step |
| `Node` | `parent`, `weight` (its share beside its siblings, `Tree::MIN_WEIGHT` 0.25 to `Tree::MAX_WEIGHT` 6.0) and `kind` |
| `Kind` | `Pane(PaneId)` or `Container(Container)` |
| `Container` | `layout`, `children`, `focus` (the child last focused), `label`, `last_split` (to go back to), `locked`, `room` |
| `Workspace` | `root`, `name`, `fullscreen`, `floating`, `float_focus`, `scope` (the focused container), `layout` (for the next window on an empty one) |
| `Float` | a floating pane: `pane`, `x`, `y`, `w`, `h` in hundredths of the tiling area, and `back` (where it was tiled) |
| `FocusState` | where the focus is everywhere, kept to be put back (`focus_state`, `restore_focus`) |
| `Invalid` | why a tree breaks its invariants |

`Layout` names i3's layouts and ctm's own. `name()` is the scope
line's word, `long_name()` a list's, `keys_word()` the word a config
binds a container's own keys with:

| `Layout` | shows | `layout …` | `keys_word()` |
|---|---|---|---|
| `SplitH` | side by side | `splith` | |
| `SplitV` | one above another | `splitv` | |
| `TabbedH` | one child, under a row of tabs | `tabbed` (`tabbed h`, `tabbed top`) | `tabbed` |
| `TabbedV` | one child, a column of tabs on its left | `tabbed v` (`tabbed left`) | `tabbed-v` |
| `TabbedB` | one child, over a row of tabs | `tabbed bottom` | `tabbed-bottom` |
| `TabbedR` | one child, a column of tabs on its right | `tabbed right` | `tabbed-right` |
| `Stacking` | one child, under a stack of titles | `stacking` | `stacking` |
| `Cards` | one child open, the titles before it above, after it below | `cards` | `cards` |
| `Carousel` | one child in the middle, the titles before it left, after it right | `carousel` | `carousel` |

`Layout::ALL` lists them in the order the settings cycle through;
`axis()` gives the `Axis` (`Horizontal` or `Vertical`) its children run
along, `is_split()` whether it shows every child, `Layout::split(axis)`
the split along an axis. `Direction` is `Left`, `Right`, `Up` or
`Down`: `axis()`, `forward()` (right and down), `word()` (`left`), and
`Direction::ALL` in the order `h j k l` names them.

The queries most code needs:

| method | gives |
|---|---|
| `Tree::new()` | one empty workspace, numbered 1 |
| `new_pane()` | a fresh `PaneId` (not yet placed) |
| `focused()` | the focused pane |
| `current()`, `previous()` | the workspace showing, the one before |
| `workspaces()`, `workspace(n)`, `current_workspace()` | workspaces by number |
| `panes()` | every pane, each workspace's tiled before its floating |
| `tiled(n)` | workspace `n`'s tiled panes, in tree order |
| `node(id)`, `container(id)`, `pane_at(id)`, `leaf(pane)` | a node, its container, its pane, a pane's leaf |
| `parent(id)`, `place(id)`, `ancestors(id)` | up the tree |
| `panes_under(id)`, `containers()` | down it |
| `path_of(id)`, `node_at(path)` | between nodes and `NodePath`s |
| `workspace_of(pane)`, `workspace_of_node(id)` | the workspace a pane or node is on |
| `float(pane)`, `float_of(pane)` | a floating pane's place |
| `nesting()` | how deep containers go below a root |

Every method keeps the invariants `check()` states: a property test
holds them over random sequences of commands, and a stored tree must
meet them to be read back. `check_size()` refuses a stored tree past
`MAX_DEPTH` (64 levels) or `MAX_NODES` (4096 nodes); `MAX_NESTING` (10)
is how deep containers may go below a root. `tidy()` keeps the tree as
i3 keeps it: an empty container goes, and a redundant split gives way
to its children (i3's `tree_flatten`); a container of one stays. `is_minimal()` says whether `tidy` would change nothing.
`Tree::WORKSPACES` is 10.

A tree is `Serialize` and `Deserialize`, keys and all, so tables keyed
by node still name the same nodes after a restore.

## Changing the tree

Each command on the tree is a method of `Tree`, beside what it is
about: `ops.rs` opening, closing, splits, layouts, resizes, folding and
workspaces; `moves.rs` focus and moves by direction, as i3's `tree.c`
and `move.c` do them; `floating.rs` the floating layer; `scope.rs` the
focused node. Most return `Option<Note>`: what happened, for the caller
to word.

```rust
use ctm_core::note::{Note, What};
use ctm_core::tree::{Direction, Tree};

let mut tree = Tree::new();
let a = tree.new_pane();
tree.insert_pane(a);
let b = tree.new_pane();
tree.insert_pane(b);
assert_eq!(tree.tiled(1), [a, b]);
// b has the focus: moved left, it swaps places with a.
assert_eq!(
    tree.move_direction(Direction::Left),
    Some(Note::Swapped(What::Pane, Direction::Left))
);
assert_eq!(tree.tiled(1), [b, a]);
```

| method | the command it is |
|---|---|
| `insert_pane(pane)` | `open`: a new pane after the focused node, where i3 opens a window, and the focus on it |
| `insert_pane_toward(pane, dir)` | a pane popped out toward `dir` of the focused pane |
| `kill()`, `close_pane(pane)` | `kill`: the focused node, or one pane |
| `split(layout)` | `split h`, `split v`: where the next pane opens |
| `set_layout(arg)` | `layout …` (`LayoutArg::Default`, `ToggleSplit`, `Set(layout)`) |
| `resize(dimension, grow)`, `resize_even()` | `resize grow\|shrink width\|height`, `resize even` |
| `fullscreen_toggle()` | `fullscreen toggle` |
| `collapse()`, `expand()`, `fold_toggle()`, `fold_all(fold)` | `collapse`, `expand`, `fold toggle`, `collapse all`, `expand all` |
| `goto_workspace(n)`, `back_and_forth()` | `workspace N`, `workspace back_and_forth` |
| `focus_direction(dir)`, `focus_toward(dir, wrap)` | `focus left` … (`focus_direction` always wraps; `focus_toward` as `focus_wrapping` says) |
| `focus_cycle(forward)`, `focus_pane_cycle(forward)` | `focus next\|prev`, `focus pane next\|prev` |
| `move_direction(dir)` | `move left` …: swap, go into a container, leave one, as i3 does |
| `move_to_workspace(n)` | `move container to workspace N` |
| `focus_parent()`, `focus_child()` | `focus parent`, `focus child` |
| `focus_child_numbered(n)`, `focus_sibling(which)` | `focus child N`, `focus sibling next\|prev\|first\|last` |
| `toggle_floating()`, `focus_mode_toggle()` | `floating toggle`, `focus mode_toggle` |
| `add_float`, `float_set`, `float_to`, `tile_back` | a floating pane placed, sized, moved, tiled again |
| `set_locked(id, locked)`, `set_pane_locked(pane, locked)` | a container or a pane locked in its place, as `lock` does |
| `name_workspace(n, name)`, `label_container(id, label)` | `rename workspace to`, `label` |

`scope()` gives the focused node as a `scope::Focus` (`Floating(pane)`
or `Node(id)`); `scope_line()` the path from the workspace to the focused
pane as `ScopePart`s, what the bar shows. Larger moves work on
`ops::Shape` (panes in splits and tabs, made already) and `ops::Spot`
(where panes stood, to put them back): `pane_shape`, `shape_of`,
`insert_shape_toward`, `insert_shape_beside`, `insert_shape_below`,
`spots_of` and `put_back`, which the map's yank, delete and put use.

The rules for focus and move by direction are written at the top of
`moves.rs`; [Layouts](../start/layouts.md) shows them from the keys.

## note: what a command did

A tree's method returns a `Note` instead of text, so a test asserts on
what happened and the manager, which knows the panes' names and the
`$mod` key, words it.

| `Note`s | about |
|---|---|
| `NoPane(dir)`, `NoNode`, `AtEdge(dir)`, `TopOfTree`, `FloatingHasFocus`, `FullscreenHasFocus` | focus and moves that went nowhere |
| `ScopeContainer(id)`, `ScopePane(pane)` | the focused node changed |
| `Swapped(what, dir)`, `MovedInto(what, dir, layout)`, `MovedOut(what, dir)`, `Wrapped(what, dir, axis)` | a node moved |
| `RootDoesNotMove`, `PaneLocked`, `InLockedGroup` | a move refused; `refused()` is true for the two locks |
| `CannotSend`, `AlreadyOn(n)`, `Sent(what, n)` | sending to a workspace |
| `FloatAt(x, y)`, `FloatSize(w, h)`, `Floated`, `Tiled`, `FloatingNoLayout` | the floating layer |
| `FocusTiling`, `FocusFloating`, `NoTiled`, `NoFloating` | focus between the layers |
| `LayoutSet(on_container, layout)`, `Split(layout, on_container)` | layouts and splits |
| `Resized(whose, weight)`, `NothingToResize`, `Even` | resizes; `Resized` says `Pane`, `Container` or `Ancestor` |
| `Folded(n)`, `Unfolded(layout)`, `FoldedAll(n)`, `UnfoldedAll(n)`, `NothingToFold`, `AlreadyFolded`, `NotFolded` | folding |
| `Killed(panes, as_container)` | what `kill` closed |

`What` is `Pane` or `Container`: the kind of node a command acted on.

## command: everything, by name

A key binding, the picker, the command line, the leader, a binding
mode and the map all name the same `Command`s, in i3's words where i3
has them. A command is read from its text (`FromStr`) and written back
as its canonical text (`Display`), which is also its name in the
model's chain of commands. Text that is no command is a
`CommandError`.

```rust
use ctm_core::command::Command;

let command: Command = "layout tabbed; mode \"default\"".parse().unwrap();
assert!(matches!(command, Command::Chain(_)));
assert!("no-such-command".parse::<Command>().is_err());
```

Commands are chained with `;`, as i3 chains them; a `;` inside double
quotes, or after `\`, is the command's own. A command that takes the
rest of the line as its text (`notify`, `label`, `describe`, `startup`,
`watch`, `cmdline`, `pane`, `pane-cmdline`, `bind`, `define`, `unbind`,
`/`, `!`) is never cut. `command::parts(text)` cuts a line as a chain
would, for a host to read each part as its own or ctm's;
`command::unquoted` takes the quotes off a quoted whole.

| text | does |
|---|---|
| `focus left\|right\|up\|down` | the pane that way (with a container focused, the node) |
| `focus parent`, `focus child` | up a level, down a level |
| `focus child N` | the focused container's child N (from 1) |
| `focus sibling next\|prev\|first\|last` | the focused node's sibling (also `focus next sibling`) |
| `focus next\|prev` | i3's: along the focused node's container |
| `focus pane next\|prev` | the next tiled pane in tree order, round the end |
| `focus mode_toggle`, `focus floating`, `focus tiling` | between the tiling and the floating layer |
| `focus back`, `focus forward` | the jump list, as vim's Ctrl+o and Ctrl+i |
| `focus predicted` | the pane the model finds likeliest next |
| `move left\|right\|up\|down` | moves the focused node |
| `move container to workspace N` | sends it there (`number N` too) |
| `workspace N` | 1 to 10 (`number N` too) |
| `workspace back_and_forth\|predicted\|next\|prev\|new` | the one before, the likeliest, round the numbers, the first free |
| `rename workspace to NAME` | names the workspace showing |
| `split h\|v` | `horizontal`, `vertical` too |
| `layout default\|toggle split\|splith\|splitv\|tabbed …\|stacking\|cards\|carousel` | the focused container's layout |
| `kill` | closes the focused node |
| `resize grow\|shrink width\|height`, `resize even` | sizes |
| `floating toggle`, `fullscreen [toggle]` | |
| `mode NAME`, `mode --once NAME` | a binding mode; `--once` for one key, then back |
| `pass` | the next key to the program as typed, a `$mod` key too |
| `open [COMPONENT]` | a new pane, of the default component when none is named |
| `collapse`, `expand`, `fold toggle`, `collapse all`, `expand all` | vim's folds on the tree |
| `undo` | brings back what the last `kill` closed |
| `yank`, `delete`, `put [before]` | the register: a node copied or taken out, then placed |
| `scroll up\|down [N\|half\|page]` | the focused pane's history |
| `restore` | the last session |
| `label [TEXT]`, `describe [TEXT]`, `startup [SCRIPT]` | the focused node's name, description, startup script |
| `picker [start\|open\|launch\|commands\|GROUP]` | the picker, on a tab |
| `map`, `settings`, `explore` | the map, the focused node's settings, the files (`Ex`, `Explore`, `Lex` …) |
| `explode`, `implode`, `explode toggle` | the tree drawn exploded, or back |
| `set [NAME [VALUE]]` | a setting, as vim's `:set` |
| `help`, `tour`, `tour stop` | the keys; a guided tour |
| `stats`, `metrics`, `monitor` | the model, the debug metrics, the running panes |
| `leader`, `menu`, `menu workspace` | the which-key panel, the menu |
| `cmdline [TEXT]`, `pane-cmdline [TEXT]` | the global command line, a pane's own, with text typed |
| `close workspace` | every pane of the workspace showing |
| `tab next\|previous` | the nearest tabbed container's tabs |
| `statusbar`, `numbers [on\|off]` | the focused pane's status bar, its line numbers |
| `lock` | locks what the scope is on, or unlocks it |
| `errors next\|previous\|clear` | panes whose programs failed |
| `watch PATTERN`, `watch off`, `/ PATTERN`, `/` | every pane's output watched |
| `matches next\|previous` | panes with matches of the watch not seen |
| `notify [info\|warn\|error] TEXT` | a notice; `low`, `normal`, `warning`, `err`, `critical` read too |
| `notices`, `notices clear`, `notices go N` | the notices posted |
| `rank more\|less [session]` | the pane used next more or less, by frecency |
| `timer [+TIME\|-TIME] [LINE]`, `timer cancel` | a timer over the screen, counting up (`+`) or down (`-`); `stop` too |
| `bind KEY COMMAND`, `unbind KEY`, `define NAME COMMAND` | the focused pane's own keys and commands |
| `host TEXT`, `exec LINE`, `!LINE` | handed to the host (imux runs `exec` in a pane) |
| `pane LINE` | runs a line in the focused pane's component |
| `exit`, `nop` | asks the host to end; nothing (to unbind a key) |

The command line also takes Neovim's names, read before the rest:

| vim | is |
|---|---|
| `q`, `quit`, `clo`, `close` | `kill` |
| `qa`, `qall`, `quitall`, `qa!`, `qall!` | `exit` |
| `sp`, `split`, `new` | `split v; open` |
| `vs`, `vsplit`, `vne`, `vnew` | `split h; open` |
| `bn`, `bnext` / `bp`, `bprev`, `bprevious`, `bN`, `bNext` | `focus pane next` / `prev` |
| `tabn`, `tabnext` / `tabp`, `tabprevious`, `tabN`, `tabNext` | `workspace next` / `prev` |
| `tabnew`, `tabe`, `tabedit`, `tabc`, `tabclose` | `workspace new`, `close workspace` |
| `term`, `terminal`, `ter` | `open` |
| `h` | `help` |
| `ls`, `buffers`, `files` | `host panes` |

`command::WORDS` lists every word a ctm command starts with, and
`is_word(word)` tests one: no host, script or extension may name a
command of its own with one, since the command line reads ctm's first.
`Command::action()` names the kind of step a command is (`focus`,
`move`, `split`, `command` …), what the model observes.

The argument types are public too: `FocusArg`, `Sibling`, `ScrollBy`,
`WorkspaceArg`, `PickerTab`, `TimerArg`, `TimerSpan` (`TimerSpan::parse("-1h30m")`),
`Level` (`Info`, `Warn`, `Error`), `NoticesArg`, `ErrorsArg`, and from
`ops`, `LayoutArg` and `Dimension`. What each command does from the
keyboard is in [Using imux](../usage.md).

## keys: chords and $mod

A `Chord` is one key with its modifiers, as a binding names it and as
the terminal sends it: `modifier` (`$mod`), `ctrl`, `alt`, `shift` and
`key`. It is written as i3 writes it, modifiers then the key, joined by
`+`:

```rust
use ctm_core::keys::{Chord, Key};

let chord: Chord = "$mod+Shift+h".parse().unwrap();
assert!(chord.modifier && chord.shift);
assert_eq!(chord.key, Key::Char('h'));
assert_eq!(chord.to_string(), "$mod+Shift+h");
// An upper-case letter is the letter with Shift, as a terminal sends it.
assert_eq!("H".parse::<Chord>().unwrap(), Chord::plain(Key::Char('h')).shifted());
```

The modifiers read are `$mod`, `Ctrl` (`Control`), `Alt` (`Mod1`) and
`Shift`, in any case. `$mod+plus` is the plus key. A `Key` is a
character, `F(1)` to `F(12)`, or one of the named keys. A config may
also give a key by its X11 name:

| names | key |
|---|---|
| `Return`, `Enter` / `Escape`, `Esc` | Enter / Esc |
| `Tab`, `space`, `BackSpace`, `Delete`, `Insert` | those keys |
| `Left`, `Right`, `Up`, `Down`, `Home`, `End` | those keys |
| `Prior`, `PageUp` / `Next`, `PageDown` | Page Up / Page Down |
| `comma` `period` `colon` `semicolon` `question` `slash` | `,` `.` `:` `;` `?` `/` |
| `plus` `minus` `equal` `bracketleft` `bracketright` `backslash` `bar` `grave` | `+` `-` `=` `[` `]` `\` `\|` `` ` `` |
| `exclam` `at` `numbersign` `dollar` `percent` `asciicircum` `ampersand` `asterisk` `parenleft` `parenright` | `!` `@` `#` `$` `%` `^` `&` `*` `(` `)` |
| `underscore` `braceleft` `braceright` `quotedbl` `apostrophe` `asciitilde` `less` `greater` | `_` `{` `}` `"` `'` `~` `<` `>` |

A terminal sends characters, not keys, so a chord read from an event is
normalised: an upper-case letter is the letter with Shift, and with
`$mod` the characters over the digits (`!` … `)`) are the digits with
Shift. `can_arrive()` says whether a terminal can ever send a chord
(`Shift+comma` arrives as `<`, so it never does); a config refuses a
key that cannot. `typed()` is the character a chord types into a line,
`erases()` whether it is Backspace either way a terminal sends it.
`under_mod()` and `as_typed()` turn a chord into and out of the `$mod`
layer. `keys::shifted_char`, `lower_of` and `upper_of` are the
character helpers they use.

`ModKey` is what `$mod` is: `Alt`, held with the key (i3's `Mod1`), or
`Prefix(chord)`, a chord pressed before it as tmux's prefix is, for the
terminals and desktops that keep Alt. `set $mod Ctrl+a` makes it a
prefix; a prefix needs Ctrl or Alt. `name()` is how help shows it.

## keymap: a component's modes and keys

A component declares its modes as `Keymaps`: its name for `map`, and
its `ModeMap`s, the first the default. A mode has a name (`normal`),
the word shown for it (`NORMAL`), the `Border` its pane is drawn with
(`Single`, `Double`, `Thick`, `Rounded`), whether a number before an
action repeats it (`counts()`), whether a printable key no sequence
names is typed (`text()`), and its `Bind`s. A bind is a sequence of
chords, the action it names, the help, and its `Role`:

| `Role` | made by | does |
|---|---|---|
| `Act` | `Bind::act(keys, action, help)` | acts at once |
| `Motion` | `Bind::motion(keys, action, help)` | moves, alone or after an operator |
| `Operator` | `Bind::operator(keys, action, help)` | waits for a motion, then acts on what it covers |

`enters_mode(name)` marks a bind that puts the pane in another mode
(the leader's panel and the menu list it there); `titled(title)` gives
it a short title for the menu. The keys are written as `keys_of` reads
them: words split at spaces, each a chord (`g g`, `Ctrl+d Enter`); one
word that is a chord is that chord (`Ctrl+d`, `Esc`); else each
character is one (`zg`, `G`). The counter from `make example
NAME=tutorial-3`, through ctm's re-exports:

```rust
/// Its keys, by mode: each key names an action, said in the help.
fn keymaps(&self) -> Keymaps {
    Keymaps {
        component: "counter".to_owned(),
        // `counts()`: a number typed first comes with the action.
        modes: vec![ModeMap::new("normal", "NORMAL").counts().binds([
            Bind::act("k", "up", "count up"),
            Bind::act("j", "down", "count down"),
            Bind::act("r", "reset", "back to zero"),
        ])],
    }
}
```

A `Reader` turns keys into what they mean, a `Step`. A count before an
action repeats it (`5j`; `0` is a motion while no count is pending), a
prefix waits for the rest of its sequence (`g` then `g`), an operator
waits for a motion (`d3w`; the operator twice, `dd`, is the line, the
motion `keymap::LINE`), Esc cancels what is pending and Backspace steps
back through it.

![A Reader turns chords into Steps: a count, an operator, a motion, an Act](../diagrams/crate-ctm-core-reader.svg)

```rust
use ctm_core::keymap::{Bind, ModeMap, Motion, Reader, Step, keys_of};

let mode = ModeMap::new("normal", "NORMAL").counts().binds([
    Bind::motion("j", "row-down", "the row below"),
    Bind::motion("w", "column-right", "the column right"),
    Bind::operator("d", "hide", "hide what the motion covers"),
]);
let mut reader = Reader::default();
let mut last = Step::Pending;
for chord in keys_of("2d3w").unwrap() {
    last = reader.feed(&mode, chord);
}
let Step::Act(act) = last else { panic!("2d3w acts") };
assert_eq!((act.action.as_str(), act.count), ("hide", Some(2)));
assert_eq!(
    act.motion,
    Some(Motion { action: "column-right".to_owned(), count: Some(3) })
);
```

| `Step` | means |
|---|---|
| `Pending` | more is to come: a prefix, a count, an operator's motion |
| `Act(Act)` | an action: `action`, `count`, `motion` (for an operator), `text` (a typed character, action `type`) |
| `Unbound(keys)` | nothing is bound to the keys pressed, as written |
| `Typed(text)` | in a mode taking text, keys that began a sequence going no further, typed |
| `Cancelled` | what was pending was cancelled |

`Act::times()` is the count, else once. The reader's `is_idle()`,
`pending_text()` (`5d…`), `count()`, `operator()`, `pending()` and
`reset()` say and clear what is pending; `continuations(mode, reader)`
lists what can follow, for the which-key panel.

Every pane answers the same navigation. `navigation()` gives its binds,
which a component's default mode starts from; `row_navigation()` the
same without `h` and `l`, for a pane whose `h` and `l` close and open;
`Move::of(action, count, page)` turns a row motion into rows to go:

| keys | action |
|---|---|
| `j`, Down / `k`, Up | `row-down` / `row-up` |
| `gg`, Home / `G`, End | `first` / `last` (`G` with a count: that row) |
| Ctrl+d / Ctrl+u | `half-down` / `half-up` |
| Ctrl+f, PageDown / Ctrl+b, PageUp | `page-down` / `page-up` |
| `h`, Left / `l`, Right | `column-left` / `column-right` |

`lint(mode)` and `lint_keymaps(keymaps)` say what is wrong with a
mode's keys: a key both a binding and the start of a longer one, two
actions on one key, an action with no key, a sequence starting with a
digit where digits are counts. `keymap::NAVIGATION` names the motions
every default mode must have. `ModeMap::remap` puts a person's own key
for an action in place of the component's (the config's `map` lines).

## line: a line being typed

`LineEdit` is every line typed with a cursor in it: a finder's query,
the command line, a label, the chat, a search. One editor, so a key
edits the same everywhere, as readline's do. `key(chord)` takes a key
and says whether the line or the cursor changed; a key that goes
nowhere (Left at the start) is left to whatever else it does there.

| key | does |
|---|---|
| a character | goes in at the cursor |
| Backspace, Ctrl+h / Delete | erases the character before / after |
| Left, Right / Ctrl+Left, Ctrl+Right, Alt+b, Alt+f | a character / a word |
| Home, Ctrl+a / End, Ctrl+e | to either end |
| Ctrl+w | erases back to the space before |
| Alt+Backspace / Alt+d | erases the word before / after |
| Ctrl+u | erases back to the start |

```rust
use ctm_core::keys::{Chord, Key};
use ctm_core::line::LineEdit;

let mut line = LineEdit::of("split");
line.insert(" v");
assert_eq!(line.text(), "split v");
assert!(line.key(Chord::plain(Key::Backspace)));
assert_eq!(line.text(), "split ");
```

`of`, `set`, `clear` and `insert` change it as a whole; `text()`,
`cursor()` (a byte offset on a character's boundary) and `split()`
read it. `Recall` steps back through what was typed before into the
same line, as vim's command line does: only the lines that begin with
what was typed, and back to it at the end. `step(line, back, history)`
takes a step, `reset()` starts over after an edit, and
`Recall::key_of(chord)` reads Ctrl+Up and Ctrl+Down for a line whose
plain Up and Down move a list.

## config: i3's grammar

`Config` is what a config says: the `$mod` key, each mode's keys, the
leader's keys, workspace names, colours and the settings. It is read in
i3's grammar, a line at a time. A later line wins over an earlier one
for the same key, so a config read over the default changes it key by
key. A line that does not read is a `ConfigError` naming its number
(`line`, `why`), and nothing of that text is taken.

![A Config is read in layers: modes.config, default.config, yours, the os blocks, lines added at run time](../diagrams/crate-ctm-core-layers.svg)

| constant or method | is |
|---|---|
| `BUILT_IN_CONFIG` | `modes.config`: the keys of COMMAND, INPUT and VISUAL |
| `DEFAULT_CONFIG` | `default.config`: `$mod`, the containers' keys, RESIZE, the leader, the timer |
| `TMUX_KEYS` | the lines `keys tmux` reads: tmux's letters in COMMAND |
| `Config::default()` | the two above, read |
| `Config::empty()` | a config that binds nothing |
| `Config::parse(text)` | the default config with `text` read over it |
| `extend(&mut self, text)` | `text` read over this config, a `#` comment after a line taken off |
| `extend_lines(text)`, `extend_lines_for(what, text)` | lines made of commands (keys bound at run time, a script's), read as they are, after the `os` blocks; `_for` keeps one text per `what` |
| `with_setting(name, value)` | this config with one setting changed, as `:set` does |
| `settings()` | the settings `:set` changes, each a `Setting` (`name`, `value`, `choices`) |
| `binding(mode, chord)`, `mode_binding(mode, chord)` | what a key runs in a mode (`mode_binding` falls back to the `$mod` layer) |
| `sequence(mode, keys)` | whether a longer sequence goes on from `keys`, and what `keys` runs |
| `chords_of(command)`, `chords_in(mode, command)` | the keys bound to a command |
| `shadowed()` | the `$mod` keys taken from the programs in INPUT that a shell or an editor binds with Alt |
| `passes(program, chord)` | whether `passthrough` gives a program a `$mod` key |
| `binding_chord(chord)` | a key as `:bind` takes it; refused when no terminal sends it |
| `pane_min_size(component)` | a kind of pane's least width and height |
| `starting_channels()` | the context channels a session starts with: the config's, else `STANDARD_CHANNELS` (FDC3's eight) |
| `glyphs()` | the symbols sent a terminal that does not say: `glyphs`, else its system's |

`DEFAULT_MODE` (`default`, written `mode "command"` too), `INPUT_MODE`
and `VISUAL_MODE` are the built-in modes, `BUILT_IN_MODES` all three.
`mode_name` and `mode_word` give a mode's name as ctm keeps it and its
word on the bar. A kind of pane's keys are kept as the mode
`pane_mode(component)` (`pane:terminal`), a layout's as
`layout_mode(layout)` (`layout:tabbed`).

The lines a config reads:

| line | does |
|---|---|
| `set $mod Mod1` | `$mod` is Alt (`Alt` too), or a prefix: `set $mod Ctrl+a` |
| `set $name VALUE` | a variable, put in where `$name` follows |
| `bindsym KEY COMMAND` | a COMMAND key; `bindsym KEY KEY … COMMAND` a sequence (`bindsym bracketright e errors next`) |
| `bindsym KEY nop` | takes a key away |
| `mode NAME [--timeout TIME] [--colour #rrggbb] {` … `}` | a binding mode and its `bindsym` lines; back to the default after `--timeout`, the bar's chip in `--colour` |
| `tabbed bindsym KEY COMMAND` | a container's own keys, by its `keys_word()` (`tabbed-v`, `stacking`, `carousel` …) |
| `pane NAME {` … `}` | a kind of pane's own `bindsym` keys, `command NAME COMMAND` commands, `min_width`, `min_height` |
| `leader KEY … COMMAND`, `leader KEY … +NAME` | the leader's keys (Space, `$mod+o`), or a named group of them |
| `map COMPONENT.MODE KEYS ACTION` | a person's own key for a component's action: `map list.normal J row-down` |
| `passthrough PROGRAM [$mod+KEY …]` | the `$mod` keys a program has in INPUT, every one when none is named |
| `keys tmux` | tmux's letters in COMMAND |
| `workspace N NAME` | names workspace N |
| `theme NAME` | `tron` (the default), `amber`, `mono`, `light` (`THEMES`) |
| `client.ROLE #rrggbb`, `client.ROLE transparent` | a colour, or the terminal's own (`none`, `default` too) |
| `bar {` `position top\|bottom` `}` | where the bar is |
| `timer {` … `}`, `timer LINE` | the timer's `duration -25m`, `exec LINE`, `unlock KEY` (`none`), `colour #rrggbb`, `text TEXT` |
| `channel ID {` `name …` `colour …` `description …` `}` | a context channel; a colour is `#rrggbb` or one of FDC3's eight by name |
| `os nix\|win\|mac {` … `}` | lines for one system, read after the rest |
| `statusline SEGMENTS \| SEGMENTS` | a pane's status line, left and right: `mode`, `git`, `path`, `status`, `keys`, `program`, `host`, `position`, `percent`, or a plugin's own |
| a setting and its value | one of the settings below |

A `#` starts a comment at a line's start, or as a word of its own after
a space, outside quotes (`config::uncommented`): a colour (`#00e5ff`)
is not one.

The settings, each a line of its own and each changed by `:set` while
you work (`settings()` lists them with their values now):

| setting | values | default |
|---|---|---|
| `theme` | `tron`, `amber`, `mono`, `light` | `tron` |
| `statusbars` | `all`, `focused`, `off` | `off` |
| `lines` | `rounded`, `middle`, `edge` | `rounded` |
| `os` | `nix`, `win`, `mac` (`linux`, `windows`, `macos` … read too) | `nix` |
| `glyphs` | `unicode`, `basic`, `ascii` | the system's: `basic` on `win` |
| `option_as_alt` | `on`, `off` | `off` |
| `focus_wrapping` | `yes`, `no` (`on`, `off` read too) | `no` |
| `focus_border` | `box`, `lines` | `lines` |
| `focus_lines` | `heavy`, `thin`, `double` | `heavy` |
| `name_chip`, `mode_chip`, `compact` | `on`, `off` | `on` |
| `numbers`, `node_numbers`, `hints` | `on`, `off` | `off` |
| `operator`, `speculate`, `desktop-notices`, `input-history` | `on`, `off` | `on` |
| `default_pane` | a component's name: `terminal`, `iterm` | the application's default |
| `iterm_editor` | `imux`, `shell` | `imux` |
| `timeoutlen` | milliseconds, or a time (`400ms`, `1s`) | 400 |
| `min_width`, `min_height` | 1 to 500 | 1 |
| `editor` | a command, or `none` | none: `$VISUAL`, `$EDITOR`, then the first of nvim, vim, vi, nano |

`client.ROLE` names one of: `focused`, `selected`, `unfocused`,
`indicator`, `scope`, `bar`, `ground`, `tabs`, `heading`, `column`,
`text`, `muted`, `mode`, `danger`, `warning`, `ok`, `info`, `new`,
`target`, `rule.1` to `rule.4`, `series.1` to `series.5` (`config::Role`,
its `named`, `name` and `all`). A colour is an `Rgb`, read from and
written as `#rrggbb`.

A config that reads, each line of a kind above:

```text
set $mod Ctrl+a
set $term terminal
bindsym $mod+Return open $term
bindsym bracketright e errors next
mode "launch" --timeout 3s --colour #e0a030 {
    bindsym t open terminal; mode "default"
    bindsym Escape mode "default"
}
bindsym $mod+x mode "launch"
tabbed bindsym Left tab previous
pane "terminal" {
    bindsym ctrl+g pane send lazygit\n
    command gs pane send git status\n
    min_width 40
}
leader f +find
leader f o picker open
map list.normal J row-down
passthrough vim $mod+h $mod+l
workspace 2 mail
theme amber
client.focused #e0a030
client.bar transparent
bar {
    position bottom
}
timer {
    duration -25m
}
statusbars focused        # all, focused or off
os mac {
    option_as_alt on
}
```

The whole default config, with every built-in key commented, is
`crates/ctm-core/src/default.config` and `modes.config`. For using a
config rather than reading one in code: [Your config](../start/config.md),
[Using imux: Config](../usage.md#config), and [Keys](../keys.md) for how
the key layers fit together.

The parts of `Config` the settings fill are public fields with public
types: `ModKey`, `ModeOptions`, `Leader` (`Run(command)` or
`Group(name, keys)`), `BarPosition`, `Map`, `TimerConfig`,
`StatusLine` and `Segment`, `Bars`, `Lines`, `FocusLines`, `Glyphs`,
`Os`, `OsBlock`, `ChannelDef`. `opens_a_block(line)` and
`closes_block(line)` tell a writer of a config's text where its top
level is. `host_words` lets a host keep lines of its own: a top-level
line starting with one of them is put in `host_lines` for the host to
read (imux's `exec-service` and `service`).

## include: files read in place

`include` is i3's: a line that reads other files in its place. A
path is beside the including file unless it starts with `/` or `~`; a
`*` or `?` in its last part matches every file there that fits, in name
order. A `$variable` set before the line is known in the files, and one
they set is known after.

```text
include themes/ocean
include ~/.config/imux/conf.d/*.conf
```

`Config::parse` does not read files: the host calls
`include::expand(path, home)` first, which gives an `Expanded`: `text`
with every include put in, `origin(line)` (the file and line a line of
it came from, for an error to name), `files()` (every file read) and
`warnings` (an include that matched nothing). A file read already is
not read again, so two files that include each other end. Includes
nest 16 deep at most, and a file, or all of them together, over
`LARGEST` (4 MiB) is an error. `include::included(line)` gives the
pattern an `include` line names.

## duration: a length of time

`duration::parse(text)` reads a length of time the one way every part
of imux takes one (a config, a plan's timeout, an agent's budget): a
number, whole or not, then `ms`, `s`, `m`, `h` or `d`, seconds when
there is none, or several such added (`1h30m`). In a sum every term
names its unit. `duration::FORMS` is the forms, for an error to name:
`90s, 500ms, 10m, 1.5h, 1h30m, 7d or seconds`.

```rust
use std::time::Duration;
use ctm_core::duration;

assert_eq!(duration::parse("1h30m"), Ok(Duration::from_secs(5400)));
assert_eq!(duration::parse("90"), Ok(Duration::from_secs(90)));
assert!(duration::parse("soon").is_err());
```

A `timer` span is read the same way, but a number alone there is
minutes (`TimerSpan::parse("+10")` is ten minutes up).

## What you do: model, hmm, operator, usage

These hold what ctm learns as a person works. They are pure: states
and actions are text, the caller says when (in milliseconds), and
nothing here knows the tree. What they are for in imux is in
[Using imux](../usage.md#the-operator-what-you-do-learned) and
[ranking](../usage.md#use-panes-keys-and-commands-ranked).

**`model`.** One mechanism, a `Table` of counts, at several levels.
`Model` holds them for a session: `nodes` (a hidden Markov model whose
hidden states are the tree's nodes and whose observations are the
actions), `workspaces` (the same one level up), `commands` and `keys`
(plain Markov chains: which follows which), and the frecency books
below. A `Table` counts `start`, `transitions` and `emissions`;
`observe(state, action, learn)` counts a step, `next()` and
`following(from)` give the likeliest next states, `predict(from,
allowed)` the likeliest one allowed, and `decode(states, actions)` is
Viterbi. A step the model suggested itself (`model::PREDICT`) counts its
action but not its transition, so it never learns from its own
guesses. `stats(level, from)` gives a `LevelStats`, what `stats` shows.

```rust
use ctm_core::model::Table;

let mut commands = Table::default();
for command in ["split v", "open", "split v", "open", "split v"] {
    commands.observe(command, None, true);
}
assert_eq!(commands.next()[0].0, "open");
```

**`hmm`.** `Hmm` is a hidden Markov model of the person's actions: six
hidden states (`Hmm::STATES`), never named, each with a probability of
every action, learned from the actions alone. `fit(actions)` is
Baum-Welch from a fixed start, so the same actions always fit the same
model; `predict(recent)` is the forward filter over the latest actions,
carried a step through the transitions: the next action's
probabilities. It tells `Hmm::VOCABULARY` (48) actions apart, the rest
`hmm::OTHER`.

**`operator`.** `Operator` is what the person at the keyboard does:
every action and how it was taken (`Via`: `Key`, `Mouse`, `Menu`,
`Line`, `Finder`), never what is typed into a program. From them, the
next action two ways (its Markov chain and its `Hmm`, each guess judged
in a `Record` so their accuracy shows), slow paths (an action taken by
the menu, the mouse or the command line that has a key: `Slow`), slips
(a key bound to nothing, an Esc just after an action, an undo, a mode
left without acting), the time to act and the time in each mode
(`Waits`), and the mouse (`MouseUse`). `act`, `miss`, `escaped`,
`slip`, `mouse`, `focused`, `reached_failure` and `moded` record;
`predict`, `guesses`, `tip` and `stats` read; `take_unsent` gives the
`Event`s to publish.

**`usage`.** `Usage` is frecency: a score that grows with use and
halves every `HALF_LIFE_S` (four hours) without it, with the plain
counts beside it. `used(now)` adds a point, `visited(dwell_ms, now)` a
point and a point a minute focused, `typed(now)` a fiftieth of a point;
`score_at(now)` reads it. A `Book` keeps one per name, up to
`Book::MOST` (500), and `ranked(now)` lists them, the most used first.
ctm keeps one per pane, per key chord and per command: what ranks the
panes for `rank more|less` and orders the pane search.

```rust
use ctm_core::usage::Book;

let mut book = Book::default();
book.used("split v", 1_000);
book.used("split v", 2_000);
book.used("kill", 2_000);
assert_eq!(book.ranked(2_000)[0].0, "split v");
```

## trace: spans

Spans over the parts of the architecture, each a node of its graph
(`imux.loop`, `ctm.render`, `ctm.pane`), timed and linked to the span
it ran inside, for a store to keep and an agent to read back. Compiled
into every build and switched at run time with `trace::set_on`: off, a
span costs one load of a flag, no clock read and no allocation. imux
turns it on in a debug build, with `IMUX_PROFILE=1`, or with
`:instrument on`; see [Performance](../performance.md).

```rust
use ctm_core::trace;

trace::set_on(true);
{
    let _outer = trace::span("demo.outer");
    let _inner = trace::span_with("demo.inner", || "pane 3".to_owned());
}
let (spans, _dropped) = trace::drain();
let inner = spans.iter().find(|span| span.node == "demo.inner");
assert_eq!(inner.map(|span| span.path.as_str()), Some("demo.outer/demo.inner"));
trace::set_on(false);
```

A span is recorded when its guard drops. `span_with` takes the detail
as a closure, so it is only made while recording is on. `drain()` gives
the finished spans, each a `trace::Record` (`id`, `parent`, `node`,
`parent_node`, `path`, `detail`, `at_us`, `took_us`, `thread`), and how
many were dropped past `trace::HELD` (200,000) waiting to be drained.
