---
title: "U6: logs and messages"
---

# U6: logs of many services, and messages to every node

```mermaid
flowchart LR
  subgraph here[your session]
    l1[pane: api logs]
    l2[pane: worker logs]
    f[filter: grep ERROR]
  end
  l1 -- output --> f
  l2 -- output --> f
  laptop[you: mesh.say] -- signed gossip --> n1[node web1: bar shows it] & n2[node web2: bar shows it]
```

Logs side by side are panes; filtered, they are streams piped into a
filter (U2). Across machines, a remote pane's output streams here:

```console
$ imux-mesh stream web1 -p 3 | grep ERROR
$ imux open -- imux-mesh stream web1 -p 3      # in a pane of its own
```

And a message to every node (or an event any extension reacts to) goes
by gossip, signed by its author; a node takes it only from peers it lets
publish that topic:

```console
$ imux call mesh.say '{"text":"deploying at 5"}'   # every node's bar
$ imux call mesh.publish '{"topic":"build.done","data":{"ok":true}}'
```

Read more: [the mesh](../mesh.md), [README: Mesh](https://github.com/rangertaha/imux#mesh-imux-mesh).
