//! The FDC3 desktop agent: what the session keeps of context channels
//! and intents. Pure: the server asks it, and does the delivering
//! (`server.rs`, `control_fdc3`).
//!
//! - **Context**: a pane on a channel broadcasts a context (a JSON object
//!   with a `type`, `fdc3.instrument`, …); the agent keeps the newest of
//!   each type per channel, and every other pane on the channel is told.
//! - **Intents**: a handler (a pane, or an app: a service or script by
//!   name) declares the intents it takes, and for which context types;
//!   a raise finds the handler, is told to it, and is answered at once
//!   with its id (FDC3's `IntentResolution`); the handler's result comes
//!   later (`fdc3.result`), kept for the raiser to ask for.
//!
//! - **Channels**: the config's (else FDC3's eight) until one is added,
//!   edited or deleted (`fdc3.channel.*`, the channels pane); from then
//!   the session's own list.
//!
//! Nothing here runs until a method is called: a session that does not
//! use FDC3 pays nothing for it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The most context types kept per channel: the oldest go.
const MOST_TYPES: usize = 64;

/// The most handlers declared: past it, more are refused.
const MOST_HANDLERS: usize = 1024;

/// The most raises whose results are kept, and for how long.
const MOST_RAISES: usize = 256;
const RAISE_KEPT: Duration = Duration::from_secs(600);

/// How long a raise waits for the handler started for it (the
/// config's `intent` block) to declare the intent.
pub(crate) const LAUNCH_WAIT: Duration = Duration::from_secs(30);

/// The biggest context taken, as JSON text.
const BIGGEST_CONTEXT: usize = 1 << 20;

/// Who handles an intent.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Handler {
    /// A pane, by number: told on its `events` stream, its component
    /// and the bus topic `fdc3.pane.N`.
    Pane(u32),
    /// A service or a script, by name: told on `fdc3.app.NAME`.
    App(String),
}

impl Handler {
    /// Read back from its JSON (`{"pane": N}`, `{"app": NAME}`).
    pub(crate) fn of(json: &Value) -> Option<Self> {
        if let Some(pane) = json["pane"].as_u64() {
            return u32::try_from(pane).ok().map(Self::Pane);
        }
        json["app"].as_str().map(|app| Self::App(app.to_owned()))
    }

    /// As JSON: `{"pane": N}` or `{"app": NAME}`.
    pub(crate) fn json(&self) -> Value {
        match self {
            Self::Pane(pane) => json!({ "pane": pane }),
            Self::App(app) => json!({ "app": app }),
        }
    }
}

/// An intent a handler takes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Declared {
    pub(crate) handler: Handler,
    pub(crate) intent: String,
    /// The context types it takes: none, any.
    pub(crate) contexts: Vec<String>,
}

impl Declared {
    fn takes(&self, context: Option<&str>) -> bool {
        self.contexts.is_empty()
            || context.is_none_or(|context| self.contexts.iter().any(|taken| taken == context))
    }

    pub(crate) fn json(&self) -> Value {
        let mut told = self.handler.json();
        told["intent"] = json!(self.intent);
        told["contexts"] = json!(self.contexts);
        told
    }
}

/// An intent raised, its result when it comes.
#[derive(Debug, Clone)]
struct Raised {
    intent: String,
    /// Its handler; none while the person chooses one.
    handler: Option<Handler>,
    /// While choosing: those to choose from, the context and the pane
    /// it was raised from, to tell the one chosen.
    choosing: Option<Choosing>,
    /// While the handler started for it comes up: the pane it runs in,
    /// the context and the pane it was raised from.
    launching: Option<Launching>,
    at: Instant,
    result: Option<Value>,
    /// Why it came to nothing (no handler chosen).
    error: Option<String>,
}

/// A raise waiting for the person to choose its handler.
#[derive(Debug, Clone)]
struct Choosing {
    choices: Vec<Handler>,
    context: Value,
    from: Option<u32>,
}

/// A raise waiting for the handler started for it to declare its intent.
#[derive(Debug, Clone)]
struct Launching {
    pane: u32,
    kind: String,
    context: Value,
    from: Option<u32>,
}

/// A raise told to its handler: its id, intent, context and the pane it
/// was raised from.
pub(crate) type Delivery = (u64, String, Value, Option<u32>);

/// Where a raise goes: to its handler, or to the person to choose one.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Raise {
    To(Handler),
    Choose(Vec<Handler>),
}

/// The agent.
#[derive(Debug, Default)]
pub(crate) struct Agent {
    /// Each channel's contexts: the newest of each type, newest last.
    current: HashMap<String, VecDeque<Value>>,
    declared: Vec<Declared>,
    raised: HashMap<u64, Raised>,
    next: u64,
    /// The channels, once the session changed them: until then, the
    /// config's.
    channels: Option<Vec<i3tui_tiles::ChannelDef>>,
    /// The handlers started for raises no one took, by the command the
    /// config's `intent` block runs: one each, never a second started
    /// while it starts, nor a pane more for each raise once it failed.
    started: HashMap<String, Started>,
}

/// A handler started for a raise ([`Agent::started`]).
#[derive(Debug, Clone, Copy)]
struct Started {
    pane: u32,
    at: Instant,
}

/// A handler started for an `intent` block, as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Starting {
    /// Starting in this pane, within [`LAUNCH_WAIT`]: a raise more waits
    /// on it.
    Waiting(u32),
    /// Started in this pane, which never declared the intent in time:
    /// nothing more is started till it is closed.
    Failed(u32),
}

/// A change to the channels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ChannelChange {
    /// A channel added, after the others.
    Add(i3tui_tiles::ChannelDef),
    /// A channel's name, colour or description, those given.
    Edit {
        id: String,
        name: Option<String>,
        colour: Option<i3tui_tiles::Rgb>,
        description: Option<String>,
    },
    /// A channel deleted, with its contexts.
    Remove(String),
}

/// The longest channel id and name.
const LONGEST_CHANNEL: usize = 64;

/// A channel's id or name, checked.
fn channel_word(what: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("a channel's {what} is not empty"));
    }
    if text.chars().count() > LONGEST_CHANNEL {
        return Err(format!(
            "a channel's {what} is at most {LONGEST_CHANNEL} characters"
        ));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("a channel's {what} has no control characters"));
    }
    Ok(())
}

/// The longest channel description.
const LONGEST_DESCRIPTION: usize = 256;

/// A channel's description, checked as its name is, but for being
/// empty: one line, not too long.
fn channel_description(text: &str) -> Result<(), String> {
    if text.chars().count() > LONGEST_DESCRIPTION {
        return Err(format!(
            "a channel's description is at most {LONGEST_DESCRIPTION} characters"
        ));
    }
    if text.chars().any(char::is_control) {
        return Err("a channel's description has no control characters".to_owned());
    }
    Ok(())
}

/// A context's type, checked: a JSON object with a `type` string.
pub(crate) fn type_of(context: &Value) -> Result<&str, String> {
    let kind = context
        .as_object()
        .and_then(|object| object.get("type"))
        .and_then(Value::as_str)
        .ok_or("a context is a JSON object with a \"type\" (\"fdc3.instrument\")")?;
    if kind.is_empty() {
        return Err("a context's type is not empty".to_owned());
    }
    if context.to_string().len() > BIGGEST_CONTEXT {
        return Err(format!(
            "a context of more than {} MiB",
            BIGGEST_CONTEXT >> 20
        ));
    }
    Ok(kind)
}

impl Agent {
    /// Context `context` broadcast on `channel`: kept as the channel's
    /// newest of its type.
    pub(crate) fn broadcast(&mut self, channel: &str, context: Value) -> Result<(), String> {
        let kind = type_of(&context)?.to_owned();
        let kept = self.current.entry(channel.to_owned()).or_default();
        kept.retain(|seen| seen["type"].as_str() != Some(kind.as_str()));
        if kept.len() >= MOST_TYPES {
            kept.pop_front();
        }
        kept.push_back(context);
        Ok(())
    }

    /// The channel's newest context, of type `kind` if named (FDC3's
    /// `getCurrentContext`).
    pub(crate) fn context(&self, channel: &str, kind: Option<&str>) -> Option<&Value> {
        let kept = self.current.get(channel)?;
        match kind {
            Some(kind) => kept
                .iter()
                .rev()
                .find(|seen| seen["type"].as_str() == Some(kind)),
            None => kept.back(),
        }
    }

    /// `handler` takes `intent`, for `contexts` (none: any). Declared
    /// again, its context types are replaced.
    pub(crate) fn add(
        &mut self,
        handler: Handler,
        intent: &str,
        contexts: Vec<String>,
    ) -> Result<(), String> {
        if intent.is_empty() {
            return Err("an intent has a name (\"ViewChart\")".to_owned());
        }
        if let Some(known) = self
            .declared
            .iter_mut()
            .find(|known| known.handler == handler && known.intent == intent)
        {
            known.contexts = contexts;
            return Ok(());
        }
        if self.declared.len() >= MOST_HANDLERS {
            return Err(format!("{MOST_HANDLERS} handlers declared already"));
        }
        self.declared.push(Declared {
            handler,
            intent: intent.to_owned(),
            contexts,
        });
        Ok(())
    }

    /// `handler` no longer takes `intent` (any, unnamed): how many went.
    pub(crate) fn remove(&mut self, handler: &Handler, intent: Option<&str>) -> usize {
        let before = self.declared.len();
        self.declared.retain(|known| {
            &known.handler != handler || intent.is_some_and(|intent| known.intent != intent)
        });
        before - self.declared.len()
    }

    /// The handlers of `intent` (any, unnamed) that take `context` (any
    /// type, unnamed), those `alive` says are still there.
    pub(crate) fn handlers(
        &self,
        intent: Option<&str>,
        context: Option<&str>,
        alive: impl Fn(&Handler) -> bool,
    ) -> Vec<&Declared> {
        self.declared
            .iter()
            .filter(|known| intent.is_none_or(|intent| known.intent == intent))
            .filter(|known| known.takes(context))
            .filter(|known| alive(&known.handler))
            .collect()
    }

    /// The intents `context` can be raised with, each once.
    pub(crate) fn intents_for(
        &self,
        context: &str,
        alive: impl Fn(&Handler) -> bool,
    ) -> Vec<String> {
        let mut names: Vec<String> = self
            .handlers(None, Some(context), alive)
            .into_iter()
            .map(|known| known.intent.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Raises `intent` with `context` (from pane `from`): to `target` if
    /// named, else to its one handler, else to the one the person
    /// chooses among several. Its id, and where it goes; refused with
    /// why when none takes it.
    pub(crate) fn raise(
        &mut self,
        intent: &str,
        context: &Value,
        target: Option<&Handler>,
        from: Option<u32>,
        alive: impl Fn(&Handler) -> bool,
    ) -> Result<(u64, Raise), String> {
        let kind = type_of(context)?;
        let found = self.handlers(Some(intent), Some(kind), alive);
        let raise = match (target, found.as_slice()) {
            (_, []) => return Err(format!("no handler takes {intent} with {kind}")),
            (Some(target), found) => Raise::To(
                found
                    .iter()
                    .find(|known| &known.handler == target)
                    .map(|known| known.handler.clone())
                    .ok_or_else(|| {
                        format!("{} does not take {intent} with {kind}", target.json())
                    })?,
            ),
            (None, [one]) => Raise::To(one.handler.clone()),
            (None, several) => {
                let mut choices: Vec<Handler> =
                    several.iter().map(|known| known.handler.clone()).collect();
                choices.dedup();
                Raise::Choose(choices)
            }
        };
        self.forget_old();
        self.next += 1;
        let (handler, choosing) = match &raise {
            Raise::To(handler) => (Some(handler.clone()), None),
            Raise::Choose(choices) => (
                None,
                Some(Choosing {
                    choices: choices.clone(),
                    context: context.clone(),
                    from,
                }),
            ),
        };
        self.raised.insert(
            self.next,
            Raised {
                intent: intent.to_owned(),
                handler,
                choosing,
                launching: None,
                at: Instant::now(),
                result: None,
                error: None,
            },
        );
        Ok((self.next, raise))
    }

    /// The handler the `intent` block that runs `run` started, its pane
    /// one of `open`: whatever type of context it was started for, a
    /// raise more waits on it, never a second started.
    pub(crate) fn starting(&self, run: &str, open: &HashSet<u32>) -> Option<Starting> {
        let started = self
            .started
            .get(run)
            .filter(|started| open.contains(&started.pane))?;
        Some(if started.at.elapsed() < LAUNCH_WAIT {
            Starting::Waiting(started.pane)
        } else {
            Starting::Failed(started.pane)
        })
    }

    /// The `intent` block that runs `run` started its handler in pane
    /// `pane`. Those whose panes are no longer `open` are forgotten.
    pub(crate) fn start(&mut self, run: &str, pane: u32, open: &HashSet<u32>) {
        self.started
            .retain(|_, started| open.contains(&started.pane));
        self.started.insert(
            run.to_owned(),
            Started {
                pane,
                at: Instant::now(),
            },
        );
    }

    /// Raises `intent` with `context` (from pane `from`) for the handler
    /// being started in pane `pane`: its id. Told to the handler once it
    /// declares the intent ([`Agent::launched`]); after [`LAUNCH_WAIT`]
    /// without, it comes to nothing.
    pub(crate) fn launch(
        &mut self,
        intent: &str,
        context: &Value,
        from: Option<u32>,
        pane: u32,
    ) -> Result<u64, String> {
        let kind = type_of(context)?.to_owned();
        self.forget_old();
        self.next += 1;
        self.raised.insert(
            self.next,
            Raised {
                intent: intent.to_owned(),
                handler: None,
                choosing: None,
                launching: Some(Launching {
                    pane,
                    kind,
                    context: context.clone(),
                    from,
                }),
                at: Instant::now(),
                result: None,
                error: None,
            },
        );
        Ok(self.next)
    }

    /// `handler` declared `intent` for `contexts` (none: any): the raises
    /// waiting on a handler started for it that it takes, now its, to
    /// tell it.
    pub(crate) fn launched(
        &mut self,
        handler: &Handler,
        intent: &str,
        contexts: &[String],
    ) -> Vec<Delivery> {
        let mut told: Vec<Delivery> = self
            .raised
            .iter_mut()
            .filter(|(_, raised)| raised.intent == intent && raised.at.elapsed() < LAUNCH_WAIT)
            .filter_map(|(id, raised)| {
                let launching = raised.launching.take_if(|launching| {
                    contexts.is_empty() || contexts.contains(&launching.kind)
                })?;
                raised.handler = Some(handler.clone());
                Some((
                    *id,
                    raised.intent.clone(),
                    launching.context,
                    launching.from,
                ))
            })
            .collect();
        told.sort_by_key(|(id, ..)| *id);
        // Started and taking its raises: no longer starting.
        if let (Handler::Pane(pane), false) = (handler, told.is_empty()) {
            self.started.retain(|_, started| started.pane != *pane);
        }
        told
    }

    /// The person chose `handler` for raise `id`: its intent, context and
    /// the pane it came from, to tell the handler. Refused when it waits
    /// for no choice, or `handler` was not among those offered.
    pub(crate) fn chosen(
        &mut self,
        id: u64,
        handler: Handler,
    ) -> Result<(String, Value, Option<u32>), String> {
        let raised = self
            .raised
            .get_mut(&id)
            .ok_or_else(|| format!("no intent raised as {id} (or long ago)"))?;
        let choosing = raised
            .choosing
            .take_if(|choosing| choosing.choices.contains(&handler))
            .ok_or_else(|| format!("intent {id} waits for no such choice"))?;
        raised.handler = Some(handler);
        Ok((raised.intent.clone(), choosing.context, choosing.from))
    }

    /// The person chose no handler for raise `id`: it comes to nothing,
    /// said to whoever waits for it.
    pub(crate) fn unchosen(&mut self, id: u64) {
        if let Some(raised) = self.raised.get_mut(&id)
            && raised.choosing.take().is_some()
        {
            raised.error = Some("no handler was chosen".to_owned());
        }
    }

    /// Raise `id`'s result, from its handler.
    pub(crate) fn result(&mut self, id: u64, result: Value) -> Result<&str, String> {
        let raised = self
            .raised
            .get_mut(&id)
            .ok_or_else(|| format!("no intent raised as {id} (or long ago)"))?;
        if raised.result.is_some() {
            return Err(format!("intent {id} has its result already"));
        }
        if raised.handler.is_none() {
            return Err(format!("intent {id} has no handler yet"));
        }
        raised.result = Some(result);
        Ok(&raised.intent)
    }

    /// Raise `id` as it stands: its intent, handler, and result if come.
    pub(crate) fn raised(&self, id: u64) -> Option<Value> {
        let raised = self.raised.get(&id)?;
        let error = raised.error.clone().or_else(|| {
            raised
                .launching
                .as_ref()
                .filter(|_| raised.at.elapsed() >= LAUNCH_WAIT)
                .map(|launching| {
                    format!(
                        "the handler started in pane {} never took {} within {} s",
                        launching.pane,
                        raised.intent,
                        LAUNCH_WAIT.as_secs()
                    )
                })
        });
        Some(json!({
            "id": id,
            "intent": raised.intent,
            "handler": raised.handler.as_ref().map(Handler::json),
            "choosing": raised.choosing.is_some(),
            "launching": raised.launching.as_ref().map(|launching| launching.pane),
            "result": raised.result,
            "done": raised.result.is_some() || error.is_some(),
            "error": error,
        }))
    }

    /// The channels: the session's, once changed, else `starting`'s.
    pub(crate) fn channels(
        &self,
        starting: impl FnOnce() -> Vec<i3tui_tiles::ChannelDef>,
    ) -> Vec<i3tui_tiles::ChannelDef> {
        self.channels.clone().unwrap_or_else(starting)
    }

    /// The channels changed by `change` (`starting` the ones before, if
    /// none were changed yet): the channels now.
    pub(crate) fn change_channels(
        &mut self,
        starting: impl FnOnce() -> Vec<i3tui_tiles::ChannelDef>,
        change: ChannelChange,
    ) -> Result<&[i3tui_tiles::ChannelDef], String> {
        let mut channels = self.channels(starting);
        let found = |channels: &[i3tui_tiles::ChannelDef], id: &str| {
            channels
                .iter()
                .position(|channel| channel.id == id)
                .ok_or_else(|| format!("no channel {id} (fdc3.channels lists them)"))
        };
        match change {
            ChannelChange::Add(mut channel) => {
                channel_word("id", &channel.id)?;
                if channel.name.trim().is_empty() {
                    channel.name.clone_from(&channel.id);
                }
                channel_word("name", &channel.name)?;
                channel_description(&channel.description)?;
                if channels.iter().any(|seen| seen.id == channel.id) {
                    return Err(format!("there is a channel {} already", channel.id));
                }
                if channels.len() >= i3tui_tiles::MOST_CHANNELS {
                    return Err(format!("at most {} channels", i3tui_tiles::MOST_CHANNELS));
                }
                channels.push(channel);
            }
            ChannelChange::Edit {
                id,
                name,
                colour,
                description,
            } => {
                let at = found(&channels, &id)?;
                if let Some(name) = &name {
                    channel_word("name", name)?;
                }
                if let Some(description) = &description {
                    channel_description(description)?;
                }
                let channel = &mut channels[at];
                if let Some(name) = name {
                    channel.name = name;
                }
                if let Some(colour) = colour {
                    channel.colour = colour;
                }
                if let Some(description) = description {
                    channel.description = description;
                }
            }
            ChannelChange::Remove(id) => {
                let at = found(&channels, &id)?;
                channels.remove(at);
                self.current.remove(&id);
            }
        }
        Ok(self.channels.insert(channels))
    }

    /// `kept` (the store's) as the channels, those that read, when the
    /// session has not changed its own: whether they were taken.
    pub(crate) fn load_channels(&mut self, kept: Vec<i3tui_tiles::ChannelDef>) -> bool {
        if self.channels.is_some() {
            return false;
        }
        let mut channels: Vec<i3tui_tiles::ChannelDef> = Vec::new();
        for channel in kept {
            // One that does not read is left out, the others kept.
            let before = channels.clone();
            if self
                .change_channels(|| before, ChannelChange::Add(channel))
                .is_ok()
            {
                channels = self.channels.take().unwrap_or_default();
            }
        }
        if channels.is_empty() {
            return false;
        }
        self.channels = Some(channels);
        true
    }

    /// The config's channels again, the session's forgotten.
    pub(crate) fn reset_channels(&mut self) {
        self.channels = None;
    }

    /// The contexts of every channel `defined` does not name forgotten:
    /// a channel gone (deleted, the config's again, the store's loaded)
    /// keeps none for a channel of its id made later.
    pub(crate) fn keep_contexts_of(&mut self, defined: &HashSet<&str>) {
        self.current.retain(|id, _| defined.contains(id.as_str()));
    }

    /// Whether the session's channels are its own (changed, or loaded).
    pub(crate) const fn own_channels(&self) -> bool {
        self.channels.is_some()
    }

    /// The intents declared, in the order they were.
    pub(crate) fn declared(&self) -> &[Declared] {
        &self.declared
    }

    /// The handlers `alive` says are gone, forgotten with their intents
    /// (a pane closed): asked when one is declared, never on a turn.
    pub(crate) fn forget_gone(&mut self, alive: impl Fn(&Handler) -> bool) {
        self.declared.retain(|known| alive(&known.handler));
    }

    fn forget_old(&mut self) {
        let now = Instant::now();
        self.raised
            .retain(|_, raised| now.duration_since(raised.at) < RAISE_KEPT);
        while self.raised.len() >= MOST_RAISES {
            let Some(oldest) = self
                .raised
                .iter()
                .min_by_key(|(_, raised)| raised.at)
                .map(|(id, _)| *id)
            else {
                break;
            };
            self.raised.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Agent, ChannelChange, Delivery, Handler, HashSet, Instant, LAUNCH_WAIT, MOST_TYPES, Raise,
        Starting,
    };
    use serde_json::{Value, json};

    fn channel(id: &str) -> i3tui_tiles::ChannelDef {
        i3tui_tiles::ChannelDef {
            id: id.to_owned(),
            name: String::new(),
            colour: i3tui_tiles::Rgb(1, 2, 3),
            description: String::new(),
        }
    }

    fn ids(channels: &[i3tui_tiles::ChannelDef]) -> Vec<&str> {
        channels.iter().map(|c| c.id.as_str()).collect()
    }

    #[test]
    fn channels_are_the_configs_until_changed_then_the_sessions() {
        let mut agent = Agent::default();
        let starting = || vec![channel("red"), channel("blue")];
        assert_eq!(ids(&agent.channels(starting)), ["red", "blue"]);
        let added = agent.change_channels(starting, ChannelChange::Add(channel("desk")));
        assert_eq!(added.map(ids), Ok(vec!["red", "blue", "desk"]));
        // Changed once, the config's no longer count.
        assert_eq!(ids(&agent.channels(Vec::new)), ["red", "blue", "desk"]);
        assert_eq!(agent.channels(Vec::new)[2].name, "desk", "named by its id");
        assert!(
            agent
                .change_channels(Vec::new, ChannelChange::Add(channel("red")))
                .is_err(),
            "ids are unique"
        );
        assert!(
            agent
                .change_channels(Vec::new, ChannelChange::Add(channel(" ")))
                .is_err()
        );
        let edit = ChannelChange::Edit {
            id: "blue".to_owned(),
            name: Some("Rates".to_owned()),
            colour: Some(i3tui_tiles::Rgb(9, 9, 9)),
            description: None,
        };
        assert!(agent.change_channels(Vec::new, edit).is_ok());
        let blue = &agent.channels(Vec::new)[1];
        assert_eq!(
            (blue.name.as_str(), blue.colour),
            ("Rates", i3tui_tiles::Rgb(9, 9, 9))
        );
        // A description as a name is checked, but that it may be empty.
        for description in ["two\nlines", &"x".repeat(257)] {
            let edit = ChannelChange::Edit {
                id: "blue".to_owned(),
                name: None,
                colour: None,
                description: Some(description.to_owned()),
            };
            assert!(
                agent.change_channels(Vec::new, edit).is_err(),
                "{description}"
            );
        }
        let edit = ChannelChange::Edit {
            id: "blue".to_owned(),
            name: None,
            colour: None,
            description: Some(String::new()),
        };
        assert!(agent.change_channels(Vec::new, edit).is_ok());
        let mut long = channel("long");
        long.description = "x".repeat(257);
        assert!(
            agent
                .change_channels(Vec::new, ChannelChange::Add(long))
                .is_err()
        );
        let edit = ChannelChange::Edit {
            id: "none".to_owned(),
            name: None,
            colour: None,
            description: None,
        };
        assert!(agent.change_channels(Vec::new, edit).is_err());
    }

    #[test]
    fn a_channel_deleted_takes_its_contexts() {
        let mut agent = Agent::default();
        assert!(agent.broadcast("red", instrument("AAPL")).is_ok());
        let removed =
            agent.change_channels(|| vec![channel("red")], ChannelChange::Remove("red".into()));
        assert_eq!(removed.map(ids), Ok(Vec::new()));
        assert_eq!(agent.context("red", None), None);
    }

    #[test]
    fn channels_no_longer_defined_keep_no_contexts() {
        let mut agent = Agent::default();
        for id in ["red", "desk"] {
            assert!(agent.broadcast(id, instrument("AAPL")).is_ok());
        }
        agent.keep_contexts_of(&HashSet::from(["red", "blue"]));
        assert!(agent.context("red", None).is_some());
        assert_eq!(agent.context("desk", None), None, "gone with its channel");
    }

    fn instrument(ticker: &str) -> serde_json::Value {
        json!({"type": "fdc3.instrument", "id": {"ticker": ticker}})
    }

    #[test]
    fn a_channel_keeps_the_newest_context_of_each_type() {
        let mut agent = Agent::default();
        assert!(
            agent.broadcast("red", json!({"id": 1})).is_err(),
            "a context has a type"
        );
        assert!(agent.broadcast("red", instrument("AAPL")).is_ok());
        assert!(
            agent
                .broadcast("red", json!({"type": "fdc3.contact", "name": "Ada"}))
                .is_ok()
        );
        assert!(agent.broadcast("red", instrument("MSFT")).is_ok());
        assert_eq!(
            agent.context("red", None),
            Some(&instrument("MSFT")),
            "the newest"
        );
        assert_eq!(
            agent
                .context("red", Some("fdc3.contact"))
                .map(|c| &c["name"]),
            Some(&json!("Ada"))
        );
        assert_eq!(agent.context("blue", None), None, "each channel its own");
        for n in 0..MOST_TYPES + 5 {
            assert!(
                agent
                    .broadcast("red", json!({"type": format!("t{n}")}))
                    .is_ok()
            );
        }
        assert_eq!(agent.current["red"].len(), MOST_TYPES, "bounded");
    }

    #[test]
    fn a_raise_goes_to_its_one_handler_or_the_one_named_and_its_result_is_kept() {
        let mut agent = Agent::default();
        let alive = |_: &Handler| true;
        let chart = Handler::Pane(4);
        assert!(
            agent
                .add(
                    chart.clone(),
                    "ViewChart",
                    vec!["fdc3.instrument".to_owned()]
                )
                .is_ok()
        );
        assert!(
            agent
                .raise(
                    "ViewChart",
                    &json!({"type": "fdc3.contact"}),
                    None,
                    None,
                    alive
                )
                .is_err_and(|why| why.contains("no handler")),
            "not for that type"
        );
        let Ok((id, Raise::To(handler))) =
            agent.raise("ViewChart", &instrument("AAPL"), None, None, alive)
        else {
            panic!("raised");
        };
        assert_eq!(handler, chart);
        assert_eq!(
            agent.raised(id).map(|r| r["done"].clone()),
            Some(json!(false))
        );
        assert_eq!(agent.result(id, json!({"ok": true})), Ok("ViewChart"));
        assert!(agent.result(id, json!(1)).is_err(), "once");
        assert_eq!(
            agent.raised(id).map(|r| r["result"]["ok"].clone()),
            Some(json!(true))
        );
    }

    #[test]
    fn a_raise_waits_for_the_handler_started_for_it() {
        let mut agent = Agent::default();
        let Ok(first) = agent.launch("ViewChart", &instrument("AAPL"), Some(3), 9) else {
            panic!("launched");
        };
        // A raise more waits on the same pane, whatever its type: one
        // block, one program started.
        let open: HashSet<u32> = [3, 9].into();
        agent.start("chart", 9, &open);
        assert_eq!(agent.starting("chart", &open), Some(Starting::Waiting(9)));
        assert_eq!(agent.starting("news", &open), None);
        assert_eq!(
            agent.starting("chart", &[3].into()),
            None,
            "its pane closed"
        );
        let Ok(second) = agent.launch("ViewChart", &instrument("MSFT"), None, 9) else {
            panic!("launched");
        };
        let Some(waiting) = agent.raised(first) else {
            panic!("kept");
        };
        assert_eq!(
            (&waiting["launching"], &waiting["done"], &waiting["handler"]),
            (&json!(9), &json!(false), &Value::Null)
        );
        // A handler of other types, or another intent, takes neither.
        let pane = Handler::Pane(9);
        assert_eq!(
            agent.launched(&pane, "ViewChart", &["fdc3.contact".to_owned()]),
            Vec::<Delivery>::new()
        );
        assert_eq!(
            agent.launched(&pane, "ViewNews", &[]),
            Vec::<Delivery>::new()
        );
        // Declared: both are its, in the order raised, each once.
        let told = agent.launched(&pane, "ViewChart", &["fdc3.instrument".to_owned()]);
        assert_eq!(
            told,
            vec![
                (first, "ViewChart".to_owned(), instrument("AAPL"), Some(3)),
                (second, "ViewChart".to_owned(), instrument("MSFT"), None),
            ]
        );
        assert_eq!(
            agent.launched(&pane, "ViewChart", &[]),
            Vec::<Delivery>::new(),
            "once"
        );
        assert_eq!(agent.starting("chart", &open), None, "started");
        assert_eq!(
            agent.raised(first).map(|raised| raised["handler"].clone()),
            Some(pane.json())
        );
        assert_eq!(agent.result(first, json!("charted")), Ok("ViewChart"));
        // One that never comes: the raise ends, said why, and is not
        // told to a handler declared too late.
        let Ok(late) = agent.launch("ViewNews", &instrument("IBM"), None, 11) else {
            panic!("launched");
        };
        let open: HashSet<u32> = [11].into();
        agent.start("news", 11, &open);
        if let (Some(raised), Some(started), Some(long_ago)) = (
            agent.raised.get_mut(&late),
            agent.started.get_mut("news"),
            Instant::now().checked_sub(LAUNCH_WAIT),
        ) {
            raised.at = long_ago;
            started.at = long_ago;
        }
        // Failed, its pane still open: nothing more started for it.
        assert_eq!(agent.starting("news", &open), Some(Starting::Failed(11)));
        let Some(ended) = agent.raised(late) else {
            panic!("kept");
        };
        assert_eq!(ended["done"], true);
        assert!(
            ended["error"]
                .as_str()
                .is_some_and(|why| why.contains("never took ViewNews")),
            "{ended}"
        );
        assert_eq!(
            agent.launched(&Handler::Pane(11), "ViewNews", &[]),
            Vec::<Delivery>::new()
        );
    }

    #[test]
    fn a_raise_two_take_waits_for_the_persons_choice() {
        let mut agent = Agent::default();
        let alive = |_: &Handler| true;
        let chart = Handler::Pane(4);
        let contexts = vec!["fdc3.instrument".to_owned()];
        assert!(agent.add(chart.clone(), "ViewChart", contexts).is_ok());
        let app = Handler::App("charts".to_owned());
        assert!(agent.add(app.clone(), "ViewChart", Vec::new()).is_ok());
        // Two take it: the person chooses; a result waits for the choice.
        let Ok((chosen, Raise::Choose(choices))) =
            agent.raise("ViewChart", &instrument("AAPL"), None, Some(7), alive)
        else {
            panic!("a choice");
        };
        assert_eq!(choices, vec![chart.clone(), app.clone()]);
        assert_eq!(
            agent.raised(chosen).map(|r| r["choosing"].clone()),
            Some(json!(true))
        );
        assert!(agent.result(chosen, json!(1)).is_err(), "no handler yet");
        assert!(
            agent.chosen(chosen, Handler::Pane(99)).is_err(),
            "not offered"
        );
        let Ok((intent, context, from)) = agent.chosen(chosen, app.clone()) else {
            panic!("chosen");
        };
        assert_eq!(
            (intent.as_str(), &context, from),
            ("ViewChart", &instrument("AAPL"), Some(7))
        );
        assert!(agent.chosen(chosen, app.clone()).is_err(), "once");
        assert_eq!(agent.result(chosen, json!(2)), Ok("ViewChart"));
        // None chosen: it comes to nothing, said.
        let Ok((dropped, Raise::Choose(_))) =
            agent.raise("ViewChart", &instrument("MSFT"), None, None, alive)
        else {
            panic!("a choice");
        };
        agent.unchosen(dropped);
        assert_eq!(
            agent
                .raised(dropped)
                .map(|r| (r["done"].clone(), r["error"].is_string())),
            Some((json!(true), true))
        );
        assert_eq!(
            agent
                .raise("ViewChart", &instrument("AAPL"), Some(&app), None, alive)
                .map(|(_, to)| to),
            Ok(Raise::To(app.clone()))
        );
        assert_eq!(
            agent
                .raise(
                    "ViewChart",
                    &instrument("AAPL"),
                    None,
                    None,
                    |handler| handler != &chart
                )
                .map(|(_, to)| to),
            Ok(Raise::To(app.clone())),
            "a pane gone takes nothing"
        );
        assert_eq!(
            agent.intents_for("fdc3.instrument", alive),
            vec!["ViewChart".to_owned()]
        );
        assert_eq!(agent.remove(&app, None), 1);
        agent.forget_gone(|handler| *handler != Handler::Pane(4));
        assert_eq!(
            agent.handlers(None, None, alive),
            Vec::<&super::Declared>::new()
        );
    }
}
