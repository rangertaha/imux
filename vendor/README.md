# Vendored crates

## vt100 0.18.1

[vt100](https://crates.io/crates/vt100) (MIT, `vt100/LICENSE`), patched in
through `[patch.crates-io]` in the workspace's `Cargo.toml`. The one change
is in `Grid::scroll_up` (`vt100.patch`): a row that falls off the end of a
full scrollback is reset and reused as the screen's new blank row, rather
than every scrolled line allocating a fresh full-width row and trimming the
old one. With scrollback on, parsing output that scrolls takes about half
the time (16 MB of `seq` at 200 columns: 4.0 s before, 2.0 s after).

Rows in the scrollback are kept at the screen's width, so a pane's
scrollback costs up to 32 bytes × columns × lines; imux keeps 2000 lines by
default (`set $scrollback N` in its config).

To update: copy the new release over `vt100/`, then apply `vt100.patch`
(regenerate it with `diff -ru` against the registry copy).

## libp2p-swarm 0.48.0

[libp2p-swarm](https://crates.io/crates/libp2p-swarm) (MIT), patched in
the same way, for `imux-mesh`. The one change is in its `Cargo.toml`
(`libp2p-swarm.patch`): its dependency on `wasm-bindgen-futures`, used on
wasm targets only, is pinned exactly (`=0.4.58`, so `js-sys =0.3.85`),
which no version of `js-sys` SurrealDB 4 (`imux-store`) accepts; one
workspace has one lock file, so the pin is relaxed to `0.4.58`. Nothing
else is changed, and imux builds no wasm target. Drop the patch when a
libp2p release no longer pins it.
