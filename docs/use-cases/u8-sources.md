# U8: pods, hosts and cloud inventories as panes

![Where the fleet's nodes come from](../diagrams/use-case-u8-sources.svg)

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

Read more: [Fleet](../fleet.md#fleet-imux-fleet).
