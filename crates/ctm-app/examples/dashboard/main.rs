//! A system dashboard, a small app on ctm-app: this machine's CPU over
//! the last two minutes, memory, swap and disks as gauges, the network's
//! rates, and the busiest processes, read once a second from `/proc`
//! (Linux) and `df`.
//!
//! In the charts: `h` / `l` a point, `+` / `-` zoom, `b` bars. In the
//! processes: `j` / `k`, `h` / `l` columns, `s` sorts. `$mod+h j k l` between
//! panes; `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ctm::widget::Widget as _;
use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::chart::{Plot, PlotWidget, Series};
use ctm_widgets::gauge::{Gauge, GaugeView};
use ctm_widgets::list::{List, ListModel};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget as _;
use support::{Demo, Registry};

/// How many seconds the charts keep.
const KEPT: usize = 120;

/// One reading of the machine.
#[derive(Default, Clone)]
struct Reading {
    /// CPU in use, 0 to 100.
    cpu: f64,
    /// Load over a minute.
    load: f64,
    /// Memory and swap: used and total, in bytes.
    memory: (u64, u64),
    swap: (u64, u64),
    /// Each disk's mount, used and total bytes.
    disks: Vec<(String, u64, u64)>,
    /// Received and sent, in KiB a second.
    network: (f64, f64),
    /// The busiest processes: pid, name, CPU %, memory MiB.
    processes: Vec<(u32, String, f64, f64)>,
}

/// What a reading is worked out from: the counters last read.
#[derive(Default)]
struct Sampler {
    cpu: Option<(u64, u64)>,
    network: Option<(u64, u64, Instant)>,
    process_ticks: HashMap<u32, u64>,
    total_ticks: u64,
    next: Option<Instant>,
    history: VecDeque<(f64, Reading)>,
}

thread_local! {
    static SAMPLER: RefCell<Sampler> = RefCell::new(Sampler::default());
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The CPU's ticks: busy and all, from `/proc/stat`'s first line.
fn cpu_ticks() -> Option<(u64, u64)> {
    let stat = read("/proc/stat");
    let ticks: Vec<u64> = stat
        .lines()
        .next()?
        .split_whitespace()
        .skip(1)
        .filter_map(|n| n.parse().ok())
        .collect();
    let all: u64 = ticks.iter().sum();
    let idle = ticks.get(3).copied().unwrap_or(0) + ticks.get(4).copied().unwrap_or(0);
    Some((all - idle, all))
}

/// `/proc/meminfo`'s `key`, in bytes.
fn meminfo(info: &str, key: &str) -> u64 {
    info.lines()
        .find(|line| line.starts_with(key))
        .and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
        .unwrap_or(0)
        * 1024
}

/// The disks `df` lists (mounted on a device), used and total bytes.
fn disks() -> Vec<(String, u64, u64)> {
    let Ok(out) = std::process::Command::new("df").args(["-P", "-k"]).output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .filter(|line| line.starts_with("/dev/"))
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let total = fields.get(1)?.parse::<u64>().ok()? * 1024;
            let used = fields.get(2)?.parse::<u64>().ok()? * 1024;
            Some(((*fields.get(5)?).to_owned(), used, total))
        })
        .take(4)
        .collect()
}

/// Bytes received and sent by every interface but loopback.
fn network_bytes() -> (u64, u64) {
    read("/proc/net/dev")
        .lines()
        .skip(2)
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            if name.trim() == "lo" {
                return None;
            }
            let fields: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect();
            Some((fields.first().copied()?, fields.get(8).copied()?))
        })
        .fold((0, 0), |(rx, tx), (r, t)| (rx + r, tx + t))
}

impl Sampler {
    /// A reading, at most once a second (the last one else).
    fn sample(&mut self) {
        let now = Instant::now();
        if self.next.is_some_and(|next| now < next) {
            return;
        }
        self.next = Some(now + Duration::from_secs(1));
        let mut reading = Reading::default();
        if let Some((busy, all)) = cpu_ticks() {
            if let Some((was_busy, was_all)) = self.cpu
                && all > was_all
            {
                #[allow(clippy::cast_precision_loss)]
                let share = (busy - was_busy) as f64 / (all - was_all) as f64;
                reading.cpu = (share * 100.0).clamp(0.0, 100.0);
            }
            self.total_ticks = all.saturating_sub(self.cpu.map_or(all, |(_, was)| was));
            self.cpu = Some((busy, all));
        }
        reading.load = read("/proc/loadavg")
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0.0);
        let info = read("/proc/meminfo");
        let total = meminfo(&info, "MemTotal:");
        reading.memory = (total.saturating_sub(meminfo(&info, "MemAvailable:")), total);
        let swap = meminfo(&info, "SwapTotal:");
        reading.swap = (swap.saturating_sub(meminfo(&info, "SwapFree:")), swap);
        reading.disks = disks();
        let (rx, tx) = network_bytes();
        if let Some((was_rx, was_tx, then)) = self.network {
            let seconds = now.duration_since(then).as_secs_f64().max(0.001);
            #[allow(clippy::cast_precision_loss)]
            let rate = |bytes: u64, was: u64| bytes.saturating_sub(was) as f64 / 1024.0 / seconds;
            reading.network = (rate(rx, was_rx), rate(tx, was_tx));
        }
        self.network = Some((rx, tx, now));
        reading.processes = self.processes();
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64().floor());
        self.history.push_back((time, reading));
        while self.history.len() > KEPT {
            self.history.pop_front();
        }
    }

    /// The processes, each its share of the CPU since the last reading.
    fn processes(&mut self) -> Vec<(u32, String, f64, f64)> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut seen = HashMap::new();
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let stat = read(&format!("/proc/{pid}/stat"));
            let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
                continue;
            };
            let name = stat[open + 1..close].to_owned();
            let fields: Vec<&str> = stat[close + 2..].split_whitespace().collect();
            let ticks = fields
                .get(11)
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0)
                + fields
                    .get(12)
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0);
            let pages = fields
                .get(21)
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
            let was = self.process_ticks.get(&pid).copied().unwrap_or(ticks);
            seen.insert(pid, ticks);
            #[allow(clippy::cast_precision_loss)]
            let cpu = if self.total_ticks > 0 {
                // A pid ended and taken again since: fewer ticks, none.
                ticks.saturating_sub(was) as f64 * 100.0 / self.total_ticks as f64
            } else {
                0.0
            };
            #[allow(clippy::cast_precision_loss)]
            let memory = (pages * 4096) as f64 / 1_048_576.0;
            found.push((pid, name, cpu, memory));
        }
        self.process_ticks = seen;
        found.sort_by(|a, b| b.2.total_cmp(&a.2).then(b.3.total_cmp(&a.3)));
        found.truncate(30);
        found
    }
}

/// The last reading, and the history, sampled first.
fn latest() -> (Reading, Vec<(f64, Reading)>) {
    SAMPLER.with(|sampler| {
        let mut sampler = sampler.borrow_mut();
        sampler.sample();
        let history: Vec<(f64, Reading)> = sampler.history.iter().cloned().collect();
        (
            history
                .last()
                .map(|(_, reading)| reading.clone())
                .unwrap_or_default(),
            history,
        )
    })
}

/// A chart of the history: the series `pick` reads from each reading.
struct History {
    title: &'static str,
    chart: PlotWidget,
    pick: fn(&Reading) -> Vec<(&'static str, f64)>,
}

impl Component for History {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.title)
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let (_, history) = latest();
        let names: Vec<&str> = history
            .last()
            .map(|(_, reading)| {
                (self.pick)(reading)
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect()
            })
            .unwrap_or_default();
        let series = names
            .iter()
            .enumerate()
            .map(|(at, name)| {
                Series::new(
                    name,
                    history
                        .iter()
                        .map(|(time, reading)| (*time, (self.pick)(reading)[at].1))
                        .collect(),
                )
            })
            .collect();
        self.chart.plot_mut().set_series(series);
        self.chart.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.chart.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.chart.act(act, pane)
    }

    fn animating(&self) -> bool {
        true
    }
}

/// Memory, swap and disks as gauges, two lines apart.
struct Usage;

impl Component for Usage {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("memory and disks")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        let (reading, _) = latest();
        let theme = Theme::default();
        #[allow(clippy::cast_precision_loss)]
        let gib = |bytes: u64| bytes as f64 / 1_073_741_824.0;
        let mut gauges = vec![
            ("memory".to_owned(), reading.memory),
            ("swap".to_owned(), reading.swap),
        ];
        gauges.extend(
            reading
                .disks
                .iter()
                .map(|(mount, used, total)| (mount.clone(), (*used, *total))),
        );
        let mut y = area.y;
        for (name, (used, total)) in gauges {
            if y >= area.bottom() || total == 0 {
                continue;
            }
            let gauge = Gauge::new(
                &format!("{name} {:.1}/{:.1} GiB", gib(used), gib(total)),
                0.0,
                gib(total),
            )
            .unit(" GiB")
            .warn_at(gib(total) * 0.8)
            .danger_at(gib(total) * 0.95)
            .at(gib(used));
            GaugeView::new(&gauge, &theme).render(Rect::new(area.x, y, area.width, 1), buf);
            y += 2;
        }
        if y < area.bottom() {
            buf.set_stringn(
                area.x,
                y,
                format!("load {:.2}", reading.load),
                usize::from(area.width),
                theme.dim(),
            );
        }
    }

    fn animating(&self) -> bool {
        true
    }
}

/// The busiest processes, as a list.
struct Processes {
    list: List,
}

impl Component for Processes {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("processes")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        let (reading, _) = latest();
        self.list.model_mut().set_rows(
            reading
                .processes
                .iter()
                .map(|(pid, name, cpu, memory)| {
                    (
                        pid.to_string(),
                        vec![
                            pid.to_string(),
                            name.clone(),
                            format!("{cpu:.1}"),
                            format!("{memory:.0}"),
                        ],
                    )
                })
                .collect(),
        );
        self.list.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.list.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.list.act(act, pane)
    }

    fn animating(&self) -> bool {
        true
    }
}

fn main() {
    let registry = Registry::new(vec![
        ("cpu", "CPU", |_| {
            Box::new(History {
                title: "cpu %",
                chart: PlotWidget::new(Plot::new(Vec::new()).time(0), Theme::default()),
                pick: |reading| vec![("cpu", reading.cpu)],
            })
        }),
        ("network", "Network", |_| {
            Box::new(History {
                title: "network KiB/s",
                chart: PlotWidget::new(Plot::new(Vec::new()).time(0), Theme::default()),
                pick: |reading| vec![("received", reading.network.0), ("sent", reading.network.1)],
            })
        }),
        ("usage", "Usage", |_| Box::new(Usage)),
        ("processes", "Processes", |_| {
            Box::new(Processes {
                list: List::new(
                    ListModel::new(["pid", "name", "cpu %", "MiB"].map(str::to_owned).to_vec()),
                    Theme::default(),
                ),
            })
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "dashboard: charts h/l + - b · processes j/k s · Alt+h j k l panes · :q",
    );
    demo.command("open cpu");
    demo.command("open usage");
    demo.command("focus left");
    demo.command("split v");
    demo.command("open network");
    demo.command("focus right");
    demo.command("split v");
    demo.command("open processes");
    demo.run();
}
