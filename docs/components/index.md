# UI Components

The parts imux's screen and its panes are made of, a page each: what
it is, its picture, how to make it, its keys. The screen and the
overlays come from [ctm](../crates/ctm/index.md); the widgets from
[ctm-widgets](../crates/ctm-widgets.md), and any program can make a pane
of them. Every widget is live in the gallery:

```sh
make example NAME=gallery            # every widget, a tab each
make example NAME=gallery TAB=tree   # open on one
```


## Screen

What ctm draws around every pane: the same for each, floating ones too.

::::{container} ui-gallery

:::{figure} ../img/ctm/tabbed.svg
:target: layouts.html
:alt: Layouts

[Layouts](layouts.md)
:::

:::{figure} ../img/ctm/floating.svg
:target: floating.html
:alt: Floating layer

[Floating layer](floating.md)
:::

::::

| component | what it is for |
|---|---|
| [Bar](bar.md) | the top line: menu, workspaces, notices, the mode |
| [Pane frame](pane-frame.md) | the lines around each pane, its name and mode letter |
| [Status line](status-line.md) | a pane's own line: what it holds and where it is |
| [Layouts](layouts.md) | split, tabbed, stacked and carousel containers |
| [Floating layer](floating.md) | panes lifted over the tiling |

## Overlays

What opens over the panes and takes the keys until it closes.

::::{container} ui-gallery

:::{figure} ../img/ctm/leader.svg
:target: leader.html
:alt: Leader

[Leader](leader.md)
:::

:::{figure} ../img/ctm/help.svg
:target: help.html
:alt: Help

[Help](help.md)
:::

:::{figure} ../img/ctm/picker.svg
:target: picker.html
:alt: Picker

[Picker](picker.md)
:::

:::{figure} ../img/ctm/map.svg
:target: map.html
:alt: Map

[Map](map.md)
:::

:::{figure} ../img/ctm/menu.svg
:target: menu.html
:alt: Menu

[Menu](menu.md)
:::

:::{figure} ../img/ctm/cmdline.svg
:target: command-line.html
:alt: Command line

[Command line](command-line.md)
:::

:::{figure} ../img/ctm/settings.svg
:target: settings.html
:alt: Settings

[Settings](settings.md)
:::

::::

| component | what it is for |
|---|---|
| [Leader](leader.md) | Space's which-key panel of commands |
| [Help](help.md) | every key and command, as bound |
| [Picker](picker.md) | everything to open, go to or run |
| [Map](map.md) | every workspace's tree as one list |
| [Menu](menu.md) | a bar of menus, each item with its key |
| [Command line](command-line.md) | `:` commands, with completions |
| [Settings](settings.md) | the focused pane's settings and colours |
| [Explorer](explorer.md) | files to open, as a tree |
| [Timer](timer.md) | a countdown on the bar |
| [Away](away.md) | what happened while you were detached |
| [Choosers](choosers.md) | a finder over any list of rows |

## Lists and records

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-list.svg
:target: list.html
:alt: List

[List](list.md)
:::

:::{figure} ../img/ctm/widget-fields.svg
:target: fields.html
:alt: Fields

[Fields](fields.md)
:::

:::{figure} ../img/ctm/widget-inspector.svg
:target: inspector.html
:alt: Inspector

[Inspector](inspector.md)
:::

::::

| component | what it is for |
|---|---|
| [List](list.md) | rows under headings, sorted, with a cursor |
| [Fields](fields.md) | a record's fields, name and value |
| [Inspector](inspector.md) | any JSON value as a tree |
| [Table](table.md) | a table a program fills, with actions and alerts |

## Choosing and entering

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-choices.svg
:target: choices.html
:alt: Choices

[Choices](choices.md)
:::

:::{figure} ../img/ctm/widget-form.svg
:target: form.html
:alt: Form

[Form](form.md)
:::

:::{figure} ../img/ctm/widget-textarea.svg
:target: textarea.html
:alt: Textarea

[Textarea](textarea.md)
:::

:::{figure} ../img/ctm/widget-date.svg
:target: date.html
:alt: Date

[Date](date.md)
:::

:::{figure} ../img/ctm/widget-range.svg
:target: range.html
:alt: Range

[Range](range.md)
:::

::::

| component | what it is for |
|---|---|
| [Choices](choices.md) | checkboxes, radio groups and toggles |
| [Form](form.md) | fields to fill in and send |
| [Inputs](inputs.md) | a line of text, a number, a secret |
| [Textarea](textarea.md) | text edited with vim's keys |
| [Date](date.md) | a day picked on a month |
| [Range](range.md) | a span of days over two months |
| [Buttons](buttons.md) | a row of buttons |

## Trees and text

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-tree.svg
:target: tree.html
:alt: Tree

[Tree](tree.md)
:::

:::{figure} ../img/ctm/widget-browser.svg
:target: browser.html
:alt: Browser

[Browser](browser.md)
:::

:::{figure} ../img/ctm/widget-reader.svg
:target: reader.html
:alt: Reader

[Reader](reader.md)
:::

:::{figure} ../img/ctm/widget-log.svg
:target: log.html
:alt: Log

[Log](log.md)
:::

::::

| component | what it is for |
|---|---|
| [Tree](tree.md) | a hierarchy opened and closed |
| [Browser](browser.md) | a tree in Miller columns |
| [Reader](reader.md) | Markdown and code, read |
| [Log](log.md) | lines by level, followed as they come |

## Charts and readings

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-chart.svg
:target: chart.html
:alt: Chart

[Chart](chart.md)
:::

:::{figure} ../img/ctm/widget-gauge.svg
:target: gauge.html
:alt: Gauge

[Gauge](gauge.md)
:::

:::{figure} ../img/ctm/widget-sparks.svg
:target: sparks.html
:alt: Sparks

[Sparks](sparks.md)
:::

:::{figure} ../img/ctm/widget-timeline.svg
:target: timeline.html
:alt: Timeline

[Timeline](timeline.md)
:::

::::

| component | what it is for |
|---|---|
| [Chart](chart.md) | series as lines |
| [Candles](candles.md) | a candlestick chart with volume |
| [Ladder](ladder.md) | a depth-of-market ladder |
| [Gauge](gauge.md) | a reading against its range |
| [Sparks](sparks.md) | small inline charts |
| [Timeline](timeline.md) | events on a time axis |

## Work going on

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-tasks.svg
:target: tasks.html
:alt: Tasks

[Tasks](tasks.md)
:::

:::{figure} ../img/ctm/widget-progress.svg
:target: progress.html
:alt: Progress

[Progress](progress.md)
:::

:::{figure} ../img/ctm/widget-clock.svg
:target: clock.html
:alt: Clock

[Clock](clock.md)
:::

:::{figure} ../img/ctm/widget-toasts.svg
:target: toasts.html
:alt: Toasts

[Toasts](toasts.md)
:::

::::

| component | what it is for |
|---|---|
| [Tasks](tasks.md) | work going on, each with its state |
| [Progress](progress.md) | progress bars, or a busy sweep |
| [Spinner](spinner.md) | something busy, for a while |
| [Clock](clock.md) | a clock or countdown in big digits |
| [Toasts](toasts.md) | notices in a corner that go away |

## Dialogs and screens

::::{container} ui-gallery

:::{figure} ../img/ctm/widget-dialog.svg
:target: dialog.html
:alt: Dialog

[Dialog](dialog.md)
:::

:::{figure} ../img/ctm/widget-login.svg
:target: login.html
:alt: Login

[Login](login.md)
:::

::::

| component | what it is for |
|---|---|
| [Dialog](dialog.md) | a question over what is behind |
| [Login](login.md) | login, lockout and logout screens |

## Pictures and panes described as JSON

| component | what it is for |
|---|---|
| [Image](image.md) | pictures drawn in the terminal |
| [Spec](spec.md) | a pane described as JSON |
