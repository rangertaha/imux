# Reader

*Trees and text · from ctm-widgets*

Text and Markdown read, wrapped, searched.

![Markdown read](../img/ctm/widget-reader.svg)

## Usage

```rust
ReaderWidget::new(
    Document::markdown("# The gallery\n\nEvery widget of *ctm-widgets*, a tab each.\n"),
    theme,
)
```

## Keys

```{include} ../crates/keys/widget-reader.md
```

With the `highlight` feature, `highlight` colours source text by its
language, with syntect's bundled syntaxes.
