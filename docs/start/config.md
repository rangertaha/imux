# Your config

The first time imux starts, it writes `~/.config/imux/config`: every
setting at its default, commented out, each with a line on what it
does. Read as it is, it changes nothing. Uncomment a line and change it
to change that setting; a session reads the file again as soon as it
is saved.

The config is written in i3's grammar, so an i3 config's keys read
here too:

```
set $mod Alt                # the modifier for imux's own keys (Ctrl+a: a tmux-style prefix)
keys i3                     # i3's keys and modes instead of the simple ones
hints on                    # the basic keys listed at the foot until learned
set $scrollback 5000        # lines each new terminal keeps
bindsym $mod+Return open    # a key and the command it runs
workspace 1 code            # a workspace's name on the bar
include themes/ocean        # a colour theme
```

![The config open in an editor, a theme included on its last line and the session drawn in it](../img/config.svg)

## Changing a setting as you work

`:set` changes a setting at once and writes it to the file, so it
stays:

```
:set focus_border lines   # only the lines between panes, no boxes
:set theme light
```

`:set` alone lists every setting with its value now, and once a name is
typed, the values it takes. `:set NAME` says one setting's value.

## Themes

imux puts a folder of themes beside the config (`tron`, `amber`,
`mono`, `light`, `ocean`, `ember`, `forest`), listed in the config
commented out. Uncomment one `include` line to use it; a
`client.<role>` line after it changes any colour.

## Keys of your own

`bindsym` binds a key to any command, a sequence of keys too, as
Neovim maps them:

```
bindsym $mod+p open                  # one key
leader g exec lazygit                # Space g, under the leader
bindsym $mod+q nop                   # take a default key away
mode "command" {
    bindsym bracketright e errors next   # ] then e, in COMMAND
}
```

A shell keeps Alt+`b f d t u l c y .` and Backspace while you type in
it, bound or not. To take one back, bind it for terminals:
`pane "terminal" { bindsym $mod+t open }`.

The [full config reference](../guide/config.md#config) has every setting,
`include`, variables and the rest.

Next: [where next](next.md).
