# Sparks

*Charts and readings · from ctm-widgets*

Sparklines, a series a line, the biggest total first.

![two sparklines](../img/ctm/widget-sparks.svg)

## Usage

```rust
Sparks::new(vec![
    ("energy".to_owned(), vec![1.0, 3.0, 2.0, 5.0, 8.0, 6.0]),
    ("shipping".to_owned(), vec![4.0, 2.0, 2.0, 1.0, 3.0, 2.0]),
])
```

## In a Rune script

A script pane's `render` draws one as a widget part ([Rune: widgets](../rune.md#widgets)):

```rust
#{ sparkline: [1, 4, 2, 6], label: "load" }
```
