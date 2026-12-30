# Port forwarding: imux forward and imux mesh proxy

`imux forward` (the same as `imux mesh forward`) makes a port here
reach a service on a node, as `ssh -L` does: a database, a dev server,
anything on TCP the node can connect to.

![A port here reaches a service on a node over the mesh](diagrams/mesh-ports.svg)

```sh
imux forward db1:5432                 # 127.0.0.1:5432 here is db1's own localhost:5432
imux forward db1:10.0.0.5:5432 15432  # a service db1 reaches, on 15432 here
imux forward --bind 0.0.0.0 web1:3000 # listened on every address here
```

It runs until Ctrl+C. On the command line, `:forward NODE:[HOST:]PORT
[LOCAL]` runs one in a pane of its own, named for it: it lasts as long
as the pane, and closing the pane stops it; the pane is in the session's
layout, so a session brought back (after a crash, or `imux kill --keep`)
forwards again. An agent does the same with
`mesh_forward`, and stops it with `close_pane` ([MCP](mcp.md)).

Each connection made to the port here is a
stream of its own to the node (`/imux/mesh/forward/1`), which connects
to the service and copies the bytes both ways until either side ends.

A node forwards only where it says, and only for the role it names (an
admin's unless said):

```toml
[forward]
allow = ["localhost:5432", "127.0.0.1:*", "10.0.0.5:5432"]  # nothing until listed
role = "admin"                                             # or "operator"
```

Each connection is checked as a call is (`forward.connect`: the peer's
role, the request fresh and not replayed, its rate), then against
`[forward]`: the host as asked and its port must be listed (a host is
matched by the name asked, so list the names peers use). Every
connection is in the audit log; a peer has at most 64 at once through a
node (UDP's are counted apart, [below](#udp)). While one is open it is in the node's `mesh.transfers`, its bytes
both ways so far.

## Every node at once: a SOCKS5 proxy

A forward reaches one service. `imux mesh proxy` reaches any a node
allows, by name, for a program that takes a SOCKS5 proxy (a browser, curl):

```sh
imux mesh proxy                       # on 127.0.0.1:1080
curl -x socks5h://127.0.0.1:1080 http://web1.mesh:8080
```

![The proxy in a pane, curl beside it: web1's page by its name, example.com refused](img/proxy.svg)

`web1.mesh:8080` is port 8080 on the node `web1`, its own `localhost`: list
it there as `localhost:8080`. Nothing else is reached unless you name a node
to go through, for the hosts only it can see:

```sh
imux mesh proxy 1081 --via gw1        # 10.0.0.5:80 is then what gw1 reaches there
```

Each connection is a forward like any other: `[forward] allow` and `role`
on the node decide, and it is audited, counted and limited the same way. A
host is matched as the program asked for it, so `gw1` lists `10.0.0.5:80`.

- Say `socks5h`, with the `h`: with `socks5` curl asks DNS for the name
  first. In Firefox, tick "Proxy DNS when using SOCKS v5".
- A browser asks for names in lower case, so it reaches only nodes named so.
- It takes TCP only, at most 256 connections at once.
- A command given `--key` or `--config` still goes through the session's node
  when that node has the same key and configuration.
- It asks no password: any user of this machine can use a port on
  127.0.0.1, as with a forward. A socket in a folder of yours keeps them out,
  where the program takes one: `imux mesh proxy ~/.mesh.sock`.
- `--bind` listens on another address, for anyone who can reach it.

To have programs in new panes use it with nothing said to each, put its port
(or `HOST:PORT`) in the config:

```text
set $mesh_proxy 1080
```

New panes then have `ALL_PROXY=socks5h://127.0.0.1:1080`, and `NO_PROXY` for
this machine's own ports (yours is kept if you set one). It is off unless
you say so, for two reasons: a program that reads `ALL_PROXY` sends it
everything, so without `--via` it reaches nothing but the mesh, and with no
proxy running it reaches nothing at all. imux does not start the proxy.

`:proxy [PORT] [--via NODE]` runs one in a pane, and `mesh_proxy` does it
for an agent. It lasts as long as the pane, and is back with the session, as
a forward is.

## The other way: a port there reaching a service here

`imux forward -R` is `ssh -R`: the node listens on a port, and each
connection made to it reaches a service on this machine.

```sh
imux forward -R web1:8080 3000        # web1's localhost:8080 reaches localhost:3000 here
imux forward -R web1:8080             # ... localhost:8080 here
```

A node listens only where its `[forward] listen` says (nothing until
listed), for the same role as above:

```toml
[forward]
listen = ["localhost:8080", "127.0.0.1:*"]
```

Every stream is still opened from here, so it works however `imux
forward` reaches the node. One (`forward.listen`, checked as a call is,
then against `listen`) asks the node to listen, and lasts as long as
the listener: Ctrl+C here closes the port there. The node says on it
when a connection comes, and a stream of its own (`forward.take`) takes
each one, which only the peer that asked may. A connection waits at
most 10 seconds to be taken, and 16 at most wait; a peer has at most 16
ports listened on at once. The listener is in the node's
`mesh.transfers` (`listen`) while it lasts, each connection too, and
each is in its audit log. `:forward -R …` and `mesh_forward` with
`reverse` do the same in a pane.

## Unix sockets

Either end, on either side, may be a Unix socket (`unix:PATH`, an
absolute path there; here, a path, made absolute from the folder you are
in), on Linux, macOS and the BSDs:

```sh
imux forward db1:unix:/var/run/postgresql/.s.PGSQL.5432 15432   # a port here, a socket there
imux forward box1:unix:/run/docker.sock ./box1-docker.sock      # a socket here, one there
imux forward -R web1:unix:/tmp/dev.sock 3000                    # a socket there, a port here
```

A node lists a socket by its exact path, in `allow` or `listen`:

```toml
[forward]
allow = ["unix:/var/run/postgresql/.s.PGSQL.5432"]
listen = ["unix:/tmp/dev.sock"]
```

A socket listened on, here or on the node, takes a path that is free:
a file there already is never replaced, and the socket's file is
removed when the forward stops. Forwarding a socket gives whoever
reaches the port all the socket gives (Docker's is root on that
machine): list one only for a role you would trust with that.

## UDP

`udp:` before the service forwards UDP; the end here is then a UDP port
too, and the node lists it as `udp:HOST:PORT` (or `udp:HOST:*`):

```sh
imux forward db1:udp:53 5353            # 127.0.0.1:5353 here is db1's own DNS
imux forward -R web1:udp:localhost:9000 9000
```

```toml
[forward]
allow = ["udp:localhost:53"]
listen = ["udp:localhost:9000"]
```

Each client (its address and port) is an association of its own: a
stream to the node, its datagrams kept whole, each answer sent back to
it, and a socket of its own on the node, so the service sees one peer a
client. An association quiet for a minute ends; a port listened on keeps
at most 100 clients at once, a new one taking the place of the one quiet
longest, and a peer has at most 128 associations through a node. A name with an IPv4 address and an IPv6
one (`localhost`) is taken as its IPv4 one, as UDP has no handshake to
try both by.
