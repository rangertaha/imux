# This machine, with a CA of its own

`setup.sh` makes a CA for your mesh, certifies this machine's node with it
and joins the mesh. Nodes then know each other by certificate: a new one
needs signing once, and no list anywhere changed.

```sh
imux new -d                 # unless a session runs already
./setup.sh laptop           # this node's name
```

The CA's keys go in the system's keychain, or stay on a YubiKey (`CA_ARGS`
in the script). They sign every node, so back them up: `imux backup`. The
last line it prints, `ca_root`, is public: put it in
`../gcp-relay/relay.tfvars`, and the relays serve whatever this CA
certified. Once they run, say where they are:

```sh
./setup.sh laptop $(cd ../gcp-relay && terraform output -json relays | jq -r '.[]')
```

A node listens on port 4001 and takes other certified nodes as viewers;
`MOST=operator` lets those certified as operators type here.

## Another machine

There, `imux mesh id` prints its ID. Sign it here:

```sh
imux mesh ca sign node web1 --key 12D3KooW… --role operator > web1.chain
```

and there, with that file (no secret) and the same root:

```sh
imux mesh enable
imux mesh join --ca-root 'ecdsa:…' --chain web1.chain --relay /ip4/…
```

Certificates last 90 days: run `setup.sh` again here, or sign again, before
then. For many servers, one can sign and renew on its own: see
[Enrollment](../../docs/pki.md#enrollment). `imux mesh ca revoke` takes a
certificate back.
