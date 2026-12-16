# Security

Who may reach a session, what each may do there, and how imux makes
sure of both. The whole of it rests on a few rules:

![Every call passes four checks: who, role, the kernel, the feature](../diagrams/security-layers.svg)

- **One place decides.** Every call, from any caller, goes through the
  session's kernel, which checks the caller's role against what the
  call needs. There is no second way in.
- **Deny by default.** The mesh is off until configured and accepts no
  peer it was not told of. A shared folder, a forwarded port, a command
  a peer may run: each is nothing until listed.
- **The least that works.** A peer gets `viewer` unless given more. A
  service acting for someone with less (the mesh, for a peer) acts
  with the lower of the two roles. A node never acts for a third node.
- **What is yours stays yours.** What you typed (passwords at a prompt
  too), your notes and your own actions are read by a peer only if it
  is an admin.

| page | what it covers |
|---|---|
| [Authentication](authentication.md) | how each caller is known: the socket, services, scripts, mesh peers, certificates, YubiKeys |
| [Authorization](authorization.md) | how the kernel checks every call, and how a mesh node checks a peer's |
| [Roles](roles.md) | `none`, `viewer`, `operator`, `admin`: what each may do, and where each caller's comes from |
| [Permissions](permissions.md) | what each feature allows on top: shared folders, forwarded ports, commands a peer may open, the fleet's inventory |

The mesh's design and threat model is [its own page](../mesh.md), and
its certificates and YubiKeys are in [PKI](../pki.md).

```{toctree}
:hidden:

Roles <roles>
Permissions <permissions>
Authentication <authentication>
Authorization <authorization>
PKI <../pki>
Threat model <../mesh>
```
