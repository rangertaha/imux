# Inspector

*Lists and records · from ctm-widgets*

Any JSON (or serde) value as a tree: objects and arrays opened and
closed, a value's path or the value itself copied.

![a JSON value as a tree](../img/ctm/widget-inspector.svg)

## Usage

```rust
let mut inspector = Inspector::new(serde_json::json!({
    "title": "Minister backs port deal", "sources": 6, "topics": ["energy", "shipping"],
}));
inspector.open_all();
InspectorWidget::new(inspector, theme)
```

## Keys

```{include} ../crates/keys/widget-inspector.md
```
