# Timer

*Overlays · from ctm*

`:timer +10m ./script.sh` counts up to ten minutes, `:timer -10m` counts
down, over the whole screen, then runs its line where the focused pane
runs: a pause that takes every key and click until it is done. The
config's `timer { }` block gives its defaults; its `unlock` key, if set,
stops it early, as does `:timer cancel`.
