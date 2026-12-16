# Clock

*Work going on · from ctm-widgets*

A countdown or a stopwatch in large seven-segment digits, signalling at
zero and at the marks set. imux's `:timer` draws one over the screen.

![a countdown in seven segments](../img/ctm/widget-clock.svg)

## Usage

```rust
let mut timer = Timer::countdown(Duration::from_secs(90), now);
timer.pause(now);
Clock::new(timer, theme)
```

## Keys

```{include} ../crates/keys/widget-clock.md
```
