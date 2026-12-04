---
title: Install and build
---

# Install and build

## Install

Each release on [GitHub](https://github.com/rangertaha/imux/releases)
carries every program built for Linux (x86_64, aarch64; glibc 2.35 or
later), macOS (Apple silicon, Intel) and Windows (x86_64), the core
alone for FreeBSD, and `SHA256SUMS`:

```console
$ curl -LO https://github.com/rangertaha/imux/releases/download/v0.0.1/imux-0.0.1-x86_64-unknown-linux-gnu.tar.gz
$ grep x86_64-unknown-linux-gnu SHA256SUMS | sha256sum -c   # SHA256SUMS from the same release
$ tar xzf imux-0.0.1-x86_64-unknown-linux-gnu.tar.gz
$ install -m755 imux-0.0.1-x86_64-unknown-linux-gnu/imux* ~/.local/bin/
```

Or from the source, with Cargo and Rust 1.95 or later (a clone builds
with the toolchain `rust-toolchain.toml` pins):

```console
$ cargo install --locked --git https://github.com/rangertaha/imux imux   # and imux-dag, imux-agents, ...
$ make install                                                         # in a clone: every program to ~/.local/bin
```

imux is not on crates.io yet: it builds with patched `vt100` and
`libp2p-swarm` (`vendor/`), which a crates.io package cannot carry.

A release is a tag: with the workspace's version set in `Cargo.toml`,
`git tag v0.0.1 && git push origin v0.0.1` runs
`.github/workflows/release.yml`, which builds each platform with
`contrib/release/package.sh` (`make dist` does the same for this machine)
and publishes the release. Started by hand, the workflow only builds and
keeps the archives as the run's artifacts.

## Build

```console
$ cargo build --workspace     # toolchain pinned in rust-toolchain.toml
$ cargo test --workspace
```

Licensed under either of [Apache License, Version 2.0](https://github.com/rangertaha/imux/blob/main/LICENSE-APACHE) or
[MIT license](https://github.com/rangertaha/imux/blob/main/LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution intentionally submitted for inclusion in imux,
as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
