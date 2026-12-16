# Buttons

*Choosing and entering · from ctm-widgets*

A row of buttons, `[ OK ] [ Cancel ]`, the chosen one marked. Dialogs,
forms and the logout screen all draw theirs with it. `Buttons::draw`
returns where each one landed (`Hits`), and `Hits::at` reads a click
against them.

## In a Rune script

A script pane's `render` draws one as a widget part ([Rune: widgets](../rune.md#widgets)):

```rust
#{ buttons: ["Deploy", "Clear"], id: "do" }
```
