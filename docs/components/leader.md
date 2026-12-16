# Leader

*Overlays · from ctm*

`Space` in COMMAND, `$mod+o` in every mode: a which-key panel slides up
above the command line and lists the keys that can follow. A group is
marked `+`; `Backspace` goes back a level. Each key runs one command and
puts you back where you were. The keys most likely to follow the last
one come first.

![the leader's which-key panel](../img/ctm/leader.svg)

![the leader's layout group, after Space l](../img/ctm/leader-layout.svg)

The config's `leader` lines make the tree, a key or a group at a time:

```
leader l +layout
leader l c layout cards
leader l f collapse
```

`timeoutlen 400` is how long keys pending in a pane wait before their
own which-key panel shows, as Neovim's.
