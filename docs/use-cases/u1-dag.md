# U1: a DAG of tasks, each in a pane

![A plan: fetch, then build, then test and lint at once, then package](../diagrams/use-case-u1-dag.svg)

A plan names tasks and what each needs; `imux dag` starts each in a pane
of its own as soon as what it needs has succeeded, as many at once as
`parallel` allows. Every task is a terminal you can watch, scroll, type
into; one that fails stops what needs it (or not: `on_failure`).

```toml
[settings]
parallel = 4
on_failure = "stop"     # or "continue"
keep = true             # a finished task's pane stays, with its exit code
layout = "cards"

[task.fetch]
run = "git pull"

[task.build]
run = "cargo build"
needs = ["fetch"]
retry = 1
timeout = "10m"

[task.test]
run = "cargo test"
needs = ["build"]
```

```console
$ imux dag --dry-run plan.toml     # the levels: what starts together (tasks joined by pipes in one)
$ imux dag -t work plan.toml       # run it in session work
```

![imux: dag, recorded](../casts/dag.svg)

`examples/dag/demo.toml`, run in a session: each task a card, each
starting as what it needs is done.

From inside imux, with the extension on: `:dag plan.toml`, its outcome on
the bar. Each task's state is an event (`dag.task`), so other extensions
follow along; `imux store` keeps every run as a graph (`store.runs`).

Read more: [DAG orchestration](../dag.md#dag-orchestration-imux-dag),
`examples/dag/`.
