//! A Rune plugin's service: what `imux::service(#{..})` declares joins
//! the session's kernel as a service in imux's process, as any program's
//! would over the socket. It subscribes to topics (its `event` function
//! hears them), provides methods (each a function: its parameters in,
//! its answer out), and publishes (`imux::publish` in its functions, as
//! the service). The kernel measures it as it measures every service, and
//! `:services` lists it beside the extensions, started and stopped alike.
//!
//! It is an operator ([`imux_kernel::Service::role`]): the kernel refuses
//! it the host's topics and methods as it refuses any program's. What its
//! functions ask of the session (`imux::command`) is held to the role the
//! kernel welcomed it with, and a call's to the caller's if that is less.
//!
//! ```rune
//! pub fn main() {
//!     imux::service(#{
//!         name: "greeter",
//!         subscribe: ["pane.opened"],
//!         provide: #{ "greeter.hello": |params| `hello ${params.name}` },
//!         event: |topic, data| imux::publish("greeter.seen", data),
//!     });
//! }
//! ```

use imux_kernel::{FromKernel, Role, ToKernel};
use rune::runtime::Value;

use crate::script::{self, Callback};

/// A service a script declared.
#[derive(Clone)]
pub(crate) struct ServiceDef {
    /// Its name, as the kernel and `:services` show it.
    pub(crate) name: String,
    /// The topics it hears.
    pub(crate) subscribe: Vec<String>,
    /// The methods it answers, each by a function of its parameters.
    pub(crate) methods: Vec<(String, Callback)>,
    /// What hears its topics' events: `|topic, data|`.
    pub(crate) event: Option<Callback>,
}

/// A script's service, joined to the kernel.
pub(crate) struct ScriptService {
    def: ServiceDef,
    /// The role the kernel welcomed it with: a viewer's until then.
    role: Role,
}

impl ScriptService {
    pub(crate) const fn new(def: ServiceDef) -> Self {
        Self {
            def,
            role: Role::Viewer,
        }
    }

    /// Runs `f` as service `name`: what it publishes meanwhile is the
    /// service's, sent after the messages `told`, and kept with the chain
    /// it was published in for the scripts' that hear it.
    fn serving(name: &str, f: impl FnOnce() -> Vec<ToKernel>) -> Vec<ToKernel> {
        /// Serving ends however `f` does: a panic in it unwinds past
        /// here, and a script's publish after it must not go out as a
        /// service's (nor what it published so far with the next one's).
        struct Served;
        impl Drop for Served {
            fn drop(&mut self) {
                script::serving(None);
                if std::thread::panicking() {
                    drop(script::take_published());
                }
            }
        }
        script::serving(Some(name));
        let served = Served;
        let mut told = f();
        drop(served);
        told.extend(
            script::take_published()
                .into_iter()
                .map(|(topic, data)| ToKernel::Publish { topic, data }),
        );
        told
    }
}

impl imux_kernel::Service for ScriptService {
    fn name(&self) -> &str {
        &self.def.name
    }

    fn role(&self) -> Role {
        Role::Operator
    }

    fn start(&mut self) -> Vec<ToKernel> {
        let mut told = vec![ToKernel::Hello {
            name: self.def.name.clone(),
            protocol: imux_kernel::PROTOCOL,
            capabilities: vec!["rune".to_owned()],
        }];
        if !self.def.subscribe.is_empty() {
            told.push(ToKernel::Subscribe {
                topics: self.def.subscribe.clone(),
            });
        }
        if !self.def.methods.is_empty() {
            told.push(ToKernel::Provide {
                methods: self
                    .def
                    .methods
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect(),
                roles: std::collections::BTreeMap::new(),
            });
        }
        told
    }

    fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
        match message {
            FromKernel::Welcome { role, .. } => {
                self.role = role;
                Vec::new()
            }
            FromKernel::Event { topic, data } => {
                let Some(f) = self.def.event.clone() else {
                    return Vec::new();
                };
                // As a listener: one deeper than the chain a script's
                // publish of it was in, so a service and a listener
                // answering each other stop.
                let Some(chain) = script::service_hears(&self.def.name, &topic) else {
                    return Vec::new();
                };
                let what = format!("service {} event {topic}", self.def.name);
                if !script::may_run(&f, &what) {
                    return Vec::new();
                }
                script::in_chain(chain, || {
                    Self::serving(&self.def.name, || {
                        script::acting(Some(self.role), || {
                            if let Err(why) = script::try_call(&what, &f, (topic, rune_of(data))) {
                                script::fail(why);
                            }
                        });
                        Vec::new()
                    })
                })
            }
            FromKernel::Call {
                id,
                method,
                params,
                role,
            } => {
                let found = self
                    .def
                    .methods
                    .iter()
                    .find(|(name, _)| *name == method)
                    .map(|(_, f)| f.clone());
                let what = format!("service {} {method}", self.def.name);
                Self::serving(&self.def.name, || {
                    let result = found
                        .ok_or_else(|| format!("{method}: not this service's"))
                        // A call with no parameters: an empty object,
                        // so `params.get("n")` reads none.
                        .and_then(|f| {
                            let params = if params.is_null() {
                                serde_json::json!({})
                            } else {
                                params
                            };
                            // As the caller, never more than the service.
                            script::acting(Some(role.min(self.role)), || {
                                script::try_call(&what, &f, (rune_of(params),))
                            })
                        })
                        .and_then(|value| {
                            script::json_of(&value).map_err(|err| format!("{what}: {err}"))
                        });
                    vec![ToKernel::Reply { id, result }]
                })
            }
            // A publish of its refused (a topic kept for another
            // extension): never heard, so never kept as heard deeper.
            FromKernel::Refused {
                topic: Some(topic),
                message,
            } => {
                script::publish_refused(&self.def.name, &topic, &message);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

/// `data` as a Rune value: unit if it does not convert. A whole number
/// past Rune's integers (above `i64::MAX`) is a float, never wrapped.
pub(crate) fn rune_of(data: serde_json::Value) -> Value {
    serde_json::from_value(fitted(data)).unwrap_or_else(|_| Value::empty())
}

/// `value` with every number above `i64::MAX` a float. JSON read from a
/// line nests at most serde's limit deep; the scripts' own, as deep as
/// [`script::json_of`] lets them.
fn fitted(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value as Json;
    match value {
        Json::Number(n) if n.is_u64() && n.as_i64().is_none() => n
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .map_or(Json::Null, Json::Number),
        Json::Array(values) => Json::Array(values.into_iter().map(fitted).collect()),
        Json::Object(map) => Json::Object(map.into_iter().map(|(k, v)| (k, fitted(v))).collect()),
        value => value,
    }
}

/// The service that hears the kernel's topics the scripts listen to
/// (`imux::listen("pane.exited", ...)`): an operator, which hears all an
/// operator may (what was typed too: the scripts are the person's own,
/// run as an operator's), and says nothing but what it subscribes to;
/// each event handed to the scripts' listeners
/// ([`script::heard`]), each as the role it listened with, at most an
/// operator's for a topic any operator may publish.
pub(crate) struct Listening {
    topics: std::collections::BTreeSet<String>,
}

impl Listening {
    pub(crate) const fn new(topics: std::collections::BTreeSet<String>) -> Self {
        Self { topics }
    }
}

/// The name of the service that hears the scripts' topics ([`Listening`]):
/// no script's service takes it.
pub(crate) const LISTENING: &str = "scripts";

impl imux_kernel::Service for Listening {
    fn name(&self) -> &'static str {
        LISTENING
    }

    fn role(&self) -> Role {
        Role::Operator
    }

    fn start(&mut self) -> Vec<ToKernel> {
        vec![
            ToKernel::Hello {
                name: LISTENING.to_owned(),
                protocol: imux_kernel::PROTOCOL,
                capabilities: vec!["rune".to_owned()],
            },
            ToKernel::Subscribe {
                topics: self.topics.iter().cloned().collect(),
            },
        ]
    }

    fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
        if let FromKernel::Event { topic, data } = message {
            script::heard(&topic, &data);
        }
        Vec::new()
    }
}
