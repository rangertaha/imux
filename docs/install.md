# Install and build

## Install

Each release on [GitHub](https://github.com/rangertaha/imux/releases)
carries imux built for Linux (x86_64, aarch64; glibc 2.35 or
later), macOS (Apple silicon, Intel) and Windows (x86_64), for FreeBSD
without the mesh and the store, and `SHA256SUMS`. Each archive but
FreeBSD's holds the [Nushell plugin](nushell.md) too (`nu_plugin_imux`).
0.0.5 is for Linux only, and adds nothing but a notice about the mesh:
elsewhere, take 0.0.4.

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

With Nix, the repository is a flake, built from the source. Name a release:
between releases imux builds against an [i3tui](https://github.com/rangertaha/i3tui)
that is not published yet, from a clone beside its own (`../i3tui`), which
neither Nix nor `cargo install --git` fetches.

```console
$ nix run github:rangertaha/imux/v0.0.5
$ nix profile install github:rangertaha/imux/v0.0.5
```

Or from the source, with Cargo and Rust 1.95 or later (a clone builds
with the toolchain `rust-toolchain.toml` pins):

```console
$ cargo install --locked imux                    # from crates.io
$ cargo install --locked --git https://github.com/rangertaha/imux --tag v0.0.5 imux
$ make install                                   # in a clone: to ~/.local/bin
```

One program: the mesh, store, fleet, DAG, agents and search are part of
it (`imux mesh`, `imux store`, …), each off until `imux NAME enable` (every
session) or `imux NAME start` (this one). `--no-default-features` builds it
without the mesh, the store and search's Model2Vec models (features
`mesh`, `store` and `models`; search then goes by hashed words), which
need C and C++ a cross build may lack: buildable for the BSDs, and for
Windows and macOS from Linux.

On crates.io, imux builds with its own fork of `vt100` (`vendor/`),
published as `imux-vt100`, and i3tui's of `rune`, `i3tui-rune`.

### In a container

Each release is also an image, `ghcr.io/rangertaha/imux` (amd64 and
arm64): a headless session `main` (`imux server -s main`), for a server
or a mesh node. 0.0.5 has none: `latest` is 0.0.4.

```sh
docker run -d --name imux \
  -v imux-config:/home/imux/.config/imux \
  -v imux-state:/home/imux/.local/state/imux \
  -v imux-data:/home/imux/.local/share/imux \
  ghcr.io/rangertaha/imux
docker exec -it imux imux attach -t main
```

The config (mesh.toml, extensions) goes in the first volume, saved
layouts and what the mesh and the fleet record in the second, notes in the
third. `docker stop` ends the session. A container has no keychain, so the
store does not start there ([The store](store.md)), and the mesh's node
needs its key another way ([Mesh records](mesh-records.md)).

A release is a tag: with the workspace's version set in `Cargo.toml`,
`git tag v0.0.4 && git push origin v0.0.4`, then
`gh workflow run release.yml --ref v0.0.4`. The workflow builds each platform with
`contrib/release/package.sh` (`make dist` does the same for this machine)
and publishes the release. Started on a branch, the workflow only builds and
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
