//! A news reader, a small app on ctm-app: feeds, the articles of the one
//! chosen, the chosen article's fields, and a timeline of the feed's
//! articles. Its session is kept.
//!
//! `j` / `k` choose a feed or an article (the panes beside follow); in
//! the article, `zv` its layout; in the timeline, `Tab` card to card,
//! `+` / `-` zoom. `$mod+h j k l` between panes. `:q` quits.
#![allow(
    clippy::disallowed_methods,
    reason = "tests and examples write as they like"
)]

#[path = "../support/mod.rs"]
mod support;

use std::borrow::Cow;
use std::cell::RefCell;

use ctm::{Act, Bind, Component, Keymaps, ModeMap, Outcome, PaneCtx, PaneView, Theme};
use ctm_widgets::fields::{FieldView, FieldsView, Item, Layout};
use ctm_widgets::list::{ListModel, ListView};
use ctm_widgets::timeline::{Entry, Source, Timeline, TimelineView};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::Widget;
use support::{Demo, Registry};

/// An article: its feed, title, author, when, and a summary.
struct Article {
    feed: usize,
    title: &'static str,
    author: &'static str,
    at: i64,
    summary: &'static str,
}

/// The feeds.
const FEEDS: [&str; 3] = ["Energy", "Shipping", "Markets"];

/// 2026-11-20, 00:00 UTC.
const START: i64 = 20_777 * 86_400;

/// The articles, by feed and time.
fn articles() -> Vec<Article> {
    let hours = |day: i64, hour: i64| START + day * 86_400 + hour * 3_600;
    vec![
        Article {
            feed: 0,
            title: "LNG supply pact signed",
            author: "A. Bello",
            at: hours(0, 9),
            summary: "Nigeria agrees a ten-year LNG supply deal.",
        },
        Article {
            feed: 0,
            title: "Grid tender reopened",
            author: "K. Osei",
            at: hours(1, 14),
            summary: "The tender for the northern grid opens again after a challenge.",
        },
        Article {
            feed: 0,
            title: "Oil at a three-week low",
            author: "M. Ruiz",
            at: hours(3, 8),
            summary: "Brent falls on weaker demand from Asia.",
        },
        Article {
            feed: 0,
            title: "Minister backs port deal",
            author: "A. Bello",
            at: hours(5, 11),
            summary: "The energy minister backs the Lagos port expansion.",
        },
        Article {
            feed: 1,
            title: "Maersk reroutes sailings",
            author: "J. Hart",
            at: hours(0, 7),
            summary: "Asia–Europe services go round the Cape.",
        },
        Article {
            feed: 1,
            title: "Santos strike talks resume",
            author: "L. Costa",
            at: hours(2, 16),
            summary: "Dockers and terminal owners meet again.",
        },
        Article {
            feed: 1,
            title: "Triple E fleet idles",
            author: "J. Hart",
            at: hours(4, 10),
            summary: "Ten ultra-large ships wait off the coast.",
        },
        Article {
            feed: 2,
            title: "China freight index rises",
            author: "W. Liu",
            at: hours(1, 9),
            summary: "The index rises for a third week.",
        },
        Article {
            feed: 2,
            title: "Rand steady",
            author: "P. Dube",
            at: hours(6, 15),
            summary: "The rand holds as gold firms.",
        },
    ]
}

/// What the panes share: the articles, and the feed and article chosen.
struct News {
    articles: Vec<Article>,
    feed: usize,
    article: usize,
    /// How many times the choice changed: what the panes redraw by.
    version: u64,
}

impl News {
    /// The chosen feed's articles, by their place.
    fn of_feed(&self) -> Vec<usize> {
        (0..self.articles.len())
            .filter(|at| self.articles[*at].feed == self.feed)
            .collect()
    }
}

thread_local! {
    static NEWS: RefCell<News> = RefCell::new(News {
        articles: articles(),
        feed: 0,
        article: 0,
        version: 0,
    });
}

/// `at` as a date and a time, in UTC.
fn when(at: i64) -> String {
    let (days, of_day) = (at.div_euclid(86_400), at.rem_euclid(86_400));
    let (year, month, day) = ctm::time::civil(days);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02}",
        of_day / 3600,
        (of_day % 3600) / 60
    )
}

fn list_keys(component: &str) -> Keymaps {
    Keymaps {
        component: component.to_owned(),
        modes: vec![ModeMap::new("normal", "NORMAL").binds([
            Bind::motion("j", "down", "the one below"),
            Bind::motion("k", "up", "the one above"),
        ])],
    }
}

/// The feeds: `j` / `k` choose one.
struct Feeds {
    list: ListModel,
}

impl Component for Feeds {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("feeds")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        ListView::new(&self.list, &Theme::default())
            .focused(pane.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> Keymaps {
        list_keys("feeds")
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        self.list.step(if act.action == "down" { 1 } else { -1 });
        let feed = self
            .list
            .selected()
            .and_then(|row| row.key.parse::<usize>().ok())
            .unwrap_or(0);
        NEWS.with(|news| {
            let mut news = news.borrow_mut();
            news.feed = feed;
            news.article = news.of_feed().first().copied().unwrap_or(0);
            news.version += 1;
        });
        Outcome::Handled
    }
}

/// The chosen feed's articles: `j` / `k` choose one.
struct Articles {
    list: ListModel,
    seen: u64,
}

impl Component for Articles {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("articles")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        NEWS.with(|news| {
            let news = news.borrow();
            if news.version != self.seen || self.list.selected().is_none() {
                self.seen = news.version;
                let rows = news
                    .of_feed()
                    .into_iter()
                    .map(|at| {
                        let article = &news.articles[at];
                        (
                            at.to_string(),
                            vec![article.title.to_owned(), when(article.at)],
                        )
                    })
                    .collect();
                self.list.set_rows(rows);
            }
        });
        ListView::new(&self.list, &Theme::default())
            .focused(pane.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> Keymaps {
        list_keys("articles")
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        self.list.step(if act.action == "down" { 1 } else { -1 });
        if let Some(at) = self
            .list
            .selected()
            .and_then(|row| row.key.parse::<usize>().ok())
        {
            NEWS.with(|news| {
                let mut news = news.borrow_mut();
                news.article = at;
                news.version += 1;
            });
        }
        Outcome::Handled
    }

    fn animating(&self) -> bool {
        true
    }
}

/// The chosen article's fields; `zv` the next layout.
struct Reader {
    layout: Layout,
}

impl Component for Reader {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("article")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, _pane: &PaneView<'_>) {
        NEWS.with(|news| {
            let news = news.borrow();
            let Some(article) = news.articles.get(news.article) else {
                return;
            };
            let at = when(article.at);
            let items = [
                Item {
                    name: "title",
                    value: article.title,
                },
                Item {
                    name: "feed",
                    value: FEEDS[article.feed],
                },
                Item {
                    name: "author",
                    value: article.author,
                },
                Item {
                    name: "published",
                    value: &at,
                },
                Item {
                    name: "summary",
                    value: article.summary,
                },
            ];
            let view = FieldView::lay(&items, usize::from(area.width), self.layout);
            FieldsView::new(&items, &view, &Theme::default()).render(area, buf);
        });
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "article".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([Bind::act(
                "zv",
                "layout",
                "the next layout",
            )])],
        }
    }

    fn act(&mut self, act: &Act, pane: &mut PaneCtx<'_>) -> Outcome {
        if act.action != "layout" {
            return Outcome::Ignored;
        }
        self.layout = self.layout.next();
        pane.say(format!("fields: {}", self.layout.name()));
        Outcome::Handled
    }

    fn animating(&self) -> bool {
        true
    }
}

/// The chosen feed's articles on a timeline.
struct Days {
    timeline: Timeline,
    seen: u64,
}

impl Component for Days {
    fn title(&self) -> Cow<'_, str> {
        Cow::Borrowed("timeline")
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer, pane: &PaneView<'_>) {
        NEWS.with(|news| {
            let news = news.borrow();
            if news.version == self.seen && !self.timeline.sources().is_empty() {
                return;
            }
            self.seen = news.version;
            let entries = news
                .of_feed()
                .into_iter()
                .map(|at| {
                    let article = &news.articles[at];
                    Entry::at(at.to_string(), article.at, vec![article.title.to_owned()])
                })
                .collect();
            self.timeline.set_sources(vec![Source {
                name: FEEDS[news.feed].to_lowercase(),
                columns: vec!["title".to_owned()],
                entries,
            }]);
            self.timeline.go_to(START);
        });
        TimelineView::new(&self.timeline, &Theme::default())
            .focused(pane.focused)
            .render(area, buf);
    }

    fn keymaps(&self) -> Keymaps {
        Keymaps {
            component: "timeline".to_owned(),
            modes: vec![ModeMap::new("normal", "NORMAL").binds([
                Bind::act("Tab", "next", "the next card"),
                Bind::act("Shift+Tab", "previous", "the card before"),
                Bind::act("+", "finer", "a finer step"),
                Bind::act("-", "coarser", "a coarser step"),
            ])],
        }
    }

    fn act(&mut self, act: &Act, _pane: &mut PaneCtx<'_>) -> Outcome {
        match act.action.as_str() {
            "next" | "previous" => {
                self.timeline.next_card(act.action == "next");
            }
            "finer" | "coarser" => {
                self.timeline.zoom(act.action == "finer");
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn animating(&self) -> bool {
        true
    }
}

fn main() {
    let registry = Registry::new(vec![
        ("feeds", "feeds", |_| {
            let mut list = ListModel::new(vec!["feed".to_owned()]);
            list.set_rows(
                FEEDS
                    .iter()
                    .enumerate()
                    .map(|(at, feed)| (at.to_string(), vec![(*feed).to_owned()]))
                    .collect(),
            );
            Box::new(Feeds { list })
        }),
        ("articles", "articles", |_| {
            Box::new(Articles {
                list: ListModel::new(vec!["title".to_owned(), "published".to_owned()]),
                seen: u64::MAX,
            })
        }),
        ("article", "article", |_| {
            Box::new(Reader {
                layout: Layout::List,
            })
        }),
        ("timeline", "timeline", |_| {
            Box::new(Days {
                timeline: Timeline::new(),
                seen: u64::MAX,
            })
        }),
    ]);
    let mut demo = Demo::new(
        registry,
        "",
        "news: j/k feeds and articles · zv the article's layout · Tab in the timeline · :q quits",
    );
    if !demo.with_session("ctm-example-news.json") {
        demo.command("open feeds");
        demo.command("open articles");
        demo.command("split v");
        demo.command("open article");
        demo.command("focus parent");
        demo.command("open timeline");
        demo.command("focus left");
        demo.command("focus left");
    }
    demo.run();
}
