# Tree

*Trees and text · from ctm-widgets*

Nodes in levels, opened and closed, a node's children read only as it
opens. A `TreeSource` gives the children of a path.

![a project's folders as a tree](../img/ctm/widget-tree.svg)

## Usage

```rust
struct Project;

impl TreeSource for Project {
    fn children(&self, path: &[String]) -> Vec<Node> {
        match path.len() {
            0 => vec![
                Node::new("crates", "crates", true),   // true: it has children
                Node::new("README.md", "README.md", false),
            ],
            _ => Vec::new(),
        }
    }
}

TreeWidget::new(Project, theme)
```

## Keys

```{include} ../crates/keys/widget-tree.md
```
