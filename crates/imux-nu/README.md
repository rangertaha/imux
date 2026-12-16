# imux-nu

A [Nushell](https://www.nushell.sh) plugin for
[imux](https://github.com/rangertaha/imux), the i3-style terminal
multiplexer. From nu you can list and start sessions, open panes, type
into a pane, read what it shows, call a session's methods, and publish
and hear its messages. Answers come back as nu tables and records.

```console
$ cargo install --locked imux-nu
$ nu -c 'plugin add ~/.cargo/bin/nu_plugin_imux'
```

```nu
imux sessions | where state == running
let pane = (imux open -t work)
imux send -t work -p $pane -e 'cargo test'
imux sub -t work pane.failed | first
imux read -t work -p $pane -S 500 | lines | where $it =~ FAILED
```

The plugin runs the `imux` program for each command. It uses the program
named in `IMUX_BIN`, else the `imux` next to the plugin, else `imux` on
the `PATH`. Build it for your nu's minor version (0.117 for this release).

The commands and more examples are in the
[docs](https://rangertaha.github.io/imux/nushell.html). Licensed under the GPL (GPL-3.0-or-later).
