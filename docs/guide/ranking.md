# Ranking: use and the operator

imux keeps how much each pane, key chord and command is used, as
frecency: a score that grows with use and halves every four hours
without it (a pane used a lot last week ranks below one used a lot this
hour, as zoxide ranks folders). A pane counts a visit when the focus
stays on it at least half a second (a point, and a point a minute it
stays) and a little for each key typed into it (counted, never what was
typed); a chord a point each press, a command each run. It is kept with
the session (detach, restore) and published every ten seconds as
`usage.panes` for imux store to keep; `imux call usage.read` answers it.

What it does:

- **Navigation.** `$mod+Space n l` goes to the pane next more
  used on this workspace, `$mod+Space n h` next less used (round from the end); `$mod+Space n k`
  and `$mod+Space n j` walk the session's ranking, switching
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
- **Predicted.** `focus predicted` (`$mod+Space n p`), where the model has learned nothing from
  here, goes to the workspace's most used other pane.

In a debug build (or `IMUX_PROFILE=1`, `:instrument on`) every command
run (`i3tui.command`), a pane's action (`i3tui.act`) and imux's host
commands (`imux.host`) are timed spans with the rest
([performance](../performance.md)): `perf.hot` names the slow ones. A span
says a command's action, never its text, and a key's span no key: what
you type, in INPUT a password too, is never in them.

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
  at most one every five minutes, with `hints on` in the config (off by default).
- **Slips.** A key bound to nothing, an Esc within two seconds of an
  action, an undo, a mode entered and left without acting in it.
- **Waits.** From the focus landing on a pane to your first action
  there, and from a pane failing to the focus reaching it (medians);
  the time spent in each mode.
- **The mouse.** Clicks, right clicks, wheel turns and drags by what
  they land on (a pane, a tab, a workspace, the menu), and how far it
  travels between clicks.

![:stats over a session: how often the next pane and workspace were guessed right, where time goes, the actions used most](../img/stats.svg)

`:stats` shows it all as charts under the model's levels: the next
action by the hidden Markov model and by the chain, each with its
record, and where time goes. It is kept with the session. Every ten
seconds the actions since are published as `operator.events` (each
one's kind, what, how, mode and milliseconds) for imux store to keep,
and `imux call operator.read` answers the whole report, the model's
transition matrix and belief included, for agents.

## Speculation: your next action's work done early

Once the prediction has earned it (forty guesses judged, and your
action among its first three at least 45% of the time), imux does the
work of what you will likely do next while you pause (150 ms after an
action, never on a key's path), and throws it away when you do
something else. Today that is a shell: when you are likely to open a
terminal (`open`, `workspace new`), one starts in the background, and
the pane that opens takes it, its prompt already drawn, instead of
waiting for your shell's rc files. One at most; let go after a minute
unused, or when the session's environment changed since. When the
early shells keep going unused, none is started for ten minutes.

And `find` (`$mod+Space f p`): it lists every pane's output, each line
once, and your shells' history, which it used to read whole each time
it opened. Each pane's lines are now kept while the pane has written
nothing and kept its size, and the history while its files are
unchanged: only what changed is read again (a second open in a quiet
session takes no time at all). When `find` is your likely next action,
what changed is read early: the history on a thread of its own, the
panes one a turn of the loop, so a key never waits for more than one.

And tests after a build: when a build ends well in a pane (`cargo build`
or `check`, `go build`) and that same build has been followed by its
tests at least half of the times it ran (three at least, the input
history's record), the tests are built in the background meanwhile, in
the pane's folder: `cargo test --no-run` with the build's own `-p`,
`--workspace`, `--features` and `--release`, or `go test -run ^$` of the
same packages. It only builds, at a low priority (`nice`), its output
nowhere, one a folder at once; the run you type next finds them built,
in the build tool's own cache. It needs the input history (`input-history
on`, the default).

`operator.read` says how it went (`speculation`: whether it is on and
trusted, how often a guess told was right, and the shells started,
used, wasted and the milliseconds saved; `find` opened, its average
milliseconds, made early, opened with nothing left to read, and the
lines taken as kept against read again; `tests_warmed` and `tests_built`,
the tests built early and how many of those builds went well), and `:stats` charts it.
`speculate off` in the config stops it. For a host, the hook is
`Components::speculate` (the likely actions, each with its chance) and
`Components::settle` (each tick, to let early work go).

**Next:** [The bar, the command line and the menu](bar.md), or back to [the guide](../usage.md).
