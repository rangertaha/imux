# Modes, timers and chained commands

The four modes, keys held for a time, and commands chained into one.

![COMMAND mode and the command line](../img/command.svg)

COMMAND, INPUT and VISUAL are built in; RESIZE is the default config's
own, and a config defines more. The default config shows the built-in
modes' keys commented out, as i3tui has them (imux binds COMMAND's `]`,
`/` and `Shift+e`, which detaches, and VISUAL's `Enter` and `/` over
them): copy a line, not a whole block, into your config, inside its
`mode` block (`mode "command"`, `mode "input"`, `mode "visual"`), and
change it; `?` shows every key as bound. A mode stays as the focus moves, but INPUT, which ends: the
pane the focus comes to starts in the home mode. With the simple keys
(the default) home is INPUT itself, so typing goes on in the next pane;
with `keys i3` it is COMMAND.

```
bindsym $mod+x mode "layout"
mode "layout" {
    bindsym c layout cards; mode "default"
    bindsym t layout tabbed; mode "default"
    bindsym b exec "make build; make test"; mode "default"
    bindsym Escape mode "default"
}
```

A mode can end by itself and colour the bar: `mode "launch" --timeout
3s --colour #e0a030 {` leaves for the default mode when no key comes for
three seconds, its chip amber meanwhile.

`:timer +10m ./script.sh` counts up to ten minutes, `:timer -10m
./script.sh` down from ten (`1h30m`, `90s`; a number alone is minutes).
It takes the whole screen in big digits, with how far along it is (and
the config's `text` under them, none by default), and
holds every key and click, `$mod`'s too, until it is done; then the line
runs where the focused pane runs (`:!`'s way). Escape pressed three times, or
`$mod+Ctrl+u`, stops it early, its line not run (`unlock none` in the
config takes both away); so does `imux cmd timer cancel` from another
terminal. Its defaults are the
config's `timer` block; the default config's runs nothing at the end
(`exec none`) and has no colour of its own. A block of your own, for
example:

```
timer {
    duration -25m           # what :timer alone runs (the default)
    exec "notify-send 'time is up'"   # none (the default): nothing run
    unlock $mod+Ctrl+u       # stops it early, as Escape three times does; none: no key
    colour #e0a030          # its digits; the theme's when left out
    text "deep work"        # under them; "" (the default) for none
}
```

Commands chain with `;`, as in i3. A `;` in double quotes is the
command's own, and in them `\"` is a quote of the string's, as i3 reads
it: `exec "sh -c \"echo a; echo b\""` is one command. A `\` outside
quotes takes the character after it too (`exec find . -exec rm {} \;`
is one command). Single quotes keep no `;`, as in i3:
`exec sh -c 'a; b'` is cut after `a`; write `exec sh -c "a; b"`.
A command that takes text takes the rest of the line,
`;`s and all: `msg`, `me`, `status`, `uname`, `note`, `rename-session`
and i3tui's `notify`, `/` and `bind` (`msg bob ok; q` sends all of it), so
one goes last in a chain (so does a `:!` line). `exec LINE` runs the line in a pane of its own, as i3's
opens a window. An extension binds keys in a mode of its own with
`keys.bind {keys, command, mode}`, the mode made when there is none.

**Next:** [Config](config.md), or back to [the guide](../usage.md).
