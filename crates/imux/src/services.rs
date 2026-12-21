//! `:services`: the session's extensions in a list (imux's own first),
//! the services the Rune plugins declared, and the programs the scripts
//! started (`imux::spawn`), each a row of its own: a
//! chip of its state (running green, starting amber, failing and stopped
//! red), its name as the title, and a status bar of what
//! it is (role, every session or not, how long it has run). Enter starts
//! the one picked in this session, or stops it. Beside the list: its
//! process's stats (pid, uptime, restarts, CPU, memory, threads), what
//! runs it, and the end of its log.

use std::path::{Path, PathBuf};
use std::time::Duration;

use imux_kernel::supervisor::{Stats, Waiting};

/// The host command the list's picks come back as: `services toggle NAME`.
pub(crate) const TOGGLE: &str = "toggle";

/// Lines of an extension's log the preview shows, its last.
const LOG_LINES: usize = 12;
/// The most of its log's end read for them.
const LOG_BYTES: u64 = 16 * 1024;

/// What a service is, in the order the list shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    /// One of imux's own extensions (`imux mesh`).
    Own,
    /// An extension of a manifest, or a config's exec-service line.
    Extension,
    /// A Rune plugin's: in imux's process, its `command` the methods it
    /// answers.
    Plugin,
    /// A program a script started (`imux::spawn`, `imux::run`): stopped
    /// from the list, never started from it.
    Program,
}

/// An extension as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Service {
    /// Its name.
    pub(crate) name: String,
    /// What it does.
    pub(crate) description: String,
    /// The role it joins with.
    pub(crate) role: String,
    /// What runs it.
    pub(crate) command: Vec<String>,
    /// What it is: imux's own extension, another, or a plugin's.
    pub(crate) kind: Kind,
    /// Started with every session (`imux NAME enable`).
    pub(crate) enabled: bool,
    /// Started in this session.
    pub(crate) started: bool,
    /// Its process, while it runs.
    pub(crate) stats: Option<Stats>,
    /// While it waits to start (again): ends in a row, the next start,
    /// how it last ended.
    pub(crate) waiting: Option<Waiting>,
    /// Ended again and again, not running steadily since.
    pub(crate) failing: bool,
    /// What the kernel measured of it, while it is joined.
    pub(crate) meter: Option<imux_kernel::Meter>,
    /// Where its output is written.
    pub(crate) log: PathBuf,
    /// A script's program: what it is, its lines each way.
    pub(crate) program: Option<crate::script::ProgramRow>,
}

impl Service {
    /// Whether it runs: a plugin's once joined, an extension's while its
    /// process is up and it has joined the kernel (one up that never
    /// joins is starting still, never seen running).
    const fn running(&self) -> bool {
        match self.kind {
            Kind::Plugin | Kind::Program => self.started,
            Kind::Own | Kind::Extension => self.stats.is_some() && self.meter.is_some(),
        }
    }

    /// Its state, in a word: see [`state`].
    const fn state(&self) -> &'static str {
        state(self.started, self.running(), self.failing)
    }

    /// Its state's colour: running green, starting amber, failing and
    /// stopped red.
    fn tone(&self) -> i3tui_tiles::Tone {
        match self.state() {
            "running" => i3tui_tiles::Tone::Ok,
            "starting" => i3tui_tiles::Tone::Warning,
            _ => i3tui_tiles::Tone::Danger,
        }
    }

    /// Its status bar: its role, whether every session starts it, and
    /// how long it has run.
    fn bar(&self) -> String {
        if let Some(program) = &self.program {
            return program_words(program).join(" · ");
        }
        let mut said = vec![
            self.role.clone(),
            if self.enabled { "enabled" } else { "disabled" }.to_owned(),
        ];
        if let Some(stats) = self.stats {
            said.push(format!("up {}", short(stats.up)));
        }
        if let Some(waiting) = self.waiting.as_ref().filter(|_| self.started) {
            said.extend(waiting_words(waiting));
        }
        if let Some(meter) = &self.meter {
            said.push(format!("{}/min", meter.per_minute));
        }
        said.join(" · ")
    }
}

/// What a script's program's row and preview say of it: whose, its
/// process, its lines each way.
fn program_words(program: &crate::script::ProgramRow) -> Vec<String> {
    let mut said = vec![
        format!("{}'s", program.script),
        format!("pid {}", program.pid),
        format!("{} lines in", program.lines_in),
        format!("{} out", program.lines_out),
    ];
    if program.dropped > 0 {
        said.push(format!("{} dropped", program.dropped));
    }
    said
}

/// A service's state in a word, one way for the list, `imux NAME status`
/// and `imux ext list`: stopped (not started here), failing (ended
/// [`imux_kernel::supervisor::FAILING`] times in a row or more, not
/// running steadily since), running, or starting (its process not up
/// yet, or waiting to start again).
pub(crate) const fn state(started: bool, running: bool, failing: bool) -> &'static str {
    match (started, failing, running) {
        (false, ..) => "stopped",
        (true, true, _) => "failing",
        (true, false, true) => "running",
        (true, false, false) => "starting",
    }
}

/// What a wait to start again says: ends in a row, the next start, how
/// it last ended.
fn waiting_words(waiting: &Waiting) -> Vec<String> {
    let mut said = Vec::new();
    if waiting.ends > 0 {
        said.push(format!("ended {}× in a row", waiting.ends));
        said.push(format!("next start in {}", short(waiting.next)));
    }
    if let Some(last) = &waiting.last {
        said.push(format!("last {last}"));
    }
    said
}

/// Where the session puts the services as they are now, while the list
/// is open: it takes them at its next draw.
pub(crate) type Fresh = std::sync::Arc<Slot>;

/// What [`Fresh`] holds: the services, until the list takes them.
pub(crate) type Slot = std::sync::Mutex<Option<Vec<Service>>>;

/// The list: the session's services, kept as they are (the session puts
/// them in [`Fresh`] each second while it is open: a service starting
/// is seen running).
pub(crate) struct Services {
    services: Vec<Service>,
    fresh: Fresh,
}

impl Services {
    pub(crate) fn new(services: Vec<Service>, fresh: Fresh) -> Self {
        Self {
            services: ordered(services),
            fresh,
        }
    }

    /// The services the session put, taken.
    fn take_fresh(&mut self) {
        let taken = self
            .fresh
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(services) = taken {
            self.services = ordered(services);
        }
    }
}

/// imux's own first, as `imux --help` lists them; then the other
/// extensions, then the plugins'.
fn ordered(mut services: Vec<Service>) -> Vec<Service> {
    services.sort_by_key(|service| service.kind);
    services
}

impl i3tui_tiles::ChooserSource for Services {
    fn title(&self) -> String {
        "Services (Enter: start or stop here)".to_owned()
    }

    fn key(&self) -> String {
        "services".to_owned()
    }

    fn stale(&self) -> bool {
        self.fresh.lock().is_ok_and(|fresh| fresh.is_some())
    }

    fn rows(&mut self, text: &str) -> Vec<i3tui_tiles::Choice> {
        self.take_fresh();
        i3tui_tiles::fuzzy::filter(
            text.trim(),
            self.services.iter().collect(),
            |service: &&Service| service.name.as_str(),
        )
        .into_iter()
        .map(|(service, _)| i3tui_tiles::Choice {
            id: service.name.clone(),
            label: service.name.clone(),
            note: service.bar(),
            ticked: false,
            tone: service.tone(),
            chip: service.state().to_owned(),
        })
        .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> i3tui_tiles::Outcome {
        ids.first().map_or(i3tui_tiles::Outcome::Handled, |name| {
            i3tui_tiles::Outcome::Host(format!("{} {TOGGLE} {name}", crate::server::SERVICES))
        })
    }

    fn preview(&mut self, id: &str) -> Vec<String> {
        let Some(service) = self.services.iter().find(|service| service.name == id) else {
            return Vec::new();
        };
        let mut lines = vec![
            format!("▶ {} · {}", service.name, service.state()),
            service.description.clone(),
            String::new(),
        ];
        if let Some(program) = &service.program {
            lines.extend([
                format!("script    {}", program.script),
                format!("command   {}", program.command.join(" ")),
                format!("pid       {}", program.pid),
                format!(
                    "lines     {} read · {} written",
                    program.lines_in, program.lines_out
                ),
                format!(
                    "dropped   {} (written while it did not read its stdin)",
                    program.dropped
                ),
                String::new(),
                "Enter stops it (and what it started); :reload ends it too".to_owned(),
            ]);
            return lines;
        }
        if service.kind == Kind::Plugin {
            lines.push("process   imux's own: a Rune plugin's, no process of its own".to_owned());
        } else {
            lines.extend(stats_lines(service));
        }
        lines.extend(meter_lines(service.meter.as_ref()));
        if service.kind == Kind::Plugin {
            lines.extend([
                String::new(),
                format!("role      {}", service.role),
                format!("methods   {}", service.command.join(", ")),
                "sessions  every one its script runs in".to_owned(),
            ]);
            return lines;
        }
        lines.extend([
            String::new(),
            format!("role      {}", service.role),
            format!("command   {}", service.command.join(" ")),
            if service.kind == Kind::Own {
                format!("sessions  imux {} enable | disable", service.name)
            } else {
                format!("sessions  imux ext enable | disable {}", service.name)
            },
            format!("log       {}", service.log.display()),
        ]);
        lines.extend(log_tail(&service.log));
        lines
    }
}

/// What the preview says of its process: its stats while it runs.
fn stats_lines(service: &Service) -> Vec<String> {
    let Some(stats) = service.stats else {
        let mut lines = vec![format!("process   none ({})", service.state())];
        if let Some(waiting) = service.waiting.as_ref().filter(|_| service.started) {
            lines.extend(
                waiting_words(waiting)
                    .into_iter()
                    .map(|said| format!("          {said}")),
            );
        }
        return lines;
    };
    let mut lines = vec![
        format!("pid       {}", stats.pid),
        format!("uptime    {}", short(stats.up)),
        format!(
            "restarts  {}",
            if stats.ends == 0 {
                "none".to_owned()
            } else {
                format!("{} in a row before this start", stats.ends)
            }
        ),
    ];
    if let Some(process) = Process::read(stats.pid) {
        let cpu = process.cpu.as_secs_f64();
        let share = 100.0 * cpu / stats.up.as_secs_f64().max(1.0);
        lines.push(format!("cpu       {cpu:.1}s ({share:.1}% on average)"));
        lines.push(format!("memory    {}", bytes(process.rss)));
        lines.push(format!("threads   {}", process.threads));
    }
    if let Ok(meta) = std::fs::metadata(&service.log) {
        lines.push(format!("log size  {}", bytes(meta.len())));
    }
    lines
}

/// What the preview says of what the kernel measured: traffic, activity,
/// calls and how fast it answers them.
fn meter_lines(meter: Option<&imux_kernel::Meter>) -> Vec<String> {
    let Some(meter) = meter else {
        return vec![String::new(), "kernel    not joined".to_owned()];
    };
    let ms = |us: u64| {
        #[allow(clippy::cast_precision_loss)]
        let ms = us as f64 / 1000.0;
        format!("{ms:.1}ms")
    };
    let mut lines = vec![
        String::new(),
        format!(
            "received  {} msgs · {}",
            meter.received,
            bytes(meter.bytes_received)
        ),
        format!(
            "sent      {} msgs · {}",
            meter.sent,
            bytes(meter.bytes_sent)
        ),
        format!(
            "activity  {}/min · {}",
            meter.per_minute,
            meter.idle_ms.map_or_else(
                || "never sent".to_owned(),
                |idle| format!("last sent {} ago", short(Duration::from_millis(idle)))
            )
        ),
        format!(
            "events    {} heard · {} published · {} calls made",
            meter.events, meter.published, meter.calls_made
        ),
        format!(
            "served    {} calls · {} errors · {} timeouts",
            meter.calls_served, meter.call_errors, meter.call_timeouts
        ),
    ];
    if meter.dropped > 0 {
        lines.push(format!(
            "dropped   {} (answers to answers too deep: a loop?)",
            meter.dropped
        ));
    }
    if meter.calls_served > 0 {
        lines.push(format!(
            "latency   avg {} · max {} · last {}",
            ms(meter.latency_avg_us),
            ms(meter.latency_max_us),
            ms(meter.latency_last_us)
        ));
    }
    lines
}

/// A process as the system tells it: CPU time used, memory held,
/// threads. Read from `/proc`, where there is one.
struct Process {
    cpu: Duration,
    rss: u64,
    threads: u64,
}

impl Process {
    #[cfg(target_os = "linux")]
    fn read(pid: u32) -> Option<Self> {
        // /proc counts CPU time in USER_HZ, 100 a second on every Linux.
        const USER_HZ: u64 = 100;
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // After the command's name, in parentheses, which may hold spaces:
        // the state (field 3) first, utime and stime fields 14 and 15.
        let fields: Vec<&str> = stat.rsplit_once(") ")?.1.split(' ').collect();
        let field = |n: usize| fields.get(n - 3)?.parse::<u64>().ok();
        let ticks = field(14)? + field(15)?;
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let line = |name: &str| {
            status
                .lines()
                .find_map(|line| line.strip_prefix(name))?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        };
        Some(Self {
            cpu: Duration::from_millis(ticks * 1000 / USER_HZ),
            rss: line("VmRSS:")? * 1024,
            threads: line("Threads:")?,
        })
    }

    #[cfg(not(target_os = "linux"))]
    const fn read(_pid: u32) -> Option<Self> {
        None
    }
}

/// `d` short: `42s`, `3m`, `2h05m`, `3d4h`.
fn short(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d{}h", s / 86_400, s % 86_400 / 3600),
    }
}

/// `n` bytes, short: `512 B`, `4.0 KiB`, `12.3 MiB`.
fn bytes(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let mut size = n as f64;
    for unit in ["B", "KiB", "MiB", "GiB"] {
        if size < 1024.0 || unit == "GiB" {
            return if unit == "B" {
                format!("{n} B")
            } else {
                format!("{size:.1} {unit}")
            };
        }
        size /= 1024.0;
    }
    format!("{n} B")
}

/// The last [`LOG_LINES`] lines of the log at `path`, or a word that
/// there are none.
fn log_tail(path: &Path) -> Vec<String> {
    use std::io::{Seek as _, SeekFrom};
    // Its end only (a log only grows; this is read at every draw), and
    // lossily: a byte not UTF-8 costs itself, not the rest.
    let Ok(mut file) = std::fs::File::open(path) else {
        return vec!["  (nothing written yet)".to_owned()];
    };
    let size = file.metadata().map_or(0, |meta| meta.len());
    // One byte more before its end: whether the read starts a line.
    let from = size.saturating_sub(LOG_BYTES + 1);
    if file.seek(SeekFrom::Start(from)).is_err() {
        return vec!["  (its log could not be read)".to_owned()];
    }
    let mut bytes = Vec::new();
    let most = usize::try_from(LOG_BYTES + 1).unwrap_or(usize::MAX);
    let read = imux_kernel::read::each_chunk(&mut file, 8192, |chunk| {
        bytes.extend_from_slice(chunk);
        bytes.len() < most
    });
    if read.is_err() {
        return vec!["  (its log could not be read)".to_owned()];
    }
    // Read from the start, or from right after a line's end: whole
    // lines. Else the first is cut: not shown when there are more, its
    // end shown when it is the only one (one line longer than the read).
    let cut = from > 0 && bytes.first() != Some(&b'\n');
    let whole = if from > 0 {
        bytes.get(1..).unwrap_or_default()
    } else {
        &bytes[..]
    };
    let text = String::from_utf8_lossy(whole);
    let mut lines: Vec<&str> = text.lines().collect();
    if cut && lines.len() > 1 {
        lines.remove(0);
    }
    lines[lines.len().saturating_sub(LOG_LINES)..]
        .iter()
        .map(|line| format!("  {line}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use i3tui_tiles::ChooserSource;

    fn service(name: &str, own: bool, started: bool, running: bool) -> Service {
        let kind = if own { Kind::Own } else { Kind::Extension };
        Service {
            name: name.to_owned(),
            description: format!("{name} does things"),
            role: "operator".to_owned(),
            command: vec!["imux".to_owned(), name.to_owned()],
            kind,
            enabled: false,
            started,
            stats: running.then_some(Stats {
                pid: std::process::id(),
                up: Duration::from_secs(125),
                ends: 0,
            }),
            waiting: (!running).then_some(Waiting {
                ends: 0,
                next: Duration::ZERO,
                last: None,
            }),
            failing: false,
            log: PathBuf::from("/nonexistent/log"),
            program: None,
            meter: running.then(|| imux_kernel::Meter {
                received: 4,
                sent: 6,
                bytes_received: 2048,
                calls_served: 2,
                latency_avg_us: 1500,
                latency_max_us: 2000,
                latency_last_us: 1000,
                per_minute: 10,
                idle_ms: Some(3000),
                ..imux_kernel::Meter::default()
            }),
        }
    }

    #[test]
    fn a_row_a_service_chip_title_and_bar_imux_s_own_first() {
        let mut list = Services::new(
            vec![
                service("watcher", false, false, false),
                service("mesh", true, true, true),
                service("store", true, true, false),
            ],
            Fresh::default(),
        );
        let rows = list.rows("");
        let names: Vec<&str> = rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(names, ["mesh", "store", "watcher"]);
        let chips: Vec<&str> = rows.iter().map(|row| row.chip.as_str()).collect();
        assert_eq!(chips, ["running", "starting", "stopped"]);
        assert_eq!(
            rows.iter().map(|row| row.tone).collect::<Vec<_>>(),
            [
                i3tui_tiles::Tone::Ok,
                i3tui_tiles::Tone::Warning,
                i3tui_tiles::Tone::Danger
            ]
        );
        assert_eq!(rows[0].note, "operator · disabled · up 2m · 10/min");
        assert_eq!(rows[2].note, "operator · disabled");
    }

    #[test]
    fn one_ending_again_and_again_is_failing_red_with_its_ends_and_next_start() {
        let mut broken = service("broken", false, true, false);
        broken.failing = true;
        broken.waiting = Some(Waiting {
            ends: 3,
            next: Duration::from_secs(4),
            last: Some("exit status: 1".to_owned()),
        });
        let mut list = Services::new(vec![broken], Fresh::default());
        let rows = list.rows("");
        assert_eq!(rows[0].chip, "failing");
        assert_eq!(rows[0].tone, i3tui_tiles::Tone::Danger);
        assert_eq!(
            rows[0].note,
            "operator · disabled · ended 3× in a row · next start in 4s · last exit status: 1"
        );
        let preview = list.preview("broken");
        assert!(
            preview.iter().any(|line| line.contains("next start in 4s")),
            "{preview:?}"
        );
        assert_eq!(state(false, false, true), "stopped");
        assert_eq!(state(true, false, true), "failing");
        assert_eq!(state(true, true, true), "failing", "up, but not steadily");
    }

    #[test]
    fn a_pick_toggles_it_here_and_the_preview_has_its_stats() {
        let mut list = Services::new(vec![service("mesh", true, true, true)], Fresh::default());
        assert!(matches!(
            list.pick(vec!["mesh".to_owned()]),
            i3tui_tiles::Outcome::Host(line) if line == "services toggle mesh"
        ));
        let preview = list.preview("mesh");
        let has = |start: &str| preview.iter().any(|line| line.starts_with(start));
        assert!(
            has("pid") && has("uptime    2m") && has("restarts  none"),
            "{preview:?}"
        );
        #[cfg(target_os = "linux")]
        assert!(has("memory") && has("threads") && has("cpu"), "{preview:?}");
        assert!(preview.iter().any(|line| line.contains("imux mesh enable")));
        assert!(has("received  4 msgs · 2.0 KiB"), "{preview:?}");
        assert!(has("activity  10/min · last sent 3s ago"), "{preview:?}");
        assert!(
            has("latency   avg 1.5ms · max 2.0ms · last 1.0ms"),
            "{preview:?}"
        );
    }

    #[test]
    fn an_extension_up_but_never_joined_is_starting() {
        let mut unjoined = service("quiet", false, true, true);
        unjoined.meter = None;
        let mut list = Services::new(vec![unjoined], Fresh::default());
        assert_eq!(list.rows("")[0].chip, "starting");
    }

    #[test]
    fn a_log_tail_shows_whole_lines_and_one_too_long_its_end() {
        let log = std::env::temp_dir().join(format!("imux-tail-{}.log", std::process::id()));
        let read = usize::try_from(LOG_BYTES).unwrap_or(usize::MAX);
        // One line longer than what is read: its end shown.
        let mut oversized = vec![b'a'; read * 2];
        oversized.extend_from_slice(b"end\n");
        let _ = std::fs::write(&log, &oversized);
        let tail = log_tail(&log);
        // Lines that start right where the read begins: all of them.
        let mut exact = vec![b'b'; 100];
        exact.push(b'\n');
        let line = format!("{}\n", "c".repeat(read / 2 - 1));
        exact.extend_from_slice(line.as_bytes());
        exact.extend_from_slice(line.as_bytes());
        let _ = std::fs::write(&log, &exact);
        let whole = log_tail(&log);
        // A line cut and lines after it: the cut one not shown.
        let mut cut = vec![b'd'; read];
        cut.extend_from_slice(b"\nlast\n");
        let _ = std::fs::write(&log, &cut);
        let after = log_tail(&log);
        let _ = std::fs::remove_file(&log);
        assert_eq!(
            tail.len(),
            1,
            "{:?}",
            tail.iter().map(String::len).collect::<Vec<_>>()
        );
        assert!(tail[0].ends_with("aend"));
        assert_eq!(whole.len(), 2);
        assert!(whole.iter().all(|line| line.trim_start().starts_with('c')));
        assert_eq!(after, ["  last"]);
    }

    #[test]
    fn short_and_bytes() {
        assert_eq!(short(Duration::from_secs(42)), "42s");
        assert_eq!(short(Duration::from_mins(125)), "2h05m");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(12 * 1024 * 1024 + 300_000), "12.3 MiB");
    }
}
