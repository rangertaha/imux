//! Display widgets in panes: a tree of the files here, a live log, the
//! README read as Markdown, and a JSON inspector.
//!
//! The tree: `j` / `k`, `l` opens, `h` closes, `zM`, `r`. The log: `e` `w`
//! `i` `d` `t` levels, `/` a filter, `f` follows, `G`. The reader: `j` /
//! `k`, Ctrl+d / Ctrl+u, `/`, `n` / `N`. The inspector: `l` / `h`, `zR` /
//! `zM`, `y` copies a value, `Y` its path. `$mod+h j k l` between panes;
//! `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ctm::widget::{Widget as _, WidgetPane};
use ctm::{Act, Component, Keymaps, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::inspector::{Inspector, InspectorWidget};
use ctm_widgets::logview::{Level, Log, LogWidget, MILLION};
use ctm_widgets::textview::{Document, ReaderWidget};
use ctm_widgets::tree::{Node, TreeSource, TreeWidget};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use support::{Demo, Registry};

/// The files under a folder, folders first, by name.
struct Files {
    root: PathBuf,
}

impl TreeSource for Files {
    fn children(&self, path: &[String]) -> Vec<Node> {
        let folder = path
            .iter()
            .fold(self.root.clone(), |at, part| at.join(part));
        let Ok(read) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut nodes: Vec<Node> = read
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let folder = entry.file_type().ok()?.is_dir();
                (!name.starts_with('.') && name != "target").then(|| {
                    let label = if folder {
                        format!("{name}/")
                    } else {
                        name.clone()
                    };
                    Node::new(&name, &label, folder)
                })
            })
            .collect();
        nodes.sort_by(|a, b| b.branch.cmp(&a.branch).then(a.key.cmp(&b.key)));
        nodes
    }
}

/// What a service says, by level, for the log to show.
const SAYS: [(Level, &str); 8] = [
    (Level::Info, "order placed"),
    (Level::Debug, "cache hit"),
    (Level::Info, "user signed in"),
    (Level::Warn, "slow query: 2.4 s"),
    (Level::Info, "invoice sent"),
    (Level::Error, "payment refused by the gateway"),
    (Level::Trace, "token refreshed"),
    (Level::Debug, "query planned"),
];

/// The log, fed a line every few tenths of a second.
struct Live {
    log: LogWidget,
    next: Instant,
    said: usize,
}

impl Component for Live {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("log")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        while self.next <= Instant::now() {
            let (level, text) = SAYS[self.said % SAYS.len()];
            self.said += 1;
            self.log
                .log_mut()
                .push(level, &format!("#{} {text}", self.said));
            self.next += Duration::from_millis(250 + (self.said as u64 * 97) % 600);
        }
        self.log.render(area, buf, pane);
    }

    fn keymaps(&self) -> Keymaps {
        self.log.keymaps()
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        self.log.act(act, pane)
    }

    fn status(&self) -> Option<String> {
        self.log.status()
    }

    fn animating(&self) -> bool {
        true
    }
}

fn readme() -> Document {
    let text = include_str!("../README.md");
    Document::markdown(text)
}

fn story() -> Inspector {
    Inspector::new(serde_json::json!({
        "id": "story:s1",
        "title": "Minister backs port deal",
        "state": "open",
        "sources": 6,
        "topics": ["energy", "shipping"],
        "entities": [
            {"id": "entity:ada", "name": "Ada Okafor", "type": "person"},
            {"id": "entity:santos", "name": "Santos", "type": "place"},
        ],
        "first_published": "2026-11-28T08:00:00Z",
    }))
}

fn main() {
    let registry = Registry::new(vec![
        ("files", "Files", |_| {
            let root = std::env::current_dir().unwrap_or_default();
            Box::new(WidgetPane::new(
                "files",
                TreeWidget::new(Files { root }, Theme::default()),
            ))
        }),
        ("log", "Log", |_| {
            Box::new(Live {
                log: LogWidget::new(Log::new(MILLION), Theme::default()),
                next: Instant::now(),
                said: 0,
            })
        }),
        ("readme", "README", |_| {
            Box::new(WidgetPane::new(
                "README",
                ReaderWidget::new(readme(), Theme::default()),
            ))
        }),
        ("story", "Story", |_| {
            Box::new(WidgetPane::new(
                "story",
                InspectorWidget::new(story(), Theme::default()),
            ))
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "display: files · log · README · story · Alt+h j k l panes · :q quits",
    );
    demo.command("open files");
    demo.command("open readme");
    demo.command("split v");
    demo.command("open log");
    demo.command("focus left");
    demo.command("split v");
    demo.command("open story");
    demo.command("focus up");
    demo.run();
}
