//! Intents across to the desktop-wide agent ([`crate::fdc3_daemon`]) and
//! back. One the desktop raises to `imux` is raised in the session as
//! the host's, so the panes, the chooser and the `intent` blocks take it
//! as they take one raised here, and its result goes back. One raised
//! here that nothing in the session takes goes out to the desktop, and
//! its pane hears who took it, or that it went unraised.

use std::time::Instant;

use i3tui_fdc3::Context;
use i3tui_fdc3::protocol::{AppIdentifier, Body, IntentEvent};
use serde_json::{Value, json};

use crate::fdc3_daemon::Went;

impl super::Session {
    /// What the desktop-wide agent sent since: its broadcasts, its
    /// raises, its answers to the session's.
    pub(super) fn fdc3_from_daemon(&mut self) {
        for message in self.fdc3.daemon.heard() {
            let request = message.meta.request_uuid;
            match message.body {
                Body::BroadcastEvent(event) => {
                    if let Some(channel) = event.channel_id {
                        self.fdc3_heard(&channel, &event.context);
                    }
                }
                Body::IntentEvent(event) => {
                    let id = message.meta.event_uuid.unwrap_or_default();
                    self.fdc3_intent_in(event, id);
                }
                body => self.fdc3.daemon.answered(request.as_deref(), body),
            }
        }
        // After its last words: they may answer what would fail.
        self.fdc3.daemon.hung_up();
        self.fdc3_answer_finds(Instant::now());
        self.fdc3_daemon_news();
    }

    /// A raise the desktop gave the session (in event `event_id`):
    /// raised here as the host's. Never sent out again: one nothing here
    /// takes now, or one of the session's own come back, is answered
    /// with why.
    fn fdc3_intent_in(&mut self, event: IntentEvent, event_id: String) {
        let now = Instant::now();
        let raise = event.raise_intent_request_uuid;
        if self.fdc3.daemon.is_me(event.originating_app.as_ref()) {
            let why = "NoAppsFound".to_owned();
            self.fdc3.daemon.answer(&raise, &event_id, Err(why));
            return;
        }
        self.fdc3_settle(now);
        let params = json!({ "intent": event.intent, "context": event.context });
        let (answer, effects) = self.fdc3.agent.command("fdc3.raise", &params, now);
        self.fdc3_deliver(effects, None, now);
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(why) => {
                self.fdc3.daemon.answer(&raise, &event_id, Err(why));
                return;
            }
        };
        if let Some(id) = answer["id"].as_str() {
            self.fdc3.daemon.came(raise, event_id, id.to_owned());
        }
        self.fdc3_raised(&mut answer, &params, None, now);
    }

    /// Raise `params` (from pane `from`), which nothing in the session
    /// takes, sent to the desktop-wide agent when one runs: answered as
    /// the session's agent answers a raise, with `desktop` and no
    /// handler yet. To `app` alone when it names one. None with no daemon.
    pub(super) fn fdc3_forward(
        &mut self,
        params: &Value,
        app: Option<AppIdentifier>,
        from: Option<u32>,
        now: Instant,
    ) -> Option<Value> {
        let intent = params["intent"].as_str()?.to_owned();
        let context = Context::from_json(params["context"].clone()).ok()?;
        if !self.fdc3_daemon_connect(now) {
            return None;
        }
        let id = self.fdc3.daemon.forward(&intent, context, app, from, now)?;
        Some(json!({ "id": id, "intent": intent, "handler": Value::Null, "desktop": true }))
    }

    /// How the raises sent to the desktop went since: their panes told
    /// who took them or why not, their results said on
    /// `fdc3.result.ID`, the person asked when several apps take one.
    pub(super) fn fdc3_daemon_news(&mut self) {
        for went in self.fdc3.daemon.news() {
            match went {
                Went::Taken { id, from, handler } => {
                    let event = json!({
                        "event": "fdc3", "kind": "raised", "id": id, "handler": handler, "desktop": true,
                    });
                    self.fdc3_tell_raiser(from, &event);
                }
                Went::Failed {
                    id,
                    from,
                    intent,
                    why,
                } => {
                    let event = json!({
                        "event": "fdc3", "kind": "unraised", "id": id, "intent": intent, "why": why,
                    });
                    self.fdc3_tell_raiser(from, &event);
                }
                Went::Result { id, intent, result } => {
                    let topic = format!("fdc3.result.{id}");
                    if self.kernel.heard(&topic) {
                        let told = json!({ "id": id, "intent": intent, "result": result });
                        self.publish(&topic, told, None);
                    }
                }
                Went::Choose {
                    id,
                    intent,
                    kind,
                    apps,
                } => {
                    let rows = apps
                        .iter()
                        .enumerate()
                        .map(|(at, app)| i3tui_tiles::Choice {
                            id: at.to_string(),
                            label: app.title.clone().unwrap_or_else(|| app.app_id.clone()),
                            note: "desktop".to_owned(),
                            ticked: false,
                            tone: i3tui_tiles::Tone::Plain,
                            chip: String::new(),
                        })
                        .collect();
                    self.fdc3_chooser(id, &intent, &kind, rows);
                }
            }
        }
        self.fdc3_answer_apps();
    }

    /// `event` told on the `events` stream of pane `from`, when it is one
    /// still open.
    fn fdc3_tell_raiser(&self, from: Option<u32>, event: &Value) {
        if let Some(terminal) = from
            .and_then(|pane| self.pane(Some(pane)).ok())
            .and_then(|pane| self.terminal_of(pane))
        {
            self.shell.streams.event(terminal, event);
        }
    }

    /// Each turn while the session handles intents: the desktop-wide
    /// agent looked for (now and then while none answers), the handlers
    /// of panes closed since let go there too, and how raises sent out
    /// went told.
    pub(super) fn fdc3_handlers_kept(&mut self, now: Instant) {
        if !self.fdc3.daemon.connected() {
            self.fdc3_daemon_connect(now);
        }
        let open = self.open_panes();
        let effects = self.fdc3.forget_closed(&open);
        if !effects.is_empty() {
            self.fdc3_deliver(effects, None, now);
        }
        self.fdc3_daemon_news();
    }
}
