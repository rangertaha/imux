# Spinner

*Work going on · from ctm-widgets*

Work of no known length, in a cell. The frame shown is a function of
the time handed to it.

## Usage

```rust
use ctm_widgets::spinner::{Spinner, SpinnerView, Style};

let spinner = Spinner::new(Style::Line, now);
let view = SpinnerView::new(&spinner, &theme, now);
```
