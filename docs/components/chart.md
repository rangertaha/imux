# Chart

*Charts and readings · from ctm-widgets*

Series as lines or bars, a cursor whose tooltip reads the values under
it, zoomed and panned along x; a histogram.

![two series as lines](../img/ctm/widget-chart.svg)

## Usage

```rust
let points: Vec<(f64, f64)> = (0..24).map(|hour| (f64::from(hour), f64::from(hour % 7))).collect();
PlotWidget::new(Plot::new(vec![Series::new("stories", points)]), theme)
```

## Keys

```{include} ../crates/keys/widget-chart.md
```
