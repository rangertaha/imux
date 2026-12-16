# U10: a remote machine's files and services, here

```mermaid
flowchart LR
  subgraph here[your machine]
    editor[your editor and tools]
    port[localhost:5432]
  end
  subgraph db1[db1, a mesh node]
    pg[postgres on its localhost]
    logs[/srv/app/logs/]
  end
  editor -->|imux cp db1:/srv/app/logs .| logs
  port -->|imux forward db1:5432| pg
```

You work on your own machine while the service runs on another: a
database, a dev server, a build box. Over the mesh, its files come to
you and its ports reach you, with the peer's role checked and every
transfer and connection in the node's audit log, and no SSH account
is needed there.

On the node, share only what you mean to (nothing is until listed):

```toml
[files]
folders = ["/srv/app"]

[forward]
allow = ["localhost:5432", "localhost:3000"]
```

Then, from here:

```sh
imux forward db1:5432 &             # psql -h localhost now reaches db1's postgres
imux forward db1:3000 13000 &       # db1's dev server on localhost:13000
imux cp db1:/srv/app/logs ./logs    # its logs, to grep here
imux cp ./build db1:/srv/app/       # a build pushed there
imux cp ./build db1:/srv/app/       # again after a small change: only the changed chunks go
```

Copies are content addressed, so copying a build again sends only what
changed, and a copy cut short continues where it stopped. A copy run in
a pane fills the pane's progress bar; `:cp FROM TO` runs one in a pane
of its own, and `:forward NODE:PORT` one that lasts as long as its pane;
`imux call mesh.transfers` on the node lists every copy and open
forward with its bytes so far. An agent does the same with `mesh_copy`,
`mesh_forward` and `mesh_transfers`.

Read more: [files and port forwarding](../mesh-network.md#files),
[the mesh](../mesh.md), [joining a network](../mesh-network.md).
