# Dialog

*Dialogs and screens · from ctm-widgets*

An alert, a confirm or a prompt, centred over what is behind, answered
with a typed `dialog::Answer`.

![a confirm over what is behind](../img/ctm/widget-dialog.svg)

## Usage

```rust
Dialog::confirm("Delete", "Delete Ada Okafor? It cannot be undone.").dangerous()
```
