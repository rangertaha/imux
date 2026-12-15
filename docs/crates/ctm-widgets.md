# ctm-widgets

Ready-made widgets for ctm, drawn in ctm's theme by role. Each is a
model and a view: the model takes keys and data and is tested without a
terminal or a clock (the time it is drawn at is handed to it), and the
view draws it. Most also come as a ctm `Widget`: a part of a pane, with
its keys, that `WidgetPane` makes a pane of its own.

```rust
use ctm::Theme;
use ctm::widget::WidgetPane;
use ctm_widgets::list::{List, ListModel};

let model = ListModel::new(vec!["name".to_owned(), "born".to_owned()]);
let pane = WidgetPane::new("people", Box::new(List::new(model, Theme::default())));
```

A component's registry (`Components::create`) hands that pane back for
a name, and `open people` opens it. [Making a UI, step by
step](../ui-tutorial.rst) builds an application from these; every
widget below is also live in the gallery:

```
make example NAME=gallery            # every widget, a tab each
make example NAME=gallery TAB=tree   # open on one
```

Its tabs run down the left: `Alt+j` and `Alt+k` go tab to tab, `?`
lists the focused widget's keys, `:q` quits. The code under each
picture below is the gallery's own
(`crates/ctm-app/examples/gallery/parts.rs`), with `theme` a
`Theme::default()`. The pictures are drawn by ctm itself (`make
ctm-shots`), and the key tables are read from each widget's keymaps, so
neither can say other than the code does.

The features: `markdown` (on by default) reads CommonMark in the
reader; `highlight` colours text by its language (syntect);
`images` draws pictures in the terminal; `passphrase` keeps the login
screens' passphrases as Argon2 hashes.

## Lists and records

### list

Rows of cells under headings, a cursor, sorted by a column, its columns
fitted to the width. `ListModel` holds the columns and the rows (each
row a key and its cells); `List` is the widget.

![a list of people, sorted by name](../img/ctm/widget-list.svg)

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

```{include} keys/widget-list.md
```

### fields

A record's fields, `name: value`, laid out as a flow, a grid, a list or
compact, with a cursor on one (`fields::Layout`).

![a record's fields in a grid](../img/ctm/widget-fields.svg)

```rust
FieldList::new(
    [("name", "Ada Okafor"), ("title", "Minister of Energy")]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .to_vec(),
    Layout::Grid,
    theme,
)
```

```{include} keys/widget-fields.md
```

### inspector

Any JSON (or serde) value as a tree: objects and arrays opened and
closed, a value's path or the value itself copied.

![a JSON value as a tree](../img/ctm/widget-inspector.svg)

```rust
let mut inspector = Inspector::new(serde_json::json!({
    "title": "Minister backs port deal", "sources": 6, "topics": ["energy", "shipping"],
}));
inspector.open_all();
InspectorWidget::new(inspector, theme)
```

```{include} keys/widget-inspector.md
```

### table

A table a source fills with JSON, its schema first: sorted, its columns
reordered and hidden, a menu (its input, its columns, its alerts),
actions on rows each with a form; what the person did comes out as
events for the source. imux's `table` pane is this widget; [Tables in
panes](../table.md) covers its messages, keys and colour code.

## Choosing and entering

### choices

Checkboxes, a radio group, a toggle, a multi-select list: options, one
or many chosen (`Pick::One`, `Pick::Many`), drawn as checks, radios or a
toggle (`Look`).

![checkboxes, a radio group and a toggle](../img/ctm/widget-choices.svg)

```rust
let mut sources = Choices::new(["Reuters", "AP", "Bloomberg"], Pick::Many);
sources.set_chosen(&["Reuters"]);
let mut level = Choices::new(["error", "warn", "info"], Pick::One);
level.set_chosen(&["warn"]);
Stack::new(Axis::Down)
    .part(ChoicesWidget::new(sources, Look::Check, theme))
    .part(ChoicesWidget::new(level, Look::Radio, theme))
    .part(ChoicesWidget::new(Choices::single("Live updates", true), Look::Toggle, theme))
```

```{include} keys/widget-choices.md
```

### form

Labelled fields, checked as they are submitted, `Tab` between them,
clicked into. Each field is one of the inputs below.

![a form of four fields](../img/ctm/widget-form.svg)

```rust
FormWidget::new(
    Form::new(vec![
        Field::text("name", "Name").required(),
        Field::number("age", "Age", 0.0, 150.0),
        Field::toggle("follow", "Follow", true),
        Field::select("level", "Alerts", ["all", "important", "none"]),
    ]),
    theme,
)
```

```{include} keys/widget-form.md
```

### inputs

The fields a form is made of, each usable alone (a prompt, a cell
edited in place, a search box): `TextInput` (a line, with readline's
keys: `Ctrl+w`, `Ctrl+u`, words with `Ctrl+Left`/`Ctrl+Right` or
`Alt+b`/`Alt+f`), `NumberInput` (held to a range), `LinesInput`,
`PasswordInput` (typed hidden), `SliderInput`, `RadioInput`,
`ChecksInput` and `DateInput` (a day typed or stepped). Each takes keys
and clicks, checks its value, and draws itself in the room it is given.

### textarea

Lines of text edited with vim's keys: NORMAL, INSERT and VISUAL,
soft-wrapped, a gutter of line numbers, a search.

![text edited with vim's keys](../img/ctm/widget-textarea.svg)

```rust
TextAreaWidget::new(
    TextArea::new("Port strike, Santos\n\nThe union called it on November 20."),
    theme,
)
```

```{include} keys/widget-textarea.md
```

### date

A day (and a time) picked on a month's calendar, with presets and typed
dates.

![a day picked on a month](../img/ctm/widget-date.svg)

```rust
DatePickerWidget::new(DatePicker::new(today), theme)
```

`today` is a day number: seconds since the epoch divided by
`ctm::time::DAY`.

```{include} keys/widget-date.md
```

### range

A range of days on two months side by side, from a preset (the last
seven days here) or picked.

![a range of days on two months](../img/ctm/widget-range.svg)

```rust
let mut range = RangePicker::new(today);
range.preset(7);
RangePickerWidget::new(range, theme)
```

```{include} keys/widget-range.md
```

### buttons

A row of buttons, `[ OK ] [ Cancel ]`, the chosen one marked. Dialogs,
forms and the logout screen all draw theirs with it. `Buttons::draw`
returns where each one landed (`Hits`), and `Hits::at` reads a click
against them.

## Trees and text

### tree

Nodes in levels, opened and closed, a node's children read only as it
opens. A `TreeSource` gives the children of a path.

![a project's folders as a tree](../img/ctm/widget-tree.svg)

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

```{include} keys/widget-tree.md
```

### browser

A tree browsed a level at a time, in Miller columns: the level above,
the level on, and a preview of the node on. `NoPreview` leaves the third
column out; `preview::FilePreviewer` previews files (listings, JSON,
zip and tar members, text).

![a tree in Miller columns](../img/ctm/widget-browser.svg)

```rust
MillerWidget::new(Project, NoPreview, theme)
```

```{include} keys/widget-browser.md
```

For files, `preview::Files` is a `TreeSource` over a folder (folders
first, hidden files left out), and `FilePreviewer` previews its leaves.

### reader

Text and Markdown read, wrapped, searched.

![Markdown read](../img/ctm/widget-reader.svg)

```rust
ReaderWidget::new(
    Document::markdown("# The gallery\n\nEvery widget of *ctm-widgets*, a tab each.\n"),
    theme,
)
```

```{include} keys/widget-reader.md
```

With the `highlight` feature, `highlight` colours source text by its
language, with syntect's bundled syntaxes.

### log

A log by level, filtered, following its end, up to a million lines.

![a log by level](../img/ctm/widget-log.svg)

```rust
let mut log = Log::new(1_000);   // the lines kept
log.push(Level::Info, "order placed");
log.push(Level::Warn, "slow query: 2.4 s");
log.push(Level::Error, "payment refused by the gateway");
LogWidget::new(log, theme)
```

```{include} keys/widget-log.md
```

## Charts and readings

### chart

Series as lines or bars, a cursor whose tooltip reads the values under
it, zoomed and panned along x; a histogram.

![two series as lines](../img/ctm/widget-chart.svg)

```rust
let points: Vec<(f64, f64)> = (0..24).map(|hour| (f64::from(hour), f64::from(hour % 7))).collect();
PlotWidget::new(Plot::new(vec![Series::new("stories", points)]), theme)
```

```{include} keys/widget-chart.md
```

### candles

A candlestick chart: each period's open, high, low and close, the volume
under the candles, the last price as a line across, and a crosshair whose
candle the top line reads out. Its source sends JSON: `candles` (every
candle, oldest first) or `candle` (one, the newest again or the next).
Up and down candles take the table's colour code (`"colours":
"red-up"` swaps them). imux's `candles` pane is this widget: [The
candles and ladder panes](../charts.md).

### ladder

A depth ladder (depth of market): prices down the middle, bid sizes on
the left and asks on the right over bars, the inside market marked, the
last trade pointed at, your working orders beside their prices. On a
price, `b` buys, `s` sells and `x` cancels what you have there, each
told to the source. imux's `ladder` pane is this widget, on the same
page.

### gauge

One reading against its range, coloured by its thresholds.

![readings against their range](../img/ctm/widget-gauge.svg)

```{include} keys/widget-gauge.md
```

### sparks

Sparklines, a series a line, the biggest total first.

![two sparklines](../img/ctm/widget-sparks.svg)

```rust
Sparks::new(vec![
    ("energy".to_owned(), vec![1.0, 3.0, 2.0, 5.0, 8.0, 6.0]),
    ("shipping".to_owned(), vec![4.0, 2.0, 2.0, 1.0, 3.0, 2.0]),
])
```

### timeline

A vertical time axis with cards of entries hung on it, by the hour, day,
week or month.

![stories on a time axis](../img/ctm/widget-timeline.svg)

```rust
let mut timeline = Timeline::new();
timeline.set_sources(vec![Source {
    name: "stories".to_owned(),
    columns: vec!["title".to_owned()],
    entries: vec![Entry::at("s1", noon - 3_600 * 5, vec!["Minister backs port deal".to_owned()])],
}]);
timeline.go_to(noon);
```

```{include} keys/widget-timeline.md
```

## Work going on

### tasks

Work in the background: each task's progress, failed or cancelled, and
a count for the bar. `Tasks::start` hands back a `TaskHandle` the work
reports through.

![a task indexing and one failed](../img/ctm/widget-tasks.svg)

```rust
let tasks = Tasks::default();
tasks.start("Indexing stories", Some(400), now).set(100, now);
tasks.start("Reading the feed", None, now).fail("the service went away");
TasksWidget::new(tasks, theme)
```

```{include} keys/widget-tasks.md
```

### progress

Progress bars, alone (`ProgressBar`) or in a group (`ProgressGroup`),
each with its rate and the time left, and a sweep when the total is not
known.

![two progress bars](../img/ctm/widget-progress.svg)

```rust
let mut export = Progress::new("Exporting", Some(40), now);
export.set(10, now);
Bars::new(vec![export], theme)
```

### spinner

Work of no known length, in a cell. The frame shown is a function of
the time handed to it.

```rust
use ctm_widgets::spinner::{Spinner, SpinnerView, Style};

let spinner = Spinner::new(Style::Line, now);
let view = SpinnerView::new(&spinner, &theme, now);
```

### clock

A countdown or a stopwatch in large seven-segment digits, signalling at
zero and at the marks set. imux's `:timer` draws one over the screen.

![a countdown in seven segments](../img/ctm/widget-clock.svg)

```rust
let mut timer = Timer::countdown(Duration::from_secs(90), now);
timer.pause(now);
Clock::new(timer, theme)
```

```{include} keys/widget-clock.md
```

### toasts

Short notices coming and going in a corner, by level.

![two notices in a corner](../img/ctm/widget-toasts.svg)

```rust
let mut toasts = Toasts::default();
toasts.push(ToastLevel::Ok, "saved", now);
toasts.push(ToastLevel::Warning, "the server is slow to answer", now);
```

## Dialogs and screens

### dialog

An alert, a confirm or a prompt, centred over what is behind, answered
with a typed `dialog::Answer`.

![a confirm over what is behind](../img/ctm/widget-dialog.svg)

```rust
Dialog::confirm("Delete", "Delete Ada Okafor? It cannot be undone.").dangerous()
```

### login, lockout and logout

A passphrase typed hidden; locked out after wrong tries, counting down;
a logout confirm with a countdown. With the `passphrase` feature,
`Passphrase` keeps the passphrase as an Argon2 hash.

![a login](../img/ctm/widget-login.svg)

![locked out after wrong tries](../img/ctm/widget-lockout.svg)

![a logout confirm counting down](../img/ctm/widget-logout.svg)

```rust
let kept = Passphrase::new("open sesame")?;
let check = move |user: &str, secret: &str| user == "ada" && kept.verify(secret);
LoginWidget::new(Login::new("Login"), check, theme)
```

```rust
LogoutWidget::new(
    Logout::new("ada")
        .with_message("Your panes keep running; log in again to see them.")
        .after(Duration::from_secs(60), now),
    theme,
)
```

```{include} keys/widget-login.md
```

## Pictures and panes described as JSON

### image

With the `images` feature: pictures drawn in the terminal with
ratatui-image, as kitty's, iTerm2's or sixel graphics where the terminal
has them and half blocks elsewhere. `Pictures::from_env` reads what the
terminal is from the environment (it never asks the terminal on stdin,
which a terminal that does not answer would leave waiting);
`Pictures::open` reads an image into a `Picture`; `PictureView` draws it
fitted to an area.

### spec

A user interface described as JSON and drawn from these widgets: what a
script, a plugin or a program outside says to draw a pane of its own
without writing a widget. Its parts are text, `rows` and `cols`, `box`,
`gauge`, bars, sparklines, lists, tables and buttons; drawing it hands
back where its clickable parts went. A script pane's `render` gives
its widgets this way ([Scripting](../scripting.md#widgets)).

```json
{"rows": [
  {"text": "Deploy", "tone": "bold"},
  {"gauge": 42, "label": "disk", "unit": "%", "warn": 80, "danger": 95},
  {"box": {"text": "all green", "tone": "ok"}, "title": "status"}
]}
```
