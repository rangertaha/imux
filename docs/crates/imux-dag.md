# imux-dag

`imux-dag` runs a plan of tasks in an imux session. A plan is a TOML
file: tasks, what each needs, and pipes between them. Each task runs in
a pane of its own once the tasks it needs have succeeded, as many at
once as the plan allows. You watch every task as a terminal, scroll it
and type into it.

It is one of imux's own extensions, compiled into the `imux` program as
`imux dag`. It runs a plan from a terminal (`imux dag PLAN`), or serves
a session so `:dag PLAN` runs one from imux's command line. Either way
it joins the session's kernel as the service `dag`, opens the tasks'
panes, hears their programs end, and publishes each task's state. The
crate's library is the plan's reader and a scheduler with no I/O.
[extensions.md](../dag.md#dag-orchestration-imux-dag) has the
short version, and [use case U1](../use-cases/u1-dag.md) a walk
through one.

![imux dag running a pipeline, a pane a task](../img/dag.svg)

## Switching it on

dag is off by default: it runs a plan's commands, so a session runs
none until its config says so. Put this in `~/.config/imux/config`,
then `imux reload` (or `$mod+Shift+c`):

```text
service dag on
```

While it is off, the session refuses every program joining as `dag`:
`imux dag PLAN`, `:dag` and runs left by a crash all run nothing and say
how to switch it on. `imux dag start` is refused too, and `imux dag
enable` says the config still keeps it off.

```console
$ imux dag enable      # serve every session from now (imux dag start: this one)
$ imux dag status
$ imux dag logs
```

As an extension, the session runs `imux dag --serve`, as an operator.

## The command

```text
imux dag [OPTIONS] [PLAN]
```

| argument or flag | what it does |
|---|---|
| `PLAN` | the plan, a TOML file of `[task.NAME]` tables; needed unless `--serve` |
| `--serve` | serve the session as an extension: `:dag PLAN` runs a plan, its outcome on the bar; not with `PLAN` |
| `-t`, `--target SESSION` | the session; the one this runs in (`IMUX_SESSION`), else `0` |
| `--dry-run` | print the plan's levels and stop; not with `--serve` |
| `--imux PATH` | the imux program (also `IMUX_BIN`); the one beside this, else `imux` on the `PATH` |

It exits 0 when every task succeeded, 1 otherwise. A plan that does not
read or check fails before anything runs, saying why.

```console
$ imux dag --dry-run examples/dag/demo.toml
level 1: fetch
level 2: build, lint
level 3: test
level 4: ship
$ imux dag -t work examples/dag/demo.toml
start fetch in pane 2: echo fetching; sleep 1; echo fetched
done  fetch in 1.0s
start build in pane 3: echo building; sleep 2; echo built
start lint in pane 4: echo linting; sleep 2; echo clean
…
```

![examples/dag/demo.toml in levels: fetch; lint and build; test; ship](../diagrams/crate-imux-dag-levels.svg)

A level's tasks need only tasks of earlier levels; tasks joined by pipes
are in one level. The run does not wait for a whole level: a task starts
as soon as what it needs is done and there is room.

### What a run prints

Each line starts with a word, padded to five characters:

| line | when |
|---|---|
| `start NAME in pane N: RUN` | a task started (`(attempt N)` when tried again) |
| `done  NAME in 1.2s` | it succeeded |
| `FAIL  NAME: exit 2` | it failed; `; trying again (N)` when it runs again |
| `FAIL  NAME: killed (Killed)` | its program was killed by a signal |
| `FAIL  NAME: …, timed out` | it was past its timeout |
| `FAIL  NAME: refused` | a person said no to its approval |
| `FAIL  NAME: not started: …` | its pane could not open (its folder, its node, …) |
| `time  NAME: past its timeout, interrupted` | Ctrl+C sent at its timeout |
| `ask   NAME: QUESTION (y/n in pane N)` | it waits for a person's approval |
| `ok    NAME: approved` | the person said yes |
| `skip  NAME: needs OTHER` | a task it needs failed |
| `skip  NAME: the plan is over` | the plan stopped before it started |

At the end comes a summary, a line a task: `done`, `failed (exit 2)`,
`failed (refused)`, `skipped`, with how long it took. A pipe to `-`
prints what it carries on the same output.

## The plan file

```toml
[settings]
parallel = 4
on_failure = "stop"
keep = true
layout = "cards"
workspace = 2

[task.fetch]
run = "git pull"

[task.build]
run = "cargo build"
needs = ["fetch"]
retry = 1
timeout = "10m"
cwd = "~/src/app"
env = { RUST_LOG = "info" }

[task.test]
run = "cargo test"
needs = ["build"]
```

An unknown field anywhere is an error.

### [settings]

| field | default | what it does |
|---|---|---|
| `parallel` | `4` | how many tasks run at once; at least 1 |
| `on_failure` | `"stop"` | `"stop"`: start nothing more once a task fails, what runs finishes. `"continue"`: run every task that does not need a failed one. |
| `keep` | `true` | a task's pane stays when it ends, showing how it ended |
| `layout` | `"cards"` | the tasks' container: `cards`, `carousel`, `tabbed`, `stacking`, `splitv` or `splith` |
| `workspace` | the one shown | the workspace the tasks open on, 1 to 10 |

The layout is checked by the session's own command reader, so a layout
the session does not know is refused when the plan is read.

### [task.NAME]

| field | default | what it does |
|---|---|---|
| `run` | required | the command, run by `sh -c` (`cmd /C` on Windows); may be several lines |
| `needs` | `[]` | tasks that must succeed first |
| `cwd` | none | where it runs; `~` is the home folder, and a relative path is taken from the plan file's folder |
| `env` | `{}` | added to its environment |
| `retry` | `0` | how many times it runs again after a failure |
| `timeout` | none | how long it may run: `90s`, `10m`, `1h`, `500ms` or seconds |
| `split` | `false` | its stdout and stderr as streams apart (`NAME.stdout`, `NAME.stderr`); set by itself when a pipe reads either |
| `approve` | none | a question a person answers yes before it starts |
| `node` | none | a node of the fleet's inventory (`fleet.toml`) to run it on; its `cwd` is then a folder there |

Each task also sees `IMUX_DAG_TASK=NAME`. A task's name is letters,
digits, `-` and `_`, at most 64 characters: a `.` would end the name in
a pipe's end.

A task past its `timeout` gets Ctrl+C. If its program has not ended 5 s
later, its pane is closed. It fails whatever its exit code (`ping` ends
0 on Ctrl+C).

A task tried again (`retry`) has its pane closed, and starts again the
way any ready task does, its pipes connected again.

### Approval

```toml
[task.build]
run = "make"

[task.deploy]
run = "./deploy.sh"
needs = ["build"]
approve = "Deploy to production?"
```

When `deploy` is ready, a pane titled `approve deploy` opens beside the
tasks and takes the focus:

```text
Approve task deploy?

  Deploy to production?

   y  yes, start it    n  no, fail it
```

`y` starts it. `n`, or closing that pane, fails it (`refused`) and
skips what needs it. While a question waits, the plan waits for it,
unless a failure stopped the plan. See
[use case U7](../use-cases/u7-approval.md) and
`examples/dag/approve.toml`.

### [[pipe]]

A pipe carries one task's stream into another's, to imux dag's own
output, or to a file ([streams.md](../streams.md) has the streams).

| field | what it is |
|---|---|
| `from` | `TASK.output`, `TASK.stdout`, `TASK.stderr`, `TASK.events`, or `TASK.CHANNEL` |
| `to` | `TASK.input`, `TASK.CHANNEL`, `-` (printed), or `file:PATH` (appended to) |
| `match` | only the lines holding this text |
| `eof` | when what it reads ends, so does the target's input (Ctrl+D) |

```toml
[task.produce]
run = "for i in $(seq 1 30); do echo line-$i; done; echo 'careful' >&2"

[task.filter]
run = "grep 7"

[[pipe]]
from = "produce.stdout"
to = "filter.input"
eof = true

[[pipe]]
from = "filter.output"
to = "-"
match = "line-"

[[pipe]]
from = "produce.stderr"
to = "file:/tmp/imux-dag-warnings.log"
```

![examples/dag/pipes.toml: produce's stdout into filter, filter's output printed, stderr to a file](../diagrams/crate-imux-dag-pipes.svg)

How pipes behave:

- Tasks joined by pipes are a group, and start together. Each opens at
  a gate, the pipes connect, and the gates open once every reader
  listens, so nothing is lost.
- A task cannot need one it is piped to, and pipes cannot run a cycle.
- A pipe reads a task's stream: never `input`, `gate` or `feed`. It
  writes a task's `input` or a channel: never `output`, `stdout`,
  `stderr`, `events` or `gate`.
- `TASK.output` into `TASK.input` is refused: a terminal's output typed
  into another terminal ends each line twice. Pipe `TASK.stdout`.
- A task piped from `stdout` or `stderr` has them apart, stderr shown in
  red in its pane. A task fed by a pipe does not echo its input.
- Several pipes into one target share it; it ends when the runs of
  every source are over.
- A task tried again after the tasks feeding it ended is given what
  their pipes carried (up to 16 MiB a pipe), then its input's end.
- A relative `file:PATH` is taken from the plan file's folder, `~` is
  the home folder.

### What a plan may hold

The plan is checked as it is read. It is refused when:

- it has no tasks, or `parallel` is 0;
- a task's `run` is empty, or a need names no task;
- a `timeout` does not read as a duration;
- the layout or workspace is not one the session has;
- a task needs itself, or tasks need each other round a cycle (the
  error names the tasks on the cycle only, `+` joining tasks of one
  pipe group);
- any word that is printed or sent on (`approve`, `cwd`, an `env` name,
  a pipe's end, `match`, …) holds a control character other than tab.
  `run` is a script, shown only escaped, so it may hold lines and
  escapes. An `env` value is never shown, so it may hold anything but
  NUL.

A plan that is no file (`imux dag /dev/stdin`, `<(gen-plan)`) takes
relative paths from the current folder. A plan reached through a link
takes them from the link's folder.

![A task waits, may be approved, runs, may be retried, and ends done, failed or skipped](../diagrams/crate-imux-dag-task-states.svg)

## Scheduling

- A task is ready when it waits and every task it needs is done. A
  group is ready when every member is.
- Ready groups start in order of how many tasks wait on them, directly
  or through others: the most waited on first.
- A group larger than `parallel` starts alone when nothing else runs.
- A task that fails for good skips every task waiting on it.
- The plan is over when nothing runs and nothing more can start. Tasks
  never started are then skipped.

The tasks' panes open beside each other in a container of their own,
laid out by `layout`. When the session has no room for a new pane, the
container becomes tabs; failing that, the oldest finished task's kept
pane is closed, then the next, until the new one opens.

## Serving a session: `:dag`

With `imux dag --serve` running (the extension), `:dag PLAN` on imux's
command line runs a plan. A relative `PLAN` is found from the folder of
the pane it was typed in. It answers `running PLAN: N tasks`, runs the
plan on a thread of its own, and puts its outcome on the bar's `dag`
segment: `dag: ready`, then `dag: PLAN done` or `dag: PLAN FAILED`.

The extension provides one method, `command.dag`, which is what `:dag`
calls.

## Events

| topic | data |
|---|---|
| `dag.run` | `{run, plan, state: "running", tasks, pipes}` as a run starts: each task's `task`, `run`, `needs`, `node`; each pipe's `from` and `to` |
| `dag.run` | `{run, plan, state}` as it ends, `state` `done` or `failed` |
| `dag.task` | `{run, task, state, …}` for every change of a task |

A task's `state` and what comes with it:

| state | with |
|---|---|
| `approving` | `pane`: where it is asked |
| `running` | `pane`, `attempt` (1 first) |
| `retrying` | `pane`, `code` of the failed attempt, `attempt` (the next) |
| `done` | `pane` |
| `failed` | `pane` and `code` when it ran; `why` for a signal (`killed (…)`), a refusal (`refused`), a run cut off (`the dag extension ended mid-run`), or a task that did not start (the reason, with `skipped`) |
| `skipped` | nothing more |

Every task ends `done`, `failed` or `skipped`. A run's id is
`PLAN-MILLISECONDS` (the plan file's name without `.toml`), with `-2`
and on when two begin together.

```console
$ imux subscribe 'dag.*'
```

The store keeps these as history when it runs.

## Records and restarts

A served run keeps a record in imux's encrypted database (with no
keychain, in `$XDG_STATE_HOME/imux/dag/runs/ID/`), by `ID`, the session's
own id. That folder holds the runs' locks either way. Its tasks' panes open at a gate and run
only once the record names them. If the extension or the session is
killed mid-run, the next dag extension of that session closes the panes
the record names and publishes those tasks and the run `failed`, `why`
"the dag extension ended mid-run". A plan run from a terminal keeps no
record. [extensions.md](../dag.md#dag-orchestration-imux-dag)
has the details: kept panes, copies of a layout, when the folder goes.

## The library

| item | what it is |
|---|---|
| `Plan` | `settings`, `tasks` (by name), `pipes`; `Plan::load(text)` reads and checks one |
| `Plan::check()` | the checks above |
| `Plan::levels()` | the tasks in levels, as `--dry-run` prints them |
| `Plan::groups()`, `Plan::group(name)` | the pipe groups, and one task's |
| `Plan::splits(name)` | whether a task's stdout and stderr are apart |
| `Plan::dependents(name)`, `Plan::dependent_counts()` | the tasks needing a task, directly or through others |
| `Plan::resolve_paths(dir)` | `cwd` and `file:` paths taken from `dir`, `~` expanded |
| `Settings` | `parallel`, `on_failure`, `keep`, `layout`, `workspace`; `layout_line()` and `workspace_line()` give the session commands |
| `OnFailure` | `Stop`, `Continue` |
| `Task` | a `[task.NAME]` table; `time_limit()` its timeout |
| `Pipe` | `from`, `to`, `filter` (`match`), `eof` |
| `End` | a pipe's end: `Task { task, stream }`, `Print` (`-`), `File(path)`; `End::read(text)` |
| `Groups` | `list` of groups and `of` each task's group |
| `State` | `Waiting`, `Running { pane, attempt }`, `Retrying { attempt }`, `Approving { pane }`, `Done`, `Failed(code)`, `Skipped` |
| `Ended` | what a task's end comes to: `Done`, `Retry(next)`, `Failed(skipped)` |
| `Scheduler` | runs a plan with no I/O (below) |
| `duration(text)` | durations as imux reads them everywhere |
| `cli::main(args)` | `imux dag ARGS` |

`Scheduler` says what to start and takes how tasks ended; the runner
opens panes and tells it:

| method | what it does |
|---|---|
| `Scheduler::new(plan)` | every task waiting |
| `ready()` | the groups to start now |
| `needs_approval(name)`, `approving(name, pane)`, `approved(name)`, `refused(name)` | the approval steps |
| `started(name, pane)` | a task runs in a pane |
| `ended(pane, code, timed_out)` | a task ended: `(name, Ended)` |
| `not_started(name)` | a task could not start: it fails |
| `over()` | whether the plan is over; skips what is left |
| `take_left()` | the tasks the end skipped, with the pane that asked about each |
| `succeeded()` | whether every task is done |
| `states()`, `running()`, `task_in(pane)`, `asked_in(pane)`, `why_failed(name)` | where things are |

```rust
use imux_dag::{Ended, Plan, Scheduler};

let plan = Plan::load("[task.a]\nrun = \"true\"\n[task.b]\nrun = \"true\"\nneeds = [\"a\"]\n")?;
let mut scheduler = Scheduler::new(plan);
assert_eq!(scheduler.ready(), vec![vec!["a".to_owned()]]);
scheduler.started("a", 7);
assert_eq!(scheduler.ended(7, Some(0), false), Some(("a".to_owned(), Ended::Done)));
assert_eq!(scheduler.ready(), vec![vec!["b".to_owned()]]);
```

`examples/dag/` has plans to try: `demo.toml`, `pipes.toml`,
`approve.toml`. Tasks on other machines: [use case
U9](../use-cases/u9-agents-across-machines.md) and
[imux-fleet](imux-fleet.md).
