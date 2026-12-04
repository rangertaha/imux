//! The session as the kernel's host: the events it publishes, the
//! methods it answers, and the way services in other processes reach it.
//!
//! Events are found by comparing the session with how it last was, once
//! a loop turn, and made only when some service listens for their topic:
//!
//! | topic             | data                                   |
//! |-------------------|----------------------------------------|
//! | `session.started` | `{"session"}`                          |
//! | `session.ending`  | `{"why"}`                              |
//! | `client.attached` | `{"clients"}`: how many there are now  |
//! | `client.detached` | `{"clients"}`                          |
//! | `pane.opened`     | `{"pane", "title", "kind"}`            |
//! | `pane.closed`     | `{"pane"}`                             |
//! | `pane.focused`    | `{"pane", "title"}`                    |
//! | `pane.title`      | `{"pane", "title"}`                    |
//!
//! The methods a service calls that no service provides are the host's
//! ([`control_of`]): `pane.list`, `pane.read`, `pane.type`, `pane.keys`,
//! `pane.open`, `pane.popup`, `pane.focus`, `pane.close`, `pane.run`,
//! `command.run`, `session.rename`, `session.reload`, `kernel.services`.

use std::collections::BTreeMap;
use std::sync::mpsc;

use imux_kernel::{FromKernel, Kernel, Link};
use serde_json::{Value, json};

use crate::proto::Control;

/// How many messages a service in another process may fall behind
/// before it is let go: it never slows the session.
pub(crate) const BACKLOG: usize = 1024;

/// A service in another process: its messages go to the thread writing
/// its connection.
pub(crate) struct Remote(pub(crate) mpsc::SyncSender<FromKernel>);

impl Link for Remote {
    fn send(&mut self, message: &FromKernel) -> bool {
        self.0.try_send(message.clone()).is_ok()
    }
}

/// How the session was at the last look: what the events are found from.
#[derive(Default)]
pub(crate) struct Seen {
    /// Each pane, by number, and its title.
    panes: BTreeMap<u32, String>,
    focused: Option<u32>,
}

/// What a pane is, for the events.
pub(crate) struct Now {
    pub(crate) pane: u32,
    pub(crate) title: String,
    pub(crate) kind: String,
}

impl Seen {
    /// Publishes what changed since the last look: the panes `now`, the
    /// one `focused`. Nothing is compared when no one listens.
    pub(crate) fn observe(
        &mut self,
        kernel: &mut Kernel,
        now: impl FnOnce() -> Vec<Now>,
        focused: Option<u32>,
    ) {
        if !kernel.heard("pane.opened")
            && !kernel.heard("pane.closed")
            && !kernel.heard("pane.title")
            && !kernel.heard("pane.focused")
        {
            return;
        }
        let now = now();
        let mut panes = BTreeMap::new();
        for pane in now {
            match self.panes.get(&pane.pane) {
                None => kernel.publish(
                    "pane.opened",
                    json!({ "pane": pane.pane, "title": pane.title, "kind": pane.kind }),
                ),
                Some(title) if *title != pane.title => kernel.publish(
                    "pane.title",
                    json!({ "pane": pane.pane, "title": pane.title }),
                ),
                Some(_) => {}
            }
            panes.insert(pane.pane, pane.title);
        }
        for gone in self.panes.keys().filter(|pane| !panes.contains_key(pane)) {
            kernel.publish("pane.closed", json!({ "pane": gone }));
        }
        if focused != self.focused
            && let Some(pane) = focused
        {
            kernel.publish(
                "pane.focused",
                json!({ "pane": pane, "title": panes.get(&pane) }),
            );
        }
        self.panes = panes;
        self.focused = focused;
    }
}

/// The host's method `method` as the control request it comes to, with
/// `params`: none for a method the host does not have.
pub(crate) fn control_of(method: &str, params: &Value) -> Result<Control, String> {
    let pane = || params["pane"].as_u64().and_then(|n| u32::try_from(n).ok());
    let text = |key: &str| params[key].as_str().map(str::to_owned);
    let words = |key: &str| -> Vec<String> {
        params[key]
            .as_array()
            .map(|words| {
                words
                    .iter()
                    .filter_map(|word| word.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let needs =
        |what: Option<String>, key: &str| what.ok_or_else(|| format!("{method} needs \"{key}\""));
    let needs_pane = || pane().ok_or_else(|| format!("{method} needs \"pane\""));
    Ok(match method {
        "pane.list" => Control::Panes,
        "pane.read" => Control::Read {
            pane: pane(),
            scrollback: params["scrollback"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0),
        },
        "pane.type" => Control::Type {
            pane: pane(),
            text: needs(text("text"), "text")?,
        },
        "pane.keys" => Control::Keys {
            pane: pane(),
            keys: words("keys"),
        },
        "pane.open" => Control::Open {
            command: words("command"),
            cwd: text("cwd"),
            env: params["env"]
                .as_object()
                .map(|env| {
                    env.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            hold: params["hold"].as_bool().unwrap_or(false),
            beside: params["beside"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok()),
            name: text("name"),
            split: params["split"].as_bool().unwrap_or(false),
            gate: params["gate"].as_bool().unwrap_or(false),
        },
        "pane.popup" => Control::Popup {
            command: words("command"),
            cwd: text("cwd"),
        },
        "pane.focus" => Control::Focus {
            pane: needs_pane()?,
        },
        "pane.close" => Control::Close {
            pane: needs_pane()?,
        },
        "pane.run" => Control::Pane {
            pane: pane(),
            line: needs(text("line"), "line")?,
        },
        "pane.streams" => Control::Streams { pane: pane() },
        "command.run" => Control::Command(needs(text("line"), "line")?),
        "session.rename" => Control::Rename(needs(text("name"), "name")?),
        "session.reload" => Control::Reload,
        "kernel.services" => Control::Services,
        _ => return Err(format!("no method {method}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use imux_kernel::{Service, ToKernel};
    use std::sync::{Arc, Mutex};

    struct Listener(Arc<Mutex<Vec<String>>>);

    impl Service for Listener {
        fn name(&self) -> &str {
            "listener"
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![ToKernel::Subscribe {
                topics: vec!["pane.*".to_owned()],
            }]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            if let FromKernel::Event { topic, data } = message {
                let _ = self
                    .0
                    .lock()
                    .map(|mut seen| seen.push(format!("{topic} {data}")));
            }
            Vec::new()
        }
    }

    fn pane(pane: u32, title: &str) -> Now {
        Now {
            pane,
            title: title.to_owned(),
            kind: "terminal".to_owned(),
        }
    }

    #[test]
    fn changes_are_published_and_only_to_listeners() {
        let mut kernel = Kernel::new("s");
        let mut seen = Seen::default();
        // No one listens: the panes are not even looked at.
        seen.observe(&mut kernel, || unreachable!("not asked"), Some(1));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let made = Arc::clone(&heard);
        kernel.add_local(Box::new(move || Box::new(Listener(Arc::clone(&made)))));
        seen.observe(&mut kernel, || vec![pane(1, "sh"), pane(2, "vim")], Some(1));
        seen.observe(
            &mut kernel,
            || vec![pane(1, "make"), pane(2, "vim")],
            Some(2),
        );
        seen.observe(&mut kernel, || vec![pane(2, "vim")], Some(2));
        let heard = heard.lock().map(|heard| heard.clone()).unwrap_or_default();
        assert_eq!(
            heard,
            [
                r#"pane.opened {"pane":1,"title":"sh","kind":"terminal"}"#,
                r#"pane.opened {"pane":2,"title":"vim","kind":"terminal"}"#,
                r#"pane.focused {"pane":1,"title":"sh"}"#,
                r#"pane.title {"pane":1,"title":"make"}"#,
                r#"pane.focused {"pane":2,"title":"vim"}"#,
                r#"pane.closed {"pane":1}"#,
            ]
        );
    }

    #[test]
    fn methods_come_to_control_requests() {
        assert_eq!(
            control_of("pane.read", &json!({ "pane": 2, "scrollback": 10 })),
            Ok(Control::Read {
                pane: Some(2),
                scrollback: 10
            })
        );
        assert_eq!(
            control_of("command.run", &json!({ "line": "split v" })),
            Ok(Control::Command("split v".to_owned()))
        );
        assert!(control_of("pane.type", &json!({})).is_err());
        assert!(control_of("nope", &Value::Null).is_err());
    }
}
