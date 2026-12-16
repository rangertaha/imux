# Log

*Trees and text · from ctm-widgets*

A log by level, filtered, following its end, up to a million lines.

![a log by level](../img/ctm/widget-log.svg)

## Usage

```rust
let mut log = Log::new(1_000);   // the lines kept
log.push(Level::Info, "order placed");
log.push(Level::Warn, "slow query: 2.4 s");
log.push(Level::Error, "payment refused by the gateway");
LogWidget::new(log, theme)
```

## Keys

```{include} ../crates/keys/widget-log.md
```
