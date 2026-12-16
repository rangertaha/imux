# ctm

ctm (the component tile manager) is an i3-style tiling framework for
terminal interfaces. A program registers its components, and ctm places
them: workspaces, containers in i3's layouts, panes, and a floating
layer, moved and focused as i3 moves and focuses them. Tree commands
hang on `$mod` keys and binding modes; every other key goes to the
component of the focused pane. imux is one program built on it; the
[gallery and the tutorial](../../ui-tutorial.rst) are others.

![ctm's screen: the bar, three panes, each with its frame and status line](../../img/ctm/screen.svg)

ctm depends on no application crate and no runtime: the program owns
the terminal and the loop ([ctm-app](../ctm-app.md) is a ready one).
Its pure half, the tree, the commands, the keys and the config, is
[ctm-core](../ctm-core.md), which ctm re-exports (`ctm::tree`,
`ctm::keymap`, `ctm::Command`, `ctm::Config`).

```{toctree}
:maxdepth: 1

Screen <screen>
Overlays <overlays>
```

- [The screen](screen.md): the bar, panes and their frames, the status
  line, the mode's letter, the focus's lines, the layouts and the
  floating layer, and the settings that change how they are drawn.
- [Overlays](overlays.md): what opens over the panes: the leader, help,
  the picker, the map, the menu, the command line, the settings, the
  explorer, the timer, choosers, and the one way every finder matches.

## The parts a program uses

| part | what it is |
|---|---|
| `Manager` | what a program holds: it takes events, draws the screen (`Manager::view`), runs commands (`Manager::command`) and gives back `Effect`s |
| `Component` | a pane's content: what it draws, its keys, what it asks for |
| `Components` | the registry: the components a program can open, by name |
| `Widget`, `WidgetPane` | a part of a pane with its keys; `WidgetPane` makes any widget a pane ([ctm-widgets](../ctm-widgets.md)) |
| `Outcome` | what a component asks for from a key or a click |
| `Effect` | what the manager asks of the program |
| `Theme` | the colours, by role; `THEMES` names the palettes |
| `State`, `persist` | the session kept and read back: the tree, the panes, what each component saved |
| `actions::Actions` | a widget's actions, each a key, its help and its handler in one place |
| `App`, `NoApp` | a program's own messages, typed (`Outcome::Send`, `Effect::Send`); `NoApp` has none |

### A component

A component draws the inside of its pane; the border, the title and the
status line are ctm's.

```{literalinclude} ../../../crates/ctm-app/examples/tutorial-1.rs
:language: rust
:start-after: "// [tutorial:component]"
:end-before: "// [/tutorial:component]"
```

`Component` has many more methods, each with a default, so a component
says only what it has:

| method | what it says |
|---|---|
| `title` | its title (required) |
| `render` | draws into the pane's inside (required) |
| `keymaps`, `act` | its modes and their keys, and what each action does |
| `click`, `select`, `released`, `scroll`, `mouse` | the mouse: a click, a selection, the wheel, or every mouse event for a program that reads them |
| `raw_keys`, `key`, `paste`, `takes_paste` | keys and pastes taken whole, as a terminal takes them |
| `commands`, `complete`, `run` | its own commands for the command line, with completions |
| `status`, `position`, `hints`, `legend` | what its status line, help and the leader show of it |
| `progress`, `running`, `badge`, `failures`, `matches`, `bar_word` | what the bar shows of it: a progress bar, a clock, a dot, counts |
| `menu`, `subject` | its entries in the menu, and what it is about |
| `has_items`, `focus_item`, `enter_items`, `move_item`, `lock_item`, `item_name` | items inside it the focus moves among, as among panes |
| `min_size`, `wanted_height`, `fits`, `margin` | the room it needs |
| `text`, `text_rows`, `text_key`, `cursor_value` | its text, for search, copy and the finders |
| `animating`, `stale`, `drawn_key`, `settling` | when it must be drawn again |
| `report`, `metrics` | what it saves with the session, and counters for `metrics` |
| `foreground`, `cwd`, `host`, `remote` | the program it runs, its directory, where it runs |
| `ended`, `hidden`, `focus_lost`, `take_selection`, `watch` | its life: ended, hidden behind another, the focus gone, a selection popped out, a pattern watched |

The [tutorial](../../ui-tutorial.rst) adds these a step at a time, from
one line of text to a pane with modes, items and a menu.

### The registry

```{literalinclude} ../../../crates/ctm-app/examples/tutorial-1.rs
:language: rust
:start-after: "// [tutorial:components]"
:end-before: "// [/tutorial:components]"
```

`open hello` (or `Return`, which opens `default_name`) makes a pane of
it. `Components` also says the picker's groups (`groups`), other ways
of opening a component (`variant`: imux's `open iterm`), and the
program's own commands, which the command line hands it as
`Effect::Host`.

### What a component asks for

A key or a click gives back an `Outcome`:

| outcome | asks |
|---|---|
| `Handled`, `Ignored` | nothing: the key was taken, or means nothing to it |
| `Run(Command)` | one of ctm's commands to run |
| `Copy(text)` | the text on the clipboard |
| `Browse(url)` | the url opened in the browser |
| `Open { .. }` | a pane of another component, made from what it gives |
| `Host(line)` | one of the program's commands |
| `Send(msg)` | the program's own message, typed |
| `Choose(source)` | a chooser over a source of rows ([Overlays](../../components/choosers.md)) |
| `Beside { group, key }`, `CloseBeside { key }` | panes about a row shown beside its pane, and closed again |
| `CommandLine(text)` | the command line, `text` typed already, on the pane's last row |

The manager turns those meant for the program into `Effect`s:
`Save` (the session changed), `Exit`, `Host`, `Copy`, `Browse` and
`Send`.

### Actions

A widget's keys and what they do are written in one place, so they
cannot drift apart:

```rust
use ctm::actions::Actions;
use ctm::{Act, Bind, ModeMap, Outcome, PaneCtx};

struct Counter {
    n: usize,
}

fn up(counter: &mut Counter, act: &Act, _: &mut PaneCtx<'_>) -> Outcome {
    counter.n += act.times();
    Outcome::Handled
}

let actions: Actions<Counter> = Actions::new("counter")
    .mode(ModeMap::new("normal", "NORMAL").counts())
    .bind(Bind::act("k", "up", "count one up"), up)
    .also(Bind::act("Up", "up", "count one up"));
assert!(actions.unhandled().is_empty());
```

Help, the leader's panel, the menu and the config's `map` lines all
read the keymaps that come from it; `unhandled` finds a key bound to an
action nothing does.

## Panes ctm brings

Two components come with ctm, for any program to open:

- `stats`: what the model of the person's actions has learned, as
  charts: how often its first guess was right, the likeliest next
  states, the actions taken most. `:stats` opens it floating.
- `metrics`: what drawing costs, a line a series (its last value,
  median and 95th percentile) and each pane's counters. `:metrics` opens
  it floating and starts recording; closing it stops. Only in debug
  builds: a release build records nothing.
