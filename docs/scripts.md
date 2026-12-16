# Scripts: your own setup in Rune

`~/.config/imux/init.rn` runs as a session starts: its `pub fn main()`,
once. It is your own setup, in [Rune](rune.md): what the config file
can say, and what it can't, such as keys bound to functions and
commands that compute.

![What runs as a session starts: config, init.rn, plugins, services](diagrams/extensions-start.svg)

```rust
// ~/.config/imux/init.rn
pub fn main() {
    // Config in i3's grammar, read over imux's defaults.
    imux::config("bindsym $mod+Shift+Return split v");

    // A layout, unless the session came back from its saved one.
    if !imux::restored() {
        imux::open([]);
        imux::command("split v");
        imux::open([]);
    }

    // A key bound to a function: tabs, or splits again.
    let tabbed = #{ on: false };
    imux::bind("$mod+t", || {
        tabbed.on = !tabbed.on;
        imux::command(if tabbed.on { "layout tabbed" } else { "layout toggle split" });
    });

    // Commands for the : line.
    imux::define("run", |args| imux::send(`${args}\n`));
}
```

`examples/rune/init.rn` is a fuller one to copy from. `:reload` runs it
again without restarting the session; a script that fails says why on
the command line, and the session goes on.

A script runs as the session's own in `main`, its hooks and its keys.
A command it defines runs as whoever runs it: typed on the `:` line,
yours; called by an agent or a program, theirs
([roles](security/roles.md)).

Every function a script can call is in [Rune](rune.md); one feature
to keep or share belongs in a [plugin](plugins.md).
