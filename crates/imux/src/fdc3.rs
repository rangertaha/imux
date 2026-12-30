//! The session's FDC3 desktop agent: i3tui's [`Agent`], embedded. Each
//! pane is an instance numbered by its pane number; a service or script
//! that handles intents is one numbered from [`APP_BASE`] up, so the two
//! never clash. The config's `intent` blocks are the agent's app
//! directory. The server feeds it and delivers what it gives back
//! (`server/fdc3_host.rs`).
//!
//! Nothing here runs until a method is called or a pane changes channel:
//! a session that does not use FDC3 pays nothing for it. One whose config
//! has `intent` blocks handles intents from the start, and looks for the
//! desktop-wide agent to declare them to.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use i3tui_fdc3::protocol::{Body, Message};
use i3tui_fdc3::{
    Agent, AppRecord, Choice, Directory, Effect, InstanceId, IntentDecl, LAUNCH_WAIT, Pick, Start,
};
use serde_json::{Value, json};

/// The first instance number of an app (a service or script): above
/// every pane number.
pub(crate) const APP_BASE: InstanceId = 1 << 32;

/// The agent and what imux keeps beside it.
pub(crate) struct Desk {
    pub(crate) agent: Agent,
    /// The desktop-wide agent, when one answers.
    pub(crate) daemon: crate::fdc3_daemon::Daemon,
    /// The apps connected to the session's own socket.
    pub(crate) joined: crate::fdc3_apps::Apps,
    /// The apps that handle intents, by name, and their instances.
    apps: HashMap<String, InstanceId>,
    /// Whose each is, when a service of the session's made it: gone with it.
    owners: HashMap<String, imux_kernel::ServiceId>,
    /// The choosers of a raise's handler still to be shown: the raise, the
    /// question and what it offers.
    pub(crate) choosers: VecDeque<(String, String, Vec<i3tui_tiles::Choice>)>,
    /// The directory's apps the config's `intent` blocks made, in order.
    launchers: Vec<String>,
    /// Raises from a pane still waiting for a handler (chosen, or one
    /// started for them): their id, the pane and the intent, told when one
    /// takes it or none will.
    pub(crate) waiting: Vec<(String, u32, String)>,
    /// The panes started for an app, and until when they are waited on.
    started: HashMap<String, (u32, Instant)>,
    /// When the agent last timed out what was late.
    expired: Instant,
}

/// Picks among several handlers: the person, when one is running (the
/// raise held for the chooser); else the first `intent` block written.
fn resolve(choices: &[Choice]) -> Pick {
    if choices.iter().any(|choice| choice.running) {
        Pick::Hold
    } else {
        Pick::One(0)
    }
}

/// The directory the config's `intent` blocks make: an app each, named
/// by its intent (`ViewChart`, then `ViewChart-2`), started by its
/// `run`. With the names it had before, each no longer made is left
/// with no start and no intents, so a reload takes it away.
pub(crate) fn launchers_directory(
    launchers: &[i3tui_tiles::IntentLauncher],
    before: &[String],
) -> (Directory, Vec<String>) {
    let mut names: Vec<String> = Vec::new();
    let mut apps = Vec::new();
    for launcher in launchers {
        let mut name = launcher.intent.clone();
        let mut n = 1;
        while names.contains(&name) {
            n += 1;
            name = format!("{}-{n}", launcher.intent);
        }
        names.push(name.clone());
        apps.push(AppRecord {
            name,
            title: Some(launcher.run.clone()),
            start: Some(Start::Command(launcher.run.clone())),
            intents: vec![IntentDecl {
                name: launcher.intent.clone(),
                contexts: launcher.contexts.clone(),
            }],
        });
    }
    for gone in before.iter().filter(|name| !names.contains(name)) {
        apps.push(AppRecord {
            name: gone.clone(),
            title: None,
            start: None,
            intents: Vec::new(),
        });
    }
    (Directory { apps }, names)
}

/// The pane instance `id` is, when it is one.
pub(crate) fn pane_of(id: InstanceId) -> Option<u32> {
    (id < APP_BASE).then(|| u32::try_from(id).ok()).flatten()
}

/// What `message`, sent to an instance, tells it as imux says it: a
/// context on its channel, or an intent raised to it. `from` is the pane
/// that did, when a pane did. Responses and channel changes are none.
pub(crate) fn told(message: &Message) -> Option<Value> {
    let from = |app: Option<&i3tui_fdc3::protocol::AppIdentifier>| {
        app.and_then(|app| app.instance_id.as_deref()?.parse().ok())
            .and_then(pane_of)
    };
    match &message.body {
        Body::BroadcastEvent(event) => Some(json!({
            "kind": "context",
            "channel": event.channel_id,
            "context": event.context,
            "from": from(event.originating_app.as_ref()),
        })),
        Body::IntentEvent(event) => Some(json!({
            "kind": "intent",
            "id": event.raise_intent_request_uuid,
            "intent": event.intent,
            "context": event.context,
            "from": from(event.originating_app.as_ref()),
        })),
        _ => None,
    }
}

impl Desk {
    /// An agent with `channels` as its user channels and `launchers` as
    /// its app directory.
    pub(crate) fn new(
        channels: Vec<i3tui_tiles::ChannelDef>,
        launchers: &[i3tui_tiles::IntentLauncher],
    ) -> Self {
        let (directory, names) = launchers_directory(launchers, &[]);
        let mut desk = Self {
            agent: Agent::new(directory).channels(channels).resolver(resolve),
            daemon: crate::fdc3_daemon::Daemon::default(),
            joined: crate::fdc3_apps::Apps::default(),
            apps: HashMap::new(),
            owners: HashMap::new(),
            choosers: VecDeque::new(),
            launchers: names,
            waiting: Vec::new(),
            started: HashMap::new(),
            expired: Instant::now(),
        };
        desk.intents_changed();
        desk
    }

    /// Joined by `apps` on the session's socket.
    pub(crate) fn joined_by(mut self, apps: crate::fdc3_apps::Apps) -> Self {
        self.joined = apps;
        self
    }

    /// The config's `intent` blocks again, after a reload.
    pub(crate) fn set_launchers(&mut self, launchers: &[i3tui_tiles::IntentLauncher]) {
        let (directory, names) = launchers_directory(launchers, &self.launchers);
        self.agent.merge_directory(directory);
        self.launchers = names;
        self.intents_changed();
    }

    /// The intents the session handles, each with the context types it
    /// takes them with (empty: any): its panes' and apps', and its
    /// `intent` blocks'.
    pub(crate) fn handled_intents(&self) -> BTreeMap<String, Vec<String>> {
        // None: any type.
        let mut handled: BTreeMap<String, Option<BTreeSet<String>>> = BTreeMap::new();
        let mut take = |intent: &str, contexts: &[String]| {
            let types = handled
                .entry(intent.to_owned())
                .or_insert_with(|| Some(BTreeSet::new()));
            if contexts.is_empty() || contexts.iter().any(|kind| kind == "*") {
                *types = None;
            } else if let Some(types) = types {
                types.extend(contexts.iter().cloned());
            }
        };
        let running = self.agent.intents_json(None, None);
        for handler in running["handlers"].as_array().into_iter().flatten() {
            let contexts: Vec<String> = handler["contexts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|kind| kind.as_str().map(str::to_owned))
                .collect();
            take(handler["intent"].as_str().unwrap_or_default(), &contexts);
        }
        let blocks = self.agent.directory().apps.iter();
        for app in blocks.filter(|app| self.launchers.contains(&app.name)) {
            for intent in &app.intents {
                take(&intent.name, &intent.contexts);
            }
        }
        handled
            .into_iter()
            .filter(|(intent, _)| !intent.is_empty())
            .map(|(intent, types)| (intent, types.map(Vec::from_iter).unwrap_or_default()))
            .collect()
    }

    /// The intents handled may have changed: the desktop-wide agent told
    /// those it handles now, when it runs.
    pub(crate) fn intents_changed(&mut self) {
        let handled = self.handled_intents();
        self.daemon.handle_intents(handled);
    }

    /// Whether instance `id` is connected.
    pub(crate) fn has(&self, id: InstanceId) -> bool {
        self.agent.instances().any(|(at, _)| at == id)
    }

    /// Pane `pane` as an instance of app `app`, connected if it was not,
    /// listening for every context on its channel: whether it was new.
    pub(crate) fn connect_pane(&mut self, pane: u32, app: &str) -> bool {
        let id = InstanceId::from(pane);
        if self.has(id) || self.agent.connect(id, app).is_err() {
            return false;
        }
        // A context an open gave the app is for the app, not its pane.
        let _ = self.agent.overhear(id);
        true
    }

    /// The instance of app `name` (a service or script), made when
    /// `make` and it has none.
    pub(crate) fn app(&mut self, name: &str, make: bool) -> Result<Option<InstanceId>, String> {
        if let Some(id) = self.apps.get(name) {
            return Ok(Some(*id));
        }
        if !make {
            return Ok(None);
        }
        let id = self
            .apps
            .values()
            .max()
            .map_or(Some(APP_BASE), |last| last.checked_add(1))
            .ok_or("no instance number left")?;
        self.agent.connect(id, name)?;
        self.apps.insert(name.to_owned(), id);
        Ok(Some(id))
    }

    /// Whether app `name` is there.
    pub(crate) fn has_app(&self, name: &str) -> bool {
        self.apps.contains_key(name)
    }

    /// App `name`, if it was made, is `service`'s.
    pub(crate) fn owned(&mut self, name: &str, service: imux_kernel::ServiceId) {
        if self.has_app(name) {
            self.owners.insert(name.to_owned(), service);
        }
    }

    /// The apps of `service`, which left, gone: what that sends.
    pub(crate) fn forget_apps(&mut self, service: imux_kernel::ServiceId) -> Vec<Effect> {
        let (its, others) = std::mem::take(&mut self.owners)
            .into_iter()
            .partition::<HashMap<_, _>, _>(|(_, of)| *of == service);
        self.owners = others;
        let gone: Vec<InstanceId> = its
            .keys()
            .filter_map(|name| self.apps.remove(name))
            .collect();
        let mut effects = Vec::new();
        for id in &gone {
            effects.extend(self.agent.disconnect(*id));
        }
        if !gone.is_empty() {
            self.intents_changed();
        }
        effects
    }

    /// The name of app instance `id`, when it is one.
    pub(crate) fn app_name(&self, id: InstanceId) -> Option<&str> {
        self.apps
            .iter()
            .find(|(_, at)| **at == id)
            .map(|(name, _)| name.as_str())
    }

    /// The pane instances whose panes are no longer `open`, gone: what
    /// that sends (the raises they were handling failed, and those that
    /// waited on an app started in one).
    pub(crate) fn forget_closed(&mut self, open: &HashSet<u32>) -> Vec<Effect> {
        let closed: Vec<InstanceId> = self
            .agent
            .instances()
            .map(|(id, _)| id)
            .filter(|id| pane_of(*id).is_some_and(|pane| !open.contains(&pane)))
            .collect();
        let mut effects = Vec::new();
        let any = !closed.is_empty();
        for id in closed {
            effects.extend(self.agent.disconnect(id));
        }
        let ended = self
            .started
            .extract_if(|_, (pane, _)| !open.contains(pane))
            .map(|(app, _)| app);
        for app in ended {
            effects.extend(self.agent.launch_failed(&app));
        }
        self.waiting.retain(|(_, pane, _)| open.contains(pane));
        if any {
            self.intents_changed();
        }
        effects
    }

    /// App `app` was started in pane `pane`, for raises that wait on it.
    pub(crate) fn started(&mut self, app: &str, pane: u32, now: Instant) {
        self.started.retain(|_, (_, until)| *until > now);
        self.started
            .insert(app.to_owned(), (pane, now + LAUNCH_WAIT));
    }

    /// The pane app `app` is starting in, while it is waited on.
    pub(crate) fn starting_in(&self, app: &str, now: Instant) -> Option<u32> {
        self.started
            .get(app)
            .filter(|(_, until)| *until > now)
            .map(|(pane, _)| *pane)
    }

    /// What ran out by `now`, at most once a second unless `now_anyway`.
    pub(crate) fn expire(&mut self, now: Instant, now_anyway: bool) -> Vec<Effect> {
        if !now_anyway && now.duration_since(self.expired) < Duration::from_secs(1) {
            return Vec::new();
        }
        self.expired = now;
        self.started.retain(|_, (_, until)| *until > now);
        self.agent.expire(now)
    }

    /// Whether anything waits on time passing: a raise from a pane or an
    /// app, an app starting, or a raise the desktop-wide agent gave.
    pub(crate) fn waits(&self) -> bool {
        !self.waiting.is_empty()
            || !self.started.is_empty()
            || !self.joined.raises.is_empty()
            || self.daemon.busy()
    }

    /// The raises the desktop-wide agent gave that are done here,
    /// answered to it with their result, or why there's none.
    pub(crate) fn answer_came(&mut self) {
        let agent = &self.agent;
        self.daemon.answer_came(|id| {
            let Some(raised) = agent.raised(id) else {
                return Some(Err("IntentDeliveryFailed".to_owned()));
            };
            if raised["done"] != true {
                return None;
            }
            Some(match raised["error"].as_str() {
                Some(why) => Err(why.to_owned()),
                None => Ok(serde_json::from_value(raised["result"].clone()).unwrap_or_default()),
            })
        });
    }

    /// The raises from panes that a handler took since, or that came to
    /// nothing: their pane and the event it is told.
    pub(crate) fn settled(&mut self) -> Vec<(u32, Value)> {
        let mut told = Vec::new();
        let agent = &self.agent;
        self.waiting.retain(|(id, pane, intent)| {
            let Some(raised) = agent.raised(id) else {
                // The handler picked was gone by then: the agent forgot it.
                told.push((
                    *pane,
                    json!({ "event": "fdc3", "kind": "unraised", "id": id, "intent": intent, "why": "IntentDeliveryFailed" }),
                ));
                return false;
            };
            if !raised["handler"].is_null() {
                told.push((
                    *pane,
                    json!({ "event": "fdc3", "kind": "raised", "id": id, "handler": raised["handler"] }),
                ));
                return false;
            }
            if raised["done"] != true {
                return true;
            }
            told.push((
                *pane,
                json!({ "event": "fdc3", "kind": "unraised", "id": id, "intent": raised["intent"], "why": raised["error"] }),
            ));
            false
        });
        told
    }
}

#[cfg(test)]
mod tests {
    use super::{APP_BASE, Desk, launchers_directory, pane_of, told};
    use i3tui_fdc3::{Context, Effect, Start};
    use std::collections::HashSet;

    fn launcher(intent: &str, contexts: &[&str], run: &str) -> i3tui_tiles::IntentLauncher {
        i3tui_tiles::IntentLauncher {
            intent: intent.to_owned(),
            contexts: contexts.iter().map(|c| (*c).to_owned()).collect(),
            run: run.to_owned(),
        }
    }

    fn channels() -> Vec<i3tui_tiles::ChannelDef> {
        vec![i3tui_tiles::ChannelDef {
            id: "red".to_owned(),
            name: "Red".to_owned(),
            colour: i3tui_tiles::Rgb(255, 0, 0),
            description: String::new(),
        }]
    }

    #[test]
    fn a_raise_the_agent_forgot_comes_back_unraised_once() {
        let mut desk = Desk::new(channels(), &[]);
        desk.waiting
            .push(("gone".to_owned(), 3, "ViewChart".to_owned()));
        let told = desk.settled();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, 3);
        assert_eq!(told[0].1["kind"], "unraised");
        assert_eq!(told[0].1["intent"], "ViewChart");
        assert_eq!(told[0].1["why"], "IntentDeliveryFailed");
        assert_eq!(desk.settled(), []);
    }

    #[test]
    fn intent_blocks_are_directory_apps_started_by_their_command() {
        let blocks = [
            launcher("ViewChart", &["fdc3.instrument"], "chart-cli"),
            launcher("ViewChart", &[], "chart-any"),
        ];
        let (directory, names) = launchers_directory(&blocks, &[]);
        assert_eq!(names, ["ViewChart", "ViewChart-2"]);
        assert_eq!(
            directory.apps[0].start,
            Some(Start::Command("chart-cli".to_owned()))
        );
        assert_eq!(directory.apps[1].intents[0].contexts, Vec::<String>::new());
        // One no longer written is left with nothing to start.
        let (again, names) = launchers_directory(&blocks[..1], &names);
        assert_eq!(names, ["ViewChart"]);
        assert_eq!(again.apps[1].name, "ViewChart-2");
        assert_eq!(
            (again.apps[1].start.as_ref(), again.apps[1].intents.len()),
            (None, 0)
        );
    }

    #[test]
    fn apps_are_numbered_above_every_pane() {
        let mut desk = Desk::new(channels(), &[]);
        let charts = desk.app("charts", true).ok().flatten();
        assert_eq!(charts, Some(APP_BASE));
        assert_eq!(desk.app("charts", true).ok().flatten(), Some(APP_BASE));
        assert_eq!(desk.app("news", false), Ok(None));
        assert_eq!(desk.app_name(APP_BASE), Some("charts"));
        assert_eq!(pane_of(APP_BASE), None);
        assert_eq!(pane_of(7), Some(7));
    }

    #[test]
    fn a_pane_on_a_channel_is_told_its_contexts_and_a_closed_one_goes() {
        let mut desk = Desk::new(channels(), &[]);
        assert!(desk.connect_pane(3, "table"));
        assert!(desk.connect_pane(5, "table"));
        assert!(!desk.connect_pane(5, "table"), "once");
        for pane in [3_u64, 5] {
            assert!(desk.agent.set_channel(pane, Some("Red")).is_ok());
        }
        let msft: Context = Context::instrument().ticker("MSFT").into();
        let Ok((sent, effects)) = desk.agent.broadcast(Some(3), "red", &msft) else {
            panic!("broadcast refused");
        };
        assert_eq!(sent, [5]);
        let Some(Effect::Send { to: 5, message }) = effects.first() else {
            panic!("{effects:?}");
        };
        let event = told(message).unwrap_or_default();
        assert_eq!(event["kind"], "context");
        assert_eq!(event["from"], 3);
        assert_eq!(event["channel"], "red");
        desk.forget_closed(&HashSet::from([3]));
        assert!(!desk.has(5));
        assert!(desk.has(3));
    }
}
