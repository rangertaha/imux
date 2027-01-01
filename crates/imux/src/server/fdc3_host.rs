//! The session's side of the FDC3 desktop agent ([`crate::fdc3`]): the
//! `fdc3.*` methods, each a pane resolved to its instance and then the
//! agent's `command`, and the delivering of what the agent gives back.
//!
//! A pane is told on its `events` stream (`{"event": "fdc3", ...}`), on
//! the bus (`fdc3.pane.N`, when a service listens), and, when its
//! component says it takes them (`"fdc3": true` in its report), by its
//! command `fdc3 JSON`. An app (a service or script) is told on
//! `fdc3.app.NAME`. A channel's contexts go out on `fdc3.context.ID` as
//! well, and to the desktop-wide agent when one runs
//! ([`crate::fdc3_daemon`]), where intents cross too (`fdc3_cross`).
//!
//! Nothing here runs until a method is called or a pane changes
//! channel: a session that does not use FDC3 pays nothing for it.

use std::time::Instant;

use i3tui_fdc3::protocol::{AppIdentifier, Body, Message};
use i3tui_fdc3::{Context, Effect, InstanceId, Start};
use serde_json::{Value, json};

use crate::fdc3::{pane_of, told};

/// What a handler chooser tells the session: the handler picked, or
/// none. Never a method a caller may name (it is not `fdc3.`).
const CHOSEN: &str = "chooser.fdc3";

/// The desktop-wide agent sent something, its reading thread says.
/// Never a method a caller may name.
const HEARD: &str = "daemon.fdc3";

/// An app joined over the session's socket did something, its reading
/// thread says. Never a method a caller may name.
pub(super) const APPS: &str = "apps.fdc3";

/// What the session's agent says to a raise nothing takes.
const NO_APPS: &str = "NoAppsFound";

/// And to one for an app it does not know.
const NO_APP: &str = "TargetAppUnavailable";

/// The app joined over the session's socket whose doing `message` tells.
fn joined_sender(message: &Message) -> Option<InstanceId> {
    let app = match &message.body {
        Body::BroadcastEvent(event) => event.originating_app.as_ref(),
        Body::IntentEvent(event) => event.originating_app.as_ref(),
        _ => None,
    };
    app.and_then(|app| app.instance_id.as_deref()?.parse().ok())
        .filter(|id| *id > crate::fdc3_apps::JOINED_BASE)
}

/// The chooser of the handler of a raise several take.
struct HandlerChooser {
    id: String,
    title: String,
    rows: Vec<i3tui_tiles::Choice>,
    shell: std::sync::Arc<crate::shell::Shell>,
    /// Whether one was picked: closed without, the raise comes to
    /// nothing.
    picked: bool,
}

impl HandlerChooser {
    fn tell(&self, pick: Option<usize>) {
        self.shell.push(crate::shell::TermEvent::Fdc3 {
            pane: 0,
            method: CHOSEN,
            params: json!({ "id": self.id, "pick": pick }),
        });
    }
}

impl i3tui_tiles::ChooserSource for HandlerChooser {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn key(&self) -> String {
        "FDC3 handler".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<i3tui_tiles::Choice> {
        i3tui_tiles::fuzzy::filter(text.trim(), self.rows.clone(), |row| row.label.as_str())
            .into_iter()
            .map(|(row, _)| row)
            .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> i3tui_tiles::Outcome {
        if let Some(pick) = ids.first().and_then(|id| id.parse().ok()) {
            self.picked = true;
            self.tell(Some(pick));
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl Drop for HandlerChooser {
    fn drop(&mut self) {
        if !self.picked {
            self.tell(None);
        }
    }
}

impl super::Session {
    /// An `fdc3.*` method, `params` its call's: the pane it is about
    /// made the agent's `instance`, then the agent's answer.
    pub(super) fn control_fdc3(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        if !params.is_object() && !params.is_null() {
            return Err(format!("{method} takes an object, by name"));
        }
        let now = Instant::now();
        self.fdc3_settle(now);
        if method == "fdc3.raised"
            && let Some(sent) = params["id"]
                .as_str()
                .and_then(|id| self.fdc3.daemon.raised(id))
        {
            return Ok(sent);
        }
        let mut params = params.clone();
        let app = imux_kernel::params::text(&params, "app")?.filter(|app| !app.is_empty());
        if let (Some(app), "fdc3.intent.add" | "fdc3.intent.remove") = (&app, method) {
            match self.fdc3.app(app, method == "fdc3.intent.add")? {
                Some(id) => params["instance"] = json!(id),
                None => return Ok(json!({ "instance": Value::Null, "removed": 0 })),
            }
        }
        let pane = self.fdc3_instance(method, &mut params, now)?;
        self.fdc3_names(&mut params, now)?;
        let new_type = method == "fdc3.broadcast" && self.fdc3_new_type(&params);
        let (answer, effects) = self.fdc3.agent.command(method, &params, now);
        self.fdc3_deliver(effects, pane, now);
        let mut answer = match answer {
            // Nothing in the session takes it: the desktop may.
            Err(why) if method == "fdc3.raise" && why == NO_APPS => {
                self.fdc3_forward(&params, None, pane, now).ok_or(why)?
            }
            // Nor is the app it names one of the session's.
            Err(why) if method == "fdc3.raise" && why == NO_APP => {
                let app = params["target_app"].as_str().map(|app| AppIdentifier {
                    app_id: app.to_owned(),
                    instance_id: None,
                });
                match app {
                    Some(app) => self
                        .fdc3_forward(&params, Some(app), pane, now)
                        .ok_or(why)?,
                    None => return Err(why),
                }
            }
            answer => answer?,
        };
        match method {
            "fdc3.join" | "fdc3.leave" => {
                if let Some(pane) = pane.and_then(|pane| self.pane(Some(pane)).ok()) {
                    let channel = answer["channel"].as_str().map(str::to_owned);
                    self.manager.set_pane_channel(pane, channel);
                }
                self.fdc3_daemon_connect(now);
            }
            "fdc3.broadcast" => self.fdc3_broadcast_out(&params, &answer, pane, new_type, now),
            "fdc3.channel.load" => self.fdc3_channels_changed(answer["taken"] != true),
            "fdc3.channel.add"
            | "fdc3.channel.edit"
            | "fdc3.channel.remove"
            | "fdc3.channel.reset" => self.fdc3_channels_changed(true),
            "fdc3.intent.add" | "fdc3.intent.remove" => {
                self.fdc3.intents_changed();
                self.fdc3_daemon_connect(now);
                self.fdc3_view();
            }
            "fdc3.raise" => self.fdc3_raised(&mut answer, &params, pane, now),
            "fdc3.result" => {
                let id = answer["id"].as_str().unwrap_or_default().to_owned();
                let topic = format!("fdc3.result.{id}");
                if self.kernel.heard(&topic) {
                    let result = self.fdc3.agent.raised(&id).map(|r| r["result"].clone());
                    let told = json!({ "id": id, "intent": answer["intent"], "result": result });
                    self.publish(&topic, told, None);
                }
            }
            _ => {}
        }
        Ok(answer)
    }

    /// The instances of panes closed since let go, and what lists them
    /// told: what that sends.
    pub(super) fn fdc3_forget_closed(&mut self) -> Vec<Effect> {
        let open = self.open_panes();
        let before = self.fdc3.agent.instances().count();
        let effects = self.fdc3.forget_closed(&open);
        if self.fdc3.agent.instances().count() != before {
            self.fdc3_view();
        }
        effects
    }

    /// Before a method: the instances of panes closed since gone (their
    /// raises failed), and raises held too long for an app failed.
    pub(super) fn fdc3_settle(&mut self, now: Instant) {
        let mut effects = self.fdc3_forget_closed();
        effects.extend(self.fdc3.expire(now, true));
        self.fdc3_deliver(effects, None, now);
    }

    /// The pane `method` is about made its `instance` in `params`, as
    /// imux finds it: `pane` by number, else the one running `terminal`,
    /// else the focused one; for a broadcast or a context with a channel
    /// named, only a pane named; for a raise, the raiser if there is
    /// one. An `instance` given is taken as it is. The pane, if one.
    fn fdc3_instance(
        &mut self,
        method: &str,
        params: &mut Value,
        now: Instant,
    ) -> Result<Option<u32>, String> {
        if let Some(id) = imux_kernel::params::count(params, "instance")? {
            if let Some(pane) = pane_of(id).and_then(|pane| self.pane(Some(pane)).ok()) {
                self.fdc3_connect(pane, now);
            }
            return Ok(self.fdc3_pane_of(id));
        }
        let named = ["pane", "terminal"]
            .iter()
            .any(|key| params.get(*key).is_some_and(|v| !v.is_null()));
        let pane = match method {
            "fdc3.join" | "fdc3.leave" | "fdc3.current" | "fdc3.intent.add"
            | "fdc3.intent.remove" => Some(self.fdc3_pane(params)?),
            "fdc3.broadcast" | "fdc3.context"
                if named || params.get("channel").is_none_or(Value::is_null) =>
            {
                Some(self.fdc3_pane(params)?)
            }
            "fdc3.raise" => self.fdc3_pane(params).ok(),
            _ => None,
        };
        let Some(pane) = pane else { return Ok(None) };
        self.fdc3_connect(pane, now);
        params["instance"] = json!(pane.get());
        Ok(Some(pane.get()))
    }

    /// What imux names otherwise, as the agent names it: a channel to
    /// edit or delete by its name, a raise's `target_pane` as the
    /// instance it is.
    fn fdc3_names(&mut self, params: &mut Value, now: Instant) -> Result<(), String> {
        if let Some(channel) = imux_kernel::params::text(params, "channel")?
            && let Some(found) = self.fdc3.agent.user_channel(&channel)
        {
            params["channel"] = json!(found.id);
        }
        if let Some(target) = imux_kernel::params::pane(params.get("target_pane"))? {
            let mut instance = InstanceId::from(target);
            if let Ok(pane) = self.pane(Some(target)) {
                self.fdc3_connect(pane, now);
                // The app running in it, when that is what handles it.
                if let Some(app) = self.fdc3_app_handling(pane, params["intent"].as_str()) {
                    instance = app;
                }
            }
            params["target_instance"] = json!(instance);
        }
        Ok(())
    }

    /// Pane `pane` as the agent's instance, connected if it was not: of
    /// the app its component is, on the channel it is on.
    fn fdc3_connect(&mut self, pane: i3tui_tiles::PaneId, now: Instant) {
        let app = self
            .manager
            .pane_component(pane)
            .unwrap_or("pane")
            .to_owned();
        if !self.fdc3.connect_pane(pane.get(), &app) {
            return;
        }
        let channel = self.manager.pane_channel(pane).map(str::to_owned);
        if let Some(Ok(effects)) = channel.map(|channel| {
            self.fdc3
                .agent
                .set_channel(InstanceId::from(pane.get()), Some(&channel))
        }) {
            self.fdc3_deliver(effects, None, now);
        }
    }

    /// Whether the broadcast `params` asks for is of another type than
    /// the channel's newest: the channels pane shows only the type.
    fn fdc3_new_type(&self, params: &Value) -> bool {
        let kind = params["context"]["type"].as_str();
        let channel = params["channel"].as_str().map(str::to_owned).or_else(|| {
            let id = params["instance"].as_u64()?;
            self.fdc3.agent.channel_of(id).map(str::to_owned)
        });
        channel
            .and_then(|channel| self.fdc3.agent.current_context(&channel, None))
            .is_none_or(|last| Some(last.kind()) != kind)
    }

    /// A broadcast made: published on `fdc3.context.CHANNEL`, passed to
    /// the desktop-wide agent when one runs, shown in the channels panes
    /// when its type is new there.
    fn fdc3_broadcast_out(
        &mut self,
        params: &Value,
        answer: &Value,
        from: Option<u32>,
        new_type: bool,
        now: Instant,
    ) {
        let channel = answer["channel"].as_str().unwrap_or_default().to_owned();
        let topic = format!("fdc3.context.{channel}");
        if self.kernel.heard(&topic) {
            let told = json!({
                "kind": "context", "channel": channel, "context": params["context"], "from": from,
            });
            self.publish(&topic, told, None);
        }
        if self.fdc3_daemon_connect(now)
            && let Ok(context) = Context::from_json(params["context"].clone())
        {
            self.fdc3.daemon.broadcast(&channel, &context);
        }
        if new_type {
            self.fdc3_view();
        }
    }

    /// What the desktop-wide agent broadcast on `channel`: broadcast in
    /// the session from no pane, not passed back.
    pub(super) fn fdc3_heard(&mut self, channel: &str, context: &Context) {
        let now = Instant::now();
        let Some(channel) = self
            .fdc3
            .agent
            .user_channel(channel)
            .map(|channel| channel.id.clone())
        else {
            return;
        };
        let new_type = self.fdc3_new_type(&json!({ "channel": channel, "context": context }));
        let Ok((_, effects)) = self.fdc3.agent.broadcast(None, &channel, context) else {
            return;
        };
        self.fdc3_deliver(effects, None, now);
        let topic = format!("fdc3.context.{channel}");
        if self.kernel.heard(&topic) {
            let told = json!({ "kind": "context", "channel": channel, "context": context, "from": Value::Null });
            self.publish(&topic, told, None);
        }
        if new_type {
            self.fdc3_view();
        }
    }

    /// Connected to the desktop-wide agent if one answers (tried again
    /// now and then while none does), listening on the session's
    /// channels: whether it is.
    pub(super) fn fdc3_daemon_connect(&mut self, now: Instant) -> bool {
        let shell = std::sync::Arc::clone(&self.shell);
        let path = crate::fdc3_apps::desktop_socket();
        let connected = self.fdc3.daemon.connect(path.as_deref(), now, move || {
            shell.push(crate::shell::TermEvent::Fdc3 {
                pane: 0,
                method: HEARD,
                params: Value::Null,
            });
        });
        if connected {
            let ids: Vec<String> = self
                .fdc3
                .agent
                .user_channels()
                .iter()
                .map(|channel| channel.id.clone())
                .collect();
            self.fdc3.daemon.listen(ids.iter().map(String::as_str));
        }
        connected
    }

    /// A raise answered: one several take offered to the person, one
    /// that waits (for that choice, or an app started for it) kept to
    /// tell its pane who took it, one waiting on an app told the pane
    /// the app starts in.
    pub(super) fn fdc3_raised(
        &mut self,
        answer: &mut Value,
        params: &Value,
        from: Option<u32>,
        now: Instant,
    ) {
        let id = answer["id"].as_str().unwrap_or_default().to_owned();
        if let Some(app) = answer["launching"].as_str()
            && let Some(pane) = self.fdc3.starting_in(app, now)
        {
            answer["pane"] = json!(pane);
        }
        let choices = answer["choosing"].as_array().cloned();
        let waits = choices.is_some() || !answer["launching"].is_null();
        if let (Some(from), true, false) = (from, waits, id.is_empty()) {
            let intent = params["intent"].as_str().unwrap_or_default().to_owned();
            self.fdc3.waiting.push((id.clone(), from, intent));
        }
        let Some(choices) = choices else { return };
        let rows = self.fdc3_choices(&choices);
        let intent = params["intent"].as_str().unwrap_or_default();
        let kind = params["context"]["type"].as_str().unwrap_or_default();
        self.fdc3_chooser(id, intent, kind, rows);
    }

    /// The person asked which handler takes raise `id` of `intent` with
    /// a context of `kind`, offered `rows`.
    pub(super) fn fdc3_chooser(
        &mut self,
        id: String,
        intent: &str,
        kind: &str,
        rows: Vec<i3tui_tiles::Choice>,
    ) {
        // Those of raises over by now are not asked: however many come
        // while something else is open, no more wait than raises do.
        let fdc3 = &self.fdc3;
        let live: Vec<bool> = (fdc3.choosers.iter())
            .map(|(id, ..)| {
                let raised = fdc3.agent.raised(id);
                fdc3.daemon.is_sent(id) || raised.is_some_and(|raise| raise["done"] != true)
            })
            .collect();
        let mut live = live.into_iter();
        self.fdc3.choosers.retain(|_| live.next().unwrap_or(true));
        let short = |text: &str| text.chars().take(80).collect::<String>();
        let title = format!("{} with {}: which handler?", short(intent), short(kind));
        self.fdc3.choosers.push_back((id, title, rows));
        self.fdc3_ask_next();
    }

    /// The next question that waits asked, once nothing the person has
    /// open would close for it: another's chooser closed is a raise
    /// cancelled.
    fn fdc3_ask_next(&mut self) {
        while !self.fdc3.choosers.is_empty() && !self.manager.overlay_open() {
            let Some((id, title, rows)) = self.fdc3.choosers.pop_front() else {
                return;
            };
            let raised = self.fdc3.agent.raised(&id);
            if self.fdc3.daemon.is_sent(&id) || raised.is_some_and(|raise| raise["done"] != true) {
                self.manager.choose(Box::new(HandlerChooser {
                    id,
                    title,
                    rows,
                    shell: std::sync::Arc::clone(&self.shell),
                    picked: false,
                }));
            }
        }
    }

    /// The rows a chooser offers `choices` (apps as the agent gives
    /// them) as, by their place: a pane by its title, its number and
    /// channel; an app by its name.
    fn fdc3_choices(&self, choices: &[Value]) -> Vec<i3tui_tiles::Choice> {
        choices
            .iter()
            .enumerate()
            .map(|(at, choice)| {
                let instance = choice["instanceId"]
                    .as_str()
                    .and_then(|id| id.parse::<InstanceId>().ok());
                let app = choice["appId"].as_str().unwrap_or_default().to_owned();
                let behind = instance.and_then(|id| self.fdc3_pane_of(id));
                let (label, note, chip) = match behind {
                    Some(number) => {
                        let pane = self.pane(Some(number)).ok();
                        // An app joined from a pane goes by its own name.
                        let joined = instance.and_then(pane_of).is_none();
                        let title = pane
                            .filter(|_| !joined)
                            .and_then(|pane| self.manager.pane_title(pane))
                            .unwrap_or_else(|| {
                                if joined {
                                    app
                                } else {
                                    format!("pane {number}")
                                }
                            });
                        let channel = pane
                            .and_then(|pane| self.manager.pane_channel(pane))
                            .and_then(|id| self.fdc3.agent.user_channel(id))
                            .map(|channel| channel.name.clone())
                            .unwrap_or_default();
                        (title, format!("pane {number}"), channel)
                    }
                    None => (app, "app".to_owned(), String::new()),
                };
                i3tui_tiles::Choice {
                    id: at.to_string(),
                    label,
                    note,
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip,
                }
            })
            .collect()
    }

    /// What the agent gave back, done: a line sent to an instance told to
    /// its pane or app, an app started in a pane beside `raiser` for a
    /// raise none running takes. Then the panes whose raises waited told
    /// who took them, or why none did.
    pub(super) fn fdc3_deliver(&mut self, effects: Vec<Effect>, raiser: Option<u32>, now: Instant) {
        let mut effects = std::collections::VecDeque::from(effects);
        while let Some(effect) = effects.pop_front() {
            match effect {
                Effect::Send { to, message } if to > crate::fdc3_apps::JOINED_BASE => {
                    // How its raises go is told from where they stand
                    // (`fdc3_answer_apps`), the desktop's as well. One
                    // refused as it came is its request's only answer.
                    if message.meta.request_uuid.is_some()
                        || !matches!(
                            message.body,
                            Body::RaiseIntentResponse(_) | Body::RaiseIntentResultResponse(_)
                        )
                    {
                        self.fdc3.joined.send(to, &message);
                    }
                }
                Effect::Send { to, message } => {
                    let Some(mut event) = told(&message) else {
                        continue;
                    };
                    if let Some(pane) = joined_sender(&message).and_then(|id| self.fdc3_pane_of(id))
                    {
                        // A pane is not told what an app in it broadcast.
                        if event["kind"] == "context" && pane_of(to) == Some(pane) {
                            continue;
                        }
                        event["from"] = json!(pane);
                    }
                    if let Some(pane) = pane_of(to) {
                        self.fdc3_tell(pane, &event);
                    } else if let Some(app) = self.fdc3.app_name(to).map(str::to_owned) {
                        self.publish(&format!("fdc3.app.{app}"), event, None);
                    }
                }
                Effect::Open { app, intent } => {
                    let opened = match &app.start {
                        Some(Start::Command(run)) => {
                            self.fdc3_launch(run, intent.as_deref().unwrap_or(&app.name), raiser)
                        }
                        _ => Err(format!("{} has no command to run", app.name)),
                    };
                    match opened {
                        Ok(pane) => {
                            self.fdc3.started(&app.name, pane.get(), now);
                            let _ = self.fdc3.connect_pane(pane.get(), &app.name);
                        }
                        Err(_) => effects.extend(self.fdc3.agent.launch_failed(&app.name)),
                    }
                }
            }
        }
        for (pane, event) in self.fdc3.settled() {
            if let Some(terminal) = self
                .pane(Some(pane))
                .ok()
                .and_then(|pane| self.terminal_of(pane))
            {
                self.shell.streams.event(terminal, &event);
            }
        }
        self.fdc3.answer_came();
        self.fdc3_answer_apps();
    }

    /// The config's `intent` block that runs `run`, for `intent`, started
    /// in a pane beside the raiser, on its channel and in its folder.
    fn fdc3_launch(
        &mut self,
        run: &str,
        intent: &str,
        raiser: Option<u32>,
    ) -> Result<i3tui_tiles::PaneId, String> {
        let raiser = raiser.and_then(|raiser| self.pane(Some(raiser)).ok());
        let spawn = crate::term::Spawn {
            command: crate::shell::script(run),
            cwd: self.folder_of(raiser)?,
            name: Some(intent.to_owned()),
            ..crate::term::Spawn::default()
        };
        let opened = self.open_called(crate::term::NAME, &spawn.to_saved(), raiser, false)?;
        let channel = raiser
            .and_then(|raiser| self.manager.pane_channel(raiser))
            .map(str::to_owned);
        if channel.is_some() {
            self.manager.set_pane_channel(opened, channel);
        }
        Ok(opened)
    }

    /// The channels changed: drawn so, every pane on one no longer
    /// defined (deleted, or gone with a reset or a load) off it, the
    /// channels panes filled, and (`save`) the list said on
    /// `fdc3.channels.saved` for the store to keep (empty: the config's).
    pub(super) fn fdc3_channels_changed(&mut self, save: bool) {
        self.fdc3_off_channels(|_| true);
        self.fdc3_channels_shown(save);
    }

    /// The channels defined now, by their ids.
    pub(super) fn fdc3_defined(&self) -> std::collections::HashSet<String> {
        let channels = self.fdc3.agent.user_channels().iter();
        channels.map(|channel| channel.id.clone()).collect()
    }

    /// The panes on one of `were` that is defined no longer, off it.
    pub(super) fn fdc3_left(&mut self, were: &std::collections::HashSet<String>) {
        self.fdc3_off_channels(|on| were.contains(on));
    }

    /// The panes on a channel not defined, those `of` says, off it.
    fn fdc3_off_channels(&mut self, of: impl Fn(&str) -> bool) {
        let defined = self.fdc3_defined();
        for pane in self.manager.all_panes() {
            if self
                .manager
                .pane_channel(pane)
                .is_some_and(|on| !defined.contains(on) && of(on))
            {
                self.manager.set_pane_channel(pane, None);
            }
        }
    }

    /// The channels as they are now drawn, listened to and (`save`) kept:
    /// [`Self::fdc3_channels_changed`].
    pub(super) fn fdc3_channels_shown(&mut self, save: bool) {
        // A pane brought back on one that came only now joins it.
        let now = Instant::now();
        for pane in self.manager.all_panes() {
            let id = InstanceId::from(pane.get());
            let on = self.manager.pane_channel(pane).map(str::to_owned);
            if on.is_some()
                && self.fdc3.has(id)
                && self.fdc3.agent.channel_of(id) != on.as_deref()
                && let Ok(effects) = self.fdc3.agent.set_channel(id, on.as_deref())
            {
                self.fdc3_deliver(effects, None, now);
            }
        }
        let channels = self.fdc3.agent.user_channels().to_vec();
        self.fdc3_looks();
        self.fdc3_view();
        if self.fdc3.daemon.connected() {
            self.fdc3
                .daemon
                .listen(channels.iter().map(|channel| channel.id.as_str()));
        }
        if save && self.kernel.heard("fdc3.channels.saved") {
            let saved: Vec<Value> = if self.fdc3.agent.own_channels() {
                self.fdc3.agent.channels_json()["channels"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.publish("fdc3.channels.saved", json!({ "channels": saved }), None);
        }
    }

    /// The agent's channels, drawn on their panes.
    pub(super) fn fdc3_looks(&mut self) {
        let looks = self
            .fdc3
            .agent
            .user_channels()
            .iter()
            .map(|channel| i3tui_tiles::ChannelLook {
                id: channel.id.clone(),
                name: channel.name.clone(),
                colour: channel.colour,
            })
            .collect();
        self.manager.set_channels(looks);
    }

    /// What the channels panes show, made and handed to each; nothing
    /// while none is open (a count, read first).
    pub(super) fn fdc3_view(&mut self) {
        if self
            .shell
            .channel_views
            .load(std::sync::atomic::Ordering::Acquire)
            == 0
        {
            return;
        }
        let views: Vec<i3tui_tiles::PaneId> = self
            .manager
            .all_panes()
            .into_iter()
            .filter(|pane| self.manager.pane_component(*pane) == Some(crate::fdc3_pane::NAME))
            .collect();
        if views.is_empty() {
            return;
        }
        let mut handlers = self.fdc3.agent.intents_json(None, None);
        for handler in handlers["handlers"].as_array_mut().into_iter().flatten() {
            if let Some(id) = handler["instance"]
                .as_u64()
                .filter(|id| pane_of(*id).is_none())
                && let Some(pane) = self.fdc3_pane_of(id)
            {
                handler["pane"] = json!(pane);
            }
        }
        let view = crate::fdc3_pane::view(
            &self.fdc3.agent.channels_json(),
            &handlers["handlers"],
            &|instance| self.fdc3_instance_label(instance),
        );
        let line = format!("view {view}");
        for pane in views {
            // Refused only by a pane gone since.
            self.tell_pane(pane, &line);
        }
    }

    /// Instance `id` as a person knows it: a pane by its title and
    /// number, an app by its name.
    fn fdc3_instance_label(&self, id: InstanceId) -> String {
        let Some(number) = pane_of(id) else {
            if id > crate::fdc3_apps::JOINED_BASE {
                let app = self.fdc3.agent.identity(id).app_id;
                return match self.fdc3_pane_of(id) {
                    Some(pane) => format!("{app} (pane {pane})"),
                    None => format!("{app} (app)"),
                };
            }
            let app = self.fdc3.app_name(id).unwrap_or("?");
            return format!("{app} (app)");
        };
        let title = self
            .pane(Some(number))
            .ok()
            .and_then(|pane| self.manager.pane_title(pane));
        match title {
            Some(title) => format!("{title} (pane {number})"),
            None => format!("pane {number} (gone)"),
        }
    }

    /// What was done in channels pane `from` ([`crate::fdc3_pane`]).
    fn fdc3_viewed(&mut self, from: u32, told: &Value) {
        let said = match crate::fdc3_pane::wanted(told) {
            crate::fdc3_pane::Wanted::Fill => {
                self.fdc3_view();
                return;
            }
            crate::fdc3_pane::Wanted::Go(pane) => {
                let gone = self
                    .pane(Some(pane))
                    .ok()
                    .is_none_or(|pane| !self.manager.focus_pane(pane));
                if gone {
                    Err(format!("pane {pane} has gone"))
                } else {
                    return;
                }
            }
            crate::fdc3_pane::Wanted::Nothing(why) => Err(why),
            crate::fdc3_pane::Wanted::Call(method, params) => {
                self.control_fdc3(method, &params).map(|_| ())
            }
        };
        if let Err(why) = said
            && let Ok(pane) = self.pane(Some(from))
        {
            let _ = self.manager.pane_run(pane, &format!("say {why}"));
        }
    }

    /// The pane a call is about: `pane` by number, else the one running
    /// `terminal` (a program in it, `IMUX_TERMINAL`), else the focused.
    fn fdc3_pane(&self, params: &Value) -> Result<i3tui_tiles::PaneId, String> {
        if let Some(pane) = imux_kernel::params::pane(params.get("pane"))? {
            return self.pane(Some(pane));
        }
        if let Some(terminal) = imux_kernel::params::count(params, "terminal")? {
            return self
                .pane_of_terminal(terminal)
                .ok_or_else(|| format!("no pane runs terminal {terminal}"));
        }
        self.pane(None)
    }

    /// Tells pane `pane` `told` (a `kind`: context or intent): on its
    /// `events` stream, its component when it takes them, the bus.
    fn fdc3_tell(&mut self, pane: u32, told: &Value) {
        let Ok(id) = self.pane(Some(pane)) else {
            return;
        };
        let mut event = told.clone();
        event["event"] = json!("fdc3");
        event["pane"] = json!(pane);
        if let Some(report) = self.manager.pane_report(id) {
            if let Some(terminal) = report["terminal"].as_u64() {
                self.shell.streams.event(terminal, &event);
            }
            if report["fdc3"].as_bool() == Some(true) {
                // Refused only by a pane that does not take it: told already.
                self.tell_pane(id, &format!("fdc3 {event}"));
            }
        }
        let topic = format!("fdc3.pane.{pane}");
        if self.kernel.heard(&topic) {
            self.publish(&topic, event, None);
        }
    }

    /// Whether any pane is on a channel.
    fn on_a_channel(&self) -> bool {
        let panes = self.manager.all_panes();
        panes
            .iter()
            .any(|id| self.manager.pane_channel(*id).is_some())
    }

    /// Each turn: the panes put on a channel or taken off since the last
    /// moved there in the agent too (told the channel's newest context,
    /// as FDC3's joining does), and, while a raise waits, what ran out
    /// timed out. While the session handles intents, or a pane is on a
    /// channel, the desktop-wide
    /// agent kept up to date (`fdc3_cross`). A turn with none of these
    /// does no more than look.
    pub(super) fn fdc3_channel_changes(&mut self) {
        let now = Instant::now();
        if self.fdc3.waits() {
            let effects = self.fdc3.expire(now, false);
            self.fdc3_deliver(effects, None, now);
            self.fdc3_answer_held(now);
        }
        if self.fdc3.daemon.wants() {
            self.fdc3_handlers_kept(now);
        } else if self.fdc3.daemon.due(now) && self.on_a_channel() {
            // What it broadcasts reaches the panes that only listen.
            self.fdc3_daemon_connect(now);
        }
        self.fdc3_ask_next();
        let changes = self.manager.take_channel_changes();
        if changes.is_empty() {
            return;
        }
        for (pane, channel) in changes {
            self.fdc3_apps_follow(pane, channel.as_deref(), now);
            let id = InstanceId::from(pane.get());
            if !self.fdc3.has(id) {
                if channel.is_some() {
                    // Connected on the channel it is on now.
                    self.fdc3_connect(pane, now);
                }
                continue;
            }
            if self.fdc3.agent.channel_of(id) != channel.as_deref()
                && let Ok(effects) = self.fdc3.agent.set_channel(id, channel.as_deref())
            {
                self.fdc3_deliver(effects, None, now);
            }
        }
        self.fdc3_daemon_connect(now);
        self.fdc3_view();
    }

    /// What a pane's component asked of the agent (a table's row picked,
    /// an action's intent): as the method, from that pane. How a raise
    /// went is told to the pane's source (`raised`, or `unraised` and
    /// why: the source handles its action itself, as with no agent); one
    /// several handlers take is chosen by the person first. A broadcast
    /// from a pane on no channel is nothing. A channels pane's wants, a
    /// chooser's answer and the desktop-wide agent's broadcasts come here
    /// as well, by names no caller may use.
    pub(super) fn fdc3_from_pane(&mut self, pane: u32, method: &str, mut params: Value) {
        match method {
            crate::fdc3_pane::VIEWED => return self.fdc3_viewed(pane, &params),
            HEARD => return self.fdc3_from_daemon(),
            APPS => return self.fdc3_from_apps(),
            CHOSEN => {
                if let Some(id) = params["id"].as_str() {
                    let pick = params["pick"]
                        .as_u64()
                        .and_then(|pick| usize::try_from(pick).ok());
                    if self.fdc3.daemon.is_sent(id) {
                        self.fdc3.daemon.choose(id, pick);
                        return self.fdc3_daemon_news();
                    }
                    let now = Instant::now();
                    let effects = self.fdc3.agent.choose(id, pick, now);
                    self.fdc3_deliver(effects, None, now);
                }
                return;
            }
            _ => {}
        }
        params["pane"] = json!(pane);
        let answer = self.control_fdc3(method, &params);
        if method != "fdc3.raise" {
            return;
        }
        let Ok(id) = self.pane(Some(pane)) else {
            return;
        };
        let event = match answer {
            Ok(answer) => {
                json!({
                    "event": "fdc3", "kind": "raised", "id": answer["id"],
                    "handler": answer["handler"], "choosing": !answer["choosing"].is_null(),
                    "launching": answer["launching"], "desktop": answer["desktop"] == true,
                })
            }
            Err(why) => {
                json!({ "event": "fdc3", "kind": "unraised", "intent": params["intent"], "why": why })
            }
        };
        if let Some(terminal) = self.terminal_of(id) {
            self.shell.streams.event(terminal, &event);
        }
    }
}
