# Image

*Pictures and panes described as JSON · from ctm-widgets*

With the `images` feature: pictures drawn in the terminal with
ratatui-image, as kitty's, iTerm2's or sixel graphics where the terminal
has them and half blocks elsewhere. `Pictures::from_env` reads what the
terminal is from the environment (it never asks the terminal on stdin,
which a terminal that does not answer would leave waiting);
`Pictures::open` reads an image into a `Picture`; `PictureView` draws it
fitted to an area.
