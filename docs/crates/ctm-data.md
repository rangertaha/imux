# ctm-data

ctm-data is live data for a ctm application, on tokio. It holds rows of
typed cells, keeps them as a source says they change, reads and follows
a source in the background at the pace its pane is seen, and wakes the
application's loop when work lands. It knows nothing of ctm's panes or
of the terminal: a component holds a `Feed` and draws its rows, and
[ctm-app](ctm-app.md) hands the runner a `Waker`. It depends on tokio,
`async-trait`, `chrono` and `serde_json`.

![A Feed reads and follows a Source on tokio, keeps the Rows, and a pane takes what changed](../diagrams/crate-ctm-data-feed.svg)

| module | what it holds |
|---|---|
| [`cell`](#cell-typed-cells-rows-and-changes) | `Cell`, `Kind`, `Schema`, `Record`, `Change` |
| [`store`](#store-rows-kept-as-their-changes-say) | `Rows`, `Applied` |
| [`json`](#json-objects-as-rows) | `JsonRows`, `cell_of` |
| [`source`](#source-sources-and-feeds) | `Source`, `Changes`, `Failure`, `Feed`, `Every`, `Status`, `RowsGuard` |
| [`pace`](#pace-work-as-often-as-the-pane-is-seen) | `Pace`, `Seen` |
| [`waker`](#waker-waking-the-loop) | `Waker` |

## cell: typed cells, rows and changes

A row is a `Record`: an id and its cells, one a column. The columns are
a `Schema` that every row of a source shares. A column is found once by
its path and read by its place, so reading a cell is an index, not a
key looked up. Text is `Arc<str>` and a record's cells are
`Arc<[Cell]>`, so copying a row never allocates.

| `Cell` | holds |
|---|---|
| `Empty` | nothing |
| `Text(Arc<str>)` | text; `Cell::text("Ada")` makes one |
| `Number(f64)` | a number |
| `Time(i64)` | a moment: milliseconds since the Unix epoch, UTC |
| `Bool(bool)` | true or false |
| `List(Arc<[Cell]>)` | several values |

`cell.kind()` gives its `Kind` (the same six names, no value).
`as_text()` and `as_number()` read a cell of that kind.
`Cell::order(a, b)` is the order to sort by: empty last, then numbers,
times, text, bools and lists, each by its value; numbers by their total
order, so a NaN has a place.

A schema only grows. `Schema::with(path)` and `add(path)` put a column
at its end unless it has it already (`add` gives its place);
`position(path)` finds a column, `paths()` lists them. A row made before
a column came has fewer cells, and `Record::get(at)` reads `Cell::Empty`
past them:

```rust
use ctm_data::cell::{Cell, Record, Schema};

let schema = Schema::default().with("name").with("born");
let ada = Record::new("ada", vec![Cell::text("Ada"), Cell::Time(-559_008_000_000)]);
assert_eq!(ada.get(schema.position("name").unwrap()), &Cell::text("Ada"));
// A column added later: the row reads empty there.
let schema = schema.with("title");
assert_eq!(ada.get(schema.position("title").unwrap()), &Cell::Empty);
```

`record.same(&other)` says whether two records are the very same row
(the same cells, shared), not only equal: what a view keeps per row is
kept by it.

A source says what changed as a `Change`:

| `Change` | means |
|---|---|
| `Reset(Vec<Record>)` | these rows and no others: a first read, or one that starts over |
| `Upsert(Record)` | this row, new or in place of the one with its id |
| `Delete(Arc<str>)` | the row with this id is gone |

## store: rows kept as their changes say

`Rows` keeps a source's rows in the order they came, each once by its
id. `apply(change)` applies one `Change` and says what it did, so a
view changes the row it drew in place instead of drawing everything
again:

| `Applied` | the rows after it |
|---|---|
| `Reset` | all of them are new |
| `Inserted(at)` | a row came, at `at` (the last place) |
| `Updated(at)` | the row at `at` is another |
| `Deleted(at)` | the row at `at` went; those after it moved up one |
| `Nothing` | the very same row again, or a delete of a row that was not there |

```rust
use ctm_data::cell::{Cell, Change, Record};
use ctm_data::store::{Applied, Rows};

let mut rows = Rows::default();
rows.apply(Change::Reset(vec![Record::new("ada", vec![Cell::text("Ada")])]));
let bo = Record::new("bo", vec![Cell::text("Bo")]);
assert_eq!(rows.apply(Change::Upsert(bo)), Applied::Inserted(1));
assert_eq!(rows.apply(Change::Delete("ada".into())), Applied::Deleted(0));
assert_eq!(rows.len(), 1);
```

`merge(records)` takes a whole fresh read as the changes it comes to:
rows no longer there deleted, rows changed by value or new upserted,
the rest left as they are (the same `Arc`s). A read into no rows is a
`Reset`. A number is compared by its bits, so a NaN read again is no
change. From the crate's tests:

```rust
let mut rows = Rows::default();
assert_eq!(
    rows.merge(vec![row("a", "A"), row("b", "B"), row("c", "C")]),
    [Applied::Reset]
);
let applied = rows.merge(vec![row("b", "B2"), row("c", "C"), row("d", "D")]);
assert_eq!(
    applied,
    [Applied::Deleted(0), Applied::Updated(0), Applied::Inserted(2)]
);
```

Here `row(id, name)` is `Record::new(id, vec![Cell::text(name)])`.
Several deletes in one merge are each said as its own delete would say
it, the place counted after those before it went.

`records()` gives the rows in order, `get(id)` one by its id, `len()`
and `is_empty()` their count, and `version()` how many times what it
holds changed (a change that did `Nothing` does not count).

## json: objects as rows

`JsonRows` makes rows from JSON objects against a schema that grows.
An object's fields become columns by their path, nested objects
flattened (`fields.born`). A string that is an RFC 3339 moment or a
`YYYY-MM-DD` date becomes `Cell::Time`; numbers, booleans and arrays
their own cells; `null` and a missing field are empty.

```rust
use ctm_data::cell::Cell;
use ctm_data::json::JsonRows;
use serde_json::json;

let mut rows = JsonRows::default();
let ada = rows.record("ada", &json!({
    "name": "Ada", "fields": {"born": "1952-03-01"}, "score": 0.9,
}));
let born = rows.schema().position("fields.born").unwrap();
assert!(matches!(ada.get(born), Cell::Time(_)));
assert_eq!(ada.get(rows.schema().position("score").unwrap()), &Cell::Number(0.9));
```

`json::cell_of(&value)` reads one JSON value as a cell the same way.

## source: sources and feeds

A `Source` is where rows come from. It reads every row there is now,
and, where it can, follows what changes from then on:

```rust
#[async_trait]
pub trait Source: Send + Sync + 'static {
    async fn read(&self) -> Result<Vec<Record>, Failure>;
    async fn follow(&self) -> Option<Box<dyn Changes>> { None }
}

#[async_trait]
pub trait Changes: Send {
    async fn next(&mut self) -> Option<Result<Change, Failure>>;
}
```

`Failure(String)` says why a source gave nothing, in words for the pane
to show. A source that cannot follow leaves `follow` as it is, and its
feed reads it again at its pane's pace. One that can returns a stream
of changes; `next` gives `None` once it is over. Both traits are
implemented with the `#[async_trait]` attribute, so the crate that
implements them depends on `async-trait` too. A source told of changes
by a broadcast, from the crate's tests:

```rust
use std::sync::Arc;
use async_trait::async_trait;
use ctm_data::cell::{Cell, Change, Record};
use ctm_data::source::{Changes, Every, Failure, Feed, Source};

struct Broadcasting(tokio::sync::broadcast::Sender<Change>);

struct Heard(tokio::sync::broadcast::Receiver<Change>);

#[async_trait]
impl Changes for Heard {
    async fn next(&mut self) -> Option<Result<Change, Failure>> {
        self.0.recv().await.ok().map(Ok)
    }
}

#[async_trait]
impl Source for Broadcasting {
    async fn read(&self) -> Result<Vec<Record>, Failure> {
        Ok(vec![Record::new("a", vec![Cell::text("A")])])
    }
    async fn follow(&self) -> Option<Box<dyn Changes>> {
        Some(Box::new(Heard(self.0.subscribe())))
    }
}

let (sender, _) = tokio::sync::broadcast::channel(16);
let feed = Feed::start(Arc::new(Broadcasting(sender)), runtime.handle(), Every::default());
```

`runtime` is a tokio runtime; `Feed::start` takes its `Handle`.

A `Feed` runs one source as a task on that runtime. Each round it
subscribes first (`follow`), then reads, so a change made during the
read is never lost between the two. The read is merged into the rows
it holds (`Rows::merge`), and the changes followed are applied as they
come (`Rows::apply`), so a view changes in place either way. When the
changes end, or nothing follows, it waits at its pane's pace and reads
again. Dropping the feed stops its task.

| `Feed` | does |
|---|---|
| `Feed::start(source, &handle, every)` | starts reading `source` on the runtime, at `every`'s pace |
| `seen(focused)` | the pane was drawn, with the focus or not: call it from `render` |
| `refresh()` | read (or follow) again now: a key such as `r` |
| `rows()` | the rows as held now: a `RowsGuard` that derefs to `Rows`, holding the lock while it lives |
| `status()` | where it stands, a `Status` |
| `take_applied()` | what changed since this was last asked, oldest first: `Vec<Applied>` |

| `Status` | means |
|---|---|
| `Loading` | its first read is on its way (the default) |
| `Live` | it has read, and follows or reads again |
| `Failed(String)` | its last read failed, in the source's words; the rows held stay |

A change that comes after a failure makes it `Live` again.

`Every` says how often a feed reads a source that cannot follow:

| field | default | when |
|---|---|---|
| `focused` | 5 s | its pane has the focus |
| `shown` | 15 s | its pane is drawn without the focus |
| `failed` | 10 s | the last read failed (and the pane is drawn) |

![A feed that cannot follow reads again every 5 s focused, 15 s shown, 10 s after a failure, and not at all unseen](../diagrams/crate-ctm-data-pace.svg)

A pane not drawn at all (another tab, another workspace) is read not
at all: its feed parks until the pane shows again. In a component the
feed is used in `render`, as below; keep the `RowsGuard` only while
drawing, since the feed's task waits on the same lock.

```rust
fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
    self.feed.seen(pane.focused);
    for applied in self.feed.take_applied() {
        // Change the view's row at the place `applied` names.
    }
    let rows = self.feed.rows();
    for record in rows.records() {
        // Draw `record`.
    }
}
```

[Step 5 of the UI tutorial](../ui-tutorial.rst) shows the same shape
with a thread of its own and a `Waker`.

## pace: work as often as the pane is seen

`Pace` is what a feed uses to know how its pane was seen. It is shared
between the pane, on the UI thread, and the feed's task. `Feed` holds
one; use it directly for background work of your own that should rest
when no one looks.

| `Pace` | does |
|---|---|
| `Pace::new()` | a pace whose pane counts as just drawn with the focus, so the work starts at once |
| `seen(focused)` | the pane was drawn; wakes the work if it was parked |
| `take()` | how the pane was seen since the last `take`: the most it was (`Focused` over `Shown`), then `Unseen` until drawn again |
| `focus()` | counts the pane as drawn with the focus (work starting over) |
| `wake()` | wakes the work; a wake with no one waiting is kept for the next wait |
| `woken().await` | waits for a wake |
| `park().await` | waits until the pane is drawn again, or a wake |
| `wait(duration).await` | waits `duration`, or less if woken: true when woken |

`Seen` is `Unseen`, `Shown` or `Focused`, ordered in that order.

```rust
use ctm_data::pace::{Pace, Seen};

let pace = Pace::new();
assert_eq!(pace.take(), Seen::Focused, "a new pane is taken as focused");
assert_eq!(pace.take(), Seen::Unseen, "not drawn since");
pace.seen(false);
pace.seen(true);
assert_eq!(pace.take(), Seen::Focused, "the most seen since it asked");
```

## waker: waking the loop

A `Waker` wakes the application's loop when background work lands, so
the loop draws it at once instead of at its next slow look. Make one,
give clones to the work, and hand it to the runner, which says once
what waking does (`set`). A `wake()` before that does nothing; every
clone wakes the same loop.

```rust
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use ctm_data::waker::Waker;

let waker = Waker::default();
let feed = waker.clone();
feed.wake(); // nothing yet: no loop
let woken = Arc::new(AtomicUsize::new(0));
let count = Arc::clone(&woken);
waker.set(move || {
    count.fetch_add(1, Ordering::SeqCst);
});
feed.wake();
assert_eq!(woken.load(Ordering::SeqCst), 1);
```

`set` returns whether it was not set before. With
[ctm-app](ctm-app.md), the application returns the waker from
`Application::waker`, and `ctm_app::run` sets it:

```rust
/// The runner tells the waker what waking does: wake its loop.
fn waker(&self) -> Option<Waker> {
    Some(self.waker.clone())
}
```

`make example NAME=tutorial-5` runs it: a thread takes a sample twice
a second and calls `waker.wake()`, and the pane draws it as it comes.
