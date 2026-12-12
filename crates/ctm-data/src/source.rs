//! [`Source`]s and their [`Feed`]s: where a pane's rows come from, read
//! in the background and kept as they change.
//!
//! A source reads what there is ([`Source::read`]) and, where it can,
//! follows what changes ([`Source::follow`]): a stream of [`Change`]s. A
//! [`Feed`] runs one on tokio, paced as its pane is seen ([`Pace`]): it
//! reads, then follows; a source that cannot follow is read again at its
//! pane's pace, each read merged into the rows held as the changes it
//! comes to ([`Rows::merge`]), so a view changes in place either way. A
//! view takes what was applied since it last looked
//! ([`Feed::take_applied`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;

use crate::cell::{Change, Record};
use crate::pace::{Pace, Seen};
use crate::store::{Applied, Rows};

/// Why a source gave nothing, in words for the pane to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure(pub String);

/// Changes as a source follows them.
#[async_trait]
pub trait Changes: Send {
    /// The next change, waiting for one; `None` once it is over.
    async fn next(&mut self) -> Option<Result<Change, Failure>>;
}

/// Where rows come from.
#[async_trait]
pub trait Source: Send + Sync + 'static {
    /// Every row there is now.
    async fn read(&self) -> Result<Vec<Record>, Failure>;

    /// The changes from now on, when it can tell them; none by default:
    /// its feed reads it again at its pane's pace.
    async fn follow(&self) -> Option<Box<dyn Changes>> {
        None
    }
}

/// Where a feed stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Status {
    /// Its first read is on its way.
    #[default]
    Loading,
    /// It has read, and follows or reads again.
    Live,
    /// Its last read failed, in the source's words; the rows held stay.
    Failed(String),
}

/// How often a feed reads a source that cannot follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Every {
    /// With its pane focused.
    pub focused: Duration,
    /// With its pane shown, not focused.
    pub shown: Duration,
    /// After a failure.
    pub failed: Duration,
}

impl Default for Every {
    fn default() -> Self {
        Self {
            focused: Duration::from_secs(5),
            shown: Duration::from_secs(15),
            failed: Duration::from_secs(10),
        }
    }
}

/// What a feed holds, shared with its task.
#[derive(Debug, Default)]
struct Held {
    rows: Rows,
    status: Status,
    /// What changed since a view last took it.
    applied: Vec<Applied>,
}

/// A source read in the background, its rows kept.
pub struct Feed {
    held: Arc<Mutex<Held>>,
    pace: Arc<Pace>,
    task: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Feed").finish_non_exhaustive()
    }
}

impl Feed {
    /// Starts reading `source` on `runtime`, at `every`'s pace.
    #[must_use]
    pub fn start(source: Arc<dyn Source>, runtime: &tokio::runtime::Handle, every: Every) -> Self {
        let held = Arc::new(Mutex::new(Held::default()));
        let pace = Arc::new(Pace::new());
        let task = runtime.spawn(run(source, Arc::clone(&held), Arc::clone(&pace), every));
        Self { held, pace, task }
    }

    /// Its pane was drawn, with the focus or not.
    pub fn seen(&self, focused: bool) {
        self.pace.seen(focused);
    }

    /// Reads (or follows) again now.
    pub fn refresh(&self) {
        self.pace.wake();
    }

    /// Its rows, as held now.
    #[must_use]
    pub fn rows(&self) -> RowsGuard<'_> {
        RowsGuard(lock(&self.held))
    }

    /// Where it stands.
    #[must_use]
    pub fn status(&self) -> Status {
        lock(&self.held).status.clone()
    }

    /// What changed since this was last asked, oldest first.
    #[must_use]
    pub fn take_applied(&self) -> Vec<Applied> {
        std::mem::take(&mut lock(&self.held).applied)
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A feed's rows, borrowed while held.
pub struct RowsGuard<'a>(MutexGuard<'a, Held>);

impl std::ops::Deref for RowsGuard<'_> {
    type Target = Rows;
    fn deref(&self) -> &Rows {
        &self.0.rows
    }
}

fn lock(held: &Mutex<Held>) -> MutexGuard<'_, Held> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The feed's task: read, then follow, or read again at the pace.
async fn run(source: Arc<dyn Source>, held: Arc<Mutex<Held>>, pace: Arc<Pace>, every: Every) {
    loop {
        // Followed before it is read: a change made while it is read
        // comes after the read, never lost between the two (one the read
        // already holds, applied again, changes nothing).
        let changes = source.follow().await;
        let read = source.read().await;
        let failed = read.is_err();
        {
            let mut held = lock(&held);
            match read {
                Ok(records) => {
                    let applied = held.rows.merge(records);
                    held.applied.extend(applied);
                    held.status = Status::Live;
                }
                Err(Failure(said)) => held.status = Status::Failed(said),
            }
        }
        // Woken while following, it reads again now; its changes over
        // (a stream closed or never opened), it waits at the pace, as a
        // read that follows nothing does.
        if !failed
            && let Some(mut changes) = changes
            && follow(&mut *changes, &held, &pace).await
        {
            continue;
        }
        // Not drawn, it waits to be, failed or not: a feed works not at
        // all while no one sees it.
        let wait = match pace.take() {
            Seen::Unseen => None,
            _ if failed => Some(every.failed),
            Seen::Shown => Some(every.shown),
            Seen::Focused => Some(every.focused),
        };
        match wait {
            Some(wait) => {
                pace.wait(wait).await;
            }
            None => pace.park().await,
        }
    }
}

/// Applies `changes` as they come, until they are over (false) or a wake
/// asks to read again (true). A change after a failure is live again.
async fn follow(changes: &mut dyn Changes, held: &Mutex<Held>, pace: &Pace) -> bool {
    loop {
        tokio::select! {
            change = changes.next() => match change {
                Some(Ok(change)) => {
                    let mut held = lock(held);
                    let applied = held.rows.apply(change);
                    held.applied.push(applied);
                    held.status = Status::Live;
                }
                Some(Err(Failure(said))) => lock(held).status = Status::Failed(said),
                None => return false,
            },
            () = pace.woken() => return true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Cell;

    fn row(id: &str, name: &str) -> Record {
        Record::new(id, vec![Cell::text(name)])
    }

    /// A source answering what it is given, one answer a read.
    struct Answers(Mutex<Vec<Result<Vec<Record>, Failure>>>);

    #[async_trait]
    impl Source for Answers {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            let mut answers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if answers.len() > 1 {
                answers.remove(0)
            } else {
                answers[0].clone()
            }
        }
    }

    /// A source that follows: it reads one row, then sends what a test
    /// pushes.
    struct Following(Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Change>>>);

    struct Received(tokio::sync::mpsc::UnboundedReceiver<Change>);

    #[async_trait]
    impl Changes for Received {
        async fn next(&mut self) -> Option<Result<Change, Failure>> {
            self.0.recv().await.map(Ok)
        }
    }

    #[async_trait]
    impl Source for Following {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            Ok(vec![row("a", "A")])
        }
        async fn follow(&self) -> Option<Box<dyn Changes>> {
            let receiver = self
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()?;
            Some(Box::new(Received(receiver)))
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        match tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(err) => panic!("{err}"),
        }
    }

    /// Waits until `ready` holds of `feed`, for up to five seconds.
    fn until(feed: &Feed, ready: impl Fn(&Feed) -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ready(feed) {
            assert!(
                std::time::Instant::now() < deadline,
                "never: {:?}",
                feed.status()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_source_read_again_is_merged_as_the_changes_it_comes_to() {
        let runtime = runtime();
        let quick = Every {
            focused: Duration::from_millis(5),
            shown: Duration::from_millis(5),
            failed: Duration::from_millis(5),
        };
        let source = Arc::new(Answers(Mutex::new(vec![
            Ok(vec![row("a", "A"), row("b", "B")]),
            Ok(vec![row("b", "B2"), row("c", "C")]),
        ])));
        let feed = Feed::start(source, runtime.handle(), quick);
        until(&feed, |feed| {
            feed.rows().len() == 2 && feed.rows().get("c").is_some()
        });
        let applied = feed.take_applied();
        assert_eq!(applied[0], Applied::Reset, "the first read");
        // Then: a gone, b changed, c new.
        assert!(applied.contains(&Applied::Deleted(0)), "{applied:?}");
        assert!(
            applied.iter().any(|a| matches!(a, Applied::Updated(_))),
            "{applied:?}"
        );
        assert!(
            applied.iter().any(|a| matches!(a, Applied::Inserted(_))),
            "{applied:?}"
        );
        assert_eq!(feed.status(), Status::Live);
    }

    #[test]
    fn a_failure_is_said_and_the_rows_held_stay() {
        let runtime = runtime();
        let source = Arc::new(Answers(Mutex::new(vec![
            Ok(vec![row("a", "A")]),
            Err(Failure("the service could not be reached".to_owned())),
        ])));
        let quick = Every {
            focused: Duration::from_millis(5),
            ..Every::default()
        };
        let feed = Feed::start(source, runtime.handle(), quick);
        until(&feed, |feed| matches!(feed.status(), Status::Failed(_)));
        assert_eq!(feed.rows().len(), 1, "kept");
    }

    #[test]
    fn a_following_source_s_changes_are_applied_as_they_come() {
        let runtime = runtime();
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let feed = Feed::start(
            Arc::new(Following(Mutex::new(Some(receiver)))),
            runtime.handle(),
            Every::default(),
        );
        until(&feed, |feed| feed.rows().len() == 1);
        let _ = sender.send(Change::Upsert(row("b", "B")));
        until(&feed, |feed| feed.rows().len() == 2);
        let _ = sender.send(Change::Delete("a".into()));
        until(&feed, |feed| feed.rows().get("a").is_none());
        assert_eq!(
            feed.take_applied(),
            [Applied::Reset, Applied::Inserted(1), Applied::Deleted(0)]
        );
    }

    /// A source told of its changes as a service tells its subscribers:
    /// only those subscribed when the change is made hear it. One is
    /// made while it is read.
    struct Broadcasting(tokio::sync::broadcast::Sender<Change>);

    struct Heard(tokio::sync::broadcast::Receiver<Change>);

    #[async_trait]
    impl Changes for Heard {
        async fn next(&mut self) -> Option<Result<Change, Failure>> {
            self.0.recv().await.ok().map(Ok)
        }
    }

    #[async_trait]
    impl Source for Broadcasting {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            // Made after the read's snapshot, before it answers.
            let _ = self.0.send(Change::Upsert(row("b", "B")));
            Ok(vec![row("a", "A")])
        }
        async fn follow(&self) -> Option<Box<dyn Changes>> {
            Some(Box::new(Heard(self.0.subscribe())))
        }
    }

    #[test]
    fn a_change_made_while_it_is_read_is_never_lost() {
        let runtime = runtime();
        let (sender, _) = tokio::sync::broadcast::channel(16);
        let feed = Feed::start(
            Arc::new(Broadcasting(sender)),
            runtime.handle(),
            Every::default(),
        );
        until(&feed, |feed| feed.rows().get("b").is_some());
        assert!(feed.rows().get("a").is_some());
    }

    /// A source whose changes end at once (a stream that closed), and
    /// that counts its reads.
    struct Closing(std::sync::atomic::AtomicUsize);

    struct Ended;

    #[async_trait]
    impl Changes for Ended {
        async fn next(&mut self) -> Option<Result<Change, Failure>> {
            None
        }
    }

    #[async_trait]
    impl Source for Closing {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(vec![row("a", "A")])
        }
        async fn follow(&self) -> Option<Box<dyn Changes>> {
            Some(Box::new(Ended))
        }
    }

    #[test]
    fn changes_that_end_wait_at_the_pace_before_it_reads_again() {
        let runtime = runtime();
        let source = Arc::new(Closing(std::sync::atomic::AtomicUsize::new(0)));
        // Never seen: read once, then parked until seen.
        let feed = Feed::start(source.clone(), runtime.handle(), Every::default());
        until(&feed, |feed| feed.rows().len() == 1);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(source.0.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    /// A source that always fails, and counts its reads.
    struct Down(std::sync::atomic::AtomicUsize);

    #[async_trait]
    impl Source for Down {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(Failure("down".to_owned()))
        }
    }

    #[test]
    fn a_failing_source_never_drawn_waits_to_be_before_it_tries_again() {
        let runtime = runtime();
        let source = Arc::new(Down(std::sync::atomic::AtomicUsize::new(0)));
        let quick = Every {
            focused: Duration::from_millis(10),
            failed: Duration::from_millis(10),
            ..Every::default()
        };
        let feed = Feed::start(source.clone(), runtime.handle(), quick);
        until(&feed, |feed| matches!(feed.status(), Status::Failed(_)));
        std::thread::sleep(Duration::from_millis(300));
        // Read as it started, and once more: then parked, never drawn.
        let reads = source.0.load(std::sync::atomic::Ordering::Relaxed);
        assert!(reads <= 2, "{reads} reads");
    }

    /// A source that follows with what a test pushes, failures too.
    struct Failing(Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<Result<Change, Failure>>>>);

    struct Told(tokio::sync::mpsc::UnboundedReceiver<Result<Change, Failure>>);

    #[async_trait]
    impl Changes for Told {
        async fn next(&mut self) -> Option<Result<Change, Failure>> {
            self.0.recv().await
        }
    }

    #[async_trait]
    impl Source for Failing {
        async fn read(&self) -> Result<Vec<Record>, Failure> {
            Ok(vec![row("a", "A")])
        }
        async fn follow(&self) -> Option<Box<dyn Changes>> {
            let receiver = self
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()?;
            Some(Box::new(Told(receiver)))
        }
    }

    #[test]
    fn a_change_after_a_failure_while_following_is_live_again() {
        let runtime = runtime();
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let feed = Feed::start(
            Arc::new(Failing(Mutex::new(Some(receiver)))),
            runtime.handle(),
            Every::default(),
        );
        until(&feed, |feed| feed.rows().len() == 1);
        let _ = sender.send(Err(Failure("a passing hiccup".to_owned())));
        until(&feed, |feed| matches!(feed.status(), Status::Failed(_)));
        let _ = sender.send(Ok(Change::Upsert(row("b", "B"))));
        until(&feed, |feed| feed.rows().len() == 2);
        assert_eq!(feed.status(), Status::Live);
    }
}
