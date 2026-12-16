# Fields

*Lists and records · from ctm-widgets*

A record's fields, `name: value`, laid out as a flow, a grid, a list or
compact, with a cursor on one (`fields::Layout`).

![a record's fields in a grid](../img/ctm/widget-fields.svg)

## Usage

```rust
FieldList::new(
    [("name", "Ada Okafor"), ("title", "Minister of Energy")]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec(),
    Layout::Grid,
    theme,
)
```

## Keys

```{include} ../crates/keys/widget-fields.md
```
