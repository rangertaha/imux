---
title: "U5: one command across servers"
---

# U5: one command across tagged servers, as cards

```mermaid
flowchart LR
  cmd[":fleet run tag:web uptime"] --> w1[web1: uptime] & w2[web2: uptime] & w3[web3: uptime]
  w1 & w2 & w3 --> sum["bar: fleet run1: 3/3 ok"]
```

A command across a selection of nodes (by name, by tag, `all`, tags
joined with `+`) runs as a deck of held panes, one a node, each keeping
its output and exit code; the bar sums them up, and `fleet.result` gives
each node's code.

```console
:fleet run tag:web uptime
:fleet run tag:kube+prod env | grep VERSION
:fleet run web1,db1 df -h
```

<div class="cast" data-src="../casts/fleet.cast"></div>

Two fleet nodes reached over the mesh (`mesh = "b"`), a command on both,
each a card; the bar: `fleet run1: 2/2 ok`.

From a plan, a task with `node = "web1"` runs there; from scripts,
`imux call fleet.run '{"nodes":"tag:web","command":"uptime"}'`.

Read more: [README: Fleet](https://github.com/rangertaha/imux#fleet-imux-fleet).
