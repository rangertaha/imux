---
title: "U1: a DAG of tasks"
---

# U1: a DAG of tasks, each in a pane

```mermaid
flowchart LR
  fetch[fetch: git pull] --> build[build: cargo build]
  build --> test[test: cargo test]
  build --> lint[lint: cargo clippy]
  test & lint --> package[package]
  classDef running fill:#fde68a
  class build running
```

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

<div class="cast" data-src="../casts/dag.cast"></div>

`examples/dag/demo.toml`, run in a session: each task a card, each
starting as what it needs is done.

From inside imux, with the extension on: `:dag plan.toml`, its outcome on
the bar. Each task's state is an event (`dag.task`), so other extensions
follow along; `imux store` keeps every run as a graph (`store.runs`).

Read more: [DAG orchestration](../extensions.md#dag-orchestration-imux-dag),
`examples/dag/`.
