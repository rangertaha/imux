# Progress

*Work going on · from ctm-widgets*

Progress bars, alone (`ProgressBar`) or in a group (`ProgressGroup`),
each with its rate and the time left, and a sweep when the total is not
known.

![two progress bars](../img/ctm/widget-progress.svg)

## Usage

```rust
let mut export = Progress::new("Exporting", Some(40), now);
export.set(10, now);
Bars::new(vec![export], theme)
```

## In a Rune script

A script pane's `render` draws one as a widget part ([Rune: widgets](../rune.md#widgets)):

```rust
#{ progress: 40, label: "indexing" }
```
