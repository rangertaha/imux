# Timeline

*Charts and readings · from ctm-widgets*

A vertical time axis with cards of entries hung on it, by the hour, day,
week or month.

![stories on a time axis](../img/ctm/widget-timeline.svg)

## Usage

```rust
let mut timeline = Timeline::new();
timeline.set_sources(vec![Source {
    name: "stories".to_owned(),
    columns: vec!["title".to_owned()],
    entries: vec![Entry::at("s1", noon - 3_600 * 5, vec!["Minister backs port deal".to_owned()])],
}]);
timeline.go_to(noon);
```

## Keys

```{include} ../crates/keys/widget-timeline.md
```
