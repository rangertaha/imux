# Workspaces and sessions

## Workspaces

Each workspace is a screen of its own. `$mod+1` to `$mod+0` switch
between workspaces 1 to 10; `$mod+Shift+1` to `$mod+Shift+0` send the
focused pane there. The bar lists the workspaces in use.

![A session holds workspaces; digits switch between them](../diagrams/workspaces.svg)

## Sessions

A session holds workspaces, and runs on its own, without a window. Keep
one per project:

```console
$ imux new -s work              # a new session named work
$ imux new -s logs -d -- htop   # started in the background, running htop
$ imux ls                       # what is running, and what is saved
$ imux attach -t work           # back to one
$ imux kill --keep -t work      # end one, its layout kept
$ imux kill -t work             # end one, and forget its layout
```

`$mod+Shift+e` detaches; the session and its programs go on. Its layout is
saved as it changes: after `imux kill --keep`, a crash or a reboot, `imux
new -s work` brings it back. A plain `imux kill` forgets it, and so does
closing the last pane.

Two windows can attach to the same session at once, each with its own
view.

Next: [finding your way when you forget a key](finding-your-way.md).
