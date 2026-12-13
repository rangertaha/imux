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
//! Nothing here runs until a method is called: a session that does not
//! use FDC3 pays nothing for it.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// The most context types kept per channel: the oldest go.
const MOST_TYPES: usize = 64;

/// The most handlers declared: past it, more are refused.
const MOST_HANDLERS: usize = 1024;

/// The most raises whose results are kept, and for how long.
const MOST_RAISES: usize = 256;
const RAISE_KEPT: Duration = Duration::from_secs(600);

/// The biggest context taken, as JSON text.
const BIGGEST_CONTEXT: usize = 1 << 20;

/// How a raise several handlers take, and none was named for, is
/// refused: the start of its error.
pub(crate) const SEVERAL: &str = "several handlers take";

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
    handler: Handler,
    at: Instant,
    result: Option<Value>,
}

/// The agent.
#[derive(Debug, Default)]
pub(crate) struct Agent {
    /// Each channel's contexts: the newest of each type, newest last.
    current: HashMap<String, VecDeque<Value>>,
    declared: Vec<Declared>,
    raised: HashMap<u64, Raised>,
    next: u64,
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

    /// Raises `intent` with `context`: to `target` if named, else to its
    /// one handler. Its id and handler, to tell it to; refused with why
    /// when none takes it, or several do and none was named.
    pub(crate) fn raise(
        &mut self,
        intent: &str,
        context: &Value,
        target: Option<&Handler>,
        alive: impl Fn(&Handler) -> bool,
    ) -> Result<(u64, Handler), String> {
        let kind = type_of(context)?;
        let found = self.handlers(Some(intent), Some(kind), alive);
        let handler = match (target, found.as_slice()) {
            (_, []) => return Err(format!("no handler takes {intent} with {kind}")),
            (Some(target), found) => found
                .iter()
                .find(|known| &known.handler == target)
                .map(|known| known.handler.clone())
                .ok_or_else(|| format!("{} does not take {intent} with {kind}", target.json()))?,
            (None, [one]) => one.handler.clone(),
            (None, several) => {
                let names: Vec<String> = several
                    .iter()
                    .map(|known| known.handler.json().to_string())
                    .collect();
                return Err(format!(
                    "{SEVERAL} {intent}: {}; name one (\"target\")",
                    names.join(", ")
                ));
            }
        };
        self.forget_old();
        self.next += 1;
        self.raised.insert(
            self.next,
            Raised {
                intent: intent.to_owned(),
                handler: handler.clone(),
                at: Instant::now(),
                result: None,
            },
        );
        Ok((self.next, handler))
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
        raised.result = Some(result);
        Ok(&raised.intent)
    }

    /// Raise `id` as it stands: its intent, handler, and result if come.
    pub(crate) fn raised(&self, id: u64) -> Option<Value> {
        let raised = self.raised.get(&id)?;
        Some(json!({
            "id": id,
            "intent": raised.intent,
            "handler": raised.handler.json(),
            "result": raised.result,
            "done": raised.result.is_some(),
        }))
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
    use super::{Agent, Handler, MOST_TYPES};
    use serde_json::json;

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
                .raise("ViewChart", &json!({"type": "fdc3.contact"}), None, alive)
                .is_err_and(|why| why.contains("no handler")),
            "not for that type"
        );
        let Ok((id, handler)) = agent.raise("ViewChart", &instrument("AAPL"), None, alive) else {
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

        let app = Handler::App("charts".to_owned());
        assert!(agent.add(app.clone(), "ViewChart", Vec::new()).is_ok());
        assert!(
            agent
                .raise("ViewChart", &instrument("AAPL"), None, alive)
                .is_err_and(|why| why.contains("several")),
            "two take it: one must be named"
        );
        assert_eq!(
            agent
                .raise("ViewChart", &instrument("AAPL"), Some(&app), alive)
                .map(|(_, to)| to),
            Ok(app.clone())
        );
        assert_eq!(
            agent
                .raise("ViewChart", &instrument("AAPL"), None, |handler| handler
                    != &chart)
                .map(|(_, to)| to),
            Ok(app.clone()),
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
