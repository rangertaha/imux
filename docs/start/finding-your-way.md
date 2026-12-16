# Finding your way

You do not have to remember the keys.

## The menu

Click `M` at the left of the bar, or right-click a pane. Each item shows
its key and its command, so the menu teaches the keys as you use it.

![The menu](../img/menu.svg)

## Help: `?`

Lists the keys of the mode you are in, one row for each thing a key
does. Type to find one; Tab goes to the other tabs (the tree, the
leader, the commands, all of them).

![Help over a workspace: the keys found, the one picked described](../img/help.svg)

## The command line: `:`

Every action is a command: `:layout tabbed`, `:split v`, `:kill`.
`Tab` completes, and the menu and help show the command behind each
key.

![The command line](../img/command.svg)

## The leader: `Space`

imux's own keys, beyond i3's, are under `Space`. Press it and pause:
it shows what comes next. `Space t e` opens a file explorer, `Space l`
the layouts.

![Three layers of keys: Alt, COMMAND, and the leader](../diagrams/key-layers.svg)

## Find a pane: `/`

Type part of a pane's name, program or output; the list shows the most
used first, with a preview.

Next: [scrolling and copying](scrolling.md).
