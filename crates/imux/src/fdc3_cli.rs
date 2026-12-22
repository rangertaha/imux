//! `imux fdc3`: the session's FDC3 desktop agent from a shell, each verb
//! one `fdc3.*` call (`imux call --list` says what each takes). From a
//! pane of the session, and no pane named, about that pane.

use std::path::Path;
use std::time::{Duration, Instant};

use clap::Subcommand;
use serde_json::{Value, json};

/// What `imux fdc3` does.
#[derive(Debug, Subcommand)]
pub(crate) enum Fdc3Action {
    /// The channels, each with the panes on it
    Channels,
    /// Puts the pane on a channel (by id or name: `red`, `Red`)
    Join {
        /// The channel
        channel: String,
    },
    /// Takes the pane off its channel
    Leave,
    /// The channel the pane is on
    Current,
    /// Broadcasts a context on the pane's channel: a JSON object with a
    /// `type` (`{"type": "fdc3.instrument", "id": {"ticker": "AAPL"}}`);
    /// `-` reads it from stdin
    Broadcast {
        /// The context
        context: String,
        /// On this channel, not the pane's
        #[arg(long)]
        channel: Option<String>,
    },
    /// The channel's newest context, of a type if named
    Context {
        /// The context type
        kind: Option<String>,
        /// This channel's, not the pane's
        #[arg(long)]
        channel: Option<String>,
    },
    /// Prints what the pane is told, a JSON line each: contexts on its
    /// channel, intents raised to it (or, with --app, to that app)
    Listen {
        /// What app NAME is told, not the pane
        #[arg(long)]
        app: Option<String>,
        /// Stop after this many
        #[arg(short = 'n', long)]
        count: Option<usize>,
    },
    /// Declares that the pane (or --app) handles an intent, for these
    /// context types (none: any)
    Add {
        /// The intent (`ViewChart`)
        intent: String,
        /// The context types it takes
        contexts: Vec<String>,
        /// An app's, by name, not the pane's
        #[arg(long)]
        app: Option<String>,
    },
    /// The pane (or --app) no longer handles the intent (any, unnamed)
    Remove {
        /// The intent
        intent: Option<String>,
        /// An app's, by name, not the pane's
        #[arg(long)]
        app: Option<String>,
    },
    /// The handlers of an intent, or of a context type (either: any)
    Intents {
        /// The intent
        #[arg(long)]
        intent: Option<String>,
        /// The context type
        #[arg(long = "type")]
        kind: Option<String>,
    },
    /// Raises an intent with a context (`-`: from stdin); prints its id
    /// and handler, or with --wait, its result when it comes
    Raise {
        /// The intent
        intent: String,
        /// The context
        context: String,
        /// To this pane's handler, when several take it
        #[arg(long)]
        to_pane: Option<u32>,
        /// To this app's handler, when several take it
        #[arg(long, conflicts_with = "to_pane")]
        to_app: Option<String>,
        /// Wait this many seconds for the result
        #[arg(long)]
        wait: Option<u64>,
    },
    /// A handler's result for raise ID: a context (JSON), or none
    Result {
        /// The raise
        id: String,
        /// Its result
        result: Option<String>,
    },
    /// A raise as it stands: its handler, its result once it came
    Raised {
        /// The raise
        id: String,
    },
}

/// JSON given on the command line, or `-` for stdin.
fn json_given(text: &str, what: &str) -> Result<Value, String> {
    let text = if text == "-" {
        let mut read = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut read)
            .map_err(|err| format!("the {what} on stdin: {err}"))?;
        read
    } else {
        text.to_owned()
    };
    serde_json::from_str(&text).map_err(|err| format!("the {what}: {err}"))
}

/// `imux fdc3`: `action` in session `name`, about `pane`, else (from
/// inside a pane of that session) the pane this runs in.
pub(crate) fn command(
    dir: &Path,
    name: Option<String>,
    pane: Option<u32>,
    action: Fdc3Action,
) -> Result<(), String> {
    let ours = name.is_none() || name == crate::here_name();
    let socket = crate::paths::socket(dir, &crate::target(name)?);
    let terminal = (pane.is_none() && ours)
        .then(|| std::env::var("IMUX_TERMINAL").ok()?.parse().ok())
        .flatten();
    run(&socket, pane, terminal, action)
}

/// Runs `action` in the session at `socket`, about `pane` if named, else
/// the one this runs in (`terminal`, from `IMUX_TERMINAL`).
fn run(
    socket: &Path,
    pane: Option<u32>,
    terminal: Option<u64>,
    action: Fdc3Action,
) -> Result<(), String> {
    let mut at = json!({});
    if let Some(pane) = pane {
        at["pane"] = json!(pane);
    } else if let Some(terminal) = terminal {
        at["terminal"] = json!(terminal);
    }
    let with = |mut params: Value| {
        if let (Some(params), Some(at)) = (params.as_object_mut(), at.as_object()) {
            params.extend(at.clone());
        }
        params
    };
    let call = |method: &str, params: Value| {
        crate::client::control(
            socket,
            crate::proto::Control::Call {
                method: method.to_owned(),
                params,
            },
        )
    };
    let answer = match action {
        Fdc3Action::Channels => call("fdc3.channels", json!({}))?,
        Fdc3Action::Join { channel } => call("fdc3.join", with(json!({ "channel": channel })))?,
        Fdc3Action::Leave => call("fdc3.leave", with(json!({})))?,
        Fdc3Action::Current => call("fdc3.current", with(json!({})))?,
        Fdc3Action::Broadcast { context, channel } => {
            let context = json_given(&context, "context")?;
            call(
                "fdc3.broadcast",
                with(json!({ "context": context, "channel": channel })),
            )?
        }
        Fdc3Action::Context { kind, channel } => {
            let answer = call(
                "fdc3.context",
                with(json!({ "type": kind, "channel": channel })),
            )?;
            answer["context"].clone()
        }
        Fdc3Action::Listen { app, count } => {
            let topic = if let Some(app) = app {
                format!("fdc3.app.{app}")
            } else {
                let current = call("fdc3.current", with(json!({})))?;
                format!("fdc3.pane.{}", current["instance"])
            };
            return crate::client::subscribe(
                socket,
                &[topic],
                crate::client::Printed::Data,
                count,
                false,
            );
        }
        Fdc3Action::Add {
            intent,
            contexts,
            app,
        } => call(
            "fdc3.intent.add",
            with(json!({ "intent": intent, "contexts": contexts, "app": app })),
        )?,
        Fdc3Action::Remove { intent, app } => call(
            "fdc3.intent.remove",
            with(json!({ "intent": intent, "app": app })),
        )?,
        Fdc3Action::Intents { intent, kind } => {
            call("fdc3.intents", json!({ "intent": intent, "type": kind }))?
        }
        Fdc3Action::Raise {
            intent,
            context,
            to_pane,
            to_app,
            wait,
        } => {
            let context = json_given(&context, "context")?;
            let raised = call(
                "fdc3.raise",
                with(json!({
                    "intent": intent, "context": context,
                    "target_pane": to_pane, "target_app": to_app,
                })),
            )?;
            match wait {
                Some(seconds) => wait_for_result(&call, &raised["id"], seconds)?,
                None => raised,
            }
        }
        Fdc3Action::Result { id, result } => {
            let result = result
                .map(|result| json_given(&result, "result"))
                .transpose()?;
            call("fdc3.result", json!({ "id": id, "result": result }))?
        }
        Fdc3Action::Raised { id } => call("fdc3.raised", json!({ "id": id }))?,
    };
    println!("{answer}");
    Ok(())
}

/// Raise `id` asked after until its result comes, or `seconds` pass.
fn wait_for_result(
    call: &impl Fn(&str, Value) -> Result<Value, String>,
    id: &Value,
    seconds: u64,
) -> Result<Value, String> {
    let until = Instant::now() + Duration::from_secs(seconds);
    let mut pause = Duration::from_millis(20);
    loop {
        let raised = call("fdc3.raised", json!({ "id": id }))?;
        if raised["done"].as_bool() == Some(true) {
            return match raised["error"].as_str() {
                Some(why) => Err(format!("intent {id}: {why}")),
                None => Ok(raised["result"].clone()),
            };
        }
        if Instant::now() >= until {
            return Err(format!("no result for intent {id} in {seconds} s"));
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(250));
    }
}
