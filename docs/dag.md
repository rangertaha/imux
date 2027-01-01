# DAG orchestration: imux dag

![imux dag running a pipeline, a pane a task](img/dag.svg)

`imux dag` (`crates/imux-dag`) runs a DAG of tasks in a session, each in a
pane of its own once the tasks it needs have succeeded: a program outside
imux, a service of its kernel. A plan is TOML:

```toml
[settings]
parallel = 4            # tasks at once
on_failure = "stop"     # or "continue": what does not need a failed task runs
keep = true             # a task's pane stays when it ends: done, or its exit code
layout = "cards"        # the tasks' panes: cards, carousel, tabbed, stacking, splitv, splith
# workspace = 5         # open them there, 1 to 10; a layout or workspace the session has not refuses the plan

[task.fetch]
run = "git pull"

[task.build]
run = "cargo build"
needs = ["fetch"]
retry = 1               # once more if it fails
timeout = "10m"         # Ctrl+C past it, the pane closed 5 s later: a failure, whatever its exit code
cwd = "~/src/app"
env = { RUST_LOG = "info" }

[task.test]
run = "cargo test"
needs = ["build"]
```

```console
$ imux dag --dry-run plan.toml          # the levels: what starts together (tasks joined by pipes in one)
$ imux dag -t work plan.toml            # run it in session work
start fetch in pane 2: git pull
done  fetch in 1.2s
start build in pane 3: cargo build
…
```

Tasks can stream into each other (use case U2), and wait for a person
(U7):

```toml
[task.produce]
run = "make test 2>&1"
[task.filter]
run = "grep -i fail"
[task.deploy]
run = "./deploy.sh"
needs = ["filter"]
approve = "Deploy to production?"   # y or n in a pane that asks

[[pipe]]
from = "produce.stdout"     # TASK.output | stdout | stderr | events | CHANNEL
to = "filter.input"         # TASK.input | TASK.CHANNEL | "-" (printed) | "file:PATH"
eof = true                  # the filter's input ends when produce's output does
[[pipe]]
from = "filter.output"
to = "-"
match = "FAIL"              # only lines holding this
```

A task's name is letters, digits, `-` and `_` (a `.` ends it in a
pipe's end). No word of a plan that is shown (`approve`, `cwd`, an
`env` name, a pipe's end or `match`…) may hold a control character, an
escape sequence that would act on the terminal it is shown in: a tab
may. `run` is a script, shown only escaped: its lines (`\r\n` too) and
escapes (`printf "\e[32mok"`) are fine. An `env` value is never shown,
only given to the task: it may hold lines (a certificate, JSON). Only
NUL, which no program can be given, is refused in either. A cycle is
told by the tasks on it only. The run's summary says why each task failed (`exit 2`, `killed (Killed)`,
`refused`, `not started: …`). A task tried again after the tasks feeding it have ended is
given what their pipes carried (up to 16 MiB a pipe: past that the run
fails, saying so), then its input's end; through a pipe with `eof = true`, from the start too while they still
run. Tasks joined by pipes start together: each opens at a gate,
the pipes connect, and the gates open once every reader listens, so
nothing is lost; a task cannot need one it is piped to, nor a cycle run
through pipes. A task piped from `stdout` or `stderr` has them apart (stderr shown
in red in its pane); a task fed by a pipe does not echo its input. A task on a
node has only its `output`, its terminal there: it goes to a file or a channel,
not to another task's `input`.

The tasks' panes open beside each other as stacked cards named by their
tasks; a task that fails skips what needs it, and the run exits 1. Each
task's state is published on the kernel as `dag.task` (`approving`,
`running`, `retrying` with the failed attempt's `code`, `done`, `failed`,
`skipped`; every task ends one of the last three: a `failed` with no
exit code has `why`, `refused` when the person said no to its approval),
and each task sees
`IMUX_DAG_TASK`.
A task's pane that fails weighs on the tree as any failure does (its
program's exit code, imux being its parent): the cards' container and
the workspace take the weight's colour, and `]e` goes to it while its
pane is kept (`keep = true`). `pane.failed` and `pane.errors` give the
same to another orchestrator or an agent.
`examples/dag/` has plans to try (`demo.toml`, `pipes.toml`,
`approve.toml`).

As an extension, `imux dag --serve` runs plans from imux's own command
line: `:dag ~/plans/release.toml`, its outcome a notice. Run either
way, a relative `cwd` and a pipe's relative `file:PATH` are taken from
the plan file's folder (a link's own folder, not its target's), and `~`
is the home folder in both. A plan that is no file (`imux dag
/dev/stdin`, `<(gen-plan)`) takes them from the current folder. While a
served plan runs, its record is kept in imux's encrypted database (with
no keychain, in `$XDG_STATE_HOME/imux/dag/runs/ID/`, the folder of its
lock, made as the session's first run begins), by `ID`, the session's own (random, given as it starts, kept
through `imux rename` and saved with its layout, so the session brought
back after a crash is the same one; `session_id` of `session.metrics`):
a dag extension of the same session started after one that was killed
mid-run, or after the session itself was, closes the panes of the tasks
it left running and publishes those tasks and the run `failed`, `why`:
"the dag extension ended mid-run". A served task's pane brought back
from the saved layout waits at its gate, its program never run again
with no run behind it, until that extension closes it (or you do); a
pane of a plan run from a terminal, which keeps no record, comes back
asking before it runs its task, as any pane does. Another session, or a later one of
the same name started afresh, never takes that record for its own. Nor
does a layout copied under another name: a live session holds its id
(a lock, `$XDG_STATE_HOME/imux/ids/ID.lock`), and one started from the
copy while it lives is given an id of its own, so ending it forgets
nothing of the first's. A session brought back under an id that is not
its layout's (the copy's), or whose layout `imux forget` took as it
started, has no record behind its panes: they come back asking
before they run, as any pane does, never waiting at a gate for ever.
A finished task's kept pane is in the record too, kept (as over) after
the run while such a pane is there: brought back from the layout, it
is closed by the next dag extension (its output is not saved, and its
task never runs again); the record goes once its kept panes are closed.
A served task's program waits at its pane's gate until the
record names its pane, so a kill at any moment leaves no task running
that the record does not lead to. Each run's id (`PLAN-MILLISECONDS`,
`-2` and on when two begin together) is its own. A rename cuts off no
run: the extension is told the new name (`session.renamed`) and runs on.
(A plan run by `imux dag PLAN` in a terminal keeps no record. Ctrl+C
there stops it: each running task is interrupted, its pane closed 5 s
later if it has not ended, and no other starts; Ctrl+C again closes
their panes at once. Killed outright, its tasks run on; the lock it claimed its id with is removed by the
next dag extension.) The folder goes when the session is ended on
purpose (once the runs in it have ended with it), or its saved layout is
forgotten (`imux forget NAME`), but never while a run in it still runs,
a live session holds its id, or another saved layout (a copy) names
it; another session's, untouched for seven days with no run in it
still running, is removed as a dag extension starts.

When the session has no room for a task's pane (the default `keep =
true` keeps every finished task's pane), the tasks' container becomes
tabs, which hold any number (no room for the first task's pane: it and
the focused pane share that pane's place, as tabs, gone again once the
tasks' panes close; the session does this for any extension that asks,
`pane.open`'s `"room": "tabs"`, and never moves the focus or ends a
pane shown fullscreen to do it);
failing that, the oldest finished task's
kept pane is closed, and the next, until the new one opens.

dag is **switched off by default**: it runs a plan's commands, so a
session runs none until its config says so. Put `service dag on` in
`~/.config/imux/config` (then `imux reload`, or `$mod+Shift+c`). While it
is off, the session refuses every program joining as dag, so `imux dag
PLAN`, `:dag`, the `dag.*` methods and runs left by a crash all run
nothing and say how to switch it on. `imux dag start` is refused too, and
`imux dag enable` says the config still keeps it off. Nothing of dag runs
or is checked while it is off: the session checks only when a program
joins.

```sh
imux dag enable      # with every session from now (imux dag start: this one)
```
