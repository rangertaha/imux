//! Apps joined to the session's FDC3 agent over its socket
//! ([`crate::fdc3_apps`]). An app is an instance of its own, so two in a
//! pane hear each other, but it is on its pane's channel: either one
//! moved moves the other. What it broadcasts and raises goes the way a
//! pane's does ([`super::Session::control_fdc3`]), so the desktop-wide
//! agent, the handler chooser and the `intent` blocks take part.

use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::Instant;

use i3tui_fdc3::protocol::{
    AppIdentifier, Body, Done, IntentResolutionInfo, Message, RaiseIntentRequest,
    RaiseIntentResponse, RaiseIntentResult,
};
use i3tui_fdc3::{Effect, InstanceId};
use serde_json::{Value, json};

use crate::fdc3_apps::{Apps, Held, Raised, What};
use crate::shell::Shell;

/// An app that lost its raise: the agent keeps so many, for so long.
const LOST: &str = "IntentDeliveryFailed";

/// The answer to a raise that came to nothing.
fn unraised(why: String) -> Body {
    Body::RaiseIntentResponse(RaiseIntentResponse {
        error: Some(why),
        ..RaiseIntentResponse::default()
    })
}

/// What `raised` (a raise as the agent says it) has its app told now,
/// `told` whether it knows who took it, and whether that is the last.
fn news(raised: Option<&Value>, told: bool) -> (Vec<Body>, bool) {
    let failed = |why: String, told: bool| {
        if told {
            Body::RaiseIntentResultResponse(RaiseIntentResult {
                intent_result: None,
                error: Some(why),
            })
        } else {
            unraised(why)
        }
    };
    let Some(raised) = raised else {
        return (vec![failed(LOST.to_owned(), told)], true);
    };
    let mut says = Vec::new();
    let handler = serde_json::from_value::<Option<AppIdentifier>>(raised["handler"].clone());
    let taken = match handler {
        Ok(Some(source)) if !told => {
            says.push(Body::RaiseIntentResponse(RaiseIntentResponse {
                intent_resolution: Some(IntentResolutionInfo {
                    source,
                    intent: raised["intent"].as_str().unwrap_or_default().to_owned(),
                }),
                ..RaiseIntentResponse::default()
            }));
            true
        }
        _ => told,
    };
    let done = raised["done"] == true;
    if done {
        says.push(match raised["error"].as_str() {
            Some(why) => failed(why.to_owned(), taken),
            None => Body::RaiseIntentResultResponse(RaiseIntentResult {
                intent_result: Some(
                    serde_json::from_value(raised["result"].clone()).unwrap_or_default(),
                ),
                error: None,
            }),
        });
    }
    (says, done)
}

/// `answer`, the session's to an app, with what the desktop `said` to
/// the same: its apps after the session's own that take an intent, and
/// its word on an app the session does not have.
fn with_desktops(answer: &mut Body, said: Option<Body>) {
    match (answer, said) {
        (Body::FindIntentResponse(answer), Some(Body::FindIntentResponse(said))) => {
            let Some(theirs) = said.app_intent.filter(|theirs| !theirs.apps.is_empty()) else {
                return;
            };
            answer.error = None;
            let Some(all) = &mut answer.app_intent else {
                answer.app_intent = Some(theirs);
                return;
            };
            for app in theirs.apps {
                if !all.apps.contains(&app) {
                    all.apps.push(app);
                }
            }
        }
        (Body::OpenResponse(answer), Some(Body::OpenResponse(said))) => *answer = said,
        // It may be opening it yet: not that there is no such app.
        (Body::OpenResponse(answer), None) => answer.error = Some("AppTimeout".to_owned()),
        _ => {}
    }
}

/// Whether `effects` tell app `id` that the session has no app it asked
/// to open.
fn no_such_app(effects: &[Effect], id: InstanceId) -> bool {
    effects.iter().any(|effect| {
        matches!(effect, Effect::Send { to, message } if *to == id
            && matches!(&message.body, Body::OpenResponse(answer)
                if answer.error.as_deref() == Some("AppNotFound")))
    })
}

/// Listens for `apps` beside the session's socket `socket`, and has the
/// panes `shell` starts from now told where: done before the first, once
/// the session's id is chosen. Where it cannot be, they are left the
/// desktop-wide agent's.
pub(super) fn serve(apps: &mut Apps, socket: &Path, shell: &Arc<Shell>) {
    let id = super::session_id();
    let path = crate::fdc3_apps::socket(socket.parent().unwrap_or(Path::new(".")), id);
    let waking = Arc::clone(shell);
    let wake = move || {
        waking.push(crate::shell::TermEvent::Fdc3 {
            pane: 0,
            method: super::fdc3_host::APPS,
            params: Value::Null,
        });
    };
    match crate::fdc3_apps::bind(&path).and_then(|bound| apps.serve(bound, id, wake)) {
        Ok(()) => shell
            .env
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(crate::fdc3_apps::env(&path)),
        Err(err) => imux_kernel::complain!("imux: no FDC3 socket at {}: {err}", path.display()),
    }
}

impl super::Session {
    /// What the apps did since.
    pub(super) fn fdc3_from_apps(&mut self) {
        for heard in self.fdc3.joined.heard() {
            match heard.what {
                What::Joined(app) => self.fdc3.joined.add(heard.id, app),
                What::Line(line) => self.fdc3_app_said(heard.id, &line),
                What::Gone => {
                    let effects = self.fdc3.agent.disconnect(heard.id);
                    self.fdc3.joined.remove(heard.id);
                    self.fdc3_deliver(effects, None, Instant::now());
                    self.fdc3.intents_changed();
                    self.fdc3_view();
                }
            }
        }
    }

    /// The pane instance `id` is, or runs in.
    pub(super) fn fdc3_pane_of(&self, id: InstanceId) -> Option<u32> {
        crate::fdc3::pane_of(id).or_else(|| {
            let terminal = self.fdc3.joined.terminal(id)?;
            Some(self.pane_of_terminal(terminal)?.get())
        })
    }

    /// App `id` sent `line`.
    fn fdc3_app_said(&mut self, id: InstanceId, line: &str) {
        let now = Instant::now();
        self.fdc3_settle(now);
        let Ok(message) = Message::parse(line) else {
            // Refused by the agent, when it was a request.
            let effects = self.fdc3.agent.handle_line(id, line, now);
            return self.fdc3_deliver(effects, None, now);
        };
        let request = message.meta.request_uuid.clone();
        let known = self.fdc3.has(id);
        if known && let Body::FindIntentRequest(asked) = &message.body {
            let (intent, context) = (asked.intent.clone(), asked.context.clone());
            let effects = self.fdc3.agent.handle(id, message, now);
            let asked = if self.fdc3_daemon_connect(now) {
                self.fdc3.daemon.find(&intent, context, now)
            } else {
                None
            };
            return self.fdc3_hold(id, asked, effects, now);
        }
        if known && let Body::OpenRequest(open) = &message.body {
            let open = open.clone();
            let raiser = self.fdc3_pane_of(id);
            let effects = self.fdc3.agent.handle(id, message, now);
            // The session's own apps first, as a raise does.
            if no_such_app(&effects, id) && self.fdc3_daemon_connect(now) {
                let asked = self.fdc3.daemon.open(open, now);
                return self.fdc3_hold(id, asked, effects, now);
            }
            return self.fdc3_deliver(effects, raiser, now);
        }
        match message.body {
            Body::RaiseIntentRequest(raise) if known => self.fdc3_app_raised(id, request, raise),
            Body::BroadcastRequest(sent) if known => {
                let params =
                    json!({ "instance": id, "channel": sent.channel_id, "context": sent.context });
                let error = self.control_fdc3("fdc3.broadcast", &params).err();
                let answer = Body::BroadcastResponse(Done { error });
                self.fdc3.joined.answer(id, request, answer);
            }
            Body::IntentResultRequest(sent) if known => {
                let params = json!({
                    "instance": id, "id": sent.raise_intent_request_uuid,
                    "result": sent.intent_result, "error": sent.error,
                });
                let error = self.control_fdc3("fdc3.result", &params).err();
                let answer = Body::IntentResultResponse(Done { error });
                self.fdc3.joined.answer(id, request, answer);
            }
            _ => self.fdc3_app_asked(id, message, known, now),
        }
    }

    /// A request of app `id`'s the agent answers itself, and what it
    /// changes in the session. `known`: it has said hello.
    fn fdc3_app_asked(&mut self, id: InstanceId, message: Message, known: bool, now: Instant) {
        let moves = matches!(
            message.body,
            Body::JoinUserChannelRequest(_) | Body::LeaveCurrentChannelRequest(_)
        );
        let intents = matches!(
            message.body,
            Body::AddIntentListenerRequest(_) | Body::IntentListenerUnsubscribeRequest(_)
        );
        let raiser = self.fdc3_pane_of(id);
        let effects = self.fdc3.agent.handle(id, message, now);
        self.fdc3_deliver(effects, raiser, now);
        let pane = raiser.and_then(|pane| self.pane(Some(pane)).ok());
        if !known && self.fdc3.has(id) {
            if let Some(pane) = raiser {
                // Started for the app its pane is an instance of.
                let app = self.fdc3.agent.identity(InstanceId::from(pane)).app_id;
                self.fdc3.agent.started_for(id, &app);
            }
            let channel = pane.and_then(|pane| self.manager.pane_channel(pane));
            if let Some(channel) = channel.map(str::to_owned)
                && let Ok(effects) = self.fdc3.agent.set_channel(id, Some(&channel))
            {
                self.fdc3_deliver(effects, None, now);
            }
            self.fdc3_daemon_connect(now);
        }
        if known && moves {
            // The pane follows, and with it (`fdc3_channel_changes`) the
            // other apps in it.
            let channel = self.fdc3.agent.channel_of(id).map(str::to_owned);
            if let Some(pane) = pane {
                self.manager.set_pane_channel(pane, channel);
            }
            self.fdc3_view();
        }
        if known && intents {
            self.fdc3.intents_changed();
            self.fdc3_daemon_connect(now);
            self.fdc3_view();
        }
    }

    /// The session's answer to app `id`, among `effects`, held until the
    /// desktop has answered `asked`; given now when it was not asked.
    fn fdc3_hold(
        &mut self,
        id: InstanceId,
        asked: Option<String>,
        effects: Vec<Effect>,
        now: Instant,
    ) {
        let Some(request) = asked else {
            return self.fdc3_deliver(effects, None, now);
        };
        for effect in effects {
            match effect {
                Effect::Send { to, message } if to == id => {
                    self.fdc3.joined.held.push(Held {
                        request: request.clone(),
                        app: id,
                        answer: message,
                    });
                }
                other => self.fdc3_deliver(vec![other], None, now),
            }
        }
    }

    /// The apps whose answers were held for the desktop's told, once its
    /// agent has said or had its time.
    pub(super) fn fdc3_answer_held(&mut self, now: Instant) {
        for (request, said) in self.fdc3.daemon.said(now) {
            let held = &mut self.fdc3.joined.held;
            let Some(at) = held.iter().position(|one| one.request == request) else {
                continue;
            };
            let mut one = held.swap_remove(at);
            with_desktops(&mut one.answer.body, said);
            self.fdc3.joined.send(one.app, &one.answer);
        }
    }

    /// App `id` raised `raise` as its request `request`: answered once a
    /// handler has it, and again with its result.
    fn fdc3_app_raised(
        &mut self,
        id: InstanceId,
        request: Option<String>,
        raise: RaiseIntentRequest,
    ) {
        let mut params =
            json!({ "instance": id, "intent": raise.intent, "context": raise.context });
        let mut desktops = None;
        if let Some(app) = raise.app {
            match app.instance_id.as_deref().map(str::parse::<u64>) {
                // The desktop numbers its instances as the session does:
                // one of another app's is not the session's.
                Some(Ok(instance))
                    if app.app_id.is_empty()
                        || self.fdc3.agent.identity(instance).app_id == app.app_id =>
                {
                    params["target_instance"] = json!(instance);
                }
                Some(_) => desktops = Some(app),
                None => params["target_app"] = json!(app.app_id),
            }
        }
        let answer = match desktops {
            Some(app) => {
                let (pane, now) = (self.fdc3_pane_of(id), Instant::now());
                self.fdc3_forward(&params, Some(app), pane, now)
                    .ok_or_else(|| "TargetInstanceUnavailable".to_owned())
            }
            None => self.control_fdc3("fdc3.raise", &params),
        };
        match answer {
            Ok(answer) => {
                self.fdc3.joined.raises.push(Raised {
                    id: answer["id"].as_str().unwrap_or_default().to_owned(),
                    app: id,
                    request,
                    told: false,
                });
                self.fdc3_answer_apps();
            }
            Err(why) => self.fdc3.joined.answer(id, request, unraised(why)),
        }
    }

    /// The apps told how their raises went since, here or on the desktop.
    pub(super) fn fdc3_answer_apps(&mut self) {
        if self.fdc3.joined.raises.is_empty() {
            return;
        }
        for mut raise in std::mem::take(&mut self.fdc3.joined.raises) {
            let raised = self
                .fdc3
                .agent
                .raised(&raise.id)
                .or_else(|| self.fdc3.daemon.raised(&raise.id));
            let (says, done) = news(raised.as_ref(), raise.told);
            raise.told |= !says.is_empty();
            for body in says {
                self.fdc3
                    .joined
                    .answer(raise.app, raise.request.clone(), body);
            }
            if !done {
                self.fdc3.joined.raises.push(raise);
            }
        }
    }

    /// Pane `pane` is on `channel` now: the apps in it too.
    pub(super) fn fdc3_apps_follow(
        &mut self,
        pane: i3tui_tiles::PaneId,
        channel: Option<&str>,
        now: Instant,
    ) {
        if self.fdc3.joined.is_empty() {
            return;
        }
        for id in self.fdc3_apps_in(pane) {
            if self.fdc3.has(id)
                && self.fdc3.agent.channel_of(id) != channel
                && let Ok(effects) = self.fdc3.agent.set_channel(id, channel)
            {
                self.fdc3_deliver(effects, None, now);
            }
        }
    }

    /// The app in pane `pane` that handles `intent`, if one does.
    pub(super) fn fdc3_app_handling(
        &self,
        pane: i3tui_tiles::PaneId,
        intent: Option<&str>,
    ) -> Option<InstanceId> {
        if self.fdc3.joined.is_empty() {
            return None;
        }
        let handlers = self.fdc3.agent.intents_json(intent, None);
        let handlers = handlers["handlers"].as_array()?;
        self.fdc3_apps_in(pane)
            .into_iter()
            .find(|id| handlers.iter().any(|handler| handler["instance"] == *id))
    }

    /// The apps running in pane `pane`, in the order they joined.
    fn fdc3_apps_in(&self, pane: i3tui_tiles::PaneId) -> Vec<InstanceId> {
        // A nu pane's programs know it by a number of its own.
        let Some(terminal) = self
            .manager
            .pane_report(pane)
            .and_then(|report| crate::nu::runs_as(&report))
        else {
            return Vec::new();
        };
        let mut apps: Vec<InstanceId> = self
            .fdc3
            .joined
            .terminals()
            .filter(|(_, at)| *at == terminal)
            .map(|(id, _)| id)
            .collect();
        apps.sort_unstable();
        apps
    }
}

#[cfg(test)]
mod tests {
    use super::news;
    use serde_json::{Value, json};

    fn raised(handler: &Value, error: &Value, done: bool) -> Value {
        json!({ "intent": "ViewChart", "handler": handler, "error": error, "done": done, "result": {} })
    }

    #[test]
    fn a_raise_is_told_once_taken_then_once_done() {
        let handler = json!({ "appId": "chart", "instanceId": "3" });
        let kinds = |raise: Option<&Value>, told| {
            let (says, done) = news(raise, told);
            let kinds: Vec<&str> = says.iter().map(i3tui_fdc3::protocol::Body::kind).collect();
            (kinds, done)
        };
        let none = Value::Null;
        let (response, result) = ("raiseIntentResponse", "raiseIntentResultResponse");
        assert_eq!(
            kinds(Some(&raised(&none, &none, false)), false),
            (vec![], false)
        );
        let taken = raised(&handler, &none, false);
        assert_eq!(kinds(Some(&taken), false), (vec![response], false));
        assert_eq!(kinds(Some(&taken), true), (vec![], false));
        assert_eq!(
            kinds(Some(&raised(&handler, &none, true)), false),
            (vec![response, result], true)
        );
        // Never taken: the raise itself is refused. Forgotten: said so.
        let cancelled = raised(&none, &json!("UserCancelled"), true);
        assert_eq!(kinds(Some(&cancelled), false), (vec![response], true));
        assert_eq!(kinds(None, true), (vec![result], true));
    }
}
