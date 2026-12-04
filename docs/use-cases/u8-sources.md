---
title: "U8: sources of nodes"
---

# U8: pods, hosts and cloud inventories as panes

```mermaid
flowchart LR
  sshc[~/.ssh/config] --> fleet[imux-fleet: nodes]
  kubectl[kubectl get pods -l app=api] --> fleet
  docker[docker ps] --> fleet
  script[any program: JSON lines, e.g. EC2] --> fleet
  fleet --> panes[panes, decks, plans, agents]
```

Nodes are found when the fleet loads: every Host in your SSH config, the
running pods a selector picks, running containers, and any program that
prints nodes as JSON lines (a cloud inventory). A node written in
`fleet.toml` wins over one found with the same name.

```toml
[source.ssh]
[source.kube.prod]
context = "prod"
namespace = "web"
selector = "app=api"
[source.docker]
filter = "label=env=dev"
[source.command.aws]
command = ["~/bin/ec2-nodes"]
```

Read more: [README: Fleet](https://github.com/rangertaha/imux#fleet-imux-fleet).
