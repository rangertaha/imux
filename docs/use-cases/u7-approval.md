---
title: "U7: approval gates"
---

# U7: rollouts with a person's approval

```mermaid
flowchart LR
  build --> canary[deploy canary]
  canary --> check[smoke test]
  check --> gate{{"Deploy to production? y/n"}}
  gate -- y --> prod[deploy production]
  gate -- n --> stop([stopped: what needs it skipped])
```

A task with `approve` asks in a pane of its own and waits for a person:
`y` runs it, `n` fails it (and what needs it is skipped). The question is
a pane like any other, so it is seen where the person is: attached here,
or through the fleet.

```toml
[task.deploy]
run = "./deploy.sh production"
needs = ["smoke"]
approve = "Deploy to production?"
```

<div class="cast" data-src="../casts/approve.cast"></div>

`examples/dag/approve.toml`: the deployment waits in a pane of its own
until `y`.

Read more: `examples/dag/approve.toml`,
[README: DAG orchestration](https://github.com/rangertaha/imux#dag-orchestration-imux-dag).
