# Browser

*Trees and text · from ctm-widgets*

A tree browsed a level at a time, in Miller columns: the level above,
the level on, and a preview of the node on. `NoPreview` leaves the third
column out; `preview::FilePreviewer` previews files (listings, JSON,
zip and tar members, text).

![a tree in Miller columns](../img/ctm/widget-browser.svg)

## Usage

```rust
MillerWidget::new(Project, NoPreview, theme)
```

## Keys

```{include} ../crates/keys/widget-browser.md
```

For files, `preview::Files` is a `TreeSource` over a folder (folders
first, hidden files left out), and `FilePreviewer` previews its leaves.
