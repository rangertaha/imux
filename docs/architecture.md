# Architecture

imux is a lean core and a kernel that extensions join. The core keeps
sessions alive, tiles terminals and draws them; everything else (plans,
agents, the fleet, history, search, the mesh) is an extension: part of
the `imux` program (`imux mesh`, `imux store`, …), run by a session as a
process of its own when switched on (`imux NAME enable`, `start`), that
speaks the [service protocol](extending.md) and can be replaced.

![Clients reach a session's tiling and kernel; the extensions sit around the kernel; the mesh reaches other machines](diagrams/architecture-overview.svg)

## The contracts

| Contract | What it carries | Reference |
|---|---|---|
| Service protocol | JSON lines: `subscribe`, `provide`, `publish`, `call`, `reply` | [extending.md](extending.md#messages) |
| Host API | the session's methods (`pane.*`, `session.*`, `command.*`, `keys.bind`, `bar.set`) and events, each with the role it needs | [extending.md](extending.md#the-host-api) |
| Streams | a pane's `output`, `input`, `events`, `stdout`, `stderr`, `gate` and channels, as raw bytes | [extending.md](extending.md#streams) |
| Feed panes | a pane an extension draws, its keys coming back | [extending.md](extending.md#feed-panes) |
| Roles | viewer, operator, admin: checked by the kernel on every call, also for the mesh's peers | [extending.md](extending.md#roles), [mesh.md](mesh.md) |

## Roles, from the inside out

![Every call carries a role, and the kernel checks it](diagrams/architecture-roles.svg)

A role is checked in one place, the kernel. A service acting for someone
with less (the mesh, for a peer) names that role on its calls, and the
kernel takes the lower of the two.
