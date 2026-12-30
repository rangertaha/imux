# Roles

Four roles, each allowed everything the one before it is, and more.

![Four roles as steps, each allowing all below it](../diagrams/security-roles.svg)

| role | may |
|---|---|
| `none` | connect, and call nothing (a mesh peer only) |
| `viewer` | read: list panes, read them, stream their output, subscribe to events |
| `operator` | act: type and press keys, open and close panes, run commands, publish its own events, provide methods of its own |
| `admin` | everything: publish the session's events, replace its methods, rename and reload the session, read what is private |

## Where a caller's role comes from

| caller | role |
|---|---|
| anything on the session's socket (you, `imux call`, `imux mcp`) | `admin` |
| a service | its manifest's, `operator` unless it says |
| a Rune script | the session's in `main`, hooks and keys; its caller's when a command line or a call runs it |
| a mesh peer on an allow list | the one `mesh.toml` gives it, `viewer` unless it says |
| a mesh peer with a certificate | the certificate's, never above the node's `ca.most` |
| a service acting for a peer | the lower of its own and the peer's |

## What only an admin reads from afar

What is a person's own: what they typed and pasted, passwords at a
prompt too (`input.history`, `input.read`, `input.replay`,
`store.typed`), their notes (`note.list`, `note.read`, `store.notes`),
and their own actions (`operator.read`), and the events they are told
on (`input.*`, `note.*`, `operator.*`). On the same machine what was typed
(`input.history`, `input.replay`, `store.typed`) takes an operator, and the
rest stays a viewer's, for your own agents; from a mesh peer, all of it is
only an admin's.

## Narrowing an operator

An operator peer can be held to less than every pane:

```toml
[peer.ci]
id = "12D3KooW…"
role = "operator"
sessions = ["build"]                     # only this session
open = ["make test", "kubectl get *"]    # only panes opened with these
```

`open` takes the words as written, more arguments only after a last
`*`, so it never allows everything by accident.
