# Relays on a cloud: imux cloud

Two nodes that cannot reach each other directly meet at a relay, a small
server with an address of its own. `imux cloud` puts relays in the regions
you name on Google Cloud, and takes them away again. A relay passes on what
it cannot read ([how a mesh finds its nodes](mesh-service.md)).

![imux cloud has OpenTofu make a relay in your Google Cloud project; two nodes that cannot reach each other meet at it](diagrams/cloud-relays.svg)

It has been tried only against stand-ins for Google Cloud so far, never the
real one.

## What it needs

- a session whose mesh has a CA ([PKI](pki.md)): the relays serve the
  nodes that CA certified, and no one else;
- [OpenTofu](https://opentofu.org/docs/intro/install) 1.6 or later. Without
  one, imux offers to download 1.13.13 for its own use, and checks it against
  its published SHA-256. In a script, `imux cloud get-tofu` does that;
- Google's `gcloud`, logged in (`gcloud auth login`), and a project with
  billing on;
- imux for the servers: an [image made with Packer](https://github.com/Rangertaha/imux/tree/HEAD/infra/gcp-relay),
  or a release's archive. 0.0.5 and before cannot reach nodes of this
  version.

## Using it

```sh
imux cloud init --project my-project --image
imux cloud add relay eu us         # or a region by a name of yours: lab=us-east1
imux cloud list
imux cloud remove us
imux cloud destroy                 # everything it made
```

In place of `--image`, `--archive 'https://…/imux-….tar.gz#SHA256'` puts a
release on a plain Debian.

`add`, `remove` and `destroy` first show the servers they would make or take
away, and `add` what a relay may cost. Only `yes` goes on, and then exactly
what was shown is done. In a script, `--yes` says it beforehand. A command
that was interrupted is finished by running it again.

When it is done, this session's `mesh.toml` names the relays, and the lines
for the other nodes are printed.

## What it costs

About $10 to $14 a month for each relay by region, and $0.12 to $0.19 for each
GiB it passes on: an estimate from Google's list prices in December 2026,
before tax and any free tier. Google bills you, not imux, and imux sets no
limit: a budget alert in Google's console tells you of more.

## Where things are kept

- The setup, the relays and OpenTofu's state are in imux's encrypted
  database, so they are in `imux backup` too. A machine with no system
  keychain cannot run it.
- Each relay's key is made here, put in Google's Secret Manager, and not
  kept. A relay taken away and added again has a new ID.
- Your login stays with `gcloud`. imux asks it for a token, good for an hour
  at most, and gives that to OpenTofu.
- `~/.local/state/imux/cloud` has OpenTofu's working files, and the
  OpenTofu imux downloaded: no key and no state.
