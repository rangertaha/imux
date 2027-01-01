//! The session as the kernel's host: the events it publishes, the
//! methods it answers, and the way services in other processes reach it.
//!
//! Events are found by comparing the session with how it last was, once
//! a loop turn, and made only when some service listens for their topic.
//! The methods and events are listed, with the roles they need, in
//! [`crate::api`].

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use imux_kernel::{FromKernel, Kernel, Link};
use serde_json::{Value, json};

use crate::proto::Control;

/// How many messages a service in another process may fall behind
/// before it is let go: it never slows the session.
pub(crate) use imux_kernel::BACKLOG;

/// A service in another process: its messages go to the thread writing
/// its connection; that thread and the one reading it count the bytes.
pub(crate) struct Remote(
    pub(crate) mpsc::SyncSender<Arc<FromKernel>>,
    pub(crate) Arc<Traffic>,
);

/// The bytes on a service's connection: those written to it, those read
/// from it.
#[derive(Default)]
pub(crate) struct Traffic {
    pub(crate) to: AtomicU64,
    pub(crate) from: AtomicU64,
}

/// A connection's side that counts what passes it into `count`.
pub(crate) struct Counted<T> {
    pub(crate) inner: T,
    pub(crate) traffic: Arc<Traffic>,
    /// Whether it counts bytes read from the service (else written to it).
    pub(crate) from: bool,
}

impl<T> Counted<T> {
    fn add(&self, n: usize) {
        let count = if self.from {
            &self.traffic.from
        } else {
            &self.traffic.to
        };
        count.fetch_add(n as u64, Ordering::Relaxed);
    }
}

impl<T: std::io::Read> std::io::Read for Counted<T> {
    // A pass-through: an interrupted read goes back as it came, to the
    // reader above (the wire's), which reads again.
    #[allow(clippy::disallowed_methods)]
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.add(n);
        Ok(n)
    }
}

impl<T: std::io::Write> std::io::Write for Counted<T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.add(n);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Link for Remote {
    fn send(&mut self, message: &FromKernel) -> bool {
        self.0.try_send(Arc::new(message.clone())).is_ok()
    }

    fn send_shared(&mut self, message: &Arc<FromKernel>) -> bool {
        self.0.try_send(Arc::clone(message)).is_ok()
    }

    fn send_owned(&mut self, message: FromKernel) -> bool {
        self.0.try_send(Arc::new(message)).is_ok()
    }

    fn traffic(&self) -> Option<(u64, u64)> {
        Some((
            self.1.to.load(Ordering::Relaxed),
            self.1.from.load(Ordering::Relaxed),
        ))
    }
}

/// How the session was at the last look: what the events are found from.
#[derive(Default)]
pub(crate) struct Seen {
    /// Each pane, by number, and its title.
    panes: BTreeMap<u32, String>,
    /// The pane focused in each view, by the view's name.
    focused: BTreeMap<String, u32>,
    /// The session's retitle count when the titles were last compared.
    retitled: u64,
    /// The use last published on `usage.panes` ([`usage_used`]).
    usage: Option<Value>,
}

/// What a usage report (`usage.panes`) says that only use changes: the
/// report, its frecency scores left out. Those fall with time alone,
/// every one at the same rate, their order kept: a report whose use is
/// the same says nothing new.
fn usage_used(report: &Value) -> Value {
    let mut used = report.clone();
    for list in ["panes", "keys", "commands"] {
        if let Some(rows) = used.get_mut(list).and_then(Value::as_array_mut) {
            for row in rows.iter_mut().filter_map(Value::as_object_mut) {
                row.remove("score");
            }
        }
    }
    used
}

/// What a pane is, for the events.
pub(crate) struct Now {
    pub(crate) pane: u32,
    pub(crate) title: String,
    pub(crate) kind: String,
}

impl Seen {
    /// Whether usage report `report` says something the last published
    /// did not ([`usage_used`]): kept as the last when it does, so the
    /// same is never published (and stored) again each ten seconds.
    pub(crate) fn usage_changed(&mut self, report: &Value) -> bool {
        let used = usage_used(report);
        if self.usage.as_ref() == Some(&used) {
            return false;
        }
        self.usage = Some(used);
        true
    }

    /// The use published forgotten: no one hears it now, and one who
    /// does later is told at once.
    pub(crate) fn forget_usage(&mut self) {
        self.usage = None;
    }

    /// Publishes what changed since the last look: the panes `now`, the
    /// one `focused` in view `view`. Nothing is compared when no one
    /// listens, and the panes only when one opened or closed (`panes`,
    /// their numbers in order, asked only when someone listens) or a
    /// program retitled one (`retitled`, the count read before the
    /// titles): an idle turn reads no title.
    pub(crate) fn observe(
        &mut self,
        kernel: &mut Kernel,
        (panes, retitled): (impl FnOnce() -> Vec<u32>, u64),
        now: impl FnOnce() -> Vec<Now>,
        (view, focused): (&str, Option<u32>),
    ) {
        if !kernel.heard("pane.opened")
            && !kernel.heard("pane.closed")
            && !kernel.heard("pane.title")
            && !kernel.heard("pane.focused")
        {
            // Nothing kept from before: the next listener hears every
            // pane opened, never one closed it was not told of.
            // The use told is not theirs: it stays told.
            *self = Self {
                usage: self.usage.take(),
                ..Self::default()
            };
            return;
        }
        if retitled != self.retitled || !self.panes.keys().eq(panes().iter()) {
            self.retitled = retitled;
            self.compare(kernel, now());
        }
        if let Some(pane) = focused
            && self.focused.get(view) != Some(&pane)
        {
            kernel.publish(
                "pane.focused",
                json!({ "pane": pane, "title": self.panes.get(&pane), "view": view }),
            );
            self.focused.insert(view.to_owned(), pane);
        }
    }

    /// Publishes the panes opened, retitled and closed since the last
    /// look, `now` the panes as they are.
    fn compare(&mut self, kernel: &mut Kernel, now: Vec<Now>) {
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
        self.panes = panes;
    }
}

/// A pane's number given as `value`: as every extension reads it.
pub(crate) use imux_kernel::params::pane as pane_number;

/// A note's id, as a string or a whole number; none when absent or
/// null. Any other value is refused, never taken for none given (which
/// `note.save` reads as "make a new note").
fn note_id(params: &Value) -> Result<Option<String>, String> {
    match params.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Ok(Some(id.clone())),
        Some(id) => id
            .as_u64()
            .map(|n| Some(n.to_string()))
            .ok_or_else(|| format!("\"id\" is a note's id (a string or a whole number), not {id}")),
    }
}

/// The `notice.*`, `input.*`, `note.*` and `chat.*` methods as the control
/// requests they come to: none for another method.
fn told_of(method: &str, params: &Value) -> Option<Result<Control, String>> {
    use imux_kernel::params;
    let pane = || pane_number(params.get("pane"));
    let text = |key: &str| params::text(params, key);
    let needs = |key: &str| text(key)?.ok_or_else(|| format!("{method} needs \"{key}\""));
    let limit = |default: usize| {
        params::count(params, "limit")?.map_or(Ok(default), |n| {
            usize::try_from(n).map_err(|_| "\"limit\": too many".to_owned())
        })
    };
    let needs_id = || note_id(params)?.ok_or_else(|| format!("{method} needs \"id\""));
    let told = || -> Result<Option<Control>, String> {
        Ok(Some(match method {
            "notice.send" => Control::Notify {
                level: text("level")?.unwrap_or_else(|| "info".to_owned()),
                title: text("title")?,
                text: needs("text")?,
                pane: pane()?,
                terminal: None,
            },
            "notice.list" => Control::Notices,
            "input.history" => Control::History {
                text: text("text")?.unwrap_or_default(),
                kind: text("kind")?,
                limit: limit(50)?,
            },
            "input.read" => Control::Typing,
            "input.replay" => Control::Replay {
                id: params::count(params, "id")?.ok_or_else(|| format!("{method} needs \"id\""))?,
                pane: pane()?,
            },
            "input.snippet" => Control::Snippet {
                text: needs("text")?,
            },
            "note.list" => Control::NoteList {
                text: text("text")?.unwrap_or_default(),
                limit: limit(100)?,
                whole: params::flag(params, "whole")?,
            },
            "note.read" => Control::NoteRead { id: needs_id()? },
            "note.save" => Control::NoteSave {
                id: note_id(params)?,
                text: needs("text")?,
            },
            "note.delete" => Control::NoteDelete { id: needs_id()? },
            "chat.send" => Control::ChatSend {
                text: needs("text")?,
                name: text("name")?,
                to: text("to")?,
                me: params::flag(params, "me")?,
            },
            "chat.read" => Control::ChatRead { limit: limit(50)? },
            "chat.who" => Control::ChatWho,
            _ => return Ok(None),
        }))
    };
    told().transpose()
}

/// `pane.open`'s `"room"`: `tabs` (room made as tabs when there is
/// none), or not given.
fn room_as_tabs(params: &Value) -> Result<bool, String> {
    match imux_kernel::params::text(params, "room")?.as_deref() {
        None => Ok(false),
        Some("tabs") => Ok(true),
        Some(other) => Err(format!("\"room\": {other}? tabs is the one way")),
    }
}

/// `pane.read` with `params`: its rows (`"rows"`), or what it shows
/// with scrollback lines before it.
fn read_of(params: &Value) -> Result<Control, String> {
    let pane = pane_number(params.get("pane"))?;
    Ok(match params.get("rows") {
        Some(rows) => {
            let row = |at: usize| {
                rows.get(at)
                    .and_then(Value::as_u64)
                    .ok_or("\"rows\": [from, to], rows counted from the first (pane.list's status.shell.output_rows)")
            };
            Control::ReadRows {
                pane,
                from: row(0)?,
                to: row(1)?,
                last_cols: rows
                    .get(2)
                    .and_then(Value::as_u64)
                    .and_then(|cols| u16::try_from(cols).ok()),
            }
        }
        None => Control::Read {
            pane,
            scrollback: imux_kernel::params::count(params, "scrollback")?.map_or(Ok(0), |n| {
                usize::try_from(n).map_err(|_| "\"scrollback\": too many".to_owned())
            })?,
        },
    })
}

/// Refuses `method`'s `params` when they are no object (one sent as text,
/// a list): each would read as left out, the call done on something else.
pub(crate) fn an_object(method: &str, params: &Value) -> Result<(), String> {
    match params {
        Value::Object(_) | Value::Null => Ok(()),
        other => {
            let shown: String = other.to_string().chars().take(60).collect();
            Err(format!("{method}: params is a JSON object, not {shown}"))
        }
    }
}

/// The host's method `method` as the control request it comes to, with
/// `params`: none for a method the host does not have.
pub(crate) fn control_of(method: &str, params: &Value) -> Result<Control, String> {
    use imux_kernel::params;
    an_object(method, params)?;
    let pane = || pane_number(params.get("pane"));
    let text = |key: &str| params::text(params, key);
    let words = |key: &str| params::words(params, key);
    let flag = |key: &str| params::flag(params, key);
    let needs = |key: &str| text(key)?.ok_or_else(|| format!("{method} needs \"{key}\""));
    let needs_pane = || pane()?.ok_or_else(|| format!("{method} needs \"pane\""));
    if let Some(told) = told_of(method, params) {
        return told;
    }
    Ok(match method {
        "pane.list" => Control::Panes,
        "pane.read" => read_of(params)?,
        "pane.type" => Control::Type {
            pane: pane()?,
            text: needs("text")?,
        },
        "pane.keys" => Control::Keys {
            pane: pane()?,
            keys: words("keys")?,
        },
        "pane.open" => Control::Open {
            command: words("command")?,
            cwd: text("cwd")?.map(std::path::PathBuf::from),
            env: params::environment(params, "env")?,
            hold: flag("hold")?,
            beside: pane_number(params.get("beside"))?,
            name: text("name")?,
            split: flag("split")?,
            gate: flag("gate")?,
            restore_gated: flag("restore_gated")?,
            keeper: text("keeper")?,
            no_echo: flag("no_echo")?,
            size: params::given(params, "size", crate::term::SIZE, crate::term::size_of)?,
            kind: text("kind")?,
            room_as_tabs: room_as_tabs(params)?,
        },
        "pane.popup" => Control::Popup {
            command: words("command")?,
            cwd: text("cwd")?.map(std::path::PathBuf::from),
        },
        "pane.errors" => Control::Errors { pane: pane()? },
        "usage.read" => Control::Usage,
        "operator.read" => Control::Operator,
        "pane.clear_errors" => Control::ClearErrors { pane: pane()? },
        "pane.focus" => Control::Focus {
            pane: needs_pane()?,
        },
        "pane.resize" => Control::Resize {
            pane: needs_pane()?,
            size: params::given(params, "size", crate::term::SIZE, crate::term::size_of)?
                .ok_or_else(|| format!("\"size\" is {}", crate::term::SIZE))?,
        },
        "pane.close" => Control::Close {
            pane: needs_pane()?,
        },
        "pane.layout" => Control::Layout {
            pane: needs_pane()?,
            layout: needs("layout")?,
        },
        "pane.run" => Control::Pane {
            pane: pane()?,
            line: needs("line")?,
        },
        "pane.streams" => Control::Streams { pane: pane()? },
        "command.run" => Control::Command(needs("line")?),
        "session.rename" => Control::Rename(needs("name")?),
        "session.reload" => Control::Reload,
        "kernel.services" => Control::Services,
        "session.metrics" => Control::Metrics,
        "action.list" => Control::Actions,
        "action.trigger" => Control::Trigger {
            name: needs("name")?,
            params: match params.get("params") {
                None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
                Some(given @ Value::Object(_)) => given.clone(),
                Some(_) => return Err(format!("{method}: \"params\": an object")),
            },
        },
        "progress.list" => Control::Tasks,
        _ => {
            return Err(match crate::api::reserved(method) {
                Some(what) => {
                    format!("{method}: no {what} extension is running, or it has no such method")
                }
                None => format!("no method {method}"),
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_not_a_number_is_an_error_not_the_focused_one() {
        assert_eq!(pane_number(None), Ok(None));
        assert_eq!(pane_number(Some(&Value::Null)), Ok(None));
        assert_eq!(pane_number(Some(&json!(3))), Ok(Some(3)));
        for wrong in [json!("99"), json!(-1), json!(2.5), json!(u64::MAX)] {
            assert!(pane_number(Some(&wrong)).is_err(), "{wrong}");
        }
        assert!(control_of("pane.type", &json!({"pane": "99", "text": "x"})).is_err());
    }

    #[test]
    fn a_viewer_s_method_draws_no_client_again_by_any_way() {
        let mut checked = 0;
        for method in crate::api::METHODS {
            let reads = crate::api::reads_only(method.name);
            let call = Control::Call {
                method: method.name.to_owned(),
                params: json!({}),
            };
            assert_eq!(call.reads_only(), reads, "imux call {}", method.name);
            if let Ok(control) = control_of(method.name, &json!({"id": "1", "text": "x"})) {
                assert_eq!(control.reads_only(), reads, "{}", method.name);
                // Asked as a request of its own, it needs no less.
                assert!(control.least_role() >= method.role, "{}", method.name);
                checked += 1;
            }
        }
        assert!(checked > 10, "the methods read as controls");
    }

    #[test]
    fn a_flag_of_the_wrong_type_is_refused_not_false() {
        assert!(control_of("chat.send", &json!({"text": "hi", "me": "yes"})).is_err());
        assert!(control_of("chat.send", &json!({"text": "hi", "me": true})).is_ok());
        assert!(control_of("chat.send", &json!({"text": "hi"})).is_ok());
    }

    #[test]
    fn a_note_id_of_the_wrong_type_is_refused_not_a_new_note() {
        for wrong in [json!(1.0e3), json!(true), json!(-4), json!(["1"])] {
            assert!(
                control_of("note.save", &json!({"id": wrong, "text": "x"})).is_err(),
                "{wrong}"
            );
            assert!(
                control_of("note.read", &json!({"id": wrong})).is_err(),
                "{wrong}"
            );
        }
        assert!(matches!(
            control_of("note.save", &json!({"id": null, "text": "x"})),
            Ok(Control::NoteSave { id: None, .. })
        ));
        assert!(matches!(
            control_of("note.save", &json!({"id": 1000, "text": "x"})),
            Ok(Control::NoteSave { id: Some(_), .. })
        ));
    }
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
        seen.observe(
            &mut kernel,
            (|| vec![1], 0),
            || unreachable!("not asked"),
            ("v", Some(1)),
        );
        let heard = Arc::new(Mutex::new(Vec::new()));
        let made = Arc::clone(&heard);
        kernel.add_local(Box::new(move || Box::new(Listener(Arc::clone(&made)))));
        seen.observe(
            &mut kernel,
            (|| vec![1, 2], 0),
            || vec![pane(1, "sh"), pane(2, "vim")],
            ("v", Some(1)),
        );
        // Nothing opened, closed or retitled: no title is read.
        seen.observe(
            &mut kernel,
            (|| vec![1, 2], 0),
            || unreachable!("not asked"),
            ("v", Some(1)),
        );
        seen.observe(
            &mut kernel,
            (|| vec![1, 2], 1),
            || vec![pane(1, "make"), pane(2, "vim")],
            ("v", Some(2)),
        );
        seen.observe(
            &mut kernel,
            (|| vec![2], 1),
            || vec![pane(2, "vim")],
            ("v", Some(2)),
        );
        let heard = heard.lock().map(|heard| heard.clone()).unwrap_or_default();
        assert_eq!(
            heard,
            [
                r#"pane.opened {"pane":1,"title":"sh","kind":"terminal"}"#,
                r#"pane.opened {"pane":2,"title":"vim","kind":"terminal"}"#,
                r#"pane.focused {"pane":1,"title":"sh","view":"v"}"#,
                r#"pane.title {"pane":1,"title":"make"}"#,
                r#"pane.focused {"pane":2,"title":"vim","view":"v"}"#,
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

    /// `usage.panes` is published when use changed, not each ten seconds
    /// as scores fall with time alone.
    #[test]
    fn a_usage_report_whose_use_is_the_same_says_nothing_new() {
        let report = |score: f64, visits: u64| {
            json!({
                "panes": [{ "pane": 1, "name": "sh", "workspace": 1, "score": score, "visits": visits, "focus_ms": 5, "keys": 3 }],
                "keys": [{ "name": "$mod+j", "score": score, "uses": 2 }],
                "commands": [],
            })
        };
        let mut seen = super::Seen::default();
        assert!(seen.usage_changed(&report(4.0, 2)), "the first");
        assert!(!seen.usage_changed(&report(3.5, 2)), "time alone");
        assert!(seen.usage_changed(&report(3.5, 3)), "used again");
        seen.forget_usage();
        assert!(seen.usage_changed(&report(3.5, 3)), "heard anew");
    }
}
