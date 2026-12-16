# Form

*Choosing and entering · from ctm-widgets*

Labelled fields, checked as they are submitted, `Tab` between them,
clicked into. Each field is one of the inputs below.

![a form of four fields](../img/ctm/widget-form.svg)

## Usage

```rust
FormWidget::new(
    Form::new(vec![
        Field::text("name", "Name").required(),
        Field::number("age", "Age", 0.0, 150.0),
        Field::toggle("follow", "Follow", true),
        Field::select("level", "Alerts", ["all", "important", "none"]),
    ]),
    theme,
)
```

## Keys

```{include} ../crates/keys/widget-form.md
```
