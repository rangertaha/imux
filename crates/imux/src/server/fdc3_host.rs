//! The session's side of the FDC3 desktop agent ([`crate::fdc3`]): the
//! `fdc3.*` methods, and the telling of panes and apps.
//!
//! A pane is told on its `events` stream (`{"event": "fdc3", ...}`), on
//! the bus (`fdc3.pane.N`, when a service listens), and, when its
//! component says it takes them (`"fdc3": true` in its report), by its
//! command `fdc3 JSON`. An app (a service or script) is told on
//! `fdc3.app.NAME`. A channel's contexts go out on `fdc3.context.ID` as
//! well, for whatever listens to the channel from outside a pane.
//!
//! Nothing here runs until a method is called or a pane changes
//! channel: a session that does not use FDC3 pays nothing for it.

use serde_json::{Value, json};

use crate::fdc3::{Handler, type_of};

impl super::Session {
    /// An `fdc3.*` method, `params` its call's.
    pub(super) fn control_fdc3(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let text = |key: &str| imux_kernel::params::text(params, key);
        match method {
            "fdc3.channels" => Ok(self.fdc3_channels()),
            "fdc3.join" => {
                let pane = self.fdc3_pane(params)?;
                let channel = self
                    .fdc3_channel_named(&text("channel")?.ok_or("fdc3.join needs \"channel\"")?)?;
                self.manager.set_pane_channel(pane, Some(channel.clone()));
                Ok(json!({ "pane": pane.get(), "channel": channel }))
            }
            "fdc3.leave" => {
                let pane = self.fdc3_pane(params)?;
                self.manager.set_pane_channel(pane, None);
                Ok(json!({ "pane": pane.get(), "channel": Value::Null }))
            }
            "fdc3.current" => {
                let pane = self.fdc3_pane(params)?;
                Ok(json!({ "pane": pane.get(), "channel": self.manager.pane_channel(pane) }))
            }
            "fdc3.broadcast" => {
                let context = params
                    .get("context")
                    .cloned()
                    .ok_or("fdc3.broadcast needs \"context\"")?;
                let kind = type_of(&context)?.to_owned();
                let channel = self.fdc3_channel_of(params)?;
                // From the pane named, or the one broadcasting on its own
                // channel; never the focused one for a channel named.
                let named = params.get("pane").is_some_and(|pane| !pane.is_null())
                    || params
                        .get("terminal")
                        .is_some_and(|terminal| !terminal.is_null());
                let from = if named || params.get("channel").is_none_or(Value::is_null) {
                    self.fdc3_pane(params).ok()
                } else {
                    None
                };
                self.fdc3.broadcast(&channel, context.clone())?;
                let told = self.fdc3_deliver(&channel, from, &context);
                Ok(json!({ "channel": channel, "type": kind, "told": told }))
            }
            "fdc3.context" => {
                let channel = self.fdc3_channel_of(params)?;
                let kind = text("type")?;
                Ok(json!({
                    "channel": channel,
                    "context": self.fdc3.context(&channel, kind.as_deref()),
                }))
            }
            _ => self.control_fdc3_intents(method, params),
        }
    }

    /// The intents' `fdc3.*` methods.
    fn control_fdc3_intents(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let text = |key: &str| imux_kernel::params::text(params, key);
        let id = || {
            imux_kernel::params::count(params, "id")?
                .ok_or_else(|| format!("{method} needs \"id\""))
        };
        match method {
            "fdc3.intent.add" => {
                let handler = self.fdc3_handler(params)?;
                let intent = text("intent")?.ok_or("fdc3.intent.add needs \"intent\"")?;
                let contexts = imux_kernel::params::words(params, "contexts")?;
                // The handlers of panes closed since go first.
                let alive = self.fdc3_alive();
                self.fdc3.forget_gone(alive);
                self.fdc3.add(handler.clone(), &intent, contexts)?;
                Ok(json!({ "handler": handler.json(), "intent": intent }))
            }
            "fdc3.intent.remove" => {
                let handler = self.fdc3_handler(params)?;
                let removed = self.fdc3.remove(&handler, text("intent")?.as_deref());
                Ok(json!({ "handler": handler.json(), "removed": removed }))
            }
            "fdc3.intents" => {
                let alive = self.fdc3_alive();
                let intent = text("intent")?;
                let kind = text("type")?;
                let handlers: Vec<Value> = self
                    .fdc3
                    .handlers(intent.as_deref(), kind.as_deref(), &alive)
                    .into_iter()
                    .map(crate::fdc3::Declared::json)
                    .collect();
                // FDC3's findIntentsByContext: the intents a type is raised with.
                let intents = kind
                    .as_deref()
                    .map(|kind| self.fdc3.intents_for(kind, &alive));
                Ok(json!({ "handlers": handlers, "intents": intents }))
            }
            "fdc3.raise" => self.fdc3_raise(params),
            "fdc3.result" => {
                let id = id()?;
                let result = params.get("result").cloned().unwrap_or(Value::Null);
                let intent = self.fdc3.result(id, result.clone())?.to_owned();
                let topic = format!("fdc3.result.{id}");
                if self.kernel.heard(&topic) {
                    let told = json!({ "id": id, "intent": intent, "result": result });
                    self.publish(&topic, told, None);
                }
                Ok(json!({ "id": id, "intent": intent }))
            }
            "fdc3.raised" => {
                let id = id()?;
                self.fdc3
                    .raised(id)
                    .ok_or_else(|| format!("no intent raised as {id} (or long ago)"))
            }
            other => Err(format!("no method {other}")),
        }
    }

    /// `fdc3.raise`: told to its handler, answered with its id.
    fn fdc3_raise(&mut self, params: &Value) -> Result<Value, String> {
        let text = |key: &str| imux_kernel::params::text(params, key);
        let intent = text("intent")?.ok_or("fdc3.raise needs \"intent\"")?;
        let context = params
            .get("context")
            .cloned()
            .ok_or("fdc3.raise needs \"context\"")?;
        let target = match (
            imux_kernel::params::pane(params.get("target_pane"))?,
            text("target_app")?,
        ) {
            (Some(pane), _) => Some(Handler::Pane(pane)),
            (None, Some(app)) => Some(Handler::App(app)),
            (None, None) => None,
        };
        let alive = self.fdc3_alive();
        let (id, handler) = self.fdc3.raise(&intent, &context, target.as_ref(), alive)?;
        let from = self.fdc3_pane(params).ok().map(ctm::PaneId::get);
        let told = json!({
            "kind": "intent", "id": id, "intent": intent, "context": context, "from": from,
        });
        self.fdc3_tell_handler(&handler, &told);
        Ok(json!({ "id": id, "intent": intent, "handler": handler.json() }))
    }

    /// The channel a call names, else the one its pane is on.
    fn fdc3_channel_of(&self, params: &Value) -> Result<String, String> {
        if let Some(channel) = imux_kernel::params::text(params, "channel")? {
            return self.fdc3_channel_named(&channel);
        }
        let pane = self.fdc3_pane(params)?;
        self.manager
            .pane_channel(pane)
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "pane {} is on no channel ($mod+c puts it on one)",
                    pane.get()
                )
            })
    }

    /// Whether a handler is still there: a pane open, any app (one gone
    /// is told on a topic no one hears).
    fn fdc3_alive(&self) -> impl Fn(&Handler) -> bool + use<> {
        let panes = self.open_panes();
        move |handler| match handler {
            Handler::Pane(pane) => panes.contains(pane),
            Handler::App(_) => true,
        }
    }

    /// The channels, each with the panes on it.
    fn fdc3_channels(&self) -> Value {
        let panes = self.manager.all_panes();
        let channels: Vec<Value> = self
            .manager
            .channels()
            .iter()
            .map(|look| {
                let on: Vec<u32> = panes
                    .iter()
                    .filter(|pane| self.manager.pane_channel(**pane) == Some(look.id.as_str()))
                    .map(|pane| pane.get())
                    .collect();
                json!({
                    "id": look.id,
                    "name": look.name,
                    "colour": format!("#{:02x}{:02x}{:02x}", look.colour.0, look.colour.1, look.colour.2),
                    "panes": on,
                })
            })
            .collect();
        json!({ "channels": channels })
    }

    /// The channel `name` names, by its id or its name (any case).
    fn fdc3_channel_named(&self, name: &str) -> Result<String, String> {
        self.manager
            .channels()
            .iter()
            .find(|look| look.id == name || look.name.eq_ignore_ascii_case(name))
            .map(|look| look.id.clone())
            .ok_or_else(|| format!("no channel {name} (fdc3.channels lists them)"))
    }

    /// The pane a call is about: `pane` by number, else the one running
    /// `terminal` (a program in it, `IMUX_TERMINAL`), else the focused.
    fn fdc3_pane(&self, params: &Value) -> Result<ctm::PaneId, String> {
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

    /// The handler a call names: `app`, else a pane as
    /// [`Self::fdc3_pane`] finds it.
    fn fdc3_handler(&self, params: &Value) -> Result<Handler, String> {
        match imux_kernel::params::text(params, "app")? {
            Some(app) if !app.is_empty() => Ok(Handler::App(app)),
            _ => self.fdc3_pane(params).map(|pane| Handler::Pane(pane.get())),
        }
    }

    /// `context`, broadcast on `channel`, told to every pane on it but
    /// `from`, and on `fdc3.context.CHANNEL`: the panes told.
    fn fdc3_deliver(
        &mut self,
        channel: &str,
        from: Option<ctm::PaneId>,
        context: &Value,
    ) -> Vec<u32> {
        let on: Vec<ctm::PaneId> = self
            .manager
            .all_panes()
            .into_iter()
            .filter(|pane| Some(*pane) != from && self.manager.pane_channel(*pane) == Some(channel))
            .collect();
        let told = json!({
            "kind": "context", "channel": channel, "context": context,
            "from": from.map(ctm::PaneId::get),
        });
        for pane in &on {
            self.fdc3_tell(*pane, &told);
        }
        let topic = format!("fdc3.context.{channel}");
        if self.kernel.heard(&topic) {
            self.publish(&topic, told, None);
        }
        on.into_iter().map(ctm::PaneId::get).collect()
    }

    /// Tells `handler` `told`: a pane as [`Self::fdc3_tell`] does, an
    /// app on `fdc3.app.NAME`.
    fn fdc3_tell_handler(&mut self, handler: &Handler, told: &Value) {
        match handler {
            Handler::Pane(pane) => {
                if let Ok(pane) = self.pane(Some(*pane)) {
                    self.fdc3_tell(pane, told);
                }
            }
            Handler::App(app) => self.publish(&format!("fdc3.app.{app}"), told.clone(), None),
        }
    }

    /// Tells pane `pane` `told` (a `kind`: context or intent): on its
    /// `events` stream, its component when it takes them, the bus.
    fn fdc3_tell(&mut self, pane: ctm::PaneId, told: &Value) {
        let mut event = told.clone();
        event["event"] = json!("fdc3");
        event["pane"] = json!(pane.get());
        if let Some(report) = self.manager.pane_report(pane) {
            if let Some(terminal) = report["terminal"].as_u64() {
                self.shell.streams.event(terminal, &event);
            }
            if report["fdc3"].as_bool() == Some(true) {
                // Refused only by a pane that does not take it: told already.
                let _ = self.manager.pane_run(pane, &format!("fdc3 {event}"));
            }
        }
        let topic = format!("fdc3.pane.{}", pane.get());
        if self.kernel.heard(&topic) {
            self.publish(&topic, event, None);
        }
    }

    /// The panes put on a channel since the last turn are told its
    /// newest context, as FDC3's joining does. A turn with none changed
    /// takes an empty list and does no more.
    pub(super) fn fdc3_channel_changes(&mut self) {
        for (pane, channel) in self.manager.take_channel_changes() {
            let Some(channel) = channel else { continue };
            if let Some(context) = self.fdc3.context(&channel, None).cloned() {
                let told = json!({ "kind": "context", "channel": channel, "context": context, "from": Value::Null });
                self.fdc3_tell(pane, &told);
            }
        }
    }

    /// What a pane's component asked of the agent (a table's row picked,
    /// an action's intent): as the method, from that pane. How a raise
    /// went is told to the pane's source (`raised`, or `unraised` and
    /// why: the source handles its action itself, as with no agent); one
    /// several handlers take is said to the person too, until there is a
    /// chooser. A broadcast from a pane on no channel is nothing.
    pub(super) fn fdc3_from_pane(&mut self, pane: u32, method: &str, mut params: Value) {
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
                json!({ "event": "fdc3", "kind": "raised", "id": answer["id"], "handler": answer["handler"] })
            }
            Err(why) => {
                if why.starts_with(crate::fdc3::SEVERAL) {
                    let _ =
                        self.post_notice("info", Some("FDC3".to_owned()), &why, Some(id), "fdc3");
                }
                json!({ "event": "fdc3", "kind": "unraised", "intent": params["intent"], "why": why })
            }
        };
        if let Some(terminal) = self.terminal_of(id) {
            self.shell.streams.event(terminal, &event);
        }
    }
}
