# U7: rollouts with a person's approval

![A deploy plan waiting at a gate for a person](../diagrams/use-case-u7-approval.svg)

A task with `approve` asks in a pane of its own and waits for a person:
`y` runs it, `n` fails it (and what needs it is skipped). The question is
a pane like any other, so it is seen where the person is: attached here,
or through the fleet.

```toml
[task.smoke]
run = "./smoke.sh staging"

[task.deploy]
run = "./deploy.sh production"
needs = ["smoke"]
approve = "Deploy to production?"
```

![imux: approve, recorded](../casts/approve.svg)

`examples/dag/approve.toml`: the deployment waits in a pane of its own
until `y`.

Read more: `examples/dag/approve.toml`,
[DAG orchestration](../dag.md#dag-orchestration-imux-dag).
