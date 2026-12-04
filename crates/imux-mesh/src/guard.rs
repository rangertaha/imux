//! What a node lets a peer's request do: checked before anything runs.
//! The peer must be allowed (the swarm closes a stranger's connection
//! before this); the request fresh (not older than [`MOST_AGE`], not
//! seen before); within the peer's rate; never for the mesh's own
//! methods (a node does not act for a third). Its role is the peer's,
//! or lower when the request asks: the session checks it against the
//! method's, as it does for its own services.

use std::collections::HashMap;

use imux_kernel::Role;
use libp2p::PeerId;

use crate::config::Config;
use crate::wire::Request;

/// The oldest a request may be, in milliseconds, and the furthest ahead
/// a clock may run.
pub const MOST_AGE: u64 = 30_000;

/// A peer's allowance of requests: it fills at `rate` a second, to
/// `burst`.
#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    at_ms: u64,
    rate: f64,
    burst: f64,
}

impl Bucket {
    fn take(&mut self, now_ms: u64) -> bool {
        #[expect(clippy::cast_precision_loss, reason = "milliseconds since the last")]
        let since = now_ms.saturating_sub(self.at_ms) as f64 / 1000.0;
        self.tokens = (self.tokens + since * self.rate).min(self.burst);
        self.at_ms = now_ms;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// An allowed peer, as the guard keeps it.
#[derive(Debug, Clone)]
struct Allowed {
    name: String,
    role: Role,
    bucket: Bucket,
}

/// What a request was let do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Let {
    /// The peer's name.
    pub peer: String,
    /// The role to call with.
    pub role: Role,
}

/// The checks, and what they remember: each peer's allowance, the
/// requests seen.
#[derive(Debug, Default)]
pub struct Guard {
    peers: HashMap<PeerId, Allowed>,
    /// Requests seen, by peer and ID: when each was made.
    seen: HashMap<(PeerId, Vec<u8>), u64>,
    pruned_ms: u64,
}

impl Guard {
    /// The guard of `config`'s peers.
    #[must_use]
    pub fn new(config: &Config) -> Self {
        let peers = config
            .peers
            .iter()
            .map(|(name, peer)| {
                (
                    peer.id,
                    Allowed {
                        name: name.clone(),
                        role: peer.role,
                        bucket: Bucket {
                            tokens: peer.burst,
                            at_ms: 0,
                            rate: peer.rate,
                            burst: peer.burst,
                        },
                    },
                )
            })
            .collect();
        Self {
            peers,
            ..Self::default()
        }
    }

    /// What `request` from `peer` may do at `now_ms`: refused with why.
    pub fn check(&mut self, peer: &PeerId, request: &Request, now_ms: u64) -> Result<Let, String> {
        let Some(allowed) = self.peers.get_mut(peer) else {
            return Err("not allowed".to_owned());
        };
        if request.id.len() != 16 {
            return Err("a request's id is 16 bytes".to_owned());
        }
        if request.at_ms + MOST_AGE < now_ms {
            return Err("stale: made more than 30 s ago".to_owned());
        }
        if request.at_ms > now_ms + MOST_AGE {
            return Err("made more than 30 s from now: check the clocks".to_owned());
        }
        if request.method.starts_with("mesh.") {
            return Err(format!(
                "{}: a node does not act for another node",
                request.method
            ));
        }
        let role = match request.role.as_str() {
            "" => allowed.role,
            asked => asked.parse::<Role>()?.min(allowed.role),
        };
        let key = (*peer, request.id.clone());
        if self.seen.contains_key(&key) {
            return Err("replayed: this request was seen before".to_owned());
        }
        if !allowed.bucket.take(now_ms) {
            return Err("rate limited: too many requests".to_owned());
        }
        let peer = allowed.name.clone();
        self.seen.insert(key, request.at_ms);
        if now_ms.saturating_sub(self.pruned_ms) >= 1000 {
            // Older than this is refused as stale anyway.
            self.seen.retain(|_, at| *at + MOST_AGE >= now_ms);
            self.pruned_ms = now_ms;
        }
        Ok(Let { peer, role })
    }

    /// The name of `peer`, when it is allowed.
    #[must_use]
    pub fn name(&self, peer: &PeerId) -> Option<&str> {
        self.peers.get(peer).map(|allowed| allowed.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;
    use libp2p::identity::Keypair;

    const NOW: u64 = 1_800_000_000_000;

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
        (Guard::new(&config), viewer, operator)
    }

    #[test]
    fn strangers_stale_and_replayed_requests_are_refused() {
        let (mut guard, viewer, _) = guard();
        let stranger = Keypair::generate_ed25519().public().to_peer_id();
        assert_eq!(
            guard.check(&stranger, &request(1, NOW), NOW).unwrap_err(),
            "not allowed"
        );

        let fresh = request(1, NOW - 1000);
        assert_eq!(
            guard.check(&viewer, &fresh, NOW).unwrap(),
            Let {
                peer: "dash".into(),
                role: Role::Viewer
            }
        );
        assert!(
            guard
                .check(&viewer, &fresh, NOW)
                .unwrap_err()
                .starts_with("replayed")
        );
        assert!(
            guard
                .check(&viewer, &request(2, NOW - 31_000), NOW)
                .unwrap_err()
                .starts_with("stale")
        );
        assert!(
            guard
                .check(&viewer, &request(3, NOW + 31_000), NOW)
                .unwrap_err()
                .contains("clocks")
        );
        let mut short = request(4, NOW);
        short.id.truncate(8);
        assert!(guard.check(&viewer, &short, NOW).is_err());
        // Seen requests are forgotten once they would be stale anyway,
        // never sooner.
        guard
            .check(&viewer, &request(5, NOW + 2000), NOW + 2000)
            .unwrap();
        assert!(guard.seen.contains_key(&(viewer, vec![1; 16])));
        guard
            .check(&viewer, &request(6, NOW + 70_000), NOW + 70_000)
            .unwrap();
        assert!(!guard.seen.contains_key(&(viewer, vec![1; 16])));
    }

    #[test]
    fn roles_only_go_down_and_the_mesh_is_not_a_relay() {
        let (mut guard, viewer, operator) = guard();
        let mut asked = request(1, NOW);
        asked.role = "admin".into();
        assert_eq!(
            guard.check(&viewer, &asked, NOW).unwrap().role,
            Role::Viewer
        );
        let mut lower = request(2, NOW);
        lower.role = "viewer".into();
        assert_eq!(
            guard.check(&operator, &lower, NOW).unwrap().role,
            Role::Viewer
        );
        assert_eq!(
            guard.check(&operator, &request(3, NOW), NOW).unwrap().role,
            Role::Operator
        );
        let mut onward = request(4, NOW);
        onward.method = "mesh.call".into();
        assert!(
            guard
                .check(&operator, &onward, NOW)
                .unwrap_err()
                .contains("another node")
        );
        let mut nonsense = request(5, NOW);
        nonsense.role = "root".into();
        assert!(guard.check(&operator, &nonsense, NOW).is_err());
    }

    #[test]
    fn a_flood_is_cut_to_the_peers_rate() {
        let (mut guard, viewer, operator) = guard();
        let let_through = (0..20u8)
            .filter(|&n| guard.check(&viewer, &request(n, NOW), NOW).is_ok())
            .count();
        assert_eq!(let_through, 3, "its burst");
        // Half a second later, one more (two a second).
        assert!(
            guard
                .check(&viewer, &request(100, NOW + 500), NOW + 500)
                .is_ok()
        );
        assert!(
            guard
                .check(&viewer, &request(101, NOW + 500), NOW + 500)
                .is_err()
        );
        // Another peer is not slowed by it.
        assert!(guard.check(&operator, &request(1, NOW), NOW).is_ok());
    }
}
