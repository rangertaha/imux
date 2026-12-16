# Authorization: what a caller may do

Once imux knows who is calling, the kernel decides what the call may
do. It decides in one place, every time.

![Every call carries a role, and the kernel checks it](../diagrams/architecture-roles.svg)

## The kernel's check

Every method has the least role that may call it: the session's own
methods theirs ([the host API](../extending.md#the-host-api) lists
each), a service's the one it named when it provided it (`operator`
unless it says). The kernel refuses a call from a lower role. It checks
publishing the same way:

- Publishing under the session's topics (`pane.`, `session.`, `input.`,
  `mesh.`, `fdc3.` and the rest) needs an `admin`, so no service can
  pass off an event as the session's or a peer's.
- Any other publish, and providing a method of one's own, needs an
  `operator`; providing one of the session's methods, so replacing it,
  needs an `admin`.
- A prefix kept for a service (`store.` for the store) is refused to any
  other below `admin`.
- A provider sees its caller's role on each call and may refuse more.

## Acting for someone else

A service that acts for a caller with less names that caller's role on
its calls, and the kernel takes the lower of the two. The mesh does
this for every peer: a `viewer` peer's call is a viewer's, however much
the mesh itself may do. A Rune script run by a caller is held to that
caller's role, for everything it does later too.

## On a mesh node

The node that owns the panes checks each peer's request against the
same table, on every request:

- Its role, from the allow list or its certificate, never more than
  the node's own limit for the CA (`ca.most`).
- No transitive trust: a request names its caller, and the caller must
  be the peer on the connection. One node never acts for another.
- Each request is fresh: one older than 30 seconds, or seen before, is
  refused.
- Rates: each peer is held to its calls, reads and typing a second.
- A node's own methods (`mesh.*`: reload, revoke, peers) and the
  store's record of its grants (`store.mesh.*`) are never a peer's to
  call, whatever its role.

What else a feature asks for is in [permissions](permissions.md).
