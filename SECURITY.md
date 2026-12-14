# Security

## Supported versions

imux is young: only the latest release, and `main`, get fixes.

## Reporting a vulnerability

Please don't open a public issue. Report it privately through GitHub's
**[Report a vulnerability](https://github.com/rangertaha/imux/security/advisories/new)**
form (the repository's Security tab), with:

- what is affected (the server, the client, `imux mcp`, the mesh, an
  extension) and the version or commit;
- how to reproduce it, and what an attacker gains;
- any fix or workaround you know of.

I'll answer within a week, keep you told as it is fixed, and credit you
in the advisory unless you'd rather not be named.

## What counts

Most worth hearing about: a way past the session socket's owner check
or a client's role, a mesh peer reaching what its trust record does not
grant (records, panes, the node's keys), a PKI or token flaw, secrets
written where others can read them, and a pane's output reaching the
outside (the clipboard, the terminal) in a way it shouldn't.
