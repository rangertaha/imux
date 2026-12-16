# List

*Lists and records · from ctm-widgets*

Rows of cells under headings, a cursor, sorted by a column, its columns
fitted to the width. `ListModel` holds the columns and the rows (each
row a key and its cells); `List` is the widget.

![a list of people, sorted by name](../img/ctm/widget-list.svg)

## Usage

```rust
let mut model = ListModel::new(
    ["name", "nationality", "born", "title"].map(str::to_owned).to_vec(),
);
model.set_rows(vec![(
    "ada".to_owned(),
    ["Ada Okafor", "Nigeria", "1952", "Minister of Energy"].map(str::to_owned).to_vec(),
)]);
List::new(model, theme)
```

## Keys

```{include} ../crates/keys/widget-list.md
```

## In a Rune script

A script pane's `render` draws one as a widget part ([Rune: widgets](../rune.md#widgets)):

```rust
#{ table: [["Ada", "1952"]], headings: ["name", "born"] }
```
