//! The desktop-wide FDC3 agent, i3tui's `i3tui-fdc3` daemon, when one
//! answers on its socket (`$I3TUI_FDC3_SOCKET`, else
//! `$XDG_RUNTIME_DIR/i3tui/fdc3.sock`). The session joins it as one app
//! instance, `imux`, and passes contexts both ways on the user channels:
//! what is broadcast in the session goes to the daemon's channel of that
//! id, and what the desktop broadcasts there comes in as a broadcast
//! with no pane behind it. Panes stay instances of the session's own
//! agent, which keeps what the daemon's wire has no word for (the
//! channels pane's edits, the handler chooser, `fdc3.raised`).
//!
//! Intents cross too. Every intent a pane, an app or an `intent` block
//! handles is a listener of `imux` at the daemon, so the desktop's raises
//! of it come in and are raised in the session. A raise nothing in the
//! session takes goes out to the daemon, kept here ([`Sent`]) until its
//! answer and result come back. One that came in is never sent out again,
//! and one of ours that comes back is answered with nothing.
//!
//! Tried at the first FDC3 use, again at most every [`RETRY`] while none
//! answers. No daemon: the session's agent alone, as before.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use i3tui_fdc3::protocol::{
    AddContextListenerRequest, AddIntentListenerRequest, AppIdentifier, AppMetadata, Body,
    BroadcastRequest, FindIntentRequest, Hello, IntentResultInfo, IntentResultRequest, Message,
    OpenRequest, RaiseIntentRequest, RaiseIntentResponse, RaiseIntentResult, Unsubscribe, Uuids,
};
use i3tui_fdc3::{Context, ResolveError};
use serde_json::{Value, json};

/// The app id the session joins the daemon as.
pub(crate) const APP_ID: &str = "imux";

/// How long after a try that found no daemon the next may be.
pub(crate) const RETRY: Duration = Duration::from_secs(10);

/// The longest line read from the daemon: a context is at most 1 MiB.
const LONGEST: usize = 4 << 20;

/// How long a line written to the daemon may take.
const WRITE_WAIT: Duration = Duration::from_secs(1);

/// The most messages from the daemon waiting for the session: past it
/// the newest are let go.
const MOST_HEARD: usize = 4096;

/// How long a raise sent out is kept, its result with it.
const KEPT: Duration = Duration::from_secs(600);

/// How long the daemon has to say which of its apps take an intent, or
/// that it opened one.
const ASK_WAIT: Duration = Duration::from_secs(2);

/// The most raises sent out kept, and the most come in waiting.
const MOST_KEPT: usize = 256;

/// What the reading thread hands the session.
#[derive(Default)]
struct Inbox {
    messages: Mutex<VecDeque<Message>>,
    /// The daemon hung up.
    gone: AtomicBool,
}

/// An intent the session handles, as the daemon was told it.
struct Listening {
    contexts: Vec<String>,
    /// The request that added it, answered with its id.
    request: String,
    uuid: Option<String>,
}

/// A raise nothing in the session took, sent to the daemon.
struct Sent {
    /// The session's id for it, a UUID.
    id: String,
    /// The request it went as last.
    request: String,
    intent: String,
    context: Context,
    /// The pane that raised it.
    from: Option<u32>,
    handler: Option<AppIdentifier>,
    /// The desktop's apps that take it, while the person picks one.
    choosing: Option<Vec<AppMetadata>>,
    result: Option<IntentResultInfo>,
    error: Option<String>,
    at: Instant,
}

impl Sent {
    const fn done(&self) -> bool {
        self.result.is_some() || self.error.is_some()
    }
}

/// The daemon asked something for an app: which apps take an intent, or
/// to open one.
struct Asked {
    request: String,
    until: Instant,
    /// Its answer, once it said.
    said: Option<Body>,
}

/// A raise the daemon gave the session, raised in it as `id`.
struct Came {
    /// The daemon's id for it.
    raise: String,
    event: String,
    id: String,
}

/// How a raise sent out went, for the session to tell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Went {
    /// An app on the desktop took it.
    Taken {
        id: String,
        from: Option<u32>,
        handler: AppIdentifier,
    },
    /// Several on the desktop take it: the person picks.
    Choose {
        id: String,
        intent: String,
        kind: String,
        apps: Vec<AppMetadata>,
    },
    /// Its handler's result.
    Result {
        id: String,
        intent: String,
        result: IntentResultInfo,
    },
    /// It came to nothing before a handler took it.
    Failed {
        id: String,
        from: Option<u32>,
        intent: String,
        why: String,
    },
}

/// The connection to the daemon, when there is one.
#[derive(Default)]
pub(crate) struct Daemon {
    /// None once it takes nothing more, though what it said may still wait
    /// in `inbox`.
    stream: Option<UnixStream>,
    inbox: Option<Arc<Inbox>>,
    tried: Option<Instant>,
    /// Who the session is at the daemon, once it said.
    me: Option<AppIdentifier>,
    /// The channels listened on.
    listening: HashSet<String>,
    /// The intents the session handles, and the context types of each
    /// (none: any). Told again on each connection.
    wanted: BTreeMap<String, Vec<String>>,
    /// Those the daemon was told.
    intents: HashMap<String, Listening>,
    sent: Vec<Sent>,
    came: Vec<Came>,
    asked: Vec<Asked>,
    news: Vec<Went>,
    next: u64,
    uuids: Uuids,
}

impl Daemon {
    /// Whether it is connected.
    pub(crate) const fn connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Whether [`Daemon::connect`] would look for one at `now`.
    pub(crate) fn due(&self, now: Instant) -> bool {
        self.stream.is_none()
            && self.inbox.is_none()
            && self.tried.is_none_or(|at| now.duration_since(at) >= RETRY)
    }

    /// Whether the session handles any intent: worth connecting for.
    pub(crate) fn wants(&self) -> bool {
        !self.wanted.is_empty()
    }

    /// Whether anything waits: a raise come in to answer, news to tell,
    /// an answer about an intent.
    pub(crate) fn busy(&self) -> bool {
        !self.came.is_empty() || !self.news.is_empty() || !self.asked.is_empty()
    }

    /// Connected to the daemon at `path`, unless it is already or was
    /// tried less than [`RETRY`] ago: `wake` is called, on a thread of
    /// its own, when what it sent waits in [`Daemon::heard`]. The intents
    /// the session handles are told it. Whether it is connected now.
    pub(crate) fn connect(
        &mut self,
        path: Option<&Path>,
        now: Instant,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        if self.stream.is_some() {
            return true;
        }
        // What the last one said comes first.
        if !self.due(now) {
            return false;
        }
        self.tried = Some(now);
        let Some(path) = path else { return false };
        let Ok(stream) = UnixStream::connect(path) else {
            return false;
        };
        let Ok(reading) = stream.try_clone() else {
            return false;
        };
        if stream.set_write_timeout(Some(WRITE_WAIT)).is_err() {
            return false;
        }
        let inbox = Arc::new(Inbox::default());
        let filling = Arc::clone(&inbox);
        let spawned = std::thread::Builder::new()
            .name("imux-fdc3-daemon".to_owned())
            .spawn(move || read(reading, &filling, &wake));
        if spawned.is_err() {
            return false;
        }
        self.stream = Some(stream);
        self.inbox = Some(inbox);
        self.send(Body::Hello(Hello {
            app_id: APP_ID.to_owned(),
        }));
        self.tell_intents();
        self.connected()
    }

    /// What the daemon sent since. Once it is seen to:
    /// [`Daemon::hung_up`].
    pub(crate) fn heard(&mut self) -> Vec<Message> {
        self.inbox.as_ref().map_or_else(Vec::new, |inbox| {
            let mut messages = inbox
                .messages
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            messages.drain(..).collect()
        })
    }

    /// A daemon that hung up let go of, once all it said was heard: what
    /// was sent out and is still not answered fails.
    pub(crate) fn hung_up(&mut self) {
        let over = self.inbox.as_ref().is_some_and(|inbox| {
            // In this order: nothing comes in after it is gone.
            inbox.gone.load(Ordering::Acquire)
                && inbox
                    .messages
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_empty()
        });
        if over {
            self.drop_connection();
        }
    }

    /// Listens on each of `channels` not listened on yet.
    pub(crate) fn listen<'a>(&mut self, channels: impl IntoIterator<Item = &'a str>) {
        for channel in channels {
            if self.stream.is_none() || self.listening.contains(channel) {
                continue;
            }
            self.listening.insert(channel.to_owned());
            self.send(Body::AddContextListenerRequest(AddContextListenerRequest {
                channel_id: Some(channel.to_owned()),
                context_type: None,
            }));
        }
    }

    /// Broadcasts `context` on the daemon's `channel`.
    pub(crate) fn broadcast(&mut self, channel: &str, context: &Context) {
        self.send(Body::BroadcastRequest(BroadcastRequest {
            channel_id: channel.to_owned(),
            context: context.clone(),
        }));
    }

    /// The intents the session handles now, each with its context types
    /// (empty: any): told the daemon, those no longer handled taken back.
    pub(crate) fn handle_intents(&mut self, wanted: BTreeMap<String, Vec<String>>) {
        self.wanted = wanted;
        self.tell_intents();
    }

    /// Makes the daemon's listeners the intents wanted.
    fn tell_intents(&mut self) {
        if self.stream.is_none() {
            return;
        }
        let stale: Vec<String> = self
            .intents
            .iter()
            .filter(|(intent, told)| self.wanted.get(*intent) != Some(&told.contexts))
            .map(|(intent, _)| intent.clone())
            .collect();
        for intent in stale {
            // One whose id has yet to come is taken back when it comes.
            if let Some(Listening {
                uuid: Some(uuid), ..
            }) = self.intents.remove(&intent)
            {
                self.unsubscribe(uuid);
            }
        }
        let new: Vec<(String, Vec<String>)> = self
            .wanted
            .iter()
            .filter(|(intent, _)| !self.intents.contains_key(*intent))
            .map(|(intent, contexts)| (intent.clone(), contexts.clone()))
            .collect();
        for (intent, contexts) in new {
            let body = Body::AddIntentListenerRequest(AddIntentListenerRequest {
                intent: intent.clone(),
                context_types: Some(contexts.clone()),
            });
            if let Some(request) = self.send(body) {
                let told = Listening {
                    contexts,
                    request,
                    uuid: None,
                };
                self.intents.insert(intent, told);
            }
        }
    }

    fn unsubscribe(&mut self, uuid: String) {
        let body = Body::IntentListenerUnsubscribeRequest(Unsubscribe {
            listener_uuid: uuid,
        });
        self.send(body);
    }

    /// Whether `app` is the session itself at the daemon.
    pub(crate) fn is_me(&self, app: Option<&AppIdentifier>) -> bool {
        app.is_some_and(|app| self.me.as_ref() == Some(app))
    }

    /// Sends a raise nothing in the session takes to the daemon, from
    /// pane `from`, for `app` when it names one: the session's id for it, none when it could not go.
    pub(crate) fn forward(
        &mut self,
        intent: &str,
        context: Context,
        app: Option<AppIdentifier>,
        from: Option<u32>,
        now: Instant,
    ) -> Option<String> {
        self.forget_old(now);
        let request = self.send(Body::RaiseIntentRequest(RaiseIntentRequest {
            intent: intent.to_owned(),
            context: context.clone(),
            app,
        }))?;
        let id = self.uuids.next_uuid();
        self.sent.push(Sent {
            id: id.clone(),
            request,
            intent: intent.to_owned(),
            context,
            from,
            handler: None,
            choosing: None,
            result: None,
            error: None,
            at: now,
        });
        Some(id)
    }

    /// Asks which of the desktop's apps take `intent` with `context`: the
    /// request, answered in [`Daemon::said`]; none when it could not go.
    pub(crate) fn find(
        &mut self,
        intent: &str,
        context: Option<Context>,
        now: Instant,
    ) -> Option<String> {
        let find = FindIntentRequest {
            intent: intent.to_owned(),
            context,
            result_type: None,
        };
        self.ask(Body::FindIntentRequest(find), now)
    }

    /// Asks for one of the desktop's apps to be opened: the request, as
    /// [`Daemon::find`]'s.
    pub(crate) fn open(&mut self, open: OpenRequest, now: Instant) -> Option<String> {
        self.ask(Body::OpenRequest(open), now)
    }

    fn ask(&mut self, body: Body, now: Instant) -> Option<String> {
        if self.asked.len() >= MOST_KEPT {
            return None;
        }
        let request = self.send(body)?;
        self.asked.push(Asked {
            request: request.clone(),
            until: now + ASK_WAIT,
            said: None,
        });
        Some(request)
    }

    /// The requests of [`Daemon::find`] and [`Daemon::open`] over by
    /// `now`, each with the answer, the session itself never among the
    /// apps found: none when the daemon said nothing in time, or is gone.
    pub(crate) fn said(&mut self, now: Instant) -> Vec<(String, Option<Body>)> {
        let gone = self.inbox.is_none();
        self.asked
            .extract_if(.., |asked| {
                asked.said.is_some() || gone || asked.until <= now
            })
            .map(|asked| (asked.request, asked.said))
            .collect()
    }

    /// The `apps` offered by the daemon, without the session itself.
    fn others(&self, mut apps: Vec<AppMetadata>) -> Vec<AppMetadata> {
        apps.retain(|app| {
            let identity = AppIdentifier {
                app_id: app.app_id.clone(),
                instance_id: app.instance_id.clone(),
            };
            !self.is_me(Some(&identity))
        });
        apps
    }

    /// Whether `id` is a raise sent out.
    pub(crate) fn is_sent(&self, id: &str) -> bool {
        self.sent.iter().any(|sent| sent.id == id)
    }

    /// The person picked `pick` of the desktop's apps for raise `id`
    /// sent out, or none: raised again to that app, or cancelled.
    pub(crate) fn choose(&mut self, id: &str, pick: Option<usize>) {
        let Some(at) = self.sent.iter().position(|sent| sent.id == id) else {
            return;
        };
        let Some(apps) = self.sent[at].choosing.take() else {
            return;
        };
        match pick.and_then(|pick| apps.get(pick)) {
            Some(app) => self.raise_to(at, app),
            None => self.fail(at, &ResolveError::UserCancelled.to_string()),
        }
    }

    /// Raise `at` sent again, to `app`.
    fn raise_to(&mut self, at: usize, app: &AppMetadata) {
        let body = Body::RaiseIntentRequest(RaiseIntentRequest {
            intent: self.sent[at].intent.clone(),
            context: self.sent[at].context.clone(),
            app: Some(AppIdentifier {
                app_id: app.app_id.clone(),
                instance_id: app.instance_id.clone(),
            }),
        });
        // Not sent: the daemon hung up, and it fails with the rest.
        if let Some(request) = self.send(body) {
            self.sent[at].request = request;
        }
    }

    /// Raise `id` sent out as it stands, as the session's agent says one.
    pub(crate) fn raised(&self, id: &str) -> Option<Value> {
        let sent = self.sent.iter().find(|sent| sent.id == id)?;
        Some(json!({
            "id": sent.id,
            "intent": sent.intent,
            "context": sent.context,
            "handler": sent.handler,
            "choosing": sent.choosing.is_some(),
            "launching": Value::Null,
            "result": sent.result,
            "done": sent.done(),
            "error": sent.error,
            "desktop": true,
        }))
    }

    /// What the daemon answered a request (`request` its id): who the
    /// session is, an intent listener's id, a raise sent out answered.
    pub(crate) fn answered(&mut self, request: Option<&str>, body: Body) {
        match body {
            Body::HelloResponse(hello) => self.me = hello.app_identifier,
            Body::AddIntentListenerResponse(added) => {
                let Some(uuid) = added.listener_uuid else {
                    return;
                };
                match self
                    .intents
                    .values_mut()
                    .find(|told| Some(told.request.as_str()) == request)
                {
                    Some(told) => told.uuid = Some(uuid),
                    // Taken back while it was being added.
                    None => self.unsubscribe(uuid),
                }
            }
            Body::RaiseIntentResponse(answer) => {
                if let Some(at) = self.sent_as(request) {
                    self.raise_answered(at, answer);
                }
            }
            Body::FindIntentResponse(mut answer) => {
                if let Some(offered) = &mut answer.app_intent {
                    offered.apps = self.others(std::mem::take(&mut offered.apps));
                }
                self.told(request, Body::FindIntentResponse(answer));
            }
            Body::OpenResponse(_) => self.told(request, body),
            Body::RaiseIntentResultResponse(answer) => {
                if let Some(at) = self.sent_as(request) {
                    self.result_came(at, answer);
                }
            }
            _ => {}
        }
    }

    /// The daemon answered `request`, one of [`Daemon::ask`]'s.
    fn told(&mut self, request: Option<&str>, body: Body) {
        let mut asked = self.asked.iter_mut();
        if let Some(asked) = asked.find(|asked| Some(asked.request.as_str()) == request) {
            asked.said = Some(body);
        }
    }

    /// The raise sent out as `request`, still waiting.
    fn sent_as(&self, request: Option<&str>) -> Option<usize> {
        let request = request?;
        self.sent
            .iter()
            .position(|sent| sent.request == request && !sent.done())
    }

    /// Raise `at` sent out was answered: taken, offered, or refused.
    fn raise_answered(&mut self, at: usize, answer: RaiseIntentResponse) {
        if let Some(why) = answer.error {
            return self.fail(at, &why);
        }
        if let Some(resolution) = answer.intent_resolution {
            let sent = &mut self.sent[at];
            sent.handler = Some(resolution.source.clone());
            self.news.push(Went::Taken {
                id: sent.id.clone(),
                from: sent.from,
                handler: resolution.source,
            });
            return;
        }
        let offered = answer.app_intent.map(|offered| offered.apps);
        let apps = self.others(offered.unwrap_or_default());
        match apps.as_slice() {
            [] => self.fail(at, &ResolveError::NoAppsFound.to_string()),
            [one] => self.raise_to(at, one),
            _ => {
                let sent = &mut self.sent[at];
                sent.choosing = Some(apps.clone());
                self.news.push(Went::Choose {
                    id: sent.id.clone(),
                    intent: sent.intent.clone(),
                    kind: sent.context.kind().to_owned(),
                    apps,
                });
            }
        }
    }

    /// Raise `at` sent out has its handler's result, or failed.
    fn result_came(&mut self, at: usize, answer: RaiseIntentResult) {
        if let Some(why) = answer.error {
            return self.fail(at, &why);
        }
        let sent = &mut self.sent[at];
        let result = answer.intent_result.unwrap_or_default();
        sent.result = Some(result.clone());
        self.news.push(Went::Result {
            id: sent.id.clone(),
            intent: sent.intent.clone(),
            result,
        });
    }

    /// Raise `at` sent out came to nothing for `why`.
    fn fail(&mut self, at: usize, why: &str) {
        let sent = &mut self.sent[at];
        sent.error = Some(why.to_owned());
        sent.choosing = None;
        // Its pane heard who took it already; a result it waits on fails.
        let from = if sent.handler.is_none() {
            sent.from
        } else {
            None
        };
        self.news.push(Went::Failed {
            id: sent.id.clone(),
            from,
            intent: sent.intent.clone(),
            why: why.to_owned(),
        });
    }

    /// How the raises sent out went since.
    pub(crate) fn news(&mut self) -> Vec<Went> {
        std::mem::take(&mut self.news)
    }

    /// The daemon's raise `raise` (in event `event`) was raised in the
    /// session as `id`: answered when its result comes.
    pub(crate) fn came(&mut self, raise: String, event: String, id: String) {
        if self.came.len() >= MOST_KEPT {
            let oldest = self.came.remove(0);
            self.answer(
                &oldest.raise,
                &oldest.event,
                Err("IntentDeliveryFailed".to_owned()),
            );
        }
        self.came.push(Came { raise, event, id });
    }

    /// Each raise come in, its state asked of `done` by the session's id
    /// for it: the result to answer with once there is one, or why there
    /// isn't, none while it waits.
    pub(crate) fn answer_came(
        &mut self,
        done: impl Fn(&str) -> Option<Result<IntentResultInfo, String>>,
    ) {
        let mut answers = Vec::new();
        self.came.retain(|came| match done(&came.id) {
            Some(result) => {
                answers.push((came.raise.clone(), came.event.clone(), result));
                false
            }
            None => true,
        });
        for (raise, event, result) in answers {
            self.answer(&raise, &event, result);
        }
    }

    /// Answers the daemon's raise `raise` with `result`, or with why
    /// there's none, which its raiser hears as an error.
    pub(crate) fn answer(
        &mut self,
        raise: &str,
        event: &str,
        result: Result<IntentResultInfo, String>,
    ) {
        let (intent_result, error) = match result {
            Ok(result) => (result, None),
            Err(why) => (IntentResultInfo::default(), Some(why)),
        };
        self.send(Body::IntentResultRequest(IntentResultRequest {
            intent_event_uuid: event.to_owned(),
            raise_intent_request_uuid: raise.to_owned(),
            intent_result,
            error,
        }));
    }

    /// Forgets raises sent out long ago, and the oldest past the most.
    fn forget_old(&mut self, now: Instant) {
        self.sent.retain(|sent| now.duration_since(sent.at) < KEPT);
        while self.sent.len() >= MOST_KEPT {
            self.sent.remove(0);
        }
    }

    /// The connection is gone: tried again later, told everything again
    /// then. Raises sent out and not answered fail, those come in are let
    /// go (there is no one to answer).
    fn drop_connection(&mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.inbox = None;
        self.me = None;
        self.listening.clear();
        self.intents.clear();
        self.came.clear();
        let waiting: Vec<usize> = (0..self.sent.len())
            .filter(|at| !self.sent[*at].done())
            .collect();
        for at in waiting {
            let why = if self.sent[at].handler.is_some() {
                "IntentHandlerRejected".to_owned()
            } else {
                ResolveError::IntentDeliveryFailed.to_string()
            };
            self.fail(at, &why);
        }
    }

    /// Sends `body` as a request: its id. Its answer comes to
    /// [`Daemon::answered`]. A connection that will not take it is sent
    /// nothing more, and let go in [`Daemon::hung_up`]: what the daemon
    /// said before may answer what was sent.
    fn send(&mut self, body: Body) -> Option<String> {
        let stream = self.stream.as_mut()?;
        self.next += 1;
        let request = format!("imux-{}", self.next);
        let mut line = Message::request(body, request.clone()).to_line();
        line.push('\n');
        if stream.write_all(line.as_bytes()).is_err() {
            // Ends the reading too, after what has come already.
            let _ = stream.shutdown(std::net::Shutdown::Both);
            self.stream = None;
            return None;
        }
        Some(request)
    }
}

/// Reads the daemon's lines until it hangs up, each message into
/// `inbox`, `wake` called when the session had none waiting.
fn read(stream: UnixStream, inbox: &Inbox, wake: &dyn Fn()) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        // One cut short is none the daemon sends: given up on.
        if !matches!(
            imux_kernel::read::line(&mut reader, &mut line, LONGEST),
            Ok(Some(true))
        ) {
            break;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        let Ok(message) = Message::parse(text.trim_end()) else {
            continue;
        };
        if !wanted(&message.body) {
            continue;
        }
        let was_empty = {
            let mut messages = inbox
                .messages
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if messages.len() >= MOST_HEARD {
                continue;
            }
            messages.push_back(message);
            messages.len() == 1
        };
        if was_empty {
            wake();
        }
    }
    inbox.gone.store(true, Ordering::Release);
    wake();
}

/// Whether the session does anything with a message of this kind.
const fn wanted(body: &Body) -> bool {
    matches!(
        body,
        Body::BroadcastEvent(_)
            | Body::IntentEvent(_)
            | Body::FindIntentResponse(_)
            | Body::OpenResponse(_)
            | Body::HelloResponse(_)
            | Body::AddIntentListenerResponse(_)
            | Body::RaiseIntentResponse(_)
            | Body::RaiseIntentResultResponse(_)
    )
}

#[cfg(test)]
mod tests {
    use super::{ASK_WAIT, Arc, Daemon, Ordering, Went};
    use i3tui_fdc3::Context;
    use i3tui_fdc3::protocol::{
        AppIdentifier, AppIntent, AppMetadata, Body, BroadcastEvent, FindIntentResponse,
        HelloResponse, IntentMetadata, IntentResolutionInfo, IntentResultInfo, ListenerAdded,
        Message, OpenRequest, OpenResponse, RaiseIntentResponse, RaiseIntentResult,
    };
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Lines, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// A daemon that is only a socket: what the session sends read, what
    /// it is sent written by the test.
    struct Fake {
        dir: PathBuf,
        path: PathBuf,
        listener: UnixListener,
    }

    impl Fake {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("imux-fdc3-daemon-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
            let path = dir.join("fdc3.sock");
            let listener = UnixListener::bind(&path).unwrap_or_else(|e| panic!("{e}"));
            Self {
                dir,
                path,
                listener,
            }
        }

        /// The session connected: its end, its lines, and its wakes.
        fn join(
            &self,
            daemon: &mut Daemon,
        ) -> (UnixStream, Lines<BufReader<UnixStream>>, mpsc::Receiver<()>) {
            let (tell, woke) = mpsc::channel();
            assert!(daemon.connect(Some(&self.path), Instant::now(), move || {
                let _ = tell.send(());
            }));
            let (end, _) = self.listener.accept().unwrap_or_else(|e| panic!("{e}"));
            let lines = BufReader::new(end.try_clone().unwrap_or_else(|e| panic!("{e}"))).lines();
            (end, lines, woke)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn next(lines: &mut Lines<BufReader<UnixStream>>) -> Message {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("hung up"))
            .unwrap_or_else(|e| panic!("{e}"));
        Message::parse(&line).unwrap_or_else(|e| panic!("{e}"))
    }

    fn answer(end: &mut UnixStream, body: Body, request: &Message) {
        let message = Message::response(body, request.meta.request_uuid.clone(), "r".to_owned());
        writeln!(end, "{}", message.to_line()).unwrap_or_else(|e| panic!("{e}"));
    }

    /// What the session heard, once woken.
    fn heard(daemon: &mut Daemon, woke: &mpsc::Receiver<()>) -> Vec<Message> {
        woke.recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|e| panic!("{e}"));
        // The wake comes as the first lands; what came with it a moment on.
        std::thread::sleep(Duration::from_millis(50));
        let messages = daemon.heard();
        for message in &messages {
            if !matches!(message.body, Body::BroadcastEvent(_) | Body::IntentEvent(_)) {
                daemon.answered(message.meta.request_uuid.as_deref(), message.body.clone());
            }
        }
        daemon.hung_up();
        messages
    }

    fn msft() -> Context {
        Context::instrument().ticker("MSFT").into()
    }

    fn me() -> AppIdentifier {
        AppIdentifier {
            app_id: "imux".to_owned(),
            instance_id: Some("7".to_owned()),
        }
    }

    /// Joined, the hello answered as instance 7.
    fn hello(
        fake: &Fake,
        daemon: &mut Daemon,
    ) -> (UnixStream, Lines<BufReader<UnixStream>>, mpsc::Receiver<()>) {
        let (mut end, mut lines, woke) = fake.join(daemon);
        let hello = next(&mut lines);
        assert_eq!(hello.kind(), "hello");
        let said = HelloResponse {
            app_identifier: Some(me()),
            error: None,
        };
        answer(&mut end, Body::HelloResponse(said), &hello);
        heard(daemon, &woke);
        assert!(daemon.is_me(Some(&me())));
        (end, lines, woke)
    }

    #[test]
    fn it_joins_the_daemon_and_passes_contexts_both_ways() {
        let fake = Fake::new("contexts");
        let mut daemon = Daemon::default();
        let (mut end, mut lines, woke) = fake.join(&mut daemon);
        daemon.listen(["fdc3.channel.1", "fdc3.channel.1"]);
        daemon.broadcast("fdc3.channel.1", &msft());
        let kinds: Vec<&str> = (0..3).map(|_| next(&mut lines).kind()).collect();
        assert_eq!(
            kinds,
            ["hello", "addContextListenerRequest", "broadcastRequest"],
            "a channel listened on once"
        );
        let event = Message::event(
            Body::BroadcastEvent(BroadcastEvent {
                channel_id: Some("fdc3.channel.1".to_owned()),
                context: msft(),
                originating_app: None,
            }),
            "e1".to_owned(),
        );
        writeln!(end, "{}", event.to_line()).unwrap_or_else(|e| panic!("{e}"));
        let messages = heard(&mut daemon, &woke);
        let Some(Body::BroadcastEvent(came)) = messages.first().map(|m| &m.body) else {
            panic!("{messages:?}");
        };
        assert_eq!(came.context, msft());
        // None answering: not connected, and not tried again at once.
        let mut none = Daemon::default();
        let now = Instant::now();
        assert!(!none.connect(Some(&fake.dir.join("none.sock")), now, || {}));
        assert!(
            !none.connect(Some(&fake.path), now, || {}),
            "tried again too soon"
        );
    }

    #[test]
    fn the_intents_handled_are_listeners_kept_as_they_change() {
        let fake = Fake::new("listeners");
        let mut daemon = Daemon::default();
        let charts = BTreeMap::from([("ViewChart".to_owned(), vec!["fdc3.instrument".to_owned()])]);
        // Wanted before there is a daemon: told it on joining.
        daemon.handle_intents(charts.clone());
        assert!(daemon.wants());
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        let add = next(&mut lines);
        let Body::AddIntentListenerRequest(asked) = &add.body else {
            panic!("{add:?}");
        };
        assert_eq!(asked.intent, "ViewChart");
        assert_eq!(
            asked.context_types,
            Some(vec!["fdc3.instrument".to_owned()])
        );
        let added = ListenerAdded {
            listener_uuid: Some("l1".to_owned()),
            error: None,
        };
        answer(&mut end, Body::AddIntentListenerResponse(added), &add);
        heard(&mut daemon, &woke);
        // The same again: nothing sent. Another type: taken back, added again.
        daemon.handle_intents(charts);
        daemon.handle_intents(BTreeMap::from([("ViewChart".to_owned(), Vec::new())]));
        let gone = next(&mut lines);
        let Body::IntentListenerUnsubscribeRequest(gone) = gone.body else {
            panic!("{gone:?}");
        };
        assert_eq!(gone.listener_uuid, "l1");
        let again = next(&mut lines);
        let Body::AddIntentListenerRequest(asked) = &again.body else {
            panic!("{again:?}");
        };
        assert_eq!(asked.context_types, Some(Vec::new()), "any type");
        // Taken back before its id came: let go of when it comes.
        daemon.handle_intents(BTreeMap::new());
        let added = ListenerAdded {
            listener_uuid: Some("l2".to_owned()),
            error: None,
        };
        answer(&mut end, Body::AddIntentListenerResponse(added), &again);
        heard(&mut daemon, &woke);
        let late = next(&mut lines);
        let Body::IntentListenerUnsubscribeRequest(late) = late.body else {
            panic!("{late:?}");
        };
        assert_eq!(late.listener_uuid, "l2");
        assert!(!daemon.wants());
    }

    #[test]
    fn a_raise_sent_out_is_taken_and_its_result_comes_back() {
        let fake = Fake::new("forward");
        let mut daemon = Daemon::default();
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        let id = daemon
            .forward("ShowNews", msft(), None, Some(4), Instant::now())
            .unwrap_or_else(|| panic!("not sent"));
        let raise = next(&mut lines);
        let Body::RaiseIntentRequest(asked) = &raise.body else {
            panic!("{raise:?}");
        };
        assert_eq!(
            (asked.intent.as_str(), asked.app.as_ref()),
            ("ShowNews", None)
        );
        let news = AppIdentifier {
            app_id: "news".to_owned(),
            instance_id: Some("2".to_owned()),
        };
        let resolved = RaiseIntentResponse {
            intent_resolution: Some(IntentResolutionInfo {
                source: news.clone(),
                intent: "ShowNews".to_owned(),
            }),
            ..RaiseIntentResponse::default()
        };
        answer(&mut end, Body::RaiseIntentResponse(resolved), &raise);
        heard(&mut daemon, &woke);
        assert_eq!(
            daemon.news(),
            [Went::Taken {
                id: id.clone(),
                from: Some(4),
                handler: news
            }]
        );
        let shown: Context = Context::instrument().ticker("SHOWN").into();
        let result = RaiseIntentResult {
            intent_result: Some(IntentResultInfo {
                context: Some(shown.clone()),
                channel: None,
            }),
            error: None,
        };
        answer(&mut end, Body::RaiseIntentResultResponse(result), &raise);
        heard(&mut daemon, &woke);
        let Some(Went::Result { result, .. }) = daemon.news().pop() else {
            panic!("no result");
        };
        assert_eq!(result.context, Some(shown));
        let raised = daemon.raised(&id).unwrap_or_default();
        assert_eq!(
            (raised["done"].as_bool(), raised["desktop"].as_bool()),
            (Some(true), Some(true))
        );
    }

    #[test]
    fn the_desktops_apps_for_an_intent_are_told_or_given_up_on() {
        let fake = Fake::new("find");
        let mut daemon = Daemon::default();
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        let now = Instant::now();
        let mut find = |daemon: &mut Daemon| {
            let request = daemon.find("ViewChart", Some(msft()), now);
            (request.unwrap_or_default(), next(&mut lines))
        };
        let (request, asked) = find(&mut daemon);
        assert_eq!(daemon.said(now), [], "nothing said yet");
        assert!(daemon.busy());
        let app = |of: AppIdentifier| AppMetadata {
            app_id: of.app_id,
            instance_id: of.instance_id,
            title: None,
        };
        let chart = AppMetadata {
            app_id: "chart".to_owned(),
            ..AppMetadata::default()
        };
        let offered = |apps| {
            Body::FindIntentResponse(FindIntentResponse {
                app_intent: Some(AppIntent {
                    apps,
                    ..AppIntent::default()
                }),
                error: None,
            })
        };
        answer(&mut end, offered(vec![app(me()), chart.clone()]), &asked);
        heard(&mut daemon, &woke);
        let others = Some(offered(vec![chart]));
        assert_eq!(daemon.said(now), [(request, others)], "never itself");
        // Nothing said in time, then the daemon gone.
        let (request, _) = find(&mut daemon);
        assert_eq!(daemon.said(now + ASK_WAIT), [(request, None)]);
        let (request, _) = find(&mut daemon);
        drop((end, lines));
        while daemon.connected() {
            let _ = woke.recv_timeout(Duration::from_millis(100));
            daemon.heard();
            daemon.hung_up();
        }
        assert_eq!(daemon.said(now), [(request, None)]);
        assert!(!daemon.busy());
    }

    #[test]
    fn an_app_opened_by_the_desktop_is_told_or_given_up_on() {
        let fake = Fake::new("open");
        let mut daemon = Daemon::default();
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        let now = Instant::now();
        let mut open = |daemon: &mut Daemon| {
            let request = daemon.open(OpenRequest::default(), now);
            (request.unwrap_or_default(), next(&mut lines))
        };
        let (request, asked) = open(&mut daemon);
        let opened = Body::OpenResponse(OpenResponse {
            app_identifier: Some(me()),
            error: None,
        });
        answer(&mut end, opened.clone(), &asked);
        heard(&mut daemon, &woke);
        assert_eq!(daemon.said(now), [(request, Some(opened))]);
        let (request, _) = open(&mut daemon);
        assert_eq!(daemon.said(now), [], "still opening");
        assert_eq!(daemon.said(now + ASK_WAIT), [(request, None)]);
    }

    /// A raise answered with its result, then the daemon gone: `before`
    /// what it said is heard, the session does something more.
    fn answered_as_it_goes(name: &str, before: impl Fn(&mut Daemon)) {
        let fake = Fake::new(name);
        let mut daemon = Daemon::default();
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        let mut raise = || {
            let id = daemon.forward("ViewChart", msft(), None, None, Instant::now());
            (id.unwrap_or_else(|| panic!("not sent")), next(&mut lines))
        };
        let ((id, raised), (left, _)) = (raise(), raise());
        let source = AppIdentifier {
            app_id: "chart".to_owned(),
            instance_id: None,
        };
        let taken = RaiseIntentResponse {
            intent_resolution: Some(IntentResolutionInfo {
                source,
                intent: "ViewChart".to_owned(),
            }),
            ..RaiseIntentResponse::default()
        };
        answer(&mut end, Body::RaiseIntentResponse(taken), &raised);
        let result = RaiseIntentResult::default();
        answer(&mut end, Body::RaiseIntentResultResponse(result), &raised);
        drop((end, lines));
        let inbox = Arc::clone(daemon.inbox.as_ref().unwrap_or_else(|| panic!("no inbox")));
        let since = Instant::now();
        while !inbox.gone.load(Ordering::Acquire) {
            assert!(since.elapsed() < Duration::from_secs(5), "never gone");
            std::thread::sleep(Duration::from_millis(5));
        }
        before(&mut daemon);
        heard(&mut daemon, &woke);
        let news = daemon.news();
        assert!(
            matches!(&news[..], [
                Went::Taken { id: a, .. },
                Went::Result { id: b, .. },
                Went::Failed { id: c, .. },
            ] if *a == id && *b == id && *c == left),
            "{news:?}"
        );
        assert!(!daemon.connected() && daemon.inbox.is_none());
    }

    #[test]
    fn what_the_daemon_says_as_it_hangs_up_is_heard() {
        answered_as_it_goes("last-words", |_| {});
    }

    #[test]
    fn what_the_daemon_said_is_heard_though_it_takes_no_more() {
        answered_as_it_goes("takes-no-more", |daemon| {
            daemon.broadcast("fdc3.channel.1", &msft());
            assert!(!daemon.connected());
            daemon.tried = None;
            let nowhere = std::path::Path::new("/nowhere");
            assert!(!daemon.connect(Some(nowhere), Instant::now(), || {}));
            assert!(daemon.tried.is_none(), "tried before the last was heard");
        });
    }

    #[test]
    fn the_session_itself_is_never_offered_and_a_hang_up_fails_whats_out() {
        let fake = Fake::new("loop");
        let mut daemon = Daemon::default();
        daemon.handle_intents(BTreeMap::from([("ViewChart".to_owned(), Vec::new())]));
        let (mut end, mut lines, woke) = hello(&fake, &mut daemon);
        assert_eq!(next(&mut lines).kind(), "addIntentListenerRequest");
        let id = daemon
            .forward("ViewChart", msft(), None, None, Instant::now())
            .unwrap_or_else(|| panic!("not sent"));
        let raise = next(&mut lines);
        // The desktop offers the session and one other app: the other is
        // raised to, never the session.
        let chart = AppMetadata {
            app_id: "chart".to_owned(),
            instance_id: Some("3".to_owned()),
            title: None,
        };
        let offered = RaiseIntentResponse {
            app_intent: Some(AppIntent {
                intent: IntentMetadata {
                    name: "ViewChart".to_owned(),
                    display_name: None,
                },
                apps: vec![
                    AppMetadata {
                        app_id: me().app_id,
                        instance_id: me().instance_id,
                        title: None,
                    },
                    chart,
                ],
            }),
            ..RaiseIntentResponse::default()
        };
        answer(&mut end, Body::RaiseIntentResponse(offered), &raise);
        heard(&mut daemon, &woke);
        let again = next(&mut lines);
        let Body::RaiseIntentRequest(asked) = &again.body else {
            panic!("{again:?}");
        };
        assert_eq!(
            asked.app.as_ref().map(|app| app.app_id.as_str()),
            Some("chart")
        );
        assert_eq!(daemon.news(), Vec::new());
        // The daemon goes: what is out fails, and the next try tells the
        // intents again.
        drop(lines);
        let _ = end.shutdown(std::net::Shutdown::Both);
        drop(end);
        let since = Instant::now();
        while daemon.connected() && since.elapsed() < Duration::from_secs(5) {
            let _ = woke.recv_timeout(Duration::from_millis(100));
            let _ = daemon.heard();
            daemon.hung_up();
        }
        assert!(!daemon.connected());
        let Some(Went::Failed { why, .. }) = daemon.news().pop() else {
            panic!("nothing failed");
        };
        assert_eq!(why, "IntentDeliveryFailed");
        assert_eq!(daemon.raised(&id).unwrap_or_default()["done"], true);
        daemon.tried = None;
        let (_end, mut lines, _woke) = fake.join(&mut daemon);
        let kinds: Vec<&str> = (0..2).map(|_| next(&mut lines).kind()).collect();
        assert_eq!(kinds, ["hello", "addIntentListenerRequest"]);
    }
}
