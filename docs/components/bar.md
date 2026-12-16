# Bar

*Screen · from ctm*

One line, at the top by default. From the left: `MENU`, which opens the
[menu](menu.md) when clicked; the workspaces, the one
showing marked, each clickable; then, near the right end, the time (or
the notices not yet seen, while there are any), and the mode in its
colour.

A pane can put a progress bar, a clock or a dot on its workspace's chip
(`Component::progress`, `running`, `badge`), so work on a workspace not
showing still shows.

```
bar {
    position bottom     # the line above the command line; top by default
}
```
