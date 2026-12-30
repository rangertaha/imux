# U6: logs of many services, and messages to every node

![Two log panes filtered into one; a signed message, a notice on every node](../diagrams/use-case-u6-logs-and-messages.svg)

Logs side by side are panes; filtered, they are streams piped into a
filter (U2). Across machines, a remote pane's output streams here:

```console
$ imux mesh stream web1 -p 3 | grep ERROR
$ imux open -- imux mesh stream web1 -p 3      # in a pane of its own
```

And a message to every node (or an event any extension reacts to) goes
by gossip, signed by its author; a node takes it only from peers it lets
publish that topic:

```console
$ imux call mesh.say '{"text":"deploying at 5"}'   # a notice on each node that subscribes to message
$ imux call mesh.publish '{"topic":"build.done","data":{"ok":true}}'
```

Read more: [the mesh](../mesh.md), [Mesh](../mesh-service.md#mesh-imux-mesh).
