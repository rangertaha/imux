# Choices

*Choosing and entering · from ctm-widgets*

Checkboxes, a radio group, a toggle, a multi-select list: options, one
or many chosen (`Pick::One`, `Pick::Many`), drawn as checks, radios or a
toggle (`Look`).

![checkboxes, a radio group and a toggle](../img/ctm/widget-choices.svg)

## Usage

```rust
let mut sources = Choices::new(["Reuters", "AP", "Bloomberg"], Pick::Many);
sources.set_chosen(&["Reuters"]);
let mut level = Choices::new(["error", "warn", "info"], Pick::One);
level.set_chosen(&["warn"]);
Stack::new(Axis::Down)
    .part(ChoicesWidget::new(sources, Look::Check, theme))
    .part(ChoicesWidget::new(level, Look::Radio, theme))
    .part(ChoicesWidget::new(Choices::single("Live updates", true), Look::Toggle, theme))
```

## Keys

```{include} ../crates/keys/widget-choices.md
```
