# Toasts

*Work going on · from ctm-widgets*

Short notices coming and going in a corner, by level.

![two notices in a corner](../img/ctm/widget-toasts.svg)

## Usage

```rust
let mut toasts = Toasts::default();
toasts.push(ToastLevel::Ok, "saved", now);
toasts.push(ToastLevel::Warning, "the server is slow to answer", now);
```
