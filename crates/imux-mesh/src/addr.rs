//! Where a node listens or is reached, as mesh.toml and invitations
//! write it: `/ip4/10.0.0.2/udp/4001/quic-v1`, with `/p2p/ID` for whose
//! it is and `/p2p-circuit` for a node behind a relay. The form is
//! libp2p's multiaddr, of which only what a node can use is read.

use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use crate::identity::PeerId;

/// The machine an address is on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Host {
    /// Its IP address.
    Ip(IpAddr),
    /// Its name, whichever kind of address it has.
    Dns(String),
    /// Its name, for an IPv4 address.
    Dns4(String),
    /// Its name, for an IPv6 address.
    Dns6(String),
}

/// What connections to an address are made over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Over {
    /// QUIC, on a UDP port.
    Quic,
    /// TCP.
    Tcp,
    /// A WebSocket: a browser's way in.
    Ws,
    /// A WebSocket over TLS, a proxy's in front of the node.
    Wss,
}

/// An address of a node's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Addr {
    /// The machine.
    pub host: Host,
    /// The port.
    pub port: u16,
    /// What it takes there.
    pub over: Over,
    /// The node there, when the address names it.
    pub node: Option<PeerId>,
    /// Set when `node` is only a relay to the one meant.
    pub relayed: Option<Relayed>,
}

/// The far side of a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Relayed {
    /// The node reached through it, when the address names it.
    pub to: Option<PeerId>,
}

impl Addr {
    /// The node the address ends with (`…/p2p/ID`).
    #[must_use]
    pub const fn ends_at(&self) -> Option<PeerId> {
        match self.relayed {
            Some(relayed) => relayed.to,
            None => self.node,
        }
    }

    /// Whether it is a WebSocket's: where a browser, which can dial
    /// neither QUIC nor TCP, reaches the node.
    #[must_use]
    pub const fn is_websocket(&self) -> bool {
        matches!(self.over, Over::Ws | Over::Wss)
    }
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.host {
            Host::Ip(IpAddr::V4(ip)) => write!(f, "/ip4/{ip}")?,
            Host::Ip(IpAddr::V6(ip)) => write!(f, "/ip6/{ip}")?,
            Host::Dns(name) => write!(f, "/dns/{name}")?,
            Host::Dns4(name) => write!(f, "/dns4/{name}")?,
            Host::Dns6(name) => write!(f, "/dns6/{name}")?,
        }
        let port = self.port;
        match self.over {
            Over::Quic => write!(f, "/udp/{port}/quic-v1")?,
            Over::Tcp => write!(f, "/tcp/{port}")?,
            Over::Ws => write!(f, "/tcp/{port}/ws")?,
            Over::Wss => write!(f, "/tcp/{port}/tls/ws")?,
        }
        if let Some(node) = self.node {
            write!(f, "/p2p/{node}")?;
        }
        if let Some(relayed) = self.relayed {
            f.write_str("/p2p-circuit")?;
            if let Some(to) = relayed.to {
                write!(f, "/p2p/{to}")?;
            }
        }
        Ok(())
    }
}

/// What an address looks like, for one that does not.
const FORMS: &str = "an address is /ip4/HOST/udp/PORT/quic-v1, /ip4/HOST/tcp/PORT or \
                     /ip4/HOST/tcp/PORT/ws (or /ip6, /dns, /dns4, /dns6), then /p2p/ID";

impl FromStr for Addr {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let rest = text.strip_prefix('/').ok_or(FORMS)?;
        let parts: Vec<&str> = rest.split('/').collect();
        let [kind, host, carrier, port, rest @ ..] = parts.as_slice() else {
            return Err(FORMS.to_owned());
        };
        let named = || {
            if host.is_empty() {
                Err("no host name".to_owned())
            } else {
                Ok((*host).to_owned())
            }
        };
        let ip = |err| format!("{host}: {err}");
        let host = match *kind {
            "ip4" => Host::Ip(IpAddr::V4(host.parse().map_err(ip)?)),
            "ip6" => Host::Ip(IpAddr::V6(host.parse().map_err(ip)?)),
            "dns" => Host::Dns(named()?),
            "dns4" => Host::Dns4(named()?),
            "dns6" => Host::Dns6(named()?),
            _ => return Err(FORMS.to_owned()),
        };
        let port = port.parse().map_err(|err| format!("port {port}: {err}"))?;
        let (over, rest) = match (*carrier, rest) {
            ("udp", ["quic-v1", rest @ ..]) => (Over::Quic, rest),
            ("tcp", ["tls", "ws", rest @ ..] | ["wss", rest @ ..]) => (Over::Wss, rest),
            ("tcp", ["ws", rest @ ..]) => (Over::Ws, rest),
            ("tcp", rest) => (Over::Tcp, rest),
            _ => return Err(FORMS.to_owned()),
        };
        let id = |id: &str| -> Result<PeerId, String> {
            id.parse().map_err(|err| format!("peer ID {id}: {err}"))
        };
        let (node, relayed) = match rest {
            [] => (None, None),
            ["p2p" | "ipfs", node] => (Some(id(node)?), None),
            ["p2p" | "ipfs", relay, "p2p-circuit"] => {
                (Some(id(relay)?), Some(Relayed { to: None }))
            }
            ["p2p" | "ipfs", relay, "p2p-circuit", "p2p" | "ipfs", to] => {
                (Some(id(relay)?), Some(Relayed { to: Some(id(to)?) }))
            }
            ["p2p-circuit", ..] => {
                return Err("name the relay (/p2p/ID) before /p2p-circuit".to_owned());
            }
            _ => return Err(FORMS.to_owned()),
        };
        Ok(Self {
            host,
            port,
            over,
            node,
            relayed,
        })
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    const ONE: &str = "12D3KooWEyoppNCUx8Yx66oV9fJnriXwCcXwDDUA2kj6vnc6iDEp";
    const TWO: &str = "12D3KooWPjceQrSwdWXPyLLeABRXmuqt69Rg3sBYbU1Nft9HyQ6X";

    #[test]
    fn an_address_is_written_as_it_was_read() {
        for text in [
            "/ip4/0.0.0.0/udp/4001/quic-v1".to_owned(),
            "/ip6/::/udp/0/quic-v1".to_owned(),
            "/ip6/fd00::1/tcp/65535".to_owned(),
            "/ip4/127.0.0.1/tcp/4002/ws".to_owned(),
            "/dns/a.example/tcp/443/tls/ws".to_owned(),
            format!("/dns4/hub.example.com/udp/4001/quic-v1/p2p/{ONE}"),
            format!("/dns6/hub.example.com/tcp/4001/p2p/{ONE}/p2p-circuit"),
            format!("/ip4/10.0.0.1/tcp/4001/p2p/{ONE}/p2p-circuit/p2p/{TWO}"),
        ] {
            let addr: Addr = text.parse().unwrap();
            assert_eq!(addr.to_string(), text);
        }
        // Two ways to say the same.
        let read = |text: &str| text.parse::<Addr>().unwrap();
        assert_eq!(
            read("/dns/a.example/tcp/443/wss"),
            read("/dns/a.example/tcp/443/tls/ws")
        );
        assert_eq!(
            read(&format!("/ip4/10.0.0.1/tcp/1/ipfs/{ONE}")),
            read(&format!("/ip4/10.0.0.1/tcp/1/p2p/{ONE}"))
        );
    }

    #[test]
    fn an_address_ends_at_the_node_it_reaches() {
        let ends = |text: &str| text.parse::<Addr>().unwrap().ends_at();
        let (one, two) = (ONE.parse().unwrap(), TWO.parse().unwrap());
        let at = format!("/ip4/10.0.0.1/tcp/1/p2p/{ONE}");
        assert_eq!(ends("/ip4/10.0.0.1/tcp/1"), None);
        assert_eq!(ends(&at), Some(one));
        assert_eq!(ends(&format!("{at}/p2p-circuit")), None);
        assert_eq!(ends(&format!("{at}/p2p-circuit/p2p/{TWO}")), Some(two));
    }

    #[test]
    fn what_no_node_can_use_is_refused() {
        for text in [
            "",
            "/",
            "10.0.0.1:4001",
            "ip4/10.0.0.1/tcp/1",
            "/ip4/10.0.0.1",
            "/ip4/10.0.0.1/tcp/1/",
            "/ip4/10.0.0.256/tcp/1",
            "/ip4/::1/tcp/1",
            "/ip6/10.0.0.1/tcp/1",
            "/ip4/10.0.0.1/tcp/65536",
            "/ip4/10.0.0.1/udp/1",
            "/ip4/10.0.0.1/udp/1/quic",
            "/ip4/10.0.0.1/tcp/1/quic-v1",
            "/ip4/10.0.0.1/tcp/1/http",
            "/ip4/10.0.0.1/tcp/1/p2p",
            "/ip4/10.0.0.1/tcp/1/p2p/nobody",
            "/ip4/10.0.0.1/tcp/1/p2p-circuit",
            "/dns4//tcp/1",
            "/dnsaddr/example.com/tcp/1",
        ] {
            assert!(text.parse::<Addr>().is_err(), "{text}");
        }
    }
}
