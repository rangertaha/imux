# Config

A config in i3's grammar is read from `$XDG_CONFIG_HOME/imux/config`
(`set $mod Ctrl+a` for a tmux-style prefix; `set $scrollback 5000` for
more than the 2000 lines a terminal keeps by default). The first time
imux starts with no file there, it writes one: every setting there is
at its default, commented out, with what each does (i3tui's keys, modes,
bar and panes, imux's keys and own settings, the themes). Read as it
is, it changes nothing; uncomment a line and change it to change that
setting. A file there already, even an empty one, is never written
over. imux also writes to it when you `:set` a setting (below).
A session reads it again when it
changes, or on `:reload` (which runs the [Rune scripts](../rune.md)
again too; a changed file or `:set` reads the config alone, the scripts'
programs, timers and progress going on): everything in it applies at once, but
`$scrollback`, which terminals opened from then on keep, and workspace
names: a workspace renamed while the session runs keeps its name until
its own `workspace N NAME` line changes.

![:set's completions: every setting with its value now and what it takes](../img/settings.svg)

`:set NAME VALUE` changes a setting at once and keeps it in that file:
its own line at the top level (outside every `os`, `mode`, `bar`,
`timer`, `pane`, `channel` and `intent` block, indented or not) changed
in place, its indent and a comment after it kept, or one added at the
end; a later line of it at the top level, which would read over it, is
commented out where it is (`# hints off`), never deleted; the file's byte-order mark and CRLF line ends, if
it has them, are kept. A file over 4 MiB, or one that is no file (a
device, a FIFO), is refused and left alone. A line read after it that
sets the same name (in an `os` block, or a file included) is named:
`kept in …, but read over by FILE line N`. `:set NAME` says its value now and what it takes; `:set` alone
opens the command line on `set `, whose completions list every setting
with its value now (`set hints   off · on|off`), and once a name is
typed, each value it takes (`now` beside the one it has). The settings:
`theme`, `statusbars`, `lines`, `focus_wrapping`, `focus_border`, `name_chip`, `mode_chip`, `os`, `glyphs`, `option_as_alt`,
`compact`, `numbers`, `node_numbers`, `hints`, `operator`, `speculate`, `desktop-notices`,
`input-history`, `default_pane`, `iterm_editor`, `min_width`, `min_height`, `timeoutlen` and `editor`. A value the config would
refuse is refused, and nothing is written; so is one holding a newline
or another control character (a value is one line).

`include PATH` reads another file in its place, as i3's does: its lines
where the `include` line is, so a `$variable` set before it is known in
it and a later line still wins. A path is the including file's folder's
unless it starts with `/` or `~`; a `*` or `?` in its last part reads
every file that fits, in name order (`include conf.d/*.conf`), none
fitting said, nothing read. A file is read once, so files that include
each other end; an error in one names that file and its line. A line that
does not read is left out as a session starts, and a notice says which
and why; read again, a config with such a line is refused while the one
in use has none, which stays in use. A session
reads its config again when the file itself changes or on `:reload`;
after changing only an included file, `:reload`. A config is at most
4 MiB, the files it includes counted in: a bigger one is an error, and
nothing of it read.

The first time imux starts it makes `themes/` beside the config, a file
a theme: `tron`, `amber`, `mono` and `light` (the built-in palettes, to
change) and `ocean`, `ember` and `forest`, each `theme BASE` and the
`client.<role>` colours over it. They are listed in the config
commented out (the config it writes holds the list; one of your own
has it added once at its end):

```
# include themes/tron
# include themes/ocean
...
```

Uncomment one; a `client.<role>` line after it changes any colour. The
folder is made once: a theme changed or taken away stays as you left it.

A `#` starts a comment at a line's start, or standing alone as a word
after one (`statusbars focused  # all, focused or off`), outside quotes:
a colour (`#00e5ff`) or a `#` in quotes (`exec sh -c 'echo # hi'`,
`A="x # y"`, `A='x # y'`) is the line's. Quotes are read as the shell
reads them: in `"`, `\"` does not end it (`"a \" # b"`); `'it''s # x'`
is two strings side by side; a `'` in a word (`don't`) is an
apostrophe. Double quotes and `\` are read here as a chain's `;` is
(above). Lines a call or a script binds (`keys.bind`,
`imux::config`) are read whole: their `#` is the command's.

A `set $name value` line makes a variable, put in where `$name` is
written after it. A line with its variables put in is at most 64 KiB
(`set $a $a$a` over and over stops there, an error); an error quotes at
most 200 characters of its line.

A `bindsym` can bind a sequence of keys, as Neovim maps them: the keys
are the words before the first that begins a command (`bindsym
bracketright e errors next` is `]` then `e`). A key that begins a
sequence and has its own binding too (`bindsym bracketright focus pane
next` beside the one above) waits
`timeoutlen` (400 ms) for the rest, and runs its own when another key
or none comes.

`map COMPONENT.MODE KEYS ACTION` binds a component's action, its keys
written as a sequence is (`map list.normal Ctrl+d Enter page-down`, or
characters run together: `map list.normal gg top`). `leader KEYS COMMAND`
binds a key under Space; a key is a plain one, or a letter with Shift
(`leader W …` or `leader Shift+w …`, the same key; a sign is written as
the character it is, `leader < …`). Esc and Backspace are the panel's
own, and so is Tab as a first key (it turns the panel's tabs). `nop` takes a key
away wherever it is bound, a default one too: `bindsym $mod+q nop`,
`leader q nop` (and a group of the leader left with no key with it).

**Next:** the [keys](../keys.md), every one in one place, or back to [the guide](../usage.md).
