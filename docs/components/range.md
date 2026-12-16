# Range

*Choosing and entering · from ctm-widgets*

A range of days on two months side by side, from a preset (the last
seven days here) or picked.

![a range of days on two months](../img/ctm/widget-range.svg)

## Usage

```rust
let mut range = RangePicker::new(today);
range.preset(7);
RangePickerWidget::new(range, theme)
```

## Keys

```{include} ../crates/keys/widget-range.md
```
