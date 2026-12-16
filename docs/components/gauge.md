# Gauge

*Charts and readings · from ctm-widgets*

One reading against its range, coloured by its thresholds.

![readings against their range](../img/ctm/widget-gauge.svg)

## Keys

```{include} ../crates/keys/widget-gauge.md
```

## In a Rune script

A script pane's `render` draws one as a widget part ([Rune: widgets](../rune.md#widgets)):

```rust
#{ gauge: 72, label: "disk", unit: "%", warn: 80, danger: 95 }
```
