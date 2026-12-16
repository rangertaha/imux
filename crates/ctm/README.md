# ctm

The component tile manager: an i3-style tiling framework for terminal
interfaces, built on [ratatui](https://ratatui.rs). An application
registers its components (`Components`) and ctm places them: workspaces,
containers in i3's layouts (split, tabbed, stacked), panes and a floating
layer, moved and focused as i3 moves and focuses windows. Tree commands
hang on `$mod` keys and binding modes; every other key goes to the
focused pane's `Component`, read with vim's grammar (counts, operators,
motions).

ctm draws the chrome: the bar, the command line, the leader's which-key
panel, the picker, help, menus, settings and the map. The application
owns the terminal and the loop: it hands `Manager` its events and draws
with `Manager::view`. Its components ask for things by typed outcomes,
the application's own requests as its own message type (`App`, with
`Manager<A: App>`), so the compiler checks every one.

Its pure core, the tree, keys, config and model, is
[ctm-core](https://github.com/rangertaha/imux/tree/main/crates/ctm-core), re-exported here. No async runtime. Widgets to
build components from are [ctm-widgets](https://github.com/rangertaha/imux/tree/main/crates/ctm-widgets); an
application's loop and its tests, [ctm-app](https://github.com/rangertaha/imux/tree/main/crates/ctm-app).

```console
$ make example NAME=gallery           # every widget, a tab each
$ FILE=data.csv make example NAME=browse
$ make example NAME=dashboard
$ make examples-list                 # every example
```

GPL-3.0-or-later.
