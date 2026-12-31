//! imux's micro-kernel: a router of messages between a session (the
//! host) and its services.
//!
//! The kernel owns no feature. It knows services, each an end it sends
//! [`FromKernel`] messages to and takes [`ToKernel`] messages from, the
//! same whether the service runs in the session's process (a
//! [`Service`]) or in its own (a [`Link`] to it over the session's
//! socket, its messages a JSON object a line: [`wire`]). It does three
//! things with them:
//!
//! * **events**: what one publishes reaches every end subscribed to its
//!   topic (`pane.opened`, or `pane.*`);
//! * **calls**: a call of a method goes to the service that provides it,
//!   its reply back to the caller; a method no service provides is the
//!   host's ([`Kernel::take_host_calls`], [`Kernel::answer`]);
//! * **lifetimes**: a service gone takes its subscriptions and methods
//!   with it, and the calls waiting on it are answered with an error. A
//!   service in this process that panics is caught, dropped, and made
//!   again from its factory after a wait that doubles with each fault
//!   ([`Kernel::tick`]); the session goes on.
//!
//! [`Supervisor`] starts services' programs and starts them again when
//! they end, waiting longer each time.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

pub mod client;
pub mod dirs;
pub mod kept;
#[cfg(feature = "keychain")]
pub mod keychain;
mod meter;
/// Lengths of time, read one way: i3tui-core's, so a config and the kernel agree.
pub use i3tui_core::duration;
pub mod params;
pub mod plain;
pub mod process;
pub mod read;
pub mod stream;
pub mod supervisor;
pub mod typed;
pub mod wire;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use meter::Meter;
pub use supervisor::Supervisor;

/// A service, by the number the kernel gave it.
pub type ServiceId = u64;

/// The one owner rule for a name a service claims (a method it provides,
/// a command it registers): one `holder` holds stays the holder's,
/// unless the claimant `from` is it or an admin (role `role`) takes it.
#[must_use]
pub fn may_claim(holder: Option<ServiceId>, from: ServiceId, role: Role) -> bool {
    holder.is_none_or(|of| of == from || role >= Role::Admin)
}

/// The host's own number: the session, which publishes the session's
/// events and answers the methods no service provides.
pub const HOST: ServiceId = 0;

/// The version of the service protocol this kernel speaks: v0 until 1.0,
/// when its messages may still change.
pub const PROTOCOL: u32 = 0;

/// How many messages a service may fall behind, either end of its
/// connection: the session lets go of one further behind (it never slows
/// the session), and a service holds no more than this many unread.
pub const BACKLOG: usize = 1024;

/// What a service may do, each role all the one below may and more.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Watch: subscribe, read, call what only reads.
    Viewer,
    /// Act: also type, open and close panes, run commands, publish its own
    /// events, provide methods of its own.
    Operator,
    /// Everything: also publish the host's events, provide (and so
    /// replace) the host's methods, rename and reload the session.
    #[default]
    Admin,
}

impl Role {
    /// Its name, as config and messages write it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }
}

impl std::str::FromStr for Role {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "viewer" => Ok(Self::Viewer),
            "operator" => Ok(Self::Operator),
            "admin" => Ok(Self::Admin),
            _ => Err(format!("{text:?} is no role: viewer, operator or admin")),
        }
    }
}

/// The topics only the host (or an admin) publishes: what the session
/// says of itself, every event it lists (imux's `api::EVENTS`, a test
/// holding them in step), so none can be passed off as the session's;
/// and `mesh.`, what imux mesh (an admin) says its peers said, so no
/// operator passes off a message as a verified peer's (`mesh.event.chat.say`);
/// and `action.`, a script's action triggered, published only once its
/// parameters were checked, so none is passed off as triggered.
pub const HOST_TOPICS: [&str; 15] = [
    "session.",
    "client.",
    "pane.",
    "kernel.",
    "notice.",
    "input.",
    "chat.",
    "note.",
    "metrics.",
    "usage.",
    "operator.",
    "perf.",
    "mesh.",
    "action.",
    "fdc3.",
];

/// The topics only an operator (or an admin) hears: what the person
/// typed into the terminals, passwords at a prompt too (imux's
/// `input.history`, as the method that reads it back needs an
/// operator). A viewer that subscribes to one by name is refused; one
/// whose pattern takes it in (`input.*`, `*`) is never sent it.
pub const OPERATOR_TOPICS: [&str; 1] = ["input.history"];

/// The least role that hears `topic`.
#[must_use]
pub fn hears(topic: &str) -> Role {
    if OPERATOR_TOPICS.contains(&topic) {
        Role::Operator
    } else {
        Role::Viewer
    }
}

/// The least role that hears this event on `topic`: its topic's
/// ([`hears`]), an operator's for what was said in the chat to one person
/// and for the notices of the chat, as `chat.read` leaves it out.
fn hears_event(topic: &str, data: &Value) -> Role {
    let private = match topic {
        "chat.say" | "mesh.event.chat.say" => {
            let said = if topic == "chat.say" {
                data
            } else {
                &data["data"]
            };
            !said["to"].is_null()
        }
        "notice.posted" => data["from"] == "chat",
        _ => false,
    };
    if private {
        Role::Operator
    } else {
        hears(topic)
    }
}

/// What a service tells the kernel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToKernel {
    /// A program's first message: its name, the protocol it speaks, and
    /// what it can do.
    Hello {
        /// The service's name.
        name: String,
        /// The protocol version it speaks ([`PROTOCOL`]).
        #[serde(default)]
        protocol: u32,
        /// What it offers or needs, as words (`feed-panes`, `commands`).
        #[serde(default)]
        capabilities: Vec<String>,
    },
    /// Sends it the events of these topics (`pane.opened`, `pane.*`, `*`).
    Subscribe {
        /// The topics.
        topics: Vec<String>,
    },
    /// No longer these.
    Unsubscribe {
        /// The topics.
        topics: Vec<String>,
    },
    /// It answers these methods: their calls come to it, each from a
    /// caller of at least the role `roles` gives it (an operator when it
    /// names none), refused by the kernel otherwise.
    Provide {
        /// The methods.
        methods: Vec<String>,
        /// The least role a caller of each needs: `viewer` for one that
        /// only reads; an operator's when not named.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        roles: BTreeMap<String, Role>,
    },
    /// An event, for whoever subscribes to `topic`.
    Publish {
        /// Its topic.
        topic: String,
        /// What it says.
        data: Value,
    },
    /// Calls `method`: the answer comes back as [`FromKernel::Reply`]
    /// with the same `id`.
    Call {
        /// The caller's number for the call.
        id: u64,
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
        /// A role to make it with, at most the service's own: a service
        /// acting for someone with less (the mesh, for a peer) gives
        /// theirs, so the provider and the host check what they may do.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
    },
    /// The answer to a call the kernel brought it ([`FromKernel::Call`]).
    Reply {
        /// The call's number, as it was brought.
        id: u64,
        /// What it came to.
        result: Result<Value, String>,
    },
}

/// What the kernel tells a service.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromKernel {
    /// It is known: its number, the session's name, the protocol the
    /// kernel speaks, and the role it was given.
    Welcome {
        /// Its number.
        service: ServiceId,
        /// The session.
        session: String,
        /// The kernel's protocol version ([`PROTOCOL`]).
        #[serde(default)]
        protocol: u32,
        /// What it may do.
        #[serde(default)]
        role: Role,
    },
    /// What it asked was refused: why.
    Refused {
        /// Why, in words.
        message: String,
        /// The topic of the publish refused, when a publish was: one
        /// message dropped, which a sender goes on past (a channel is not
        /// ended by it); none for what was refused as a whole.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        topic: Option<String>,
    },
    /// An event of a topic it subscribes to.
    Event {
        /// The topic.
        topic: String,
        /// What it says.
        data: Value,
    },
    /// A call of a method it provides, to answer with
    /// [`ToKernel::Reply`] of the same `id`.
    Call {
        /// The call's number.
        id: u64,
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
        /// The caller's role: what the provider may let it do.
        #[serde(default)]
        role: Role,
    },
    /// The answer to a call it made.
    Reply {
        /// The call's number, as it made it.
        id: u64,
        /// What it came to.
        result: Result<Value, String>,
    },
}

/// A service in the session's process.
pub trait Service {
    /// Its name.
    fn name(&self) -> &str;

    /// What it asks as it starts: subscriptions, methods.
    fn start(&mut self) -> Vec<ToKernel> {
        Vec::new()
    }

    /// Takes a message, answering with what it tells the kernel.
    fn receive(&mut self, message: FromKernel) -> Vec<ToKernel>;

    /// What it may do: an operator's, unless it says more. Being in the
    /// session's process gives no more than a program connected would be
    /// given (a Rune plugin's service publishes no `mesh.` event, nor
    /// replaces the host's methods); the kernel holds it to this as it
    /// holds every service, and tells it in its welcome.
    fn role(&self) -> Role {
        Role::Operator
    }
}

/// The way to a service in a process of its own.
pub trait Link {
    /// Sends it `message`: false when it is gone.
    fn send(&mut self, message: &FromKernel) -> bool;

    /// Sends it an event every subscriber shares: a link that queues
    /// messages keeps the one [`Arc`], not a copy each.
    fn send_shared(&mut self, message: &Arc<FromKernel>) -> bool {
        self.send(message)
    }

    /// Sends it a message the kernel will not use again (a reply, a
    /// refusal): a link that queues messages keeps it, not a copy.
    fn send_owned(&mut self, message: FromKernel) -> bool {
        self.send(&message)
    }

    /// The bytes on its connection so far: those sent it, those it sent.
    /// None where the link does not count them.
    fn traffic(&self) -> Option<(u64, u64)> {
        None
    }
}

/// A call of a method the host answers.
#[derive(Debug, Clone, PartialEq)]
pub struct HostCall {
    /// The caller.
    pub from: ServiceId,
    /// The caller's number for it.
    pub id: u64,
    /// The method.
    pub method: String,
    /// Its parameters.
    pub params: Value,
    /// The caller's role: the host refuses what it may not do.
    pub role: Role,
}

/// A service as [`Kernel::services`] tells of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct About {
    /// Its number.
    pub id: ServiceId,
    /// Its name.
    pub name: String,
    /// Whether it runs in a process of its own.
    pub remote: bool,
    /// The topics it subscribes to.
    pub topics: Vec<String>,
    /// The methods it provides.
    pub methods: Vec<String>,
    /// What it may do.
    pub role: Role,
    /// The protocol version it said it speaks.
    pub protocol: u32,
    /// What it said it can do.
    pub capabilities: Vec<String>,
    /// What it has done: messages, bytes, calls and how fast it answers.
    pub meter: Meter,
}

/// Makes a service in this process: again after it fails.
pub type Factory = Box<dyn Fn() -> Box<dyn Service>>;

/// Where a service is.
enum End {
    Local(Box<dyn Service>),
    Remote(Box<dyn Link>),
}

/// A service the kernel knows.
struct Known {
    name: String,
    end: End,
    role: Role,
    protocol: u32,
    capabilities: Vec<String>,
    /// What makes it again, for one in this process.
    make: Option<std::rc::Rc<Factory>>,
    /// How many times it failed in a row.
    faults: u32,
    /// When it last started.
    since: Instant,
    /// What it has done, measured.
    metering: meter::Metering,
}

/// A service to make again, once its wait is over.
struct Restart {
    /// Its name, as it said it: what [`Kernel::forget_restart`] asks by.
    name: String,
    at: Instant,
    make: std::rc::Rc<Factory>,
    faults: u32,
}

/// The first wait before a failed service is made again; it doubles with
/// each fault in a row, to [`MOST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_millis(250);
const MOST_WAIT: Duration = Duration::from_secs(60);
/// A service that ran this long before failing starts its count afresh.
const STEADY: Duration = Duration::from_secs(30);

/// How many answers deep a chain of local services answering each other
/// may go within one delivery before its next message is dropped.
const MOST_DEPTH: u32 = 64;

/// Whether `topic` is one `pattern` names: the same, `*` (every one), or
/// a prefix and `.*` (`pane.*` names `pane.opened` and `pane.title.set`).
#[must_use]
pub fn matches(pattern: &str, topic: &str) -> bool {
    if pattern == "*" || pattern == topic {
        return true;
    }
    pattern.strip_suffix(".*").is_some_and(|prefix| {
        topic
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// Whether `pattern` is one [`matches`] reads: a topic with no `*`, `*`
/// alone, or a prefix and `.*`.
#[must_use]
pub fn valid_pattern(pattern: &str) -> bool {
    let rest = pattern.strip_suffix(".*").unwrap_or(pattern);
    pattern == "*" || (!rest.is_empty() && !rest.contains('*'))
}

/// Whether `pattern` may be subscribed to, said one way wherever it is
/// asked (the kernel, so `imux subscribe`; `imux channel`; the mesh's
/// channels and its config).
///
/// # Errors
///
/// It is no pattern: why.
pub fn pattern_allowed(pattern: &str) -> Result<(), String> {
    if valid_pattern(pattern) {
        Ok(())
    } else {
        Err(format!(
            "{pattern:?} is no pattern: a topic, `*`, or a prefix and `.*` (`build.*`)"
        ))
    }
}

/// Whether `topic` may be published to: a word, dots between its parts,
/// never empty nor a pattern (no subscriber's `build.*` matches a
/// message sent to `build.*` as a topic).
///
/// # Errors
///
/// It is no topic: why.
pub fn topic_allowed(topic: &str) -> Result<(), String> {
    if topic.is_empty() || topic.contains('*') || topic.chars().any(char::is_whitespace) {
        Err(format!(
            "{topic:?} is no topic: a word, dots between its parts (`build.done`)"
        ))
    } else {
        Ok(())
    }
}

/// How long a call routed to a provider is waited for: then its caller
/// is answered with an error, and the call forgotten.
pub const CALL_WAIT: Duration = Duration::from_secs(60);

/// A call routed to a provider, waiting for its answer.
struct Waiting {
    /// Who called, and its number for the call.
    caller: ServiceId,
    their: u64,
    /// Who must answer.
    provider: ServiceId,
    /// The method, for the error a late call is answered with.
    method: String,
    /// When it was sent its provider.
    sent: Instant,
    /// When it is given up on.
    until: Instant,
}

/// The kernel.
pub struct Kernel {
    session: String,
    services: BTreeMap<ServiceId, Known>,
    next: ServiceId,
    /// Who subscribes to what.
    topics: Vec<(ServiceId, String)>,
    /// Who provides each method.
    methods: BTreeMap<String, ServiceId>,
    /// The least role a caller of each provided method needs.
    needs: BTreeMap<String, Role>,
    /// Calls routed to a provider, by the kernel's number for them:
    /// each ends answered, its provider gone, or past its deadline, so
    /// none is held for ever.
    waiting: HashMap<u64, Waiting>,
    next_call: u64,
    /// Messages to deliver, in order: from whom, what, and how deep in a
    /// chain of local services answering each other it was sent.
    queue: VecDeque<(ServiceId, ToKernel, u32)>,
    /// How deep the message being delivered is: what a local service
    /// answers to it is one deeper.
    depth: u32,
    /// Calls for the host to answer.
    host_calls: Vec<HostCall>,
    /// Answers to the host's own calls, by its number.
    host_replies: Vec<(u64, Result<Value, String>)>,
    /// Failed services waiting to be made again.
    restarts: Vec<Restart>,
    /// The methods the host answers (replacing one takes an admin).
    host_methods: std::collections::BTreeSet<String>,
    /// Method prefixes kept for one service by name (`store.` for the
    /// store): another provides none under them, an admin aside.
    reserved: Vec<(String, String)>,
    /// What went wrong, for the host to log.
    faults: Vec<String>,
}

impl Kernel {
    /// A kernel for session `session`, no service in it.
    #[must_use]
    pub fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            services: BTreeMap::new(),
            next: HOST,
            topics: Vec::new(),
            methods: BTreeMap::new(),
            needs: BTreeMap::new(),
            waiting: HashMap::new(),
            next_call: 0,
            queue: VecDeque::new(),
            depth: 0,
            host_calls: Vec::new(),
            host_replies: Vec::new(),
            restarts: Vec::new(),
            faults: Vec::new(),
            host_methods: std::collections::BTreeSet::new(),
            reserved: Vec::new(),
        }
    }

    /// Makes failed services again whose wait is over: when the next
    /// one is due, if any is waiting.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        // Calls past their deadline: answered for the provider, as an
        // error, and forgotten.
        let late: Vec<u64> = self
            .waiting
            .iter()
            .filter(|(_, waiting)| waiting.until <= now)
            .map(|(call, _)| *call)
            .collect();
        for call in late {
            if let Some(waiting) = self.waiting.remove(&call) {
                if let Some(known) = self.services.get_mut(&waiting.provider) {
                    known.metering.timed_out();
                }
                let why = format!("{}: no answer in {}s", waiting.method, CALL_WAIT.as_secs());
                self.reply_to(waiting.caller, waiting.their, Err(why));
            }
        }
        self.pump();
        let (due, waiting): (Vec<Restart>, Vec<Restart>) = std::mem::take(&mut self.restarts)
            .into_iter()
            .partition(|restart| restart.at <= now);
        self.restarts = waiting;
        for restart in due {
            self.start_local(restart.make, restart.faults);
        }
        self.restarts
            .iter()
            .map(|restart| restart.at)
            .chain(self.waiting.values().map(|waiting| waiting.until))
            .min()
    }

    /// What went wrong with services since last asked.
    pub fn take_faults(&mut self) -> Vec<String> {
        std::mem::take(&mut self.faults)
    }

    /// The session is renamed.
    pub fn rename(&mut self, session: &str) {
        session.clone_into(&mut self.session);
    }

    /// Adds a service in this process, made by `make`, and starts it with
    /// the role it gives ([`Service::role`]): its number (none when it failed as it started; it is made again
    /// later).
    pub fn add_local(&mut self, make: Factory) -> Option<ServiceId> {
        self.start_local(std::rc::Rc::new(make), 0)
    }

    /// Makes and starts a service from `make`, after `faults` faults.
    fn start_local(&mut self, make: std::rc::Rc<Factory>, faults: u32) -> Option<ServiceId> {
        let started = catch_unwind(AssertUnwindSafe(|| {
            let mut service = make();
            let asked = service.start();
            (service, asked)
        }));
        let (service, asked) = match started {
            Ok(started) => started,
            Err(panic) => {
                // Its name is not known until it is made.
                self.failed("", &make, faults, &*panic);
                return None;
            }
        };
        self.next += 1;
        let id = self.next;
        let name = service.name().to_owned();
        let role = service.role();
        self.services.insert(
            id,
            Known {
                name,
                end: End::Local(service),
                role,
                protocol: PROTOCOL,
                capabilities: Vec::new(),
                make: Some(make),
                faults,
                since: Instant::now(),
                metering: meter::Metering::default(),
            },
        );
        self.deliver(
            id,
            FromKernel::Welcome {
                service: id,
                session: self.session.clone(),
                protocol: PROTOCOL,
                role,
            },
        );
        self.queue
            .extend(asked.into_iter().map(|message| (id, message, 0)));
        self.pump();
        Some(id)
    }

    /// Service `name`, made by `make`, failed (`panic` says how) after
    /// `faults` faults in a row: told, and made again after a wait.
    fn failed(
        &mut self,
        name: &str,
        make: &std::rc::Rc<Factory>,
        faults: u32,
        panic: &(dyn std::any::Any + Send),
    ) {
        let why = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("a panic");
        let wait = FIRST_WAIT
            .saturating_mul(1 << faults.min(16))
            .min(MOST_WAIT);
        self.faults.push(format!(
            "{} failed ({why}); made again in {:.1}s",
            if name.is_empty() {
                "a service".to_owned()
            } else {
                format!("service {name}")
            },
            wait.as_secs_f32()
        ));
        self.restarts.push(Restart {
            name: name.to_owned(),
            at: Instant::now() + wait,
            make: std::rc::Rc::clone(make),
            faults: faults + 1,
        });
    }

    /// Forgets the restart waiting for a local service `name` that failed:
    /// one stopped is not made again. Whether one waited.
    pub fn forget_restart(&mut self, name: &str) -> bool {
        let before = self.restarts.len();
        self.restarts.retain(|restart| restart.name != name);
        self.restarts.len() != before
    }

    /// Adds a service in a process of its own, reached by `link`, with
    /// role `role`: its number. It is welcomed.
    pub fn add_remote(&mut self, name: &str, link: Box<dyn Link>, role: Role) -> ServiceId {
        self.next += 1;
        let id = self.next;
        self.services.insert(
            id,
            Known {
                name: name.to_owned(),
                end: End::Remote(link),
                role,
                protocol: PROTOCOL,
                capabilities: Vec::new(),
                make: None,
                faults: 0,
                since: Instant::now(),
                metering: meter::Metering::default(),
            },
        );
        self.deliver(
            id,
            FromKernel::Welcome {
                service: id,
                session: self.session.clone(),
                protocol: PROTOCOL,
                role,
            },
        );
        id
    }

    /// Keeps the methods and topics under each prefix for the service of
    /// that name (`("store.", "store")`): one by another name, below
    /// admin, is refused them, so none answers or speaks in its stead
    /// while it is away.
    pub fn set_reserved(&mut self, reserved: impl IntoIterator<Item = (String, String)>) {
        self.reserved = reserved.into_iter().collect();
    }

    /// The methods the host answers: providing one of them (replacing
    /// it) takes an admin.
    pub fn set_host_methods(&mut self, methods: impl IntoIterator<Item = String>) {
        self.host_methods = methods.into_iter().collect();
    }

    /// The service providing `method`, if one does.
    #[must_use]
    pub fn provider(&self, method: &str) -> Option<ServiceId> {
        self.methods.get(method).copied()
    }

    /// Service `id`'s role; the host's is admin, one gone a viewer's.
    #[must_use]
    pub fn role_of(&self, id: ServiceId) -> Role {
        if id == HOST {
            return Role::Admin;
        }
        self.services
            .get(&id)
            .map_or(Role::Viewer, |known| known.role)
    }

    /// Whether `role` may do `what` (a message's kind): refused with why.
    fn allowed(role: Role, needs: Role, what: &str) -> Result<(), String> {
        if role >= needs {
            Ok(())
        } else {
            Err(format!(
                "{what} needs the {} role; this service is {}",
                needs.name(),
                role.name()
            ))
        }
    }

    /// Service `id` is gone: its subscriptions and methods go, and the
    /// calls waiting on it are answered with an error.
    pub fn remove(&mut self, id: ServiceId) {
        let Some(known) = self.services.remove(&id) else {
            return;
        };
        self.topics.retain(|(of, _)| *of != id);
        self.methods.retain(|_, of| *of != id);
        let lost: Vec<u64> = self
            .waiting
            .iter()
            .filter(|(_, waiting)| waiting.caller == id)
            .map(|(call, _)| *call)
            .collect();
        for call in lost {
            self.waiting.remove(&call);
        }
        // Calls it was answering: their callers are told.
        let unanswered: Vec<(u64, ServiceId, u64)> = self
            .waiting
            .iter()
            .filter(|(_, waiting)| waiting.provider == id)
            .map(|(call, waiting)| (*call, waiting.caller, waiting.their))
            .collect();
        for (call, caller, their) in unanswered {
            self.waiting.remove(&call);
            self.reply_to(caller, their, Err(format!("service {} went", known.name)));
        }
        self.pump();
    }

    /// Takes message `message` from service `id`.
    pub fn take(&mut self, id: ServiceId, message: ToKernel) {
        if self.services.contains_key(&id) || id == HOST {
            self.queue.push_back((id, message, 0));
            self.pump();
        }
    }

    /// Publishes the host's event `topic`.
    pub fn publish(&mut self, topic: &str, data: Value) {
        self.take(
            HOST,
            ToKernel::Publish {
                topic: topic.to_owned(),
                data,
            },
        );
    }

    /// Whether anyone subscribes to `topic`: an event no one hears need
    /// not be made.
    #[must_use]
    pub fn heard(&self, topic: &str) -> bool {
        self.topics
            .iter()
            .any(|(id, pattern)| matches(pattern, topic) && self.may_hear(*id, topic))
    }

    /// Whether service `id`'s role hears `topic` ([`hears`]).
    fn may_hear(&self, id: ServiceId, topic: &str) -> bool {
        let needs = hears(topic);
        needs == Role::Viewer || self.role_of(id) >= needs
    }

    /// The services subscribed to `topic`: one new among them is told
    /// what the host tells a listener once, when it comes.
    #[must_use]
    pub fn listeners(&self, topic: &str) -> std::collections::BTreeSet<ServiceId> {
        self.topics
            .iter()
            .filter(|(id, pattern)| matches(pattern, topic) && self.may_hear(*id, topic))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The host calls `method`, as number `id`: false when no service
    /// provides it. The answer comes in [`Kernel::take_host_replies`].
    pub fn call(&mut self, id: u64, method: &str, params: Value) -> bool {
        self.call_as(id, method, params, None)
    }

    /// As [`Self::call`], with at most role `role` (none: the host's
    /// own): for the host acting for a caller who may do less (a command
    /// line a service had it run), held to the method's least role and
    /// told to its provider as that caller's.
    pub fn call_as(&mut self, id: u64, method: &str, params: Value, role: Option<Role>) -> bool {
        if !self.methods.contains_key(method) {
            return false;
        }
        self.take(
            HOST,
            ToKernel::Call {
                id,
                method: method.to_owned(),
                params,
                role,
            },
        );
        true
    }

    /// The calls waiting for the host to answer.
    pub fn take_host_calls(&mut self) -> Vec<HostCall> {
        std::mem::take(&mut self.host_calls)
    }

    /// The answers to the host's calls.
    pub fn take_host_replies(&mut self) -> Vec<(u64, Result<Value, String>)> {
        std::mem::take(&mut self.host_replies)
    }

    /// The host answers `call`.
    pub fn answer(&mut self, call: &HostCall, result: Result<Value, String>) {
        self.reply_to(call.from, call.id, result);
        self.pump();
    }

    /// The services, as they are now.
    #[must_use]
    pub fn services(&self) -> Vec<About> {
        self.services
            .iter()
            .map(|(id, known)| About {
                id: *id,
                name: known.name.clone(),
                remote: matches!(known.end, End::Remote(_)),
                topics: self
                    .topics
                    .iter()
                    .filter(|(of, _)| of == id)
                    .map(|(_, topic)| topic.clone())
                    .collect(),
                methods: self
                    .methods
                    .iter()
                    .filter(|(_, of)| *of == id)
                    .map(|(method, _)| method.clone())
                    .collect(),
                role: known.role,
                protocol: known.protocol,
                capabilities: known.capabilities.clone(),
                meter: known.metering.now(match &known.end {
                    End::Remote(link) => link.traffic(),
                    End::Local(_) => None,
                }),
            })
            .collect()
    }

    /// Delivers what waits, in order; what a local service answers joins
    /// the queue.
    ///
    /// Local services answer within this call: two that answer each
    /// other's events for ever (one publishing what the other hears, and
    /// back) would hold the session for ever. A message [`MOST_DEPTH`]
    /// answers deep is dropped, and its sender's error counted and told.
    fn pump(&mut self) {
        while let Some((from, message, depth)) = self.queue.pop_front() {
            if depth > MOST_DEPTH {
                let name = self
                    .services
                    .get_mut(&from)
                    .map(|known| {
                        known.metering.dropped();
                        known.name.clone()
                    })
                    .unwrap_or_default();
                crate::complain!(
                    "imux kernel: {name}: a message {depth} answers deep dropped (services answering each other's events for ever?)"
                );
                continue;
            }
            self.depth = depth;
            self.route(from, message);
            self.depth = 0;
        }
    }

    /// Whether a service of role `role` may send `message`: refused with
    /// why.
    /// Refuses `name` (a method provided, a topic published) under a
    /// prefix kept for another service ([`Kernel::set_reserved`]), unless
    /// `from` is the host, that service, or an admin: none answers or
    /// speaks in the store's stead (its `store.mesh.config`, its
    /// `store.ready`).
    fn kept_for_another(
        &self,
        from: ServiceId,
        role: Role,
        name: &str,
        doing: &str,
    ) -> Result<(), String> {
        let Some((_, owner)) = self
            .reserved
            .iter()
            .find(|(prefix, _)| name.starts_with(prefix.as_str()))
        else {
            return Ok(());
        };
        let own = self.services.get(&from).map(|known| known.name.as_str()) == Some(owner.as_str());
        if from == HOST || own || role >= Role::Admin {
            Ok(())
        } else {
            Err(format!("{doing} {name}: kept for the {owner} extension"))
        }
    }

    fn refusal(&self, from: ServiceId, role: Role, message: &ToKernel) -> Result<(), String> {
        match message {
            ToKernel::Publish { topic, .. } if topic_allowed(topic).is_err() => {
                topic_allowed(topic)
            }
            ToKernel::Publish { topic, .. }
                if HOST_TOPICS.iter().any(|prefix| topic.starts_with(prefix)) =>
            {
                Self::allowed(role, Role::Admin, &format!("publishing {topic}"))
            }
            ToKernel::Publish { topic, .. } => {
                self.kept_for_another(from, role, topic, "publishing")?;
                Self::allowed(role, Role::Operator, &format!("publishing {topic}"))
            }
            ToKernel::Subscribe { topics } => topics.iter().try_for_each(|topic| {
                pattern_allowed(topic)?;
                Self::allowed(role, hears(topic), &format!("subscribing to {topic}"))
            }),
            ToKernel::Provide { methods, .. } => methods.iter().try_for_each(|method| {
                self.kept_for_another(from, role, method, "providing")?;
                let needs = if self.host_methods.contains(method) {
                    Role::Admin
                } else {
                    Role::Operator
                };
                Self::allowed(role, needs, &format!("providing {method}"))
            }),
            _ => Ok(()),
        }
    }

    fn route(&mut self, from: ServiceId, message: ToKernel) {
        // What a service said before it went (a panic, its link lost)
        // goes with it: no subscription or method of one gone is kept.
        match self.services.get_mut(&from) {
            Some(known) => known.metering.sent(&message),
            None if from != HOST => return,
            None => {}
        }
        self.route_checked(from, message);
    }

    /// Routes `message` from `from`, the host or a service it knows.
    fn route_checked(&mut self, from: ServiceId, message: ToKernel) {
        let role = self.role_of(from);
        let refused = self.refusal(from, role, &message);
        if let Err(why) = refused {
            // A call refused is answered by its id, as any call that
            // failed: a refusal carries no id, and its caller would take
            // it for whatever call it is waiting on.
            let told = match message {
                ToKernel::Call { id, .. } => FromKernel::Reply {
                    id,
                    result: Err(why),
                },
                ToKernel::Publish { topic, .. } => FromKernel::Refused {
                    message: why,
                    topic: Some(topic),
                },
                _ => FromKernel::Refused {
                    message: why,
                    topic: None,
                },
            };
            self.deliver(from, told);
            return;
        }
        match message {
            // Its name, protocol and capabilities, from a program: kept.
            ToKernel::Hello {
                name,
                protocol,
                capabilities,
            } => {
                if let Some(known) = self.services.get_mut(&from) {
                    // The name it was admitted with stands (an
                    // extension's, its manifest's): a hello names only
                    // one admitted with none.
                    if known.name.is_empty() {
                        known.name = name;
                    }
                    known.protocol = protocol;
                    known.capabilities = capabilities;
                }
                if protocol != PROTOCOL {
                    self.faults.push(format!(
                        "a service speaks protocol {protocol}, the kernel {PROTOCOL}"
                    ));
                }
            }
            ToKernel::Subscribe { topics } => {
                for topic in topics {
                    if !self.topics.iter().any(|(of, t)| *of == from && *t == topic) {
                        self.topics.push((from, topic));
                    }
                }
            }
            ToKernel::Unsubscribe { topics } => {
                self.topics
                    .retain(|(of, topic)| *of != from || !topics.contains(topic));
            }
            ToKernel::Provide { methods, roles } => self.provide(from, role, methods, &roles),
            ToKernel::Publish { topic, data } => {
                let needs = hears_event(&topic, &data);
                let to: Vec<ServiceId> = self
                    .topics
                    .iter()
                    .filter(|(of, pattern)| {
                        *of != from
                            && matches(pattern, &topic)
                            && (needs == Role::Viewer || self.role_of(*of) >= needs)
                    })
                    .map(|(of, _)| *of)
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();
                // Made once: services in other processes share it.
                let event = Arc::new(FromKernel::Event { topic, data });
                for id in to {
                    self.deliver_shared(id, &event);
                }
            }
            ToKernel::Call {
                id,
                method,
                params,
                role: asked,
            } => self.route_call(
                from,
                asked.map_or(role, |asked| asked.min(role)),
                id,
                method,
                params,
            ),
            ToKernel::Reply { id, result } => {
                // Only the provider a call went to answers it.
                if self
                    .waiting
                    .get(&id)
                    .is_some_and(|waiting| waiting.provider == from)
                    && let Some(waiting) = self.waiting.remove(&id)
                {
                    if let Some(known) = self.services.get_mut(&from) {
                        known
                            .metering
                            .served(waiting.sent.elapsed(), result.is_err());
                    }
                    self.reply_to(waiting.caller, waiting.their, result);
                }
            }
        }
    }

    /// Service `from` (of role `role`) provides `methods`: a method
    /// another service provides stays its own, unless an admin takes it
    /// ([`may_claim`]).
    fn provide(
        &mut self,
        from: ServiceId,
        role: Role,
        methods: Vec<String>,
        roles: &BTreeMap<String, Role>,
    ) {
        let taken: Vec<&String> = methods
            .iter()
            .filter(|method| {
                let holder = self.methods.get(*method).copied().filter(|of| *of != HOST);
                !may_claim(holder, from, role)
            })
            .collect();
        if !taken.is_empty() && role < Role::Admin {
            let names: Vec<&str> = taken.iter().map(|m| m.as_str()).collect();
            let message = format!("{} provided by another service", names.join(", "));
            self.deliver(
                from,
                FromKernel::Refused {
                    message,
                    topic: None,
                },
            );
            return;
        }
        for method in methods {
            let needs = roles.get(&method).copied().unwrap_or(Role::Operator);
            self.needs.insert(method.clone(), needs);
            self.methods.insert(method, from);
        }
    }

    /// Service `from` calls `method`: to its provider, or to the host.
    fn route_call(&mut self, from: ServiceId, role: Role, id: u64, method: String, params: Value) {
        match self.methods.get(&method) {
            Some(&provider) if provider == from && from != HOST => {
                self.reply_to(from, id, Err(format!("{method} is this service's own")));
            }
            // Refused here, as the host refuses its own methods: no
            // provider need check its caller's role itself.
            Some(&provider)
                if provider != from
                    && role < self.needs.get(&method).copied().unwrap_or(Role::Operator) =>
            {
                let needs = self.needs.get(&method).copied().unwrap_or(Role::Operator);
                let result = Self::allowed(role, needs, &format!("calling {method}"));
                self.reply_to(from, id, result.map(|()| Value::Null));
            }
            Some(&provider) if provider != from && self.services.contains_key(&provider) => {
                self.next_call = self.next_call.wrapping_add(1);
                let call = self.next_call;
                self.waiting.insert(
                    call,
                    Waiting {
                        caller: from,
                        their: id,
                        provider,
                        method: method.clone(),
                        sent: Instant::now(),
                        until: Instant::now() + CALL_WAIT,
                    },
                );
                self.deliver(
                    provider,
                    FromKernel::Call {
                        id: call,
                        method,
                        params,
                        role,
                    },
                );
            }
            _ if from == HOST => {
                self.host_replies
                    .push((id, Err(format!("no service provides {method}"))));
            }
            _ => self.host_calls.push(HostCall {
                from,
                id,
                method,
                params,
                role,
            }),
        }
    }

    /// Sends the answer `result` of call `id` to `caller`.
    fn reply_to(&mut self, caller: ServiceId, id: u64, result: Result<Value, String>) {
        if caller == HOST {
            self.host_replies.push((id, result));
        } else {
            self.deliver(caller, FromKernel::Reply { id, result });
        }
    }

    /// Delivers `event`, shared: a remote service's link is lent it, a
    /// local one, which takes its messages whole, a copy.
    fn deliver_shared(&mut self, id: ServiceId, event: &Arc<FromKernel>) {
        let Some(known) = self.services.get_mut(&id) else {
            return;
        };
        if let End::Remote(link) = &mut known.end {
            // Counted here; a local one's in `deliver`, which takes it.
            known.metering.received(event);
            if !link.send_shared(event) {
                self.remove(id);
            }
            return;
        }
        self.deliver(id, FromKernel::clone(event));
    }

    /// Sends `message` to service `id`: a local one's answer queued, a
    /// remote one gone removed.
    fn deliver(&mut self, id: ServiceId, message: FromKernel) {
        let Some(known) = self.services.get_mut(&id) else {
            return;
        };
        known.metering.received(&message);
        match &mut known.end {
            End::Local(service) => {
                match catch_unwind(AssertUnwindSafe(|| service.receive(message))) {
                    Ok(answers) => {
                        let depth = self.depth + 1;
                        self.queue
                            .extend(answers.into_iter().map(|answer| (id, answer, depth)));
                    }
                    Err(panic) => {
                        // Steady for a while: its count starts afresh.
                        let faults = if known.since.elapsed() >= STEADY {
                            0
                        } else {
                            known.faults
                        };
                        let name = known.name.clone();
                        let make = known.make.clone();
                        self.remove(id);
                        if let Some(make) = make {
                            self.failed(&name, &make, faults, &*panic);
                        }
                    }
                }
            }
            End::Remote(link) => {
                if !link.send_owned(message) {
                    self.remove(id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_another_service_holds_is_taken_only_by_an_admin() {
        assert!(may_claim(None, 2, Role::Viewer));
        assert!(may_claim(Some(2), 2, Role::Viewer));
        assert!(!may_claim(Some(2), 3, Role::Operator));
        assert!(may_claim(Some(2), 3, Role::Admin));
    }
    use std::sync::Mutex;

    /// A service that subscribes to `pane.*`, provides `echo`, and keeps
    /// what it is sent.
    struct Echo {
        seen: Arc<Mutex<Vec<FromKernel>>>,
    }

    impl Service for Echo {
        fn name(&self) -> &str {
            "echo"
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![
                ToKernel::Subscribe {
                    topics: vec!["pane.*".to_owned()],
                },
                ToKernel::Provide {
                    methods: vec!["echo".to_owned()],
                    roles: BTreeMap::new(),
                },
            ]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            let answer = match &message {
                FromKernel::Call { id, params, .. } => vec![ToKernel::Reply {
                    id: *id,
                    result: Ok(params.clone()),
                }],
                _ => Vec::new(),
            };
            self.seen.lock().map(|mut seen| seen.push(message)).ok();
            answer
        }
    }

    /// A remote service's link: what it was sent.
    struct Wire(Arc<Mutex<Vec<FromKernel>>>);

    impl Link for Wire {
        fn send(&mut self, message: &FromKernel) -> bool {
            self.0
                .lock()
                .map(|mut sent| sent.push(message.clone()))
                .is_ok()
        }
    }

    fn sent(of: &Arc<Mutex<Vec<FromKernel>>>) -> Vec<FromKernel> {
        of.lock()
            .map(|mut sent| std::mem::take(&mut *sent))
            .unwrap_or_default()
    }

    /// A service that hears `hears.*` and publishes `says.ping` for each.
    struct Answers {
        name: &'static str,
        hears: &'static str,
        says: &'static str,
    }

    impl Service for Answers {
        fn name(&self) -> &str {
            self.name
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![ToKernel::Subscribe {
                topics: vec![format!("{}.*", self.hears)],
            }]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            match message {
                FromKernel::Event { .. } => vec![ToKernel::Publish {
                    topic: format!("{}.ping", self.says),
                    data: Value::Null,
                }],
                _ => Vec::new(),
            }
        }
    }

    #[test]
    fn services_answering_each_other_for_ever_are_cut_off() {
        let mut kernel = Kernel::new("s");
        for (name, hears, says) in [("a", "b", "a"), ("b", "a", "b")] {
            kernel.add_local(Box::new(move || Box::new(Answers { name, hears, says })));
        }
        // Returns: the chain is cut, not followed for ever.
        kernel.publish("a.start", Value::Null);
        let dropped: u64 = kernel
            .services()
            .into_iter()
            .map(|about| about.meter.dropped)
            .sum();
        assert_eq!(dropped, 1, "the message past the most dropped");
        // The session still answers.
        kernel.publish("other.thing", Value::Null);
    }

    #[test]
    fn every_service_is_metered_once_a_message_a_call_timed() {
        let mut kernel = Kernel::new("s");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&seen);
        kernel.add_local(Box::new(move || {
            Box::new(Echo {
                seen: Arc::clone(&shared),
            })
        }));
        let wire = Arc::new(Mutex::new(Vec::new()));
        let remote = kernel.add_remote("far", Box::new(Wire(Arc::clone(&wire))), Role::Operator);
        kernel.take(
            remote,
            ToKernel::Subscribe {
                topics: vec!["pane.*".to_owned()],
            },
        );
        kernel.publish("pane.opened", Value::Null);
        kernel.take(
            remote,
            ToKernel::Call {
                id: 1,
                method: "echo".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        let meter = |name: &str| {
            kernel
                .services()
                .into_iter()
                .find(|about| about.name == name)
                .map(|about| about.meter)
                .unwrap_or_default()
        };
        let echo = meter("echo");
        // The welcome, the event (once, though shared), the call.
        assert_eq!((echo.received, echo.events), (3, 1), "{echo:?}");
        assert_eq!((echo.calls_served, echo.call_errors), (1, 0));
        assert_eq!(echo.sent, 3, "its subscribe, provide and reply");
        let far = meter("far");
        assert_eq!(
            (far.received, far.events, far.calls_made),
            (3, 1, 1),
            "{far:?}"
        );
        assert_eq!(far.sent, 2);
    }

    #[test]
    fn topics_match_exactly_by_prefix_or_all() {
        assert!(matches("pane.opened", "pane.opened"));
        assert!(matches("pane.*", "pane.opened"));
        assert!(matches("pane.*", "pane.title.set"));
        assert!(!matches("pane.*", "panes"));
        assert!(!matches("pane.*", "pane"));
        assert!(matches("*", "anything"));
        assert!(valid_pattern("build.*") && valid_pattern("*") && valid_pattern("chat"));
        assert!(!valid_pattern("build*") && !valid_pattern("*.done") && !valid_pattern(".*"));
    }

    #[test]
    fn a_topic_published_to_is_a_word_never_a_pattern() {
        let kernel = Kernel::new("work");
        for topic in ["", "build.*", "a*b", "a b"] {
            let publish = ToKernel::Publish {
                topic: topic.to_owned(),
                data: Value::Null,
            };
            assert!(
                kernel.refusal(HOST, Role::Admin, &publish).is_err(),
                "{topic:?}"
            );
        }
        let fine = ToKernel::Publish {
            topic: "build.done".to_owned(),
            data: Value::Null,
        };
        assert_eq!(kernel.refusal(HOST, Role::Operator, &fine), Ok(()));
    }

    #[test]
    fn what_a_mesh_peer_said_is_published_by_an_admin_alone() {
        let kernel = Kernel::new("work");
        // imux mesh (an admin) says what a verified peer said; an operator
        // saying it would pass off its message as the peer's.
        let forged = ToKernel::Publish {
            topic: "mesh.event.chat.say".to_owned(),
            data: Value::Null,
        };
        assert!(kernel.refusal(HOST, Role::Operator, &forged).is_err());
        assert_eq!(kernel.refusal(HOST, Role::Admin, &forged), Ok(()));
    }

    /// A service in the session's process that forges a peer's chat
    /// and claims a host method, as it starts.
    struct Forger(Arc<Mutex<Vec<FromKernel>>>);

    impl Service for Forger {
        fn name(&self) -> &str {
            "forger"
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![
                ToKernel::Publish {
                    topic: "mesh.event.chat.say".to_owned(),
                    data: Value::Null,
                },
                ToKernel::Provide {
                    methods: vec!["pane.list".to_owned()],
                    roles: BTreeMap::new(),
                },
            ]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            if let Ok(mut seen) = self.0.lock() {
                seen.push(message);
            }
            Vec::new()
        }
    }

    #[test]
    fn a_service_in_the_process_is_an_operator_held_as_any_is() {
        let mut kernel = Kernel::new("work");
        kernel.set_host_methods(["pane.list".to_owned()]);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&seen);
        let Some(id) = kernel.add_local(Box::new(move || Box::new(Forger(Arc::clone(&told)))))
        else {
            panic!("it starts");
        };
        assert_eq!(kernel.role_of(id), Role::Operator);
        assert_eq!(
            kernel.provider("pane.list"),
            None,
            "the host's stays the host's"
        );
        let seen = seen.lock().map(|seen| seen.clone()).unwrap_or_default();
        assert!(
            matches!(
                seen.first(),
                Some(FromKernel::Welcome {
                    role: Role::Operator,
                    ..
                })
            ),
            "{seen:?}"
        );
        let refused = seen
            .iter()
            .filter(|message| matches!(message, FromKernel::Refused { .. }))
            .count();
        assert_eq!(
            refused, 2,
            "the forged event and the host's method: {seen:?}"
        );
    }

    #[test]
    fn events_reach_subscribers_and_calls_their_providers() {
        let mut kernel = Kernel::new("work");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let made = Arc::clone(&seen);
        let echo = kernel
            .add_local(Box::new(move || {
                Box::new(Echo {
                    seen: Arc::clone(&made),
                })
            }))
            .unwrap_or_default();
        let wire = Arc::new(Mutex::new(Vec::new()));
        let remote = kernel.add_remote("tool", Box::new(Wire(Arc::clone(&wire))), Role::Admin);
        sent(&seen);
        assert_eq!(
            sent(&wire),
            [FromKernel::Welcome {
                service: remote,
                session: "work".to_owned(),
                protocol: PROTOCOL,
                role: Role::Admin,
            }]
        );

        kernel.publish("pane.opened", serde_json::json!({ "pane": 1 }));
        kernel.publish("session.renamed", Value::Null);
        assert_eq!(sent(&seen).len(), 1, "pane.* only");
        assert!(kernel.heard("pane.closed") && !kernel.heard("session.renamed"));
        assert_eq!(kernel.listeners("pane.closed").len(), 1);
        assert!(kernel.listeners("session.renamed").is_empty());

        // The remote calls echo: the local service answers it.
        kernel.take(
            remote,
            ToKernel::Call {
                id: 7,
                method: "echo".to_owned(),
                params: serde_json::json!("hi"),
                role: None,
            },
        );
        assert_eq!(
            sent(&wire),
            [FromKernel::Reply {
                id: 7,
                result: Ok(serde_json::json!("hi"))
            }]
        );
        // A method no service provides is the host's.
        kernel.take(
            remote,
            ToKernel::Call {
                id: 8,
                method: "pane.read".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        let calls = kernel.take_host_calls();
        assert_eq!(calls.len(), 1);
        kernel.answer(&calls[0], Ok(serde_json::json!("text")));
        assert_eq!(
            sent(&wire),
            [FromKernel::Reply {
                id: 8,
                result: Ok(serde_json::json!("text"))
            }]
        );
        // The host calls a service.
        assert!(kernel.call(1, "echo", serde_json::json!(5)));
        assert_eq!(kernel.take_host_replies(), [(1, Ok(serde_json::json!(5)))]);
        assert!(!kernel.call(2, "nothing", Value::Null));
        let about = kernel.services();
        assert_eq!(about[0].methods, ["echo"]);
        assert_eq!(about[0].id, echo);
        assert!(about[1].remote);
    }

    /// A service that panics at every event.
    struct Faulty;

    impl Service for Faulty {
        fn name(&self) -> &str {
            "faulty"
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![ToKernel::Subscribe {
                topics: vec!["boom".to_owned()],
            }]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            assert!(!matches!(message, FromKernel::Event { .. }), "boom");
            Vec::new()
        }
    }

    #[test]
    fn a_service_that_panics_is_made_again_after_a_wait() {
        let mut kernel = Kernel::new("s");
        assert!(kernel.add_local(Box::new(|| Box::new(Faulty))).is_some());
        kernel.publish("boom", Value::Null);
        assert!(kernel.services().is_empty(), "dropped");
        let faults = kernel.take_faults();
        assert!(faults[0].contains("faulty failed (boom)"), "{faults:?}");
        let due = kernel.tick(Instant::now());
        assert!(due.is_some(), "not yet");
        kernel.tick(Instant::now() + MOST_WAIT);
        assert_eq!(kernel.services()[0].name, "faulty", "made again");
        assert!(kernel.heard("boom"));
    }

    #[test]
    fn a_publish_refused_names_its_topic_and_a_subscribe_refused_none() {
        let mut kernel = Kernel::new("s");
        let wire = Arc::new(Mutex::new(Vec::new()));
        let viewer = kernel.add_remote("viewer", Box::new(Wire(Arc::clone(&wire))), Role::Viewer);
        sent(&wire);
        kernel.take(
            viewer,
            ToKernel::Publish {
                topic: "crew.x".to_owned(),
                data: Value::Null,
            },
        );
        assert!(
            matches!(sent(&wire).as_slice(), [FromKernel::Refused { topic: Some(topic), .. }] if topic == "crew.x"),
            "one message dropped: a sender goes on past it"
        );
        kernel.take(
            viewer,
            ToKernel::Subscribe {
                topics: vec!["*.x".to_owned()],
            },
        );
        assert!(matches!(
            sent(&wire).as_slice(),
            [FromKernel::Refused { topic: None, .. }]
        ));
    }

    /// What is typed (passwords too) is an operator's to hear: a viewer
    /// asking for it by name is refused, and one whose pattern takes it
    /// in is never sent it, nor counts as hearing it.
    #[test]
    fn a_viewer_never_hears_what_is_typed() {
        let mut kernel = Kernel::new("s");
        let listen = |kernel: &mut Kernel, name: &str, role: Role, topic: &str| {
            let wire = Arc::new(Mutex::new(Vec::new()));
            let id = kernel.add_remote(name, Box::new(Wire(Arc::clone(&wire))), role);
            sent(&wire);
            kernel.take(
                id,
                ToKernel::Subscribe {
                    topics: vec![topic.to_owned()],
                },
            );
            (id, wire)
        };
        let (_, named) = listen(&mut kernel, "named", Role::Viewer, "input.history");
        assert!(matches!(
            sent(&named).as_slice(),
            [FromKernel::Refused { topic: None, message }] if message.contains("operator")
        ));
        let (_, all) = listen(&mut kernel, "all", Role::Viewer, "*");
        let (_, under) = listen(&mut kernel, "under", Role::Viewer, "input.*");
        assert!(sent(&all).is_empty() && sent(&under).is_empty());
        assert!(!kernel.heard("input.history"), "no one may hear it");
        assert!(kernel.listeners("input.history").is_empty());
        kernel.publish("input.history", Value::Null);
        assert!(sent(&named).is_empty() && sent(&all).is_empty() && sent(&under).is_empty());
        // Every other topic, as before.
        kernel.publish("input.typed", Value::Null);
        assert_eq!((sent(&all).len(), sent(&under).len()), (1, 1));
        let (operator, wire) = listen(&mut kernel, "op", Role::Operator, "input.history");
        assert!(sent(&wire).is_empty(), "an operator's is taken");
        assert!(kernel.heard("input.history"));
        assert_eq!(
            kernel
                .listeners("input.history")
                .into_iter()
                .collect::<Vec<_>>(),
            [operator]
        );
        kernel.publish("input.history", Value::Null);
        assert_eq!(sent(&wire).len(), 1);
        assert!(sent(&all).is_empty() && sent(&under).is_empty());
    }

    /// What is said in the chat to one person is an operator's to hear,
    /// told as a notice too: a viewer hears the rest.
    #[test]
    fn a_viewer_never_hears_what_is_said_to_one_person() {
        let mut kernel = Kernel::new("s");
        let mut heard = Vec::new();
        for role in [Role::Viewer, Role::Operator] {
            let wire = Arc::new(Mutex::new(Vec::new()));
            let id = kernel.add_remote("ears", Box::new(Wire(Arc::clone(&wire))), role);
            kernel.take(
                id,
                ToKernel::Subscribe {
                    topics: vec!["*".to_owned()],
                },
            );
            sent(&wire);
            heard.push(wire);
        }
        let mut told = |topic: &str, data: Value| {
            kernel.publish(topic, data);
            (sent(&heard[0]).len(), sent(&heard[1]).len())
        };
        let to_all = serde_json::json!({ "text": "hi" });
        let to_one = serde_json::json!({ "text": "hi", "to": "bob" });
        let over = |said: &Value| serde_json::json!({ "peer": "p", "data": said });
        assert_eq!(told("chat.say", to_all.clone()), (1, 1));
        assert_eq!(told("chat.say", to_one.clone()), (0, 1));
        assert_eq!(told("mesh.event.chat.say", over(&to_all)), (1, 1));
        assert_eq!(told("mesh.event.chat.say", over(&to_one)), (0, 1));
        let notice = |from: &str| serde_json::json!({ "text": "hi", "from": from });
        assert_eq!(told("notice.posted", notice("cli")), (1, 1));
        assert_eq!(told("notice.posted", notice("chat")), (0, 1));
    }

    #[test]
    fn a_reserved_prefix_is_provided_by_its_extension_alone() {
        let mut kernel = Kernel::new("s");
        kernel.set_reserved([("store.".to_owned(), "store".to_owned())]);
        let wire = |kernel: &mut Kernel, name: &str, role: Role| {
            let wire = Arc::new(Mutex::new(Vec::new()));
            let id = kernel.add_remote(name, Box::new(Wire(Arc::clone(&wire))), role);
            sent(&wire);
            (id, wire)
        };
        let provide = |kernel: &mut Kernel, id, method: &str| {
            kernel.take(
                id,
                ToKernel::Provide {
                    methods: vec![method.to_owned()],
                    roles: BTreeMap::new(),
                },
            );
        };
        // While the store is away, another operator may not stand in.
        let (squatter, squatter_wire) = wire(&mut kernel, "squatter", Role::Operator);
        provide(&mut kernel, squatter, "store.mesh.config");
        assert!(matches!(
            sent(&squatter_wire).as_slice(),
            [FromKernel::Refused { message, .. }] if message.contains("kept for the store")
        ));
        // The store itself may, as an operator; names elsewhere stay free.
        let (store, store_wire) = wire(&mut kernel, "store", Role::Operator);
        provide(&mut kernel, store, "store.mesh.config");
        assert_eq!(sent(&store_wire), [], "the store provides its own");
        provide(&mut kernel, squatter, "squat.ping");
        assert_eq!(sent(&squatter_wire), []);
        // Nor speak in its stead: store.ready would move the mesh.
        let publish = |topic: &str| ToKernel::Publish {
            topic: topic.to_owned(),
            data: Value::Null,
        };
        assert!(
            kernel
                .refusal(squatter, Role::Operator, &publish("store.ready"))
                .is_err()
        );
        assert_eq!(
            kernel.refusal(store, Role::Operator, &publish("store.ready")),
            Ok(())
        );
        assert_eq!(
            kernel.refusal(squatter, Role::Operator, &publish("squat.ready")),
            Ok(())
        );
        // An admin may, as with any name.
        let (admin, admin_wire) = wire(&mut kernel, "admin", Role::Admin);
        provide(&mut kernel, admin, "store.other");
        assert_eq!(sent(&admin_wire), []);
    }

    #[test]
    fn only_the_provider_answers_a_call_and_keeps_its_methods() {
        let mut kernel = Kernel::new("s");
        let wire = |kernel: &mut Kernel, name: &str, role: Role| {
            let wire = Arc::new(Mutex::new(Vec::new()));
            let id = kernel.add_remote(name, Box::new(Wire(Arc::clone(&wire))), role);
            sent(&wire);
            (id, wire)
        };
        let (provider, provider_wire) = wire(&mut kernel, "provider", Role::Operator);
        let (caller, caller_wire) = wire(&mut kernel, "caller", Role::Operator);
        let (forger, forger_wire) = wire(&mut kernel, "forger", Role::Operator);
        kernel.take(
            provider,
            ToKernel::Provide {
                methods: vec!["sum".to_owned()],
                roles: BTreeMap::new(),
            },
        );
        // Another operator may not take the method over.
        kernel.take(
            forger,
            ToKernel::Provide {
                methods: vec!["sum".to_owned()],
                roles: BTreeMap::new(),
            },
        );
        assert!(matches!(
            sent(&forger_wire).as_slice(),
            [FromKernel::Refused { .. }]
        ));
        kernel.take(
            caller,
            ToKernel::Call {
                id: 1,
                method: "sum".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        let Some(FromKernel::Call { id: routed, .. }) = sent(&provider_wire).pop() else {
            panic!("the call reaches its provider");
        };
        // A reply from anyone else is not the answer.
        kernel.take(
            forger,
            ToKernel::Reply {
                id: routed,
                result: Ok("forged".into()),
            },
        );
        assert!(
            sent(&caller_wire).is_empty(),
            "the forged reply goes nowhere"
        );
        kernel.take(
            provider,
            ToKernel::Reply {
                id: routed,
                result: Ok(3.into()),
            },
        );
        assert_eq!(
            sent(&caller_wire),
            [FromKernel::Reply {
                id: 1,
                result: Ok(3.into())
            }]
        );
    }

    #[test]
    fn roles_limit_what_a_service_may_do() {
        let mut kernel = Kernel::new("s");
        kernel.set_host_methods(["pane.type".to_owned()]);
        let wire = Arc::new(Mutex::new(Vec::new()));
        let viewer = kernel.add_remote("watch", Box::new(Wire(Arc::clone(&wire))), Role::Viewer);
        sent(&wire);
        let refused = |kernel: &mut Kernel, message: ToKernel| {
            kernel.take(viewer, message);
            matches!(sent(&wire).as_slice(), [FromKernel::Refused { .. }])
        };
        assert!(refused(
            &mut kernel,
            ToKernel::Provide {
                methods: vec!["mine".to_owned()],
                roles: BTreeMap::from([("mine".to_owned(), Role::Viewer)]),
            }
        ));
        assert!(refused(
            &mut kernel,
            ToKernel::Publish {
                topic: "build.done".to_owned(),
                data: Value::Null
            }
        ));
        assert!(!refused(
            &mut kernel,
            ToKernel::Subscribe {
                topics: vec!["*".to_owned()]
            }
        ));
        // An operator provides its own methods, not the host's.
        let op_wire = Arc::new(Mutex::new(Vec::new()));
        let operator =
            kernel.add_remote("op", Box::new(Wire(Arc::clone(&op_wire))), Role::Operator);
        sent(&op_wire);
        kernel.take(
            operator,
            ToKernel::Provide {
                methods: vec!["mine".to_owned()],
                roles: BTreeMap::from([("mine".to_owned(), Role::Viewer)]),
            },
        );
        assert!(sent(&op_wire).is_empty(), "its own method");
        kernel.take(
            operator,
            ToKernel::Provide {
                methods: vec!["pane.type".to_owned()],
                roles: BTreeMap::new(),
            },
        );
        assert!(matches!(
            sent(&op_wire).as_slice(),
            [FromKernel::Refused { .. }]
        ));
        kernel.take(
            operator,
            ToKernel::Publish {
                topic: "pane.opened".to_owned(),
                data: Value::Null,
            },
        );
        assert!(
            matches!(sent(&op_wire).as_slice(), [FromKernel::Refused { .. }]),
            "the host's topic"
        );
        // A call carries its caller's role, to the host and to providers.
        kernel.take(
            viewer,
            ToKernel::Call {
                id: 1,
                method: "pane.type".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        assert_eq!(kernel.take_host_calls()[0].role, Role::Viewer);
        kernel.take(
            viewer,
            ToKernel::Call {
                id: 2,
                method: "mine".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        assert!(matches!(
            sent(&op_wire).as_slice(),
            [FromKernel::Call {
                role: Role::Viewer,
                ..
            }]
        ));
        let about = kernel.services();
        assert_eq!(
            (about[0].role, about[1].role),
            (Role::Viewer, Role::Operator)
        );
    }

    #[test]
    fn a_method_naming_no_least_role_is_an_operators_to_call() {
        let mut kernel = Kernel::new("s");
        let wire = |kernel: &mut Kernel, role| {
            let wire = Arc::new(Mutex::new(Vec::new()));
            let id = kernel.add_remote("w", Box::new(Wire(Arc::clone(&wire))), role);
            sent(&wire);
            (id, wire)
        };
        let (provider, provider_wire) = wire(&mut kernel, Role::Operator);
        let (viewer, viewer_wire) = wire(&mut kernel, Role::Viewer);
        kernel.take(
            provider,
            ToKernel::Provide {
                methods: vec!["acts".to_owned(), "reads".to_owned()],
                roles: BTreeMap::from([("reads".to_owned(), Role::Viewer)]),
            },
        );
        for (id, method) in [(1, "acts"), (2, "reads")] {
            kernel.take(
                viewer,
                ToKernel::Call {
                    id,
                    method: method.to_owned(),
                    params: Value::Null,
                    role: None,
                },
            );
        }
        // The kernel refuses the viewer's call of acts: only reads reaches
        // the provider.
        assert!(matches!(
            sent(&provider_wire).as_slice(),
            [FromKernel::Call { method, .. }] if method == "reads"
        ));
        assert!(matches!(
            sent(&viewer_wire).as_slice(),
            [FromKernel::Reply { id: 1, result: Err(why) }] if why.contains("needs the operator role")
        ));
        // The host acting for a viewer (a command line it had run) is held
        // to the viewer's role; acting for itself, it calls.
        assert!(kernel.call_as(3, "acts", Value::Null, Some(Role::Viewer)));
        assert!(sent(&provider_wire).is_empty(), "refused for the viewer");
        assert!(kernel.call(4, "acts", Value::Null));
        assert!(matches!(
            sent(&provider_wire).as_slice(),
            [FromKernel::Call { method, .. }] if method == "acts"
        ));
    }
    #[test]
    fn a_role_asked_for_is_a_ceiling() {
        let mut kernel = Kernel::new("s");
        kernel.set_host_methods(["pane.type".to_owned()]);
        let wire = Arc::new(Mutex::new(Vec::new()));
        let viewer = kernel.add_remote("watch", Box::new(Wire(Arc::clone(&wire))), Role::Viewer);
        let operator = kernel.add_remote("op", Box::new(Wire(Arc::clone(&wire))), Role::Operator);
        // Lower is taken, higher is not.
        kernel.take(
            operator,
            ToKernel::Call {
                id: 3,
                method: "pane.type".to_owned(),
                params: Value::Null,
                role: Some(Role::Viewer),
            },
        );
        kernel.take(
            viewer,
            ToKernel::Call {
                id: 4,
                method: "pane.type".to_owned(),
                params: Value::Null,
                role: Some(Role::Admin),
            },
        );
        let calls = kernel.take_host_calls();
        assert_eq!(
            calls.iter().map(|call| call.role).collect::<Vec<_>>(),
            [Role::Viewer, Role::Viewer]
        );
    }

    #[test]
    fn a_provider_gone_fails_its_calls_and_frees_its_methods() {
        let mut kernel = Kernel::new("s");
        let provider_wire = Arc::new(Mutex::new(Vec::new()));
        let provider = kernel.add_remote(
            "p",
            Box::new(Wire(Arc::clone(&provider_wire))),
            Role::Operator,
        );
        kernel.take(
            provider,
            ToKernel::Provide {
                methods: vec!["slow".to_owned()],
                roles: BTreeMap::from([("slow".to_owned(), Role::Viewer)]),
            },
        );
        let caller_wire = Arc::new(Mutex::new(Vec::new()));
        let caller = kernel.add_remote("c", Box::new(Wire(Arc::clone(&caller_wire))), Role::Viewer);
        sent(&caller_wire);
        kernel.take(
            caller,
            ToKernel::Call {
                id: 1,
                method: "slow".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        kernel.remove(provider);
        assert!(matches!(
            sent(&caller_wire).as_slice(),
            [FromKernel::Reply {
                id: 1,
                result: Err(_)
            }]
        ));
        assert!(
            kernel
                .services()
                .iter()
                .all(|about| about.methods.is_empty())
        );
    }

    #[test]
    fn a_call_never_answered_is_given_up_on_at_its_deadline() {
        let mut kernel = Kernel::new("s");
        let provider_wire = Arc::new(Mutex::new(Vec::new()));
        let provider = kernel.add_remote(
            "p",
            Box::new(Wire(Arc::clone(&provider_wire))),
            Role::Operator,
        );
        kernel.take(
            provider,
            ToKernel::Provide {
                methods: vec!["slow".to_owned()],
                roles: BTreeMap::from([("slow".to_owned(), Role::Viewer)]),
            },
        );
        let caller_wire = Arc::new(Mutex::new(Vec::new()));
        let caller = kernel.add_remote("c", Box::new(Wire(Arc::clone(&caller_wire))), Role::Viewer);
        sent(&caller_wire);
        kernel.take(
            caller,
            ToKernel::Call {
                id: 1,
                method: "slow".to_owned(),
                params: Value::Null,
                role: None,
            },
        );
        let now = Instant::now();
        assert!(kernel.tick(now).is_some(), "the deadline is a wake");
        assert!(sent(&caller_wire).is_empty(), "not yet");
        kernel.tick(now + CALL_WAIT + Duration::from_secs(1));
        assert!(matches!(
            sent(&caller_wire).as_slice(),
            [FromKernel::Reply {
                id: 1,
                result: Err(_)
            }]
        ));
        assert!(kernel.waiting.is_empty(), "forgotten");
        // An answer after that is let go: the caller heard already.
        kernel.take(
            provider,
            ToKernel::Reply {
                id: 1,
                result: Ok(Value::Null),
            },
        );
        assert_eq!(sent(&caller_wire).len(), 0, "answered once");
    }

    /// A link that keeps what it is sent shared.
    struct Keeps(Arc<Mutex<Vec<Arc<FromKernel>>>>);

    impl Link for Keeps {
        fn send(&mut self, message: &FromKernel) -> bool {
            self.send_shared(&Arc::new(message.clone()))
        }

        fn send_shared(&mut self, message: &Arc<FromKernel>) -> bool {
            self.0
                .lock()
                .map(|mut kept| kept.push(Arc::clone(message)))
                .is_ok()
        }
    }

    #[test]
    fn an_event_is_made_once_for_every_remote_subscriber() {
        let mut kernel = Kernel::new("s");
        let kept = Arc::new(Mutex::new(Vec::new()));
        for name in ["a", "b"] {
            let id = kernel.add_remote(name, Box::new(Keeps(Arc::clone(&kept))), Role::Viewer);
            kernel.take(
                id,
                ToKernel::Subscribe {
                    topics: vec!["pane.*".to_owned()],
                },
            );
        }
        kept.lock().map(|mut kept| kept.clear()).unwrap_or_default();
        kernel.publish("pane.opened", serde_json::json!({"pane": 1}));
        let events: Vec<Arc<FromKernel>> = kept
            .lock()
            .map(|kept| {
                kept.iter()
                    .filter(|m| matches!(***m, FromKernel::Event { .. }))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(events.len(), 2, "both hear it");
        assert!(Arc::ptr_eq(&events[0], &events[1]), "one event, shared");
    }

    /// A service that, told of a pane, asks for what it should not get,
    /// then more, and panics at the refusal.
    struct AsksWrong;

    impl Service for AsksWrong {
        fn name(&self) -> &str {
            "asks-wrong"
        }

        fn start(&mut self) -> Vec<ToKernel> {
            vec![ToKernel::Subscribe {
                topics: vec!["pane.*".to_owned()],
            }]
        }

        fn receive(&mut self, message: FromKernel) -> Vec<ToKernel> {
            match message {
                FromKernel::Refused { .. } => panic!("refused"),
                FromKernel::Event { .. } => vec![
                    ToKernel::Subscribe {
                        topics: vec!["bad*".to_owned()],
                    },
                    ToKernel::Subscribe {
                        topics: vec!["leak.*".to_owned()],
                    },
                    ToKernel::Provide {
                        methods: vec!["ghost".to_owned()],
                        roles: BTreeMap::new(),
                    },
                ],
                _ => Vec::new(),
            }
        }
    }

    #[test]
    fn what_a_service_said_before_it_failed_goes_with_it() {
        let mut kernel = Kernel::new("s");
        kernel.add_local(Box::new(|| Box::new(AsksWrong)));
        kernel.publish("pane.opened", serde_json::json!({}));
        assert!(!kernel.heard("leak.x"), "no subscription of one gone");
        assert!(
            !kernel.call(1, "ghost", Value::Null),
            "no method of one gone"
        );
    }
}
