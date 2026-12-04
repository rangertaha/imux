//! The gallery's parts: every widget of ctm-widgets as a pane, on fixed
//! sample data (so a snapshot of each stays the same), and the order of
//! its tabs.

use std::time::{Duration, Instant};

use ctm::widget::{Axis, Stack, Widget, WidgetPane};
use ctm::{Component, Keymaps, PaneView, Theme};
use ctm_widgets::auth::{Login, LoginWidget, Logout, LogoutWidget, Passphrase};
use ctm_widgets::chart::{Plot, PlotWidget, Series};
use ctm_widgets::choice::{Choices, ChoicesWidget, Look, Pick};
use ctm_widgets::datepick::{DatePicker, DatePickerWidget, RangePicker, RangePickerWidget};
use ctm_widgets::dialog::{Dialog, DialogView};
use ctm_widgets::fields::{FieldList, Layout};
use ctm_widgets::form::{Field, Form, FormWidget};
use ctm_widgets::gauge::{Gauge, GaugeView};
use ctm_widgets::inspector::{Inspector, InspectorWidget};
use ctm_widgets::list::{List, ListModel};
use ctm_widgets::logview::{Level, Log, LogWidget};
use ctm_widgets::miller::{MillerWidget, NoPreview};
use ctm_widgets::progress::{Bars, Progress};
use ctm_widgets::sparks::{Sparks, SparksView};
use ctm_widgets::spinner::{Spinner, SpinnerView, Style};
use ctm_widgets::tasks::{Tasks, TasksWidget};
use ctm_widgets::textarea::{TextArea, TextAreaWidget};
use ctm_widgets::textview::{Document, ReaderWidget};
use ctm_widgets::timeline::{Entry, Source, Timeline, TimelineView};
use ctm_widgets::timer::{Clock, Timer};
use ctm_widgets::toast::{Level as ToastLevel, Toasts, ToastsView};
use ctm_widgets::tree::{Node, TreeSource, TreeWidget};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget as _;

/// The gallery's tabs, in order: each its name (a component) and what it
/// shows.
pub(crate) const TABS: [(&str, &str); 25] = [
    ("list", "a list: rows under headings, sorted"),
    ("fields", "a record's fields, in four layouts"),
    ("choices", "checkboxes, a radio group, a toggle"),
    ("textarea", "text edited with vim's keys"),
    ("date", "a day picked on a month"),
    ("range", "a range of days on two months"),
    ("form", "labelled fields, checked on submit"),
    ("tree", "nodes opened and closed"),
    ("log", "a log by level, filtered"),
    ("reader", "Markdown read and searched"),
    ("inspector", "a JSON value as a tree"),
    ("chart", "series as lines or bars"),
    ("browser", "a tree in Miller columns"),
    ("tasks", "work in the background"),
    ("progress", "progress bars"),
    ("clock", "a countdown in seven segments"),
    ("gauge", "readings against their range"),
    ("spinner", "work of no known length"),
    ("toasts", "notices in a corner"),
    ("dialog", "a confirm, over what is behind"),
    ("timeline", "entries on a time axis"),
    ("sparks", "sparklines, a series a line"),
    (
        "login",
        "a username and a hidden password (ada, open sesame); Enter logs in",
    ),
    ("lockout", "locked out after wrong tries, counting down"),
    ("logout", "a logout confirm, counting down"),
];

/// 2026-12-01, noon, UTC: the gallery's fixed now.
const NOON: i64 = 1_796_126_400;

/// A sample tree: folders of a project.
struct Project;

impl TreeSource for Project {
    fn children(&self, path: &[String]) -> Vec<Node> {
        match path.len() {
            0 => vec![
                Node::new("crates", "crates", true),
                Node::new("docs", "docs", true),
                Node::new("README.md", "README.md", false),
            ],
            1 if path[0] == "crates" => vec![
                Node::new("ctm", "ctm", true),
                Node::new("ctm-widgets", "ctm-widgets", true),
            ],
            1 => vec![Node::new("spec.md", "spec.md", false)],
            _ => vec![
                Node::new("lib.rs", "lib.rs", false),
                Node::new("Cargo.toml", "Cargo.toml", false),
            ],
        }
    }
}

/// The views that draw over a buffer alone, as gallery parts.
enum Show {
    Gauge,
    Spinner(Instant),
    Toasts(Toasts),
    Dialog(Dialog),
    Timeline(Timeline),
    Sparks(Sparks),
}

impl<A: ctm::App> Widget<A> for Show {
    fn render(&mut self, area: Rect, buf: &mut Buffer, _view: &PaneView<'_>) {
        let theme = Theme::default();
        match self {
            Self::Gauge => {
                let readings = [
                    Gauge::new("disk", 0.0, 100.0)
                        .unit("%")
                        .warn_at(80.0)
                        .danger_at(95.0)
                        .at(42.0),
                    Gauge::new("memory", 0.0, 100.0)
                        .unit("%")
                        .warn_at(80.0)
                        .danger_at(95.0)
                        .at(86.0),
                    Gauge::new("battery", 0.0, 100.0)
                        .unit("%")
                        .warn_at(20.0)
                        .danger_at(8.0)
                        .falling()
                        .at(6.0),
                ];
                for (y, gauge) in (area.y..area.bottom()).step_by(2).zip(&readings) {
                    GaugeView::new(gauge, &theme)
                        .render(Rect::new(area.x, y, area.width.min(50), 1), buf);
                }
            }
            Self::Spinner(start) => {
                let styles = [
                    (Style::Dots, "reading the feed"),
                    (Style::Circle, "indexing"),
                    (Style::Line, "exporting"),
                ];
                for (y, (style, label)) in (area.y..area.bottom()).zip(styles) {
                    let spinner = Spinner::new(style, *start);
                    SpinnerView::new(&spinner, &theme, *start)
                        .label(label)
                        .render(Rect::new(area.x, y, area.width, 1), buf);
                }
            }
            Self::Toasts(toasts) => ToastsView::new(toasts, &theme).render(area, buf),
            Self::Dialog(dialog) => DialogView::new(dialog, &theme).render(area, buf),
            Self::Timeline(timeline) => TimelineView::new(timeline, &theme).render(area, buf),
            Self::Sparks(sparks) => SparksView::new(sparks, &theme).render(area, buf),
        }
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps::default()
    }
}

fn people() -> ListModel {
    let mut model = ListModel::new(
        ["name", "nationality", "born", "title"]
            .map(str::to_owned)
            .to_vec(),
    );
    let rows = [
        (
            "ada",
            ["Ada Okafor", "Nigeria", "1952", "Minister of Energy"],
        ),
        ("bo", ["Bo Lindqvist", "Sweden", "1968", "Port director"]),
        ("chen", ["Chen Wei", "China", "1975", "Shipping analyst"]),
    ];
    model.set_rows(
        rows.iter()
            .map(|(key, cells)| ((*key).to_owned(), cells.map(str::to_owned).to_vec()))
            .collect(),
    );
    model
}

fn log() -> Log {
    let mut log = Log::new(1_000);
    for (level, text) in [
        (Level::Info, "order placed"),
        (Level::Debug, "cache hit"),
        (Level::Warn, "slow query: 2.4 s"),
        (Level::Error, "payment refused by the gateway"),
        (Level::Info, "invoice sent"),
    ] {
        log.push(level, text);
    }
    log
}

fn plot() -> Plot {
    let points = |scale: f64| {
        (0..24)
            .map(|hour| {
                (
                    f64::from(hour),
                    (f64::from(hour) / 3.0).sin().mul_add(scale, scale * 2.0),
                )
            })
            .collect()
    };
    Plot::new(vec![
        Series::new("stories", points(5.0)),
        Series::new("items", points(12.0)),
    ])
}

fn timeline() -> Timeline {
    let mut timeline = Timeline::new();
    timeline.set_sources(vec![Source {
        name: "stories".to_owned(),
        columns: vec!["title".to_owned()],
        entries: vec![
            Entry::at(
                "s1",
                NOON - 3_600 * 5,
                vec!["Minister backs port deal".to_owned()],
            ),
            Entry::at(
                "s2",
                NOON - 3_600 * 30,
                vec!["Santos strike talks resume".to_owned()],
            ),
            Entry::at("s3", NOON - 3_600 * 60, vec!["Dockers walk out".to_owned()]),
        ],
    }]);
    timeline.go_to(NOON);
    timeline
}

/// The gallery's part `name`, as a pane: the input and listing parts
/// here, the others in [`views`].
pub(crate) fn part(name: &str) -> Option<Box<dyn Component>> {
    let theme = Theme::default();
    let today = NOON.div_euclid(ctm::time::DAY);
    let pane = |title: &str, widget: Box<dyn Widget>| -> Box<dyn Component> {
        Box::new(WidgetPane::new(title, widget))
    };
    Some(match name {
        "list" => pane(name, Box::new(List::new(people(), theme))),
        "fields" => pane(
            name,
            Box::new(FieldList::new(
                [
                    ("name", "Ada Okafor"),
                    ("title", "Minister of Energy"),
                    ("nationality", "Nigeria"),
                    ("born", "1952-03-01"),
                ]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .to_vec(),
                Layout::Grid,
                theme,
            )),
        ),
        "choices" => {
            let mut sources = Choices::new(["Reuters", "AP", "Bloomberg"], Pick::Many);
            sources.set_chosen(&["Reuters"]);
            let mut level = Choices::new(["error", "warn", "info"], Pick::One);
            level.set_chosen(&["warn"]);
            pane(
                name,
                Box::new(
                    Stack::new(Axis::Down)
                        .part(ChoicesWidget::new(sources, Look::Check, theme))
                        .part(ChoicesWidget::new(level, Look::Radio, theme))
                        .part(ChoicesWidget::new(
                            Choices::single("Live updates", true),
                            Look::Toggle,
                            theme,
                        )),
                ),
            )
        }
        "textarea" => pane(
            name,
            Box::new(TextAreaWidget::new(
                TextArea::new("Port strike, Santos\n\nThe union called it on November 20."),
                theme,
            )),
        ),
        "date" => pane(
            name,
            Box::new(DatePickerWidget::new(DatePicker::new(today), theme)),
        ),
        "range" => {
            let mut range = RangePicker::new(today);
            range.preset(7);
            pane(name, Box::new(RangePickerWidget::new(range, theme)))
        }
        "form" => pane(
            name,
            Box::new(FormWidget::new(
                Form::new(vec![
                    Field::text("name", "Name").required(),
                    Field::number("age", "Age", 0.0, 150.0),
                    Field::toggle("follow", "Follow", true),
                    Field::select("level", "Alerts", ["all", "important", "none"]),
                ]),
                theme,
            )),
        ),
        _ => return views(name),
    })
}

/// The gallery's views and the rest: part `name`, as a pane.
fn views(name: &str) -> Option<Box<dyn Component>> {
    let theme = Theme::default();
    let start = Instant::now();
    let pane = |title: &str, widget: Box<dyn Widget>| -> Box<dyn Component> {
        Box::new(WidgetPane::new(title, widget))
    };
    Some(match name {
        "tree" => pane(name, Box::new(TreeWidget::new(Project, theme))),
        "log" => pane(name, Box::new(LogWidget::new(log(), theme))),
        "reader" => pane(
            name,
            Box::new(ReaderWidget::new(
                Document::markdown(
                    "# The gallery\n\nEvery widget of *ctm-widgets*, a tab each.\n\n- `Tab` the next part\n- `/` searches\n",
                ),
                theme,
            )),
        ),
        "inspector" => {
            let mut inspector = Inspector::new(serde_json::json!({
                "title": "Minister backs port deal", "sources": 6, "topics": ["energy", "shipping"],
            }));
            inspector.open_all();
            pane(name, Box::new(InspectorWidget::new(inspector, theme)))
        }
        "chart" => pane(name, Box::new(PlotWidget::new(plot(), theme))),
        "browser" => pane(name, Box::new(MillerWidget::new(Project, NoPreview, theme))),
        "tasks" => {
            let tasks = Tasks::default();
            tasks
                .start("Indexing stories", Some(400), start)
                .set(100, start);
            let failed = tasks.start("Reading the feed", None, start);
            failed.fail("the service went away");
            pane(name, Box::new(TasksWidget::new(tasks, theme)))
        }
        "progress" => {
            let mut export = Progress::new("Exporting", Some(40), start);
            export.set(10, start);
            let mut index = Progress::new("Indexing", Some(600), start);
            index.set(450, start);
            pane(name, Box::new(Bars::new(vec![export, index], theme)))
        }
        "clock" => {
            let mut timer = Timer::countdown(Duration::from_secs(90), start);
            timer.pause(start);
            pane(name, Box::new(Clock::new(timer, theme)))
        }
        "gauge" => pane(name, Box::new(Show::Gauge)),
        "spinner" => pane(name, Box::new(Show::Spinner(start))),
        "toasts" => {
            let mut toasts = Toasts::default();
            toasts.push(ToastLevel::Ok, "saved", start);
            toasts.push(ToastLevel::Warning, "the server is slow to answer", start);
            pane(name, Box::new(Show::Toasts(toasts)))
        }
        "dialog" => pane(
            name,
            Box::new(Show::Dialog(
                Dialog::confirm("Delete", "Delete Ada Okafor? It cannot be undone.").dangerous(),
            )),
        ),
        "timeline" => pane(name, Box::new(Show::Timeline(timeline()))),
        "sparks" => pane(
            name,
            Box::new(Show::Sparks(Sparks::new(vec![
                ("energy".to_owned(), vec![1.0, 3.0, 2.0, 5.0, 8.0, 6.0]),
                ("shipping".to_owned(), vec![4.0, 2.0, 2.0, 1.0, 3.0, 2.0]),
            ]))),
        ),
        "login" | "lockout" => {
            // The passphrase kept as a hash, as an application would.
            let kept = Passphrase::new("open sesame").ok()?;
            let check = move |user: &str, secret: &str| user == "ada" && kept.verify(secret);
            let mut login = Login::new("Login");
            if name == "lockout" {
                login = login.with_user("ada");
                for _ in 0..3 {
                    login.type_str("guess");
                    let _ = login.submit(start, |_, _| false);
                }
            }
            pane(name, Box::new(LoginWidget::new(login, check, theme)))
        }
        "logout" => pane(
            name,
            Box::new(LogoutWidget::new(
                Logout::new("ada")
                    .with_message("Your panes keep running; log in again to see them.")
                    .after(Duration::from_secs(60), start),
                theme,
            )),
        ),
        _ => return None,
    })
}
