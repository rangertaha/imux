# U5: one command across tagged servers, as cards

![One command on every web node; a notice sums them up](../diagrams/use-case-u5-fleet-run.svg)

A command across a selection of nodes (by name, by tag, `all`, tags
joined with `+`) runs as a deck of held panes, one a node, each keeping
its output and exit code; a notice sums them up, and `fleet.result` gives
each node's code.

```console
:fleet run tag:web uptime
:fleet run tag:kube+prod env | grep VERSION
:fleet run web1,db1 df -h
```

![imux: fleet, recorded](../casts/fleet.svg)

Two fleet nodes reached over the mesh (`mesh = "b"`), a command on both,
each a card. The recording's build summed a run up on the bar and named it
`run1`; now its end is a notice, and it is named by when it began,
`run-1765432100000`.

From a plan, a task with `node = "web1"` runs there; from scripts,
`imux call fleet.run '{"nodes":"tag:web","command":"uptime"}'`.

Read more: [Fleet](../fleet.md#fleet-imux-fleet).
