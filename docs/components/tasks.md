# Tasks

*Work going on · from ctm-widgets*

Work in the background: each task's progress, failed or cancelled, and
a count for the bar. `Tasks::start` hands back a `TaskHandle` the work
reports through.

![a task indexing and one failed](../img/ctm/widget-tasks.svg)

## Usage

```rust
let tasks = Tasks::default();
tasks.start("Indexing stories", Some(400), now).set(100, now);
tasks.start("Reading the feed", None, now).fail("the service went away");
TasksWidget::new(tasks, theme)
```

## Keys

```{include} ../crates/keys/widget-tasks.md
```
