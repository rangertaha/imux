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

use crate::fdc3::{ChannelChange, Handler, Raise, type_of};

/// What a handler chooser tells the session: the handler picked, or
/// none. Never a method a caller may name (it is not `fdc3.`).
const CHOSEN: &str = "chooser.fdc3";

/// The chooser of the handler of a raise several take.
struct HandlerChooser {
    id: u64,
    title: String,
    rows: Vec<i3tui_tiles::Choice>,
    shell: std::sync::Arc<crate::shell::Shell>,
    /// Whether one was picked: closed without, the raise comes to
    /// nothing.
    picked: bool,
}

impl HandlerChooser {
    fn tell(&self, handler: &Value) {
        self.shell.push(crate::shell::TermEvent::Fdc3 {
            pane: 0,
            method: CHOSEN,
            params: json!({ "id": self.id, "handler": handler }),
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
        if let Some(handler) = ids.first().and_then(|id| serde_json::from_str(id).ok()) {
            self.picked = true;
            self.tell(&handler);
        }
        i3tui_tiles::Outcome::Handled
    }
}

impl Drop for HandlerChooser {
    fn drop(&mut self) {
        if !self.picked {
            self.tell(&Value::Null);
        }
    }
}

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
                let new_type = self
                    .fdc3
                    .context(&channel, None)
                    .is_none_or(|last| last["type"].as_str() != Some(kind.as_str()));
                self.fdc3.broadcast(&channel, context.clone())?;
                let told = self.fdc3_deliver(&channel, from, &context);
                // Shown only by type: the same type again changes nothing.
                if new_type {
                    self.fdc3_view();
                }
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
            "fdc3.channel.load" | "fdc3.channel.reset" => {
                self.control_fdc3_channels_kept(method, params)
            }
            channels if channels.starts_with("fdc3.channel.") => {
                self.control_fdc3_channels(channels, params)
            }
            _ => self.control_fdc3_intents(method, params),
        }
    }

    /// The `fdc3.channel.*` methods: a channel added, edited, deleted.
    fn control_fdc3_channels(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let text = |key: &str| imux_kernel::params::text(params, key);
        let colour = || {
            text("colour")?
                .map(|colour| i3tui_tiles::channel_colour(colour.trim()))
                .transpose()
        };
        let change = match method {
            "fdc3.channel.add" => {
                let id = text("channel")?.ok_or("fdc3.channel.add needs \"channel\"")?;
                ChannelChange::Add(i3tui_tiles::ChannelDef {
                    id: id.trim().to_owned(),
                    name: text("name")?.unwrap_or_default().trim().to_owned(),
                    colour: colour()?.unwrap_or(i3tui_tiles::Rgb(0x88, 0x88, 0x88)),
                    description: text("description")?.unwrap_or_default(),
                })
            }
            "fdc3.channel.edit" => ChannelChange::Edit {
                id: self.fdc3_channel_named(
                    &text("channel")?.ok_or("fdc3.channel.edit needs \"channel\"")?,
                )?,
                name: text("name")?.map(|name| name.trim().to_owned()),
                colour: colour()?,
                description: text("description")?,
            },
            "fdc3.channel.remove" => ChannelChange::Remove(self.fdc3_channel_named(
                &text("channel")?.ok_or("fdc3.channel.remove needs \"channel\"")?,
            )?),
            other => return Err(format!("no method {other}")),
        };
        let manager = &self.manager;
        self.fdc3
            .change_channels(|| manager.config().starting_channels(), change)?;
        self.fdc3_channels_changed(true);
        Ok(self.fdc3_channels())
    }

    /// `fdc3.channel.load` (the store's channels, as it starts) and
    /// `fdc3.channel.reset` (the config's again).
    fn control_fdc3_channels_kept(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        if method == "fdc3.channel.reset" {
            self.fdc3.reset_channels();
            self.fdc3_channels_changed(true);
            return Ok(self.fdc3_channels());
        }
        let kept: Vec<i3tui_tiles::ChannelDef> = params["channels"]
            .as_array()
            .ok_or("fdc3.channel.load needs \"channels\", a list")?
            .iter()
            .map(|channel| {
                let text = |key: &str| channel[key].as_str().unwrap_or_default().to_owned();
                i3tui_tiles::ChannelDef {
                    id: text("id"),
                    name: text("name"),
                    colour: i3tui_tiles::channel_colour(&text("colour"))
                        .unwrap_or(i3tui_tiles::Rgb(0x88, 0x88, 0x88)),
                    description: text("description"),
                }
            })
            .collect();
        let taken = self.fdc3.load_channels(kept);
        // Not taken (the session changed its own first): its own said
        // again, for the store to keep.
        self.fdc3_channels_changed(!taken);
        Ok(json!({ "taken": taken }))
    }

    /// The channels changed: drawn so, every pane on one no longer
    /// defined (deleted, or gone with a reset or a load) off it and its
    /// contexts forgotten, the channels panes filled, and (`save`) the
    /// list said on `fdc3.channels.saved` for the store to keep (empty:
    /// the config's).
    fn fdc3_channels_changed(&mut self, save: bool) {
        let manager = &self.manager;
        let channels = self.fdc3.channels(|| manager.config().starting_channels());
        let defined: std::collections::HashSet<&str> =
            channels.iter().map(|channel| channel.id.as_str()).collect();
        self.fdc3.keep_contexts_of(&defined);
        for pane in self.manager.all_panes() {
            if self
                .manager
                .pane_channel(pane)
                .is_some_and(|on| !defined.contains(on))
            {
                self.manager.set_pane_channel(pane, None);
            }
        }
        let looks = channels
            .iter()
            .map(|channel| i3tui_tiles::ChannelLook {
                id: channel.id.clone(),
                name: channel.name.clone(),
                colour: channel.colour,
            })
            .collect();
        self.manager.set_channels(looks);
        self.fdc3_view();
        if save && self.kernel.heard("fdc3.channels.saved") {
            let saved: Vec<Value> = if self.fdc3.own_channels() {
                self.fdc3_channels()["channels"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            self.publish("fdc3.channels.saved", json!({ "channels": saved }), None);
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
                self.fdc3.add(handler.clone(), &intent, contexts.clone())?;
                // Raises that waited for a handler started for them.
                for (id, intent, context, from) in self.fdc3.launched(&handler, &intent, &contexts)
                {
                    self.fdc3_deliver_raise(id, &intent, &context, from, &handler);
                }
                self.fdc3_view();
                Ok(json!({ "handler": handler.json(), "intent": intent }))
            }
            "fdc3.intent.remove" => {
                let handler = self.fdc3_handler_declared(params)?;
                let removed = self.fdc3.remove(&handler, text("intent")?.as_deref());
                if removed > 0 {
                    self.fdc3_view();
                }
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
        let from = self.fdc3_pane(params).ok().map(i3tui_tiles::PaneId::get);
        // None takes it: what the config says to start for it, if any.
        let kind = type_of(&context)?;
        if target.is_none()
            && self
                .fdc3
                .handlers(Some(&intent), Some(kind), &alive)
                .is_empty()
            && let Some(run) = self
                .manager
                .config()
                .intent_launcher(&intent, kind)
                .map(|launcher| launcher.run.clone())
        {
            return self.fdc3_launch(&intent, &context, from, &run);
        }
        let (id, raise) = self
            .fdc3
            .raise(&intent, &context, target.as_ref(), from, &alive)?;
        match raise {
            Raise::To(handler) => {
                let told = json!({
                    "kind": "intent", "id": id, "intent": intent, "context": context, "from": from,
                });
                self.fdc3_tell_handler(&handler, &told);
                Ok(json!({ "id": id, "intent": intent, "handler": handler.json() }))
            }
            Raise::Choose(choices) => {
                let rows = self.fdc3_choices(&choices);
                let kind = type_of(&context).unwrap_or_default().to_owned();
                self.manager.choose(Box::new(HandlerChooser {
                    id,
                    title: format!("{intent} with {kind}: which handler?"),
                    rows,
                    shell: std::sync::Arc::clone(&self.shell),
                    picked: false,
                }));
                Ok(json!({ "id": id, "intent": intent, "handler": Value::Null, "choosing": true }))
            }
        }
    }

    /// Raise of `intent` with `context` (from pane `from`) that no handler
    /// takes, the config's `intent` block saying to `run` one: started
    /// in a pane beside the raiser, on its channel and in its folder
    /// (or a raise more waits on one already starting), the raise told
    /// to it once it declares the intent.
    fn fdc3_launch(
        &mut self,
        intent: &str,
        context: &Value,
        from: Option<u32>,
        run: &str,
    ) -> Result<Value, String> {
        let open = self.open_panes();
        let pane = match self.fdc3.starting(run, &open) {
            Some(crate::fdc3::Starting::Waiting(pane)) => pane,
            Some(crate::fdc3::Starting::Failed(pane)) => {
                return Err(format!(
                    "the handler for {intent} started in pane {pane} (`{run}`) never declared it within {} s: close pane {pane} to start it again",
                    crate::fdc3::LAUNCH_WAIT.as_secs()
                ));
            }
            None => {
                let raiser = from.and_then(|from| self.pane(Some(from)).ok());
                let spawn = crate::term::Spawn {
                    command: crate::shell::script(run),
                    cwd: raiser.and_then(|raiser| self.manager.pane_cwd(raiser)),
                    name: Some(intent.to_owned()),
                    ..crate::term::Spawn::default()
                };
                let opened =
                    self.open_called(crate::term::NAME, &spawn.to_saved(), raiser, false)?;
                let channel = raiser
                    .and_then(|raiser| self.manager.pane_channel(raiser))
                    .map(str::to_owned);
                if channel.is_some() {
                    self.manager.set_pane_channel(opened, channel);
                }
                self.fdc3.start(run, opened.get(), &open);
                opened.get()
            }
        };
        let id = self.fdc3.launch(intent, context, from, pane)?;
        Ok(json!({ "id": id, "intent": intent, "handler": Value::Null, "launching": pane }))
    }

    /// The rows a chooser offers `choices` as: a pane by its title, its
    /// number and channel; an app by its name.
    fn fdc3_choices(&self, choices: &[Handler]) -> Vec<i3tui_tiles::Choice> {
        choices
            .iter()
            .map(|handler| {
                let (label, note, chip) = match handler {
                    Handler::Pane(number) => {
                        let pane = self.pane(Some(*number)).ok();
                        let title = pane
                            .and_then(|pane| self.manager.pane_title(pane))
                            .unwrap_or_else(|| format!("pane {number}"));
                        let channel = pane
                            .and_then(|pane| self.manager.pane_channel(pane))
                            .and_then(|id| {
                                self.manager
                                    .channels()
                                    .iter()
                                    .find(|look| look.id == id)
                                    .map(|look| look.name.clone())
                            })
                            .unwrap_or_default();
                        (title, format!("pane {number}"), channel)
                    }
                    Handler::App(app) => (app.clone(), "app".to_owned(), String::new()),
                };
                i3tui_tiles::Choice {
                    id: handler.json().to_string(),
                    label,
                    note,
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip,
                }
            })
            .collect()
    }

    /// The person chose `handler` (as JSON) for raise `id`, or none: the
    /// handler told, the pane it came from told how it went.
    fn fdc3_chose(&mut self, id: u64, handler: Option<&Value>) {
        let Some(handler) = handler.and_then(Handler::of) else {
            self.fdc3.unchosen(id);
            return;
        };
        let Ok((intent, context, from)) = self.fdc3.chosen(id, handler.clone()) else {
            return;
        };
        self.fdc3_deliver_raise(id, &intent, &context, from, &handler);
    }

    /// Raise `id` of `intent` with `context`, its handler found after it
    /// was answered (chosen, or started for it): told to `handler`, and
    /// the pane it came from told who took it.
    fn fdc3_deliver_raise(
        &mut self,
        id: u64,
        intent: &str,
        context: &Value,
        from: Option<u32>,
        handler: &Handler,
    ) {
        let told = json!({
            "kind": "intent", "id": id, "intent": intent, "context": context, "from": from,
        });
        self.fdc3_tell_handler(handler, &told);
        if let Some(terminal) = from
            .and_then(|from| self.pane(Some(from)).ok())
            .and_then(|from| self.terminal_of(from))
        {
            let event =
                json!({ "event": "fdc3", "kind": "raised", "id": id, "handler": handler.json() });
            self.shell.streams.event(terminal, &event);
        }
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

    /// The channels, each with the panes on it and the type of the last
    /// context broadcast on it.
    fn fdc3_channels(&self) -> Value {
        let panes = self.manager.all_panes();
        let channels: Vec<Value> = self
            .fdc3
            .channels(|| self.manager.config().starting_channels())
            .into_iter()
            .map(|channel| {
                let on: Vec<u32> = panes
                    .iter()
                    .filter(|pane| self.manager.pane_channel(**pane) == Some(channel.id.as_str()))
                    .map(|pane| pane.get())
                    .collect();
                let i3tui_tiles::Rgb(red, green, blue) = channel.colour;
                json!({
                    "id": channel.id,
                    "name": channel.name,
                    "colour": format!("#{red:02x}{green:02x}{blue:02x}"),
                    "description": channel.description,
                    "panes": on,
                    "last": self.fdc3.context(&channel.id, None).map(|context| &context["type"]),
                })
            })
            .collect();
        json!({ "channels": channels })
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
        let view = crate::fdc3_pane::view(&self.fdc3_channels(), self.fdc3.declared(), &|pane| {
            self.fdc3_pane_label(pane)
        });
        let line = format!("view {view}");
        for pane in views {
            // Refused only by a pane gone since.
            let _ = self.manager.pane_run(pane, &line);
        }
    }

    /// Pane `number` as a person knows it: its title and number.
    fn fdc3_pane_label(&self, number: u32) -> String {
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

    /// The handler a call names: `app`, else a pane as
    /// [`Self::fdc3_pane`] finds it.
    fn fdc3_handler(&self, params: &Value) -> Result<Handler, String> {
        match imux_kernel::params::text(params, "app")? {
            Some(app) if !app.is_empty() => Ok(Handler::App(app)),
            _ => self.fdc3_pane(params).map(|pane| Handler::Pane(pane.get())),
        }
    }

    /// The handler a call names as it was declared: `app`, or `pane` by
    /// its number whether it is open or has closed (its intents, left
    /// behind, are taken away by it), else as [`Self::fdc3_handler`]
    /// finds it.
    fn fdc3_handler_declared(&self, params: &Value) -> Result<Handler, String> {
        let app = imux_kernel::params::text(params, "app")?;
        match imux_kernel::params::pane(params.get("pane"))? {
            Some(pane) if app.is_none_or(|app| app.is_empty()) => Ok(Handler::Pane(pane)),
            _ => self.fdc3_handler(params),
        }
    }

    /// `context`, broadcast on `channel`, told to every pane on it but
    /// `from`, and on `fdc3.context.CHANNEL`: the panes told.
    fn fdc3_deliver(
        &mut self,
        channel: &str,
        from: Option<i3tui_tiles::PaneId>,
        context: &Value,
    ) -> Vec<u32> {
        let on: Vec<i3tui_tiles::PaneId> = self
            .manager
            .all_panes()
            .into_iter()
            .filter(|pane| Some(*pane) != from && self.manager.pane_channel(*pane) == Some(channel))
            .collect();
        let told = json!({
            "kind": "context", "channel": channel, "context": context,
            "from": from.map(i3tui_tiles::PaneId::get),
        });
        for pane in &on {
            self.fdc3_tell(*pane, &told);
        }
        let topic = format!("fdc3.context.{channel}");
        if self.kernel.heard(&topic) {
            self.publish(&topic, told, None);
        }
        on.into_iter().map(i3tui_tiles::PaneId::get).collect()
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
    fn fdc3_tell(&mut self, pane: i3tui_tiles::PaneId, told: &Value) {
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
        let changes = self.manager.take_channel_changes();
        if changes.is_empty() {
            return;
        }
        self.fdc3_view();
        for (pane, channel) in changes {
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
    /// several handlers take is chosen by the person first. A broadcast
    /// from a pane on no channel is nothing. A channels pane's wants and a
    /// chooser's answer come here as well, by names no caller may use.
    pub(super) fn fdc3_from_pane(&mut self, pane: u32, method: &str, mut params: Value) {
        // A chooser's answer: never a method anyone may call.
        if method == crate::fdc3_pane::VIEWED {
            self.fdc3_viewed(pane, &params);
            return;
        }
        if method == CHOSEN {
            if let Some(id) = params["id"].as_u64() {
                self.fdc3_chose(
                    id,
                    params.get("handler").filter(|handler| !handler.is_null()),
                );
            }
            return;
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
                    "handler": answer["handler"], "choosing": answer["choosing"] == true,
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
