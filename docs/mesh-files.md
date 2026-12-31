# Files between nodes: imux cp

`imux cp` (the same as `imux mesh cp`) copies files and folders between
this machine and a node, as `scp` does, one side `NODE:PATH`:

![Only the chunks the receiver lacks travel](diagrams/mesh-files.svg)

```sh
imux cp db1:~/logs/app.log .          # pulled here
imux cp ./build db1:/srv/app/         # pushed into a folder there
imux cp --force ./build db1:/srv/app/ # a file there with other content replaced
imux cp --from db2 --from db3 db1:/srv/app/build ./build   # chunks from all three
```

A node takes part only for the folders it shares, and only for the role
it names (an admin's unless said):

```toml
[files]
folders = ["~/shared", "/srv/app"]  # nothing is shared until listed
role = "admin"                      # or "operator"
most = "10G"                        # the most one transfer brings here
                                    # (each file, folder, link 4 KB more)
```

It goes on a stream of its own, `/imux/mesh/file/1`, checked as a call
is (`file.get`, `file.put`: the peer's role, the request fresh and not
replayed, its rate), then against `[files]`: the path, links resolved,
must be inside a shared folder; every transfer is in the audit log, at
most 4 at once from a peer.

Files are content addressed. Each is cut where its content says
(FastCDC, chunks of 16 to 256 KB, 64 KB on average) and each chunk is
named by its BLAKE3 hash. The side that sends lists the tree, each
file's chunks with it; the side that receives asks only for the chunks
it has nowhere else (the file it replaces, a copy cut short before) and
checks each one's hash as it lands. So a copy made again sends nothing,
a file changed in the middle sends only the chunks near the change, and
a copy cut short goes on where it stopped, given the same folder to land
in. (A folder copied to a name not there yet takes that name; copied
there again, it lands inside it, as with `scp`.) Whichever side opened the
stream, the one that receives drives it.

With a store, each side keeps where the chunks of the files it sent or
took are (files of 1 MB or more; `store.chunks.find`, `store.chunks.keep`,
an admin's): a copy then takes a chunk from any of them, not only the
file it replaces, so the same build copied to a second folder sends
nothing. A place is taken only while its file is as it was kept (its
size, modified time and inode the same), and each chunk's hash is
checked again as it is read. The index keeps at most 4 million places,
the oldest let go; with no store, a copy reuses only the file it
replaces.

A pull can take chunks from other nodes too (`--from NODE`, as many as
wanted). For each file of 1 MB or more, the chunks not here already are
shared out, the node that sends one share and each other node one, all
at once; what the others lack, the node that sends gives after. Another
node answers (`file.chunks`, checked as `get` is) only from its index:
files it has sent or taken, inside a folder it shares, as they were
kept. Each chunk is checked by its hash as it lands, whoever gave it,
and a node that fails is asked no more. The file's wants go in rounds,
so a chunk can be asked again of the node that sends; chunks are
written where they go in the file, so they can come in any order.

A copy shows how far it is on stderr (a percent, bytes done of the
tree's, the rate); run in an imux pane, it also sets the pane's
progress (OSC 9;4), so the pane's bar and the progress list follow it,
red if it fails. The sender says the tree's size first, so both ends
know the whole. A node lists the transfers peers have going on it, each
with its peer, `get` or `put`, the path, and bytes done of the total:
`imux call mesh.transfers` (an operator's).

On the command line, `:cp FROM TO` runs `imux cp` in a pane of its own,
in the folder of the pane it was typed in; the pane stays when it ends,
to read. An agent copies with `mesh_copy` and lists with
`mesh_transfers` ([MCP](mcp.md)).

What lands, lands safely:

- A name in the tree is plain parts only (no `..`, nothing absolute),
  and nothing is written through a link, one there already or one the
  tree made.
- Each file is written as `.NAME.imux-part` (a very long name cut short)
  beside its place and moved
  over it once whole: never half a file. One copy lands on a file at a
  time (`.NAME.imux-lock` held while it does); a second at once is
  refused, `another copy lands there now`.
- A file there with other content is refused unless `--force`; one with
  the same content is left as it is, its executable bit made as sent.
- A long list of refusals says the first 100, then how many more.
- Links in a folder are kept as links, never followed (one named itself is
  what it leads to, under its own name); of a file's mode only the
  executable bit is kept.
