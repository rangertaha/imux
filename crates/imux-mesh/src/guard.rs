//! What a node lets a peer's request do: checked before anything runs.
//! The peer must be allowed (the swarm closes a stranger's connection
//! before this); the request fresh (not older than [`MOST_AGE`], not
//! seen before); within the peer's rate; never for the mesh's own
//! methods (a node does not act for a third). Its role is the peer's,
//! or lower when the request asks: the session checks it against the
//! method's, as it does for its own services.
//!
//! An operator may be narrowed: to sessions (`sessions`: a viewer in any
//! other), and to the programs it may open panes with (`open`: then it
//! may type only into the panes it opened, and do nothing else an
//! operator may). What it types is held to a rate of its own.

use std::collections::{HashMap, HashSet};

use crate::identity::PeerId;
use imux_kernel::Role;

use serde_json::Value;

use crate::config::Config;
use crate::wire::Request;

/// The methods that type into a pane.
const TYPING: [&str; 3] = ["pane.type", "pane.keys", "pane.run"];

/// The methods that act on a pane named: a narrowed operator's own only.
const ON_A_PANE: [&str; 5] = [
    "pane.type",
    "pane.keys",
    "pane.run",
    "pane.close",
    "pane.focus",
];

/// The oldest a request may be, in milliseconds, and the furthest ahead
/// a clock may run.
pub const MOST_AGE: u64 = 30_000;

/// Whether a request made at `at_ms` (a peer's word, any number) is
/// fresh at `now_ms`: the one check of a request's age, done without
/// arithmetic a peer's number could overflow.
pub fn fresh(at_ms: u64, now_ms: u64) -> Result<(), &'static str> {
    if at_ms.abs_diff(now_ms) <= MOST_AGE {
        Ok(())
    } else if at_ms < now_ms {
        Err("stale: made more than 30 s ago")
    } else {
        Err("made more than 30 s from now: check the clocks")
    }
}

/// A peer's allowance of requests: it fills at `rate` a second, to
/// `burst`.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at_ms: u64,
    rate: f64,
    burst: f64,
}

impl Bucket {
    fn new(rate: f64, burst: f64) -> Self {
        Self {
            tokens: burst,
            at_ms: 0,
            rate,
            burst,
        }
    }

    /// Carries over what `old` has spent (its tokens, when it last
    /// counted), held to this bucket's own burst: a reload changes the
    /// allowance, not what was used of it.
    fn spent(&mut self, old: &Self) {
        self.tokens = old.tokens.min(self.burst);
        self.at_ms = old.at_ms;
    }

    fn take(&mut self, now_ms: u64) -> bool {
        self.take_n(1.0, now_ms)
    }

    fn take_n(&mut self, n: f64, now_ms: u64) -> bool {
        #[expect(clippy::cast_precision_loss, reason = "milliseconds since the last")]
        let since = now_ms.saturating_sub(self.at_ms) as f64 / 1000.0;
        self.tokens = (self.tokens + since * self.rate).min(self.burst);
        self.at_ms = now_ms;
        if self.tokens >= n {
            self.tokens -= n;
            true
        } else {
            false
        }
    }
}

/// A peer's typing allowance, `typing` bytes a second to sixteen
/// seconds' worth: one for all it types, its calls (`pane.type`, refused
/// past it) and its input streams (charged each chunk they carry, made
/// to wait past it), so no way of typing escapes the rate.
#[derive(Debug, Clone)]
pub struct Typing {
    bucket: std::sync::Arc<std::sync::Mutex<Bucket>>,
    /// Set once the peer may type no longer: what waits to be typed is
    /// dropped.
    over: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Typing {
    fn new(typing: f64) -> Self {
        Self {
            bucket: std::sync::Arc::new(std::sync::Mutex::new(Bucket::new(typing, typing * 16.0))),
            over: std::sync::Arc::default(),
        }
    }

    /// Whether the peer it was given to may type no longer.
    #[must_use]
    pub fn is_over(&self) -> bool {
        self.over.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn end(&self) {
        self.over.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn bucket(&self) -> std::sync::MutexGuard<'_, Bucket> {
        self.bucket
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Takes `n` bytes at `now_ms` if they are there: whether they were.
    fn take(&self, n: f64, now_ms: u64) -> bool {
        self.bucket().take_n(n, now_ms)
    }

    /// Takes the rate and most of `new`, keeping what was spent.
    fn retune(&self, new: &Self) {
        let new = *new.bucket();
        let mut bucket = self.bucket();
        bucket.rate = new.rate;
        bucket.burst = new.burst;
        bucket.tokens = bucket.tokens.min(new.burst);
    }

    /// Charges `n` bytes carried at `now_ms`: how long to wait before
    /// passing them on (none when the allowance holds them). They are
    /// charged at once, so bytes waiting count against what comes next.
    #[must_use]
    pub fn charge(&self, n: usize, now_ms: u64) -> std::time::Duration {
        let mut bucket = self.bucket();
        #[expect(clippy::cast_precision_loss, reason = "a length")]
        let n = n as f64;
        #[expect(clippy::cast_precision_loss, reason = "milliseconds since the last")]
        let since = now_ms.saturating_sub(bucket.at_ms) as f64 / 1000.0;
        bucket.tokens = (bucket.tokens + since * bucket.rate).min(bucket.burst) - n;
        bucket.at_ms = now_ms;
        if bucket.tokens >= 0.0 {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_secs_f64(-bucket.tokens / bucket.rate)
        }
    }
}

/// An allowed peer, as the guard keeps it.
#[derive(Debug, Clone)]
struct Allowed {
    name: String,
    /// None: it may connect, never call.
    role: Option<Role>,
    /// Its allowance of requests that act.
    bucket: Bucket,
    /// Its allowance of reads: calls made as a viewer, which change
    /// nothing.
    reads: Bucket,
    sessions: Option<Vec<String>>,
    open: Option<Vec<Allowance>>,
    typing: Typing,
    /// The panes it opened.
    opened: HashSet<u64>,
    /// Admitted by a certificate: when it ends, in seconds.
    until: Option<u64>,
}

/// What a request was let do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Let {
    /// The peer's name.
    pub peer: String,
    /// The role to call with.
    pub role: Role,
    /// Whether it types into a pane (shown in the session's bar).
    pub typed: bool,
}

/// The checks, and what they remember: each peer's allowance, the
/// requests seen.
#[derive(Debug, Default)]
pub struct Guard {
    /// The session this node is.
    session: String,
    peers: HashMap<PeerId, Allowed>,
    /// Requests seen, by peer and ID: when each was made.
    seen: HashMap<(PeerId, Vec<u8>), u64>,
    pruned_ms: u64,
}

impl Guard {
    /// The guard of `config`'s peers, for session `session`.
    #[must_use]
    pub fn new(config: &Config, session: &str) -> Self {
        let peers = config
            .peers
            .iter()
            .map(|(name, peer)| {
                (
                    peer.id,
                    Allowed {
                        name: name.clone(),
                        role: peer.role,
                        bucket: Bucket::new(peer.rate, peer.burst),
                        reads: Bucket::new(peer.reads, peer.reads_burst),
                        sessions: peer.sessions.clone(),
                        open: peer.open.as_ref().map(|open| {
                            open.iter()
                                .filter_map(|line| Allowance::parse(line).ok())
                                .collect()
                        }),
                        typing: Typing::new(peer.typing),
                        opened: HashSet::new(),
                        until: peer.until,
                    },
                )
            })
            .collect();
        Self {
            session: session.to_owned(),
            peers,
            ..Self::default()
        }
    }

    /// Takes `config`'s peers from now: what it remembers of the ones
    /// still there (requests seen, panes opened, allowances) kept.
    pub fn reload(&mut self, config: &Config) {
        let mut fresh = Self::new(config, &self.session);
        for (id, allowed) in &mut fresh.peers {
            if let Some(known) = self.peers.remove(id) {
                allowed.opened = known.opened;
                // What it spent is kept; its allowance is the new config's.
                allowed.bucket.spent(&known.bucket);
                allowed.reads.spent(&known.reads);
                // The same allowance (its streams hold it), at the new rate;
                // over for one that typed and may no longer.
                if known.role >= Some(Role::Operator) && allowed.role < Some(Role::Operator) {
                    known.typing.end();
                    continue;
                }
                known.typing.retune(&allowed.typing);
                allowed.typing = known.typing;
            }
        }
        // Those left are let in no longer.
        for gone in self.peers.values() {
            gone.typing.end();
        }
        self.peers = fresh.peers;
        self.seen
            .retain(|(peer, _), _| self.peers.contains_key(peer));
    }

    /// What `peer` sent and still waits to be typed is dropped: it is
    /// disconnected. What it types when it is back is held to what is left
    /// of the same allowance.
    pub fn cut(&mut self, peer: &PeerId) {
        if let Some(allowed) = self.peers.get_mut(peer) {
            allowed.typing.end();
            allowed.typing.over = std::sync::Arc::default();
        }
    }

    /// What `request` from `peer` (its parameters `params`) may do at
    /// `now_ms`: refused with why.
    pub fn check(
        &mut self,
        peer: &PeerId,
        request: &Request,
        params: &Value,
        now_ms: u64,
    ) -> Result<Let, String> {
        let Some(allowed) = self.peers.get_mut(peer) else {
            return Err("not allowed".to_owned());
        };
        let Some(own) = allowed.role else {
            return Err("this peer makes no calls here (role none)".to_owned());
        };
        if allowed.until.is_some_and(|until| now_ms / 1000 > until) {
            return Err("its certificate has expired".to_owned());
        }
        if request.id.len() != 16 {
            return Err("a request's id is 16 bytes".to_owned());
        }
        fresh(request.at_ms, now_ms)?;
        // The node's own methods (`mesh.*`, `command.mesh`, its pane, and
        // the store's copy of its grants, `store.mesh.*`) are its
        // person's, never a peer's.
        if NODES_OWN.iter().any(|own| request.method.starts_with(own))
            || request.method == "command.mesh"
        {
            return Err(format!(
                "{}: a node does not act for another node",
                request.method
            ));
        }
        if !params.is_object() {
            return Err("parameters are a JSON object".to_owned());
        }
        let mut role = match request.role.as_str() {
            "" => own,
            asked => asked.parse::<Role>()?.min(own),
        };
        let key = (*peer, request.id.clone());
        if self.seen.contains_key(&key) {
            return Err("replayed: this request was seen before".to_owned());
        }
        let method = request.method.as_str();
        if role >= Role::Operator
            && allowed
                .sessions
                .as_ref()
                .is_some_and(|sessions| !sessions.contains(&self.session))
        {
            role = Role::Viewer;
        }
        // A call made as a viewer changes nothing (the session refuses
        // a viewer anything else): it is a read, from an allowance of its
        // own, so a peer's looks never use up what it acts with.
        let (bucket, what) = if role == Role::Viewer {
            (&mut allowed.reads, "reads")
        } else {
            (&mut allowed.bucket, "requests")
        };
        if !bucket.take(now_ms) {
            return Err(format!("rate limited: too many {what}"));
        }
        self.seen.insert(key, request.at_ms);
        if now_ms.saturating_sub(self.pruned_ms) >= 1000 {
            // Older than this is refused as stale anyway.
            self.seen.retain(|_, at| fresh(*at, now_ms).is_ok());
            self.pruned_ms = now_ms;
        }
        if role >= Role::Operator
            && let Some(open) = &allowed.open
        {
            role = narrowed(method, params, open, &allowed.opened)?;
        }
        if role < Role::Admin && personal(method, params) {
            return Err(format!(
                "{method}: the person's own records (what they typed, their notes): an admin's from a peer"
            ));
        }
        // A command line may type (`pane send`): each is charged as typing,
        // one that does told of as typing too.
        let line = method == "command.run";
        let typed = role >= Role::Operator
            && (TYPING.contains(&method) || (line && line_types(params["line"].as_str())));
        let charged = typed || (line && role >= Role::Operator);
        if charged && !allowed.typing.take(typed_bytes(method, params)?, now_ms) {
            return Err("typing too fast: wait, or send less at once".to_owned());
        }
        Ok(Let {
            peer: allowed.name.clone(),
            role,
            typed,
        })
    }

    /// `peer` opened pane `pane`: it may type into it when narrowed.
    pub fn opened(&mut self, peer: &PeerId, pane: u64) {
        if let Some(allowed) = self.peers.get_mut(peer) {
            allowed.opened.insert(pane);
        }
    }

    /// Pane `pane` closed: no one's any longer.
    pub fn closed(&mut self, pane: u64) {
        for allowed in self.peers.values_mut() {
            allowed.opened.remove(&pane);
        }
    }

    /// `peer`'s typing allowance: what its input streams charge, the
    /// one its typed calls take from.
    #[must_use]
    pub fn typing(&self, peer: &PeerId) -> Option<Typing> {
        self.peers.get(peer).map(|allowed| allowed.typing.clone())
    }

    /// The name of `peer`, when it is allowed.
    #[must_use]
    pub fn name(&self, peer: &PeerId) -> Option<&str> {
        self.peers.get(peer).map(|allowed| allowed.name.as_str())
    }
}

/// What a peer never calls, whatever its role: the node's own methods
/// and the store's record of its grants.
const NODES_OWN: [&str; 2] = ["mesh.", "store.mesh."];

/// The methods that read the person's own records: what they typed
/// (passwords at a prompt too), how, their notes, what they did. A
/// viewer's or an operator's locally (their own agents); from a peer,
/// an admin's alone, so a peer let in to watch never reads them.
const PERSONAL: [&str; 8] = [
    "input.history",
    "input.read",
    // Puts an entry back, and answers with its text.
    "input.replay",
    "store.typed",
    "note.list",
    "note.read",
    "store.notes",
    "operator.read",
];

/// The topics the session tells the person's own records on, kept by
/// the store as events: what they did, what they typed, their notes, and
/// what each peer did here (as `mesh.audit` itself, an admin's).
const PERSONAL_TOPICS: [&str; 4] = ["operator.", "input.", "note.", "mesh.audit"];

/// Whether `method` reads the person's own records ([`PERSONAL`]): one
/// of them, or the store's events of a topic that can be one of theirs
/// (none named: every topic).
fn personal(method: &str, params: &Value) -> bool {
    if method == "store.events" {
        let topic = params["topic"].as_str().unwrap_or_default();
        return PERSONAL_TOPICS
            .iter()
            .any(|own| topic.starts_with(own) || own.starts_with(topic));
    }
    PERSONAL.contains(&method)
}

/// Whether topic pattern `pattern` (a topic, or one ending in `*`) can
/// match a topic of the host's ([`imux_kernel::HOST_TOPICS`]): what the
/// session says of itself and of its person (what was typed, notes,
/// panes' keys, the mesh's audit). A channel a peer opens carries such
/// topics to an admin alone, as publishing them takes one.
#[must_use]
pub fn reaches_host_topic(pattern: &str) -> bool {
    let (stem, open) = match pattern.strip_suffix('*') {
        Some(stem) => (stem, true),
        None => (pattern, false),
    };
    imux_kernel::HOST_TOPICS.iter().any(|host| {
        stem.starts_with(host)
            || (open && host.starts_with(stem))
            || host.strip_suffix('.') == Some(stem)
    })
}

/// A command line a narrowed operator may open a pane with: its words
/// exactly as written (a program by name, not a path ending in it), and
/// any further arguments only when the line ends in `*`. A program's
/// arguments can make it run anything (`git -c core.pager=…`, `make
/// -f`), so allowing them is said, never implied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowance {
    words: Vec<String>,
    more: bool,
}

impl Allowance {
    /// `line`'s words (split on whitespace), a last `*` allowing more.
    pub fn parse(line: &str) -> Result<Self, String> {
        let mut words: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let more = words.last().is_some_and(|word| word == "*");
        if more {
            words.pop();
        }
        if words.is_empty() || words.iter().any(|word| word == "*") {
            return Err(format!(
                "{line:?}: a command line, its program first, `*` only last"
            ));
        }
        Ok(Self { words, more })
    }

    fn allows(&self, command: &[Value]) -> bool {
        let given: Option<Vec<&str>> = command.iter().map(Value::as_str).collect();
        given.is_some_and(|given| {
            given.len() >= self.words.len()
                && (self.more || given.len() == self.words.len())
                && self.words.iter().zip(&given).all(|(word, arg)| word == arg)
        })
    }
}

impl std::fmt::Display for Allowance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words.join(" "))?;
        if self.more {
            f.write_str(" *")?;
        }
        Ok(())
    }
}

/// The parameters a narrowed operator may give `pane.open` and
/// `pane.popup`: any other (`cwd`, `env`, one added later) is refused, so
/// a new way to change what runs is closed until allowed. `gate` only
/// holds an allowed command until its gate opens (`imux mesh run` always
/// sends it), and opening it is typing into the peer's own pane.
const NARROWED_OPEN: &[&str] = &[
    "command", "kind", "hold", "name", "split", "beside", "size", "gate",
];

/// What a narrowed operator (`open`) may do with `method`: open a pane
/// with a command line allowed, act on a pane it opened (as an
/// operator), any other method as a viewer; refused with why.
fn narrowed(
    method: &str,
    params: &Value,
    open: &[Allowance],
    opened: &HashSet<u64>,
) -> Result<Role, String> {
    match method {
        "pane.open" | "pane.popup" => {
            if let Some((name, _)) = params.as_object().and_then(|given| {
                given.iter().find(|(name, value)| {
                    !value.is_null() && !NARROWED_OPEN.contains(&name.as_str())
                })
            }) {
                return Err(format!("{method}: this peer may not give {name}"));
            }
            // Read as the session reads them (imux_kernel::params): a value
            // of the wrong type refused here, never taken for none given.
            let kind = imux_kernel::params::text(params, "kind")
                .map_err(|why| format!("{method}: {why}"))?;
            if kind.is_some_and(|kind| kind != "terminal") {
                return Err(format!("{method}: this peer opens terminals only"));
            }
            match params["command"].as_array() {
                Some(command) if open.iter().any(|allowed| allowed.allows(command)) => {
                    Ok(Role::Operator)
                }
                _ => Err(format!(
                    "{method}: this peer may open only {}",
                    open.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        }
        _ if ON_A_PANE.contains(&method) => match params["pane"].as_u64() {
            Some(pane) if opened.contains(&pane) => Ok(Role::Operator),
            _ => Err(format!(
                "{method}: this peer may act only on the panes it opened"
            )),
        },
        _ => Ok(Role::Viewer),
    }
}

/// Whether a command line has a word that types into a pane (`pane send`,
/// `key`, `paste`), wherever in it: told of once too often, never missed.
fn line_types(line: Option<&str>) -> bool {
    line.unwrap_or_default()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| ["send", "key", "paste"].contains(&word))
}

/// How much `method` types: bytes of text, or keys. What it types given
/// as the wrong type is refused, never charged as nothing.
fn typed_bytes(method: &str, params: &Value) -> Result<f64, String> {
    let wrong = |why: String| format!("{method}: {why}");
    let length = match method {
        "pane.type" => imux_kernel::params::text(params, "text")
            .map_err(wrong)?
            .map_or(0, |text| text.len()),
        "pane.run" | "command.run" => {
            imux_kernel::params::text(params, "line")
                .map_err(wrong)?
                .map_or(0, |line| line.len())
                + 1
        }
        _ => imux_kernel::params::given(params, "keys", "a list of keys", |keys| {
            keys.as_array().map(Vec::len)
        })
        .map_err(wrong)?
        .unwrap_or(1),
    };
    #[expect(clippy::cast_precision_loss, reason = "a length")]
    let length = length as f64;
    Ok(length)
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use crate::identity::Keypair;
    use serde_json::json;

    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn a_command_line_that_types_is_typing_and_its_end_stops_what_waits() {
        let peer = Keypair::generate_ed25519().public().to_peer_id();
        let config = |role: &str| {
            Config::parse(&format!(
                "[peer.a]\nid = \"{peer}\"\nrole = \"{role}\"\ntyping = 4\n"
            ))
            .unwrap()
        };
        let mut guard = Guard::new(&config("operator"), "main");
        let run = |guard: &mut Guard, line: &str, id: u8| {
            let params = json!({ "line": line });
            let request = Request {
                id: vec![id; 16],
                at_ms: NOW,
                method: "command.run".to_owned(),
                params: params.to_string(),
                role: String::new(),
            };
            guard.check(&peer, &request, &params, NOW)
        };
        assert!(!run(&mut guard, "workspace 2", 1).unwrap().typed);
        assert!(run(&mut guard, "pane send echo hi", 2).unwrap().typed);
        // Past its sixteen seconds' worth: refused, as pane.type is.
        let long = format!("pane send {}", "x".repeat(60));
        let refused = run(&mut guard, &long, 3).map(|lets| lets.typed);
        assert!(refused.unwrap_err().contains("too fast"));
        // Its streams go on over a reload that leaves it an operator, and
        // no further once it is not, or is gone.
        let typing = guard.typing(&peer).unwrap();
        guard.reload(&config("operator"));
        assert!(!typing.is_over());
        guard.reload(&config("viewer"));
        assert!(typing.is_over());
        guard.reload(&config("operator"));
        let typing = guard.typing(&peer).unwrap();
        assert!(!typing.is_over());
        // So is what one disconnected had waiting, not what it types next.
        guard.cut(&peer);
        assert!(typing.is_over());
        let typing = guard.typing(&peer).unwrap();
        assert!(!typing.is_over());
        guard.reload(&Config::parse("").unwrap());
        assert!(typing.is_over());
    }

    fn check(
        guard: &mut Guard,
        peer: &PeerId,
        request: &Request,
        now_ms: u64,
    ) -> Result<Let, String> {
        guard.check(peer, request, &json!({}), now_ms)
    }

    fn request(n: u8, at_ms: u64) -> Request {
        Request {
            id: vec![n; 16],
            at_ms,
            method: "pane.list".into(),
            params: "{}".into(),
            role: String::new(),
        }
    }

    fn guard() -> (Guard, PeerId, PeerId) {
        let viewer = Keypair::generate_ed25519().public().to_peer_id();
        let operator = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "[peer.dash]\nid = \"{viewer}\"\nrate = 2.0\nburst = 3.0\n\
             [peer.ci]\nid = \"{operator}\"\nrole = \"operator\"\n"
        ))
        .unwrap();
        (Guard::new(&config, "main"), viewer, operator)
    }

    #[test]
    fn strangers_stale_and_replayed_requests_are_refused() {
        let (mut guard, viewer, _) = guard();
        let stranger = Keypair::generate_ed25519().public().to_peer_id();
        assert_eq!(
            check(&mut guard, &stranger, &request(1, NOW), NOW).unwrap_err(),
            "not allowed"
        );

        let fresh = request(1, NOW - 1000);
        assert_eq!(
            check(&mut guard, &viewer, &fresh, NOW).unwrap(),
            Let {
                peer: "dash".into(),
                role: Role::Viewer,
                typed: false,
            }
        );
        assert!(
            check(&mut guard, &viewer, &fresh, NOW)
                .unwrap_err()
                .starts_with("replayed")
        );
        assert!(
            check(&mut guard, &viewer, &request(2, NOW - 31_000), NOW)
                .unwrap_err()
                .starts_with("stale")
        );
        assert!(
            check(&mut guard, &viewer, &request(3, NOW + 31_000), NOW)
                .unwrap_err()
                .contains("clocks")
        );
        // A peer's number at either end is refused, never overflowed.
        assert!(
            check(&mut guard, &viewer, &request(5, u64::MAX), NOW)
                .unwrap_err()
                .contains("clocks")
        );
        assert!(
            check(&mut guard, &viewer, &request(6, 0), NOW)
                .unwrap_err()
                .starts_with("stale")
        );
        assert_eq!(super::fresh(u64::MAX, u64::MAX), Ok(()));
        let mut short = request(4, NOW);
        short.id.truncate(8);
        assert!(check(&mut guard, &viewer, &short, NOW).is_err());
        // Seen requests are forgotten once they would be stale anyway,
        // never sooner.
        check(&mut guard, &viewer, &request(5, NOW + 2000), NOW + 2000).unwrap();
        assert!(guard.seen.contains_key(&(viewer, vec![1; 16])));
        check(&mut guard, &viewer, &request(6, NOW + 70_000), NOW + 70_000).unwrap();
        assert!(!guard.seen.contains_key(&(viewer, vec![1; 16])));
    }

    #[test]
    fn a_peer_reads_the_persons_records_as_an_admin_alone_and_never_the_grants() {
        let viewer = Keypair::generate_ed25519().public().to_peer_id();
        let operator = Keypair::generate_ed25519().public().to_peer_id();
        let admin = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "[peer.dash]\nid = \"{viewer}\"\n\
             [peer.ci]\nid = \"{operator}\"\nrole = \"operator\"\n\
             [peer.mine]\nid = \"{admin}\"\nrole = \"admin\"\n"
        ))
        .unwrap();
        let mut guard = Guard::new(&config, "main");
        let mut n = 0;
        let mut ask = |guard: &mut Guard, peer: &PeerId, method: &str| {
            n += 1;
            let mut asked = request(n, NOW);
            asked.method = method.into();
            check(guard, peer, &asked, NOW)
        };
        for method in ["input.history", "store.typed", "note.read", "operator.read"] {
            for peer in [&viewer, &operator] {
                let refused = ask(&mut guard, peer, method).unwrap_err();
                assert!(
                    refused.contains("an admin's from a peer"),
                    "{method}: {refused}"
                );
            }
            assert_eq!(ask(&mut guard, &admin, method).unwrap().role, Role::Admin);
        }
        assert!(
            ask(&mut guard, &viewer, "pane.list").is_ok(),
            "the rest as before"
        );
        assert!(
            ask(&mut guard, &operator, "input.replay").is_err(),
            "a replay answers with what was typed"
        );
        // The store's events of the person's topics, or of every topic.
        let mut m = 100;
        let mut events = |guard: &mut Guard, peer: &PeerId, topic: Option<&str>| {
            m += 1;
            let mut asked = request(m, NOW);
            asked.method = "store.events".into();
            let params = topic.map_or_else(|| json!({}), |topic| json!({ "topic": topic }));
            guard.check(peer, &asked, &params, NOW)
        };
        for topic in [
            None,
            Some("operator.events"),
            Some("op"),
            Some("input."),
            Some("note"),
            Some("mesh.audit"),
        ] {
            assert!(events(&mut guard, &viewer, topic).is_err(), "{topic:?}");
            assert!(events(&mut guard, &admin, topic).is_ok(), "{topic:?}");
        }
        let read = events(&mut guard, &viewer, Some("mesh.event"));
        assert!(read.is_ok(), "{read:?}");
        assert!(events(&mut guard, &viewer, Some("agent.")).is_ok());
        // The store's record of the grants is the node's, as mesh.* is.
        for method in [
            "store.mesh.configure",
            "store.mesh.config",
            "store.mesh.trusted",
        ] {
            let refused = ask(&mut guard, &admin, method).unwrap_err();
            assert!(
                refused.contains("does not act for another node"),
                "{method}"
            );
        }
    }

    #[test]
    fn a_channel_pattern_reaching_the_hosts_topics_is_told_apart() {
        for reaches in [
            "*",
            "in*",
            "input.*",
            "input.history",
            "pane.key",
            "mesh.audit",
            "note",
        ] {
            assert!(reaches_host_topic(reaches), "{reaches}");
        }
        for apart in ["crew.*", "crew.done", "build", "noted.*", "panes"] {
            assert!(!reaches_host_topic(apart), "{apart}");
        }
    }

    #[test]
    fn roles_only_go_down_and_the_mesh_is_not_a_relay() {
        let (mut guard, viewer, operator) = guard();
        let mut asked = request(1, NOW);
        asked.role = "admin".into();
        assert_eq!(
            check(&mut guard, &viewer, &asked, NOW).unwrap().role,
            Role::Viewer
        );
        let mut lower = request(2, NOW);
        lower.role = "viewer".into();
        assert_eq!(
            check(&mut guard, &operator, &lower, NOW).unwrap().role,
            Role::Viewer
        );
        assert_eq!(
            check(&mut guard, &operator, &request(3, NOW), NOW)
                .unwrap()
                .role,
            Role::Operator
        );
        let mut onward = request(4, NOW);
        onward.method = "mesh.call".into();
        assert!(
            check(&mut guard, &operator, &onward, NOW)
                .unwrap_err()
                .contains("another node")
        );
        // Its pane is the node's own too.
        let mut pane = request(6, NOW);
        pane.method = "command.mesh".into();
        assert!(
            check(&mut guard, &operator, &pane, NOW)
                .unwrap_err()
                .contains("another node")
        );
        let mut nonsense = request(5, NOW);
        nonsense.role = "root".into();
        assert!(check(&mut guard, &operator, &nonsense, NOW).is_err());
    }

    #[test]
    fn a_flood_is_cut_to_the_peers_rate() {
        let (mut guard, viewer, operator) = guard();
        // A viewer's calls are reads: five times its rate and burst.
        let let_through = (0..40u8)
            .filter(|&n| check(&mut guard, &viewer, &request(n, NOW), NOW).is_ok())
            .count();
        assert_eq!(let_through, 15, "its burst of reads");
        // A fifth of a second later, two more (ten a second).
        assert!(check(&mut guard, &viewer, &request(100, NOW + 200), NOW + 200).is_ok());
        assert!(check(&mut guard, &viewer, &request(101, NOW + 200), NOW + 200).is_ok());
        assert!(
            check(&mut guard, &viewer, &request(102, NOW + 200), NOW + 200)
                .unwrap_err()
                .contains("too many reads")
        );
        // Another peer is not slowed by it.
        assert!(check(&mut guard, &operator, &request(1, NOW), NOW).is_ok());
    }

    #[test]
    fn reads_and_acts_have_allowances_of_their_own() {
        let operator = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "[peer.ci]\nid = \"{operator}\"\nrole = \"operator\"\nrate = 1.0\nburst = 2.0\nreads = 1.0\nreads_burst = 3.0\n"
        ))
        .unwrap();
        let mut guard = Guard::new(&config, "main");
        let as_viewer = |n: u8| Request {
            role: "viewer".into(),
            ..request(n, NOW)
        };
        // Its acts spent: it can still look, as a viewer.
        assert!(check(&mut guard, &operator, &request(1, NOW), NOW).is_ok());
        assert!(check(&mut guard, &operator, &request(2, NOW), NOW).is_ok());
        assert!(
            check(&mut guard, &operator, &request(3, NOW), NOW)
                .unwrap_err()
                .contains("too many requests")
        );
        for n in 10..13 {
            assert_eq!(
                check(&mut guard, &operator, &as_viewer(n), NOW)
                    .unwrap()
                    .role,
                Role::Viewer
            );
        }
        // Its reads spent: its acts' allowance is its own.
        assert!(check(&mut guard, &operator, &as_viewer(13), NOW).is_err());
        assert!(check(&mut guard, &operator, &request(4, NOW + 1000), NOW + 1000).is_ok());
    }

    fn call(method: &str, n: u8) -> Request {
        Request {
            method: method.into(),
            ..request(n, NOW)
        }
    }

    #[test]
    #[expect(clippy::too_many_lines, reason = "one scenario, start to end")]
    fn a_narrowed_operator_opens_what_it_may_and_types_only_there() {
        let ci = Keypair::generate_ed25519().public().to_peer_id();
        let elsewhere = Keypair::generate_ed25519().public().to_peer_id();
        let config = Config::parse(&format!(
            "[peer.ci]\nid = \"{ci}\"\nrole = \"operator\"\nopen = [\"make test\", \"cargo *\"]\ntyping = 10.0\n\
             [peer.other]\nid = \"{elsewhere}\"\nrole = \"operator\"\nsessions = [\"build\"]\n"
        ))
        .unwrap();
        let mut guard = Guard::new(&config, "main");
        let mut n = 0;
        let mut ask = |guard: &mut Guard, peer: &PeerId, method: &str, params: Value| {
            n += 1;
            guard.check(peer, &call(method, n), &params, NOW)
        };

        // Opens with a program named, as written; no env, no other kind.
        let open = ask(
            &mut guard,
            &ci,
            "pane.open",
            json!({"command": ["make", "test"]}),
        )
        .unwrap();
        assert_eq!((open.role, open.typed), (Role::Operator, false));
        // Held until its gate opens, as `imux mesh run` asks.
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.open",
                json!({"command": ["make", "test"], "gate": true}),
            )
            .is_ok()
        );
        // A line ending in `*` takes any arguments after its words.
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.open",
                json!({"command": ["cargo", "test", "-p", "x"], "name": "t", "hold": true}),
            )
            .is_ok()
        );
        for refused in [
            json!({}),
            // A line without `*` is the whole command: nothing less, no more.
            json!({"command": ["make"]}),
            json!({"command": ["make", "test", "-f", "/tmp/x.mk"]}),
            json!({"command": ["make", "-f", "/tmp/x.mk"]}),
            // Only the parameters allowed: none that changes what runs.
            json!({"command": ["make", "test"], "cwd": "/tmp/x"}),
            json!({"command": ["sh", "-c", "make"]}),
            json!({"command": ["/tmp/x/make"]}),
            json!({"command": "make"}),
            json!({"command": ["make", "test"], "env": {"LD_PRELOAD": "/tmp/x.so"}}),
            json!({"command": ["make", "test"], "kind": "feed"}),
            // A kind of the wrong type is not "none given".
            json!({"command": ["make", "test"], "kind": 5}),
            json!({"command": ["make", "test"], "kind": ["feed"]}),
        ] {
            assert!(
                ask(&mut guard, &ci, "pane.open", refused.clone()).is_err(),
                "{refused}"
            );
        }

        // Types into its own pane, not another, not the focused one.
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.type",
                json!({"pane": 7, "text": "y"})
            )
            .is_err()
        );
        guard.opened(&ci, 7);
        let typed = ask(
            &mut guard,
            &ci,
            "pane.type",
            json!({"pane": 7, "text": "y"}),
        )
        .unwrap();
        assert_eq!((typed.role, typed.typed), (Role::Operator, true));
        assert!(ask(&mut guard, &ci, "pane.type", json!({"text": "y"})).is_err());
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.keys",
                json!({"pane": 8, "keys": ["Enter"]})
            )
            .is_err()
        );
        // Anything else an operator may: as a viewer.
        assert_eq!(
            ask(&mut guard, &ci, "command.run", json!({"line": "exec sh"}))
                .unwrap()
                .role,
            Role::Viewer
        );
        assert_eq!(
            ask(&mut guard, &ci, "pane.list", json!({})).unwrap().role,
            Role::Viewer
        );

        // Typing has a rate of its own (ten bytes a second here).
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.type",
                json!({"pane": 7, "text": "x".repeat(400)})
            )
            .unwrap_err()
            .starts_with("typing too fast")
        );
        // A closed pane is no one's.
        guard.closed(7);
        assert!(
            ask(
                &mut guard,
                &ci,
                "pane.type",
                json!({"pane": 7, "text": "y"})
            )
            .is_err()
        );

        // An operator in "build" only is a viewer in "main".
        assert_eq!(
            ask(&mut guard, &elsewhere, "pane.type", json!({"text": "y"}))
                .unwrap()
                .role,
            Role::Viewer
        );
        let mut build = Guard::new(&config, "build");
        assert_eq!(
            build
                .check(
                    &elsewhere,
                    &call("pane.type", 1),
                    &json!({"text": "y"}),
                    NOW
                )
                .unwrap()
                .role,
            Role::Operator
        );
    }

    #[test]
    fn a_peer_of_role_none_connects_but_calls_nothing() {
        let hub = Keypair::generate_ed25519().public().to_peer_id();
        let config =
            Config::parse(&format!("[peer.hub]\nid = \"{hub}\"\nrole = \"none\"\n")).unwrap();
        let mut guard = Guard::new(&config, "main");
        assert!(
            check(&mut guard, &hub, &request(1, NOW), NOW)
                .unwrap_err()
                .contains("no calls")
        );
        assert_eq!(guard.name(&hub), Some("hub"));
    }

    #[test]
    fn a_reload_keeps_what_it_knew_of_peers_that_stay() {
        let (mut guard, viewer, operator) = guard();
        guard.opened(&operator, 4);
        check(&mut guard, &viewer, &request(1, NOW), NOW).unwrap();
        // The operator gone, the viewer kept: its request still seen.
        let config = Config::parse(&format!("[peer.dash]\nid = \"{viewer}\"\n")).unwrap();
        guard.reload(&config);
        assert!(
            check(&mut guard, &viewer, &request(1, NOW), NOW)
                .unwrap_err()
                .starts_with("replayed")
        );
        assert_eq!(
            check(&mut guard, &operator, &request(2, NOW), NOW).unwrap_err(),
            "not allowed"
        );
    }

    #[test]
    fn a_reload_keeps_what_was_spent_and_takes_the_new_allowance() {
        let (mut guard, viewer, _) = guard();
        // Its burst of 15 reads (a viewer's calls) spent.
        for n in 0..15 {
            check(&mut guard, &viewer, &request(n, NOW), NOW).unwrap();
        }
        assert!(check(&mut guard, &viewer, &request(15, NOW), NOW).is_err());
        // A reload does not refill it...
        let config = Config::parse(&format!(
            "[peer.dash]\nid = \"{viewer}\"\nreads = 100.0\nreads_burst = 50.0\n"
        ))
        .unwrap();
        guard.reload(&config);
        assert!(check(&mut guard, &viewer, &request(16, NOW), NOW).is_err());
        // ...but it refills at the new rate (100 a second: 10 in 100 ms).
        let later = NOW + 100;
        let through = (20..50u8)
            .filter(|&n| check(&mut guard, &viewer, &request(n, later), later).is_ok())
            .count();
        assert_eq!(through, 10);
        // A lower burst holds what was saved to it at once.
        let config = Config::parse(&format!(
            "[peer.dash]\nid = \"{viewer}\"\nreads = 1.0\nreads_burst = 1.0\n"
        ))
        .unwrap();
        let much_later = NOW + 60_000;
        guard.reload(&config);
        let through = (60..70u8)
            .filter(|&n| check(&mut guard, &viewer, &request(n, much_later), much_later).is_ok())
            .count();
        assert_eq!(through, 1);
    }

    #[test]
    fn what_a_stream_pipes_and_what_a_call_types_share_one_allowance() {
        // 10 bytes a second, 160 at most.
        let typing = Typing::new(10.0);
        assert_eq!(typing.charge(160, NOW), std::time::Duration::ZERO);
        // Spent by the stream: a typed call is refused...
        assert!(!typing.take(1.0, NOW));
        // ...and more piped waits for its bytes, a second for ten.
        assert_eq!(typing.charge(10, NOW), std::time::Duration::from_secs(1));
        // Retuned by a reload: what was spent kept, the new rate used.
        typing.retune(&Typing::new(100.0));
        assert_eq!(typing.charge(0, NOW + 1000), std::time::Duration::ZERO);
        assert!(typing.take(90.0, NOW + 1000));
    }

    #[test]
    fn an_allowance_is_a_command_line_and_star_only_last() {
        assert!(Allowance::parse("make test").is_ok());
        assert!(Allowance::parse("cargo *").is_ok());
        for bad in ["", "  ", "*", "make * test"] {
            assert!(Allowance::parse(bad).is_err(), "{bad:?}");
        }
        let id = Keypair::generate_ed25519().public().to_peer_id();
        let config =
            |open: &str| Config::parse(&format!("[peer.x]\nid = \"{id}\"\nopen = [{open}]\n"));
        assert!(config("\"make *\"").is_ok());
        assert!(config("\"*\"").unwrap_err().contains("open"));
    }
}
