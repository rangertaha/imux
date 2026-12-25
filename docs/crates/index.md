# The crates

imux is a workspace of crates. Each has its section here: everything in
it, how to use it, with examples and pictures.

They are the multiplexer, its services and its mesh. The terminal
interface (the tiling, the bar, the widgets) is
[i3tui](https://rangertaha.github.io/i3tui/), a framework of its own that any
application can build on.

| crate | what it is |
|---|---|
| [imux](imux.md) | the program: sessions, pane kinds, commands |
| [imux-kernel](imux-kernel.md) | the router of messages between a session and its services |
| [imux-store](imux-store.md) | the database: what was typed and run, notes, timings, the mesh's records |
| `imux-state` | what imux keeps of its own (layouts, notes, records), encrypted, or in files with no keychain |
| [imux-search](imux-search.md) | search over what the panes showed |
| [imux-mesh](imux-mesh.md) | sessions on many machines, over WireGuard |
| `imux-cloud` | [relays on a cloud](../cloud.md), made with OpenTofu |
| [imux-fleet](imux-fleet.md) | the machines imux reaches, named and tagged |
| [imux-agents](imux-agents.md) | AI agents in panes |
| [imux-dag](imux-dag.md) | tasks run in order, across machines |
| [imux-nu](imux-nu.md) | the Nushell plugin |

```{toctree}
:hidden:
:maxdepth: 2

imux
imux-kernel
imux-store
imux-search
imux-mesh
imux-fleet
imux-agents
imux-dag
imux-nu
```
