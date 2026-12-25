# Relays on Google Cloud

Tiny Compute Engine servers running imux as mesh relays, one in each
region you name, for nodes that cannot reach each other directly. They
pass on the nodes' encrypted traffic: a relay can see who talks to whom
and how much, not what is said. The nodes can call nothing on it.

- `image/`: Packer makes the servers' image from Debian 13, with Salt
  putting imux and its service in. There is no key in it.
- the rest: [OpenTofu](https://opentofu.org), 1.6 or later, makes the
  servers. Each has a network, a fixed address and a key of its own, UDP
  and TCP port 4001 open to all, and SSH through Google's tunnel only.

Not yet run on Google Cloud itself: the image and the servers are checked
only as far as a machine without an account can.

## The image

```sh
gcloud auth application-default login
cd image
packer init .
packer build -var project_id=MY-PROJECT -var imux_binary=../../../target/release/imux .
```

Packer makes a server for some minutes, in the project's `default` network
unless `-var network=NAME` says otherwise. A build that cannot run imux on
Debian 13 fails here.

## The keys

Each relay needs a key of its own, never a copy of another node's. On a
machine with a keychain (which keeps a copy):

```sh
for relay in us eu asia; do
  home=$(mktemp -d)
  echo "$relay: $(HOME=$home imux mesh id)"
  HOME=$home imux mesh key export "$relay.key"
done
```

Copy `example.tfvars` to `relay.tfvars` and fill it in: the project, each
relay's region and ID, and `ca_root`, the root of your mesh's CA
([`../local`](../local/README.md) makes one). The relays serve every node
it certified. Without a CA, name each node in `peers` with its ID.
Then make the secrets, put the keys in, and make the rest:

```sh
tofu init
tofu apply -var-file=relay.tfvars -target=google_secret_manager_secret.node_key
for relay in us eu asia; do
  gcloud secrets versions add "imux-relay-$relay-node-key" \
    --project=MY-PROJECT --data-file="$relay.key" && rm "$relay.key"
done
tofu apply -var-file=relay.tfvars
```

OpenTofu never sees the keys, so they are not in its state. A server
fetches its own at boot, and can read no other's.

## Using them

`tofu output` gives the lines for each node's `mesh.toml`. A node
behind NAT names the relays it is reached through; with two or more, it
stays reachable when one goes:

```toml
relays = [
  "/ip4/203.0.113.7/udp/4001/quic-v1/p2p/12D3KooW…",
  "/ip4/198.51.100.9/udp/4001/quic-v1/p2p/12D3KooW…",
]
```

On the nodes that call it, `addr` is each of those addresses it is reached
through, then `/p2p-circuit/p2p/` and its own ID (for one in `peers`,
`peer_addresses` has them), and each relay is a peer with no rights:

```toml
[peer.relay-eu]
id = "12D3KooW…"
role = "none"

[peer.laptop]
id = "12D3KooW…"
addr = ["/ip4/203.0.113.7/udp/4001/quic-v1/p2p/12D3KooW…/p2p-circuit/p2p/12D3KooW…"]
```

## Looking after them

```sh
gcloud compute ssh imux-relay-eu --zone=europe-west1-b --tunnel-through-iap
sudo journalctl -u google-startup-scripts -u imux-relay
```

A new image, or a change to `ca_root` or `peers`, replaces the servers, all at once: to do it
one by one, apply with `-target='google_compute_instance.relay["eu"]'`
first. The servers hold nothing of their own, and their addresses stay.
Adding a region to `relays` touches no other. `tofu destroy` takes
everything away but the images, the keys' secrets too.

Each server, its disk, its address and the traffic it passes on are
billed: see Google's prices and what its free tier covers.
