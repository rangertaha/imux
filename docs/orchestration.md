# Orchestration

imux runs work for you in panes you can watch: tasks in order, in
parallel, piped into each other, held for a person's yes, on this
machine or many. Each task is a pane, so nothing runs out of sight, and
a failed one weighs its pane until you look.

![A plan: fetch, then build, then test and lint at once, then package](diagrams/use-case-u1-dag.svg)

## The ways to run work

| when you want | use | where |
|---|---|---|
| tasks that need each other, in order and in parallel | a plan: `imux dag plan.toml` | [DAG](dag.md) |
| one task's output fed to another | pipes in a plan, or a pane's streams | [DAG](dag.md), [Streams](streams.md) |
| a person to say yes before going on | `approve` on a task of a plan | [DAG](dag.md) |
| one command on many machines | `:fleet run tag:web CMD` | [Fleet](fleet.md) |
| a task on another machine in a plan | `node = "web1"` on the task: a fleet node | [DAG](dag.md), [agents across machines](use-cases/u9-agents-across-machines.md) |
| agents handing work to agents | a lead agent and its crew | [Crews](agent-crews.md) |
| a task from a key or a command | `imux::task` in a Rune script | [Rune: tasks](rune.md#tasks) |

## A plan in a minute

```toml
[task.build]
run = "cargo build"

[task.test]
run = "cargo test"
needs = ["build"]

[task.ship]
run = "./ship.sh"
needs = ["test"]
approve = "Ship it?"
```

```sh
imux dag ship.toml       # a pane a task, each started when what it needs is done
```

`build` runs first; `test` once it passes; `ship` once you answer `y`
in the pane that asks. A failed task stops what needs it. With the
extension on (`imux dag enable`), `:dag ship.toml` runs it from imux's
own command line, its outcome on the bar.

## Use cases

- [A DAG of tasks, each in a pane](use-cases/u1-dag.md)
- [Streams between tasks](use-cases/u2-streams.md)
- [One command across tagged servers](use-cases/u5-fleet-run.md)
- [Rollouts with a person's approval](use-cases/u7-approval.md)

```{toctree}
:hidden:

DAG <dag>
Streams <streams>
```
