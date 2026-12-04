---
title: "U3: a fleet"
---

# U3: a fleet, panes on hundreds of machines

```mermaid
flowchart TB
  you[your session] --> fleet[imux-fleet]
  fleet -->|ssh| web1[web1]
  fleet -->|kubectl exec| pod[prod/api-0]
  fleet -->|docker exec| box[dev-db]
  fleet -->|imux-mesh run| far[laptop: a mesh node]
  you --> tree[":mesh: nodes grouped by tag"]
  tree -.->|open a node: its panes| far
```

Machines come into panes the way you already reach them: SSH with your
keys and `~/.ssh/config`, `kubectl exec`, `docker exec`, or the imux mesh
(libp2p, for machines behind NAT and fleets too large for SSH).

```toml
# ~/.config/imux/fleet.toml
[node.web1]
ssh = "deploy@web1.example.com"
tags = ["web", "prod"]
[node.api]
kube = { pod = "api-0", context = "prod", namespace = "web" }
[node.laptop]
mesh = "laptop"         # a peer in mesh.toml

[source.ssh]            # every Host in ~/.ssh/config
```

```console
:fleet open db1                 # a shell there, in a pane
:fleet attach web1 work         # web1's own imux session, in a pane
:mesh                           # the mesh as a tree: hundreds of nodes
```

<div class="cast" data-src="../casts/mesh.cast"></div>

Two sessions on one machine as two mesh nodes: `:mesh` shows node b,
connected; opened, it lists its panes; a pane opened streams here.

Who may do what on whose machine is the mesh's: allow lists or
certificates, roles checked by the node that owns the panes, every
request audited.

Read more: [README: Fleet](https://github.com/rangertaha/imux#fleet-imux-fleet),
[the mesh](../mesh.md), [the PKI](../pki.md).
