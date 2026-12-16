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

The components, by kind; each kind opens in the menu to its components.

| kind | what | components |
|---|---|---|
| [Screen](screen-parts.md) | what ctm draws around every pane | [Bar](bar.md), [Pane frame](pane-frame.md), [Status line](status-line.md), [Layouts](layouts.md), [Floating layer](floating.md) |
| [Overlays](overlays.md) | what opens over the panes and takes the keys | [Leader](leader.md), [Help](help.md), [Picker](picker.md), [Map](map.md), [Menu](menu.md), [Command line](command-line.md), [Settings](settings.md), [Explorer](explorer.md), [Timer](timer.md), [Away](away.md), [Choosers](choosers.md) |
| [Lists](lists.md) | rows, records and data | [List](list.md), [Fields](fields.md), [Inspector](inspector.md), [Table](table.md) |
| [Inputs](inputs-group.md) | choosing and entering | [Choices](choices.md), [Form](form.md), [Inputs](inputs.md), [Textarea](textarea.md), [Date](date.md), [Range](range.md), [Buttons](buttons.md) |
| [Trees & text](trees-and-text.md) | hierarchies, Markdown and logs | [Tree](tree.md), [Browser](browser.md), [Reader](reader.md), [Log](log.md) |
| [Charts](charts.md) | charts and readings | [Chart](chart.md), [Candles](candles.md), [Ladder](ladder.md), [Gauge](gauge.md), [Sparks](sparks.md), [Timeline](timeline.md) |
| [Activity](activity.md) | work going on, and notices | [Tasks](tasks.md), [Progress](progress.md), [Spinner](spinner.md), [Clock](clock.md), [Toasts](toasts.md) |
| [Dialogs](dialogs.md) | questions and login screens | [Dialog](dialog.md), [Login](login.md) |
| [Media](media.md) | pictures, and panes described as JSON | [Image](image.md), [Spec](spec.md) |

```{toctree}
:hidden:

Screen <screen-parts>
Overlays <overlays>
Lists <lists>
Inputs <inputs-group>
Trees & text <trees-and-text>
Charts <charts>
Activity <activity>
Dialogs <dialogs>
Media <media>
```
