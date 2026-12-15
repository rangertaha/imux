# The crates

imux is a workspace of crates. Each has its section here: everything in
it, how to use it, with examples and pictures.

The ctm crates make the terminal interface, and any application can
build on them; the imux crates are the multiplexer, its services and
its mesh.

| crate | what it is |
|---|---|
| [ctm](ctm/index.md) | the tiling manager: the screen, its panes and everything drawn around them |
| [ctm-widgets](ctm-widgets.md) | ready-made widgets: lists, forms, charts, trees, dialogs and more |
| [ctm-core](ctm-core.md) | the tree of panes, commands, keys and the config, with no drawing |
| [ctm-data](ctm-data.md) | live data: sources, feeds and the waker |
| [ctm-app](ctm-app.md) | the runner an application's main calls |
| [imux](imux.md) | the program: sessions, pane kinds, commands |
| [imux-kernel](imux-kernel.md) | the router of messages between a session and its services |
| [imux-store](imux-store.md) | the database: what was typed and run, notes, timings, the mesh's records |
| [imux-search](imux-search.md) | search over what the panes showed |
| [imux-mesh](imux-mesh.md) | sessions on many machines, over libp2p |
| [imux-fleet](imux-fleet.md) | the machines imux reaches, named and tagged |
| [imux-agents](imux-agents.md) | AI agents in panes |
| [imux-dag](imux-dag.md) | tasks run in order, across machines |
| [imux-nu](imux-nu.md) | the Nushell plugin |

```{toctree}
:hidden:
:maxdepth: 2

ctm/index
ctm-widgets
ctm-core
ctm-data
ctm-app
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
