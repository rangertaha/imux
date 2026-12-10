---
title: Architecture
---

# Architecture

imux is a lean core and a kernel that extensions join. The core keeps
sessions alive, tiles terminals and draws them; everything else (plans,
agents, the fleet, history, search, the mesh) is an extension: part of
the `imux` program (`imux mesh`, `imux store`, …), run by a session as a
process of its own when switched on (`imux NAME enable`, `start`), that
speaks the [service protocol](extending.md) and can be replaced.

```mermaid
flowchart LR
  subgraph clients[Clients]
    t1[terminal: imux attach]
    t2[another terminal]
    cli[imux call, imux stream]
    mcp[imux mcp: an AI agent]
  end
  subgraph session[A session: imux server]
    tiles[tiling tree: ctm]
    panes[terminal panes: PTY + vt100]
    kernel((kernel))
    streams[pane streams]
  end
  subgraph ext[Extensions: processes of their own, part of imux]
    dag[imux dag]
    agents[imux agents]
    fleet[imux fleet]
    store[imux store: SurrealDB]
    search[imux search]
    mesh[imux mesh: libp2p]
  end
  t1 & t2 --> tiles
  cli --> kernel
  cli --> streams
  mcp --> kernel
  tiles --- panes
  panes --- streams
  kernel <--> dag & agents & fleet & store & search & mesh
  mesh <-. QUIC, Noise .-> other[(other machines' sessions)]
```

## The contracts

| Contract | What it carries | Reference |
|---|---|---|
| Service protocol | JSON lines: `subscribe`, `provide`, `publish`, `call`, `reply` | [extending.md](extending.md#messages) |
| Host API | the session's methods (`pane.*`, `session.*`, `command.*`, `keys.bind`, `bar.set`) and events, each with the role it needs | [extending.md](extending.md#the-host-api) |
| Streams | a pane's `output`, `input`, `events`, `stdout`, `stderr`, `gate` and channels, as raw bytes | [extending.md](extending.md#streams) |
| Feed panes | a pane an extension draws, its keys coming back | [extending.md](extending.md#feed-panes) |
| Roles | viewer, operator, admin: checked by the kernel on every call, also for the mesh's peers | [extending.md](extending.md#roles), [mesh.md](mesh.md) |

## Roles, from the inside out

```mermaid
flowchart TB
  peer[a mesh peer] -->|its role, from mesh.toml or its certificate| node[imux mesh: admin]
  node -->|call with at most the peer's role| kernel((kernel))
  svc[an extension] -->|its manifest's role| kernel
  kernel -->|refuses what the role may not| host[the session's methods]
  kernel --> providers[other extensions' methods: told the caller's role]
```

A role is checked in one place, the kernel. A service acting for someone
with less (the mesh, for a peer) names that role on its calls, and the
kernel takes the lower of the two.
