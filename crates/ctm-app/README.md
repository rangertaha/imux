# ctm-app

The runner of an application built on [ctm](https://github.com/rangertaha/imux/tree/main/crates/ctm), an i3-style tiling
framework for terminal interfaces. An application implements
`Application` (the `Manager` it holds, the events it is handed, its work
as time passes); `run` sets the terminal up and puts it back on any exit
or panic, takes a signal to end (or the terminal going away) as a key to
leave, draws only when
something changed, puts copies on the clipboard by OSC 52 (over SSH too),
and records each frame's costs in the debug metrics.

`testing` drives an application without a terminal: keys pressed, text
typed, the screen drawn at a size, and `until` the screen shows what a
test waits for.

Its examples are ctm's (`make examples-list` lists them): `make example
NAME=gallery` shows every widget (`TAB=<name>` opens on one, and `tests/gallery.rs`
holds each to a snapshot); `tutorial-1`, `tutorial-2` … build an
application step by step; `browse`, `tail`, `logs`, `dashboard`,
`board` and `news` are small applications.

GPL-3.0-or-later.
