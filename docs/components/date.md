# Date

*Choosing and entering · from ctm-widgets*

A day (and a time) picked on a month's calendar, with presets and typed
dates.

![a day picked on a month](../img/ctm/widget-date.svg)

## Usage

```rust
DatePickerWidget::new(DatePicker::new(today), theme)
```

`today` is a day number: seconds since the epoch divided by
`ctm::time::DAY`.

## Keys

```{include} ../crates/keys/widget-date.md
```
