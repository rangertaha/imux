# Install and build

## Install

> **If you run a mesh:** the release after 0.0.5 moves it to WireGuard, and
> its nodes cannot reach nodes on 0.0.5 or older. Upgrade all your nodes
> together, relays first, and not over the mesh itself.

0.0.5 itself comes built for Linux, and from the source everywhere else
(`cargo install --locked imux`): it is 0.0.4 with that notice.

Each release on [GitHub](https://github.com/rangertaha/imux/releases)
carries imux built for Linux (x86_64, aarch64; glibc 2.35 or
later), macOS (Apple silicon, Intel) and Windows (x86_64), for FreeBSD
without the mesh and the store, and `SHA256SUMS`. Each archive but
FreeBSD's holds the [Nushell plugin](nushell.md) too (`nu_plugin_imux`):

```console
$ curl -LO https://github.com/rangertaha/imux/releases/download/v0.0.5/imux-0.0.5-x86_64-unknown-linux-gnu.tar.gz
$ grep x86_64-unknown-linux-gnu SHA256SUMS | sha256sum -c   # SHA256SUMS from the same release
$ tar xzf imux-0.0.5-x86_64-unknown-linux-gnu.tar.gz
$ install -m755 imux-0.0.5-x86_64-unknown-linux-gnu/imux ~/.local/bin/
```

On Debian, Ubuntu, Fedora and the like, the release's `.deb` and `.rpm`
install the same programs in `/usr/bin`, the systemd user unit in
`/usr/lib/systemd/user` (see [As a service](platforms.md#as-a-service)
for its use), and upgrade and remove as any package does:

```console
$ curl -LO https://github.com/rangertaha/imux/releases/download/v0.0.5/imux_0.0.5_amd64.deb
$ sudo apt install ./imux_0.0.5_amd64.deb          # arm64: imux_0.0.5_arm64.deb

$ curl -LO https://github.com/rangertaha/imux/releases/download/v0.0.5/imux-0.0.5.x86_64.rpm
$ sudo dnf install ./imux-0.0.5.x86_64.rpm         # aarch64: imux-0.0.5.aarch64.rpm
```

`SHA256SUMS` covers them as it covers the archives.

On Windows, with [Scoop](https://scoop.sh) (the bucket follows the
releases by itself):

```console
> scoop bucket add imux https://github.com/rangertaha/scoop-imux
> scoop install imux/imux
```

With Nix, the repository is a flake, built from the source:

```console
$ nix run github:rangertaha/imux
$ nix profile install github:rangertaha/imux
```

Or from the source, with Cargo and Rust 1.95 or later (a clone builds
with the toolchain `rust-toolchain.toml` pins):

```console
$ cargo install --locked imux                    # from crates.io
$ cargo install --locked --git https://github.com/rangertaha/imux imux   # the latest
$ make install                                   # in a clone: to ~/.local/bin
```

One program: the mesh, store, fleet, DAG, agents and search are part of
it (`imux mesh`, `imux store`, …), each off until `imux NAME enable` (every
session) or `imux NAME start` (this one). `--no-default-features` builds it
without the mesh, the store and search's Model2Vec models (features
`mesh`, `store` and `models`; search then goes by hashed words), which
need C and C++ a cross build may lack: buildable for the BSDs, and for
Windows and macOS from Linux.

On crates.io, imux builds with its own forks of `vt100`, `rune` and
`libp2p-stream` (`vendor/`), published as `imux-vt100`, `imux-rune` and
`imux-libp2p-stream`.

### In a container

Each release is also an image, `ghcr.io/rangertaha/imux` (amd64 and
arm64): a headless session `main` (`imux server -s main`), for a server
or a mesh node.

```sh
docker run -d --name imux \
  -v imux-config:/home/imux/.config/imux \
  -v imux-state:/home/imux/.local/state/imux \
  ghcr.io/rangertaha/imux
docker exec -it imux imux attach -t main
```

The config (mesh.toml, extensions) goes in the first volume, the
mesh's keys and the store in the second. `docker stop` ends the session.

A release is a tag: with the workspace's version set in `Cargo.toml`,
`git tag v0.0.5 && git push origin v0.0.5` runs
`.github/workflows/release.yml`, which builds each platform with
`contrib/release/package.sh` (`make dist` does the same for this machine)
and publishes the release. Started by hand, the workflow only builds and
keeps the archives as the run's artifacts.

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

Licensed under the [GNU GPL, version 3 or later](https://github.com/rangertaha/imux/blob/main/LICENSE) (GPL-3.0-or-later).
Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in imux shall be licensed as above, without any
additional terms or conditions.
