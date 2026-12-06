//! Charts in panes: two series fed live along time, the same as bars,
//! and a histogram of response times.
//!
//! In a chart: `h` / `l` the cursor point to point (its values in the
//! tooltip), `+` / `-` zoom around it, `H` / `L` pan, `0` all of it, `b`
//! lines or bars. `$mod+j k l ;` between panes; `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ctm::widget::{Widget as _, WidgetPane};
use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::chart::{Plot, PlotWidget, Series};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use support::{Demo, Registry};

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64().floor())
}

/// Stories and items a minute, made up: waves with a trend.
fn rates(at: f64) -> (f64, f64) {
    let t = at / 60.0;
    let stories = 20.0 + 8.0 * (t / 7.0).sin() + 3.0 * (t / 2.3).cos();
    let items = 60.0 + 25.0 * (t / 11.0).sin() + (t % 13.0);
    (stories.round(), items.round())
}

/// A chart fed a point a second: the last hour, by the minute.
struct Live {
    chart: PlotWidget,
    next: Instant,
    bars: bool,
}

impl Live {
    fn new(bars: bool) -> Self {
        let mut chart = PlotWidget::new(Plot::new(Vec::new()).time(0), Theme::default());
        if bars {
            chart.plot_mut().toggle_look();
        }
        Self {
            chart,
            next: Instant::now(),
            bars,
        }
    }

    fn feed(&mut self) {
        if Instant::now() < self.next {
            return;
        }
        self.next = Instant::now() + Duration::from_secs(1);
        // Whole minutes, so the cursor stays on a point as time passes.
        let end = (now() / 60.0).floor() * 60.0;
        let minutes: Vec<f64> = (0..60).map(|m| end - f64::from(59 - m) * 60.0).collect();
        let stories = minutes.iter().map(|at| (*at, rates(*at).0)).collect();
        let items = minutes.iter().map(|at| (*at, rates(*at).1)).collect();
        self.chart.plot_mut().set_series(vec![
            Series::new("stories", stories),
            Series::new("items", items),
        ]);
    }
}

impl Component for Live {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(if self.bars { "now" } else { "the last hour" })
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        self.feed();
        self.chart.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.chart.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.chart.act(act, pane)
    }

    fn status(&self) -> Option<String> {
        self.chart.status()
    }

    fn animating(&self) -> bool {
        true
    }
}

/// Response times in milliseconds, made up: most fast, a slow tail.
fn response_times() -> Vec<f64> {
    (0..500_u32)
        .map(|n| {
            let n = f64::from(n);
            40.0 + (n * 7.3 % 60.0) + if n % 17.0 == 0.0 { 400.0 } else { 0.0 }
        })
        .collect()
}

fn main() {
    let registry = Registry::new(vec![
        ("hour", "The last hour", |_| Box::new(Live::new(false))),
        ("now", "Now", |_| Box::new(Live::new(true))),
        ("latency", "Latency", |_| {
            Box::new(WidgetPane::new(
                "latency (ms)",
                PlotWidget::new(Plot::of_histogram(&response_times(), 8), Theme::default()),
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "charts: h/l cursor · +/- zoom · H/L pan · 0 all · b bars · Alt+j k l ; · :q",
    );
    demo.command("open hour");
    demo.command("split v");
    demo.command("open now");
    demo.command("split h");
    demo.command("open latency");
    demo.command("focus up");
    demo.run();
}
