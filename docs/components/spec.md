# Spec

*Pictures and panes described as JSON · from ctm-widgets*

A user interface described as JSON and drawn from these widgets: what a
script, a plugin or a program outside says to draw a pane of its own
without writing a widget. Its parts are text, `rows` and `cols`, `box`,
`gauge`, bars, sparklines, lists, tables and buttons; drawing it hands
back where its clickable parts went. A script pane's `render` gives
its widgets this way ([Scripting](../rune.md#widgets)).

## Usage

```json
{"rows": [
  {"text": "Deploy", "tone": "bold"},
  {"gauge": 42, "label": "disk", "unit": "%", "warn": 80, "danger": 95},
  {"box": {"text": "all green", "tone": "ok"}, "title": "status"}
]}
```
