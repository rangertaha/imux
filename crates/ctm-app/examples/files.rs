//! A file browser and a task panel: the files here in Miller columns
//! (the folder above, this one, a preview: text highlighted, JSON laid
//! out, zip and tar members, images drawn), and tasks running in the
//! background, one of them failing.
//!
//! The browser: `j` / `k`, `l` into a folder (or opens a file), `h` up,
//! `gg` / `G`, `r`. The tasks: `j` / `k`, `x` cancels, `c` clears the
//! finished; the bar counts those running. `$mod+h j k l` between panes;
//! `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use std::time::{Duration, Instant};

use ctm::Theme;
use ctm::widget::WidgetPane;
use ctm_widgets::image::Pictures;
use ctm_widgets::miller::MillerWidget;
use ctm_widgets::preview::{FilePreviewer, Files};
use ctm_widgets::tasks::{Tasks, TasksWidget};
use support::{Demo, Registry};

/// Three jobs at their own pace; the third fails half way, unless
/// cancelled first.
fn start_jobs(tasks: &Tasks) {
    let jobs = [
        ("Indexing stories", 400_u64, 18_u64),
        ("Exporting entities", 120, 60),
        ("Reading the feed", 200, 30),
    ];
    for (n, (label, total, pace)) in jobs.into_iter().enumerate() {
        let handle = tasks.start(label, Some(total), Instant::now());
        std::thread::spawn(move || {
            for done in 1..=total {
                if handle.cancelled() {
                    handle.stopped();
                    return;
                }
                if n == 2 && done == total / 2 {
                    handle.fail("the service went away");
                    return;
                }
                handle.set(done, Instant::now());
                std::thread::sleep(Duration::from_millis(pace));
            }
            handle.done();
        });
    }
}

fn main() {
    let tasks = Tasks::default();
    start_jobs(&tasks);
    let panel = tasks.clone();
    let registry = Registry::new(vec![("files", "Files", |_| {
        let root = std::env::current_dir().unwrap_or_default();
        let previews = FilePreviewer::new(root.clone()).with_pictures(Pictures::from_env());
        Box::new(WidgetPane::new(
            "files",
            MillerWidget::new(Files::new(root), previews, Theme::default()),
        ))
    })])
    .with("tasks", "Tasks", move |_| {
        Box::new(WidgetPane::new(
            "tasks",
            TasksWidget::new(panel.clone(), Theme::default()),
        ))
    });
    let mut demo = Demo::new(
        registry,
        "",
        "files: hjkl · gg G · r · tasks: x cancels · c clears · Alt+h j k l panes · :q",
    );
    demo.command("open files");
    demo.command("split v");
    demo.command("open tasks");
    demo.command("resize shrink height 30");
    demo.command("focus up");
    demo.run();
}
