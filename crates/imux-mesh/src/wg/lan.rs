//! Peers found on the local network (`mdns = true`): each node says now
//! and then, to everyone there, that it is there, in a way only those who
//! know its ID can read. To others it is a number that changes each time.
//!
//! A packet made up, or an old one sent again from elsewhere, gets a call
//! that fails: the node there has to answer as itself.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use tokio::net::UdpSocket;

use crate::identity::PeerId;

/// Where it is said: a group of the local scope, which routers keep in.
pub const GROUP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 192, 77, 88), 47_788);
/// How often.
pub const EVERY: Duration = Duration::from_secs(15);

const HERE: [u8; 4] = *b"iWh*";
const FRESH: usize = 32;
const CODE: usize = 32;
/// The whole: [`HERE`], a fresh number, the port, the code over both.
const LENGTH: usize = 4 + FRESH + 2 + CODE;

/// What says that node `me` takes calls at `port` here.
#[must_use]
pub fn here(me: &PeerId, port: u16) -> Vec<u8> {
    let fresh: [u8; FRESH] = rand::random();
    let port = port.to_be_bytes();
    let code = code(me, &fresh, port);
    [&HERE[..], &fresh, &port, code.as_bytes()].concat()
}

/// Which of `peers` says it is there with `packet`, and at which port.
pub fn heard(packet: &[u8], peers: impl IntoIterator<Item = PeerId>) -> Option<(PeerId, u16)> {
    if packet.len() != LENGTH {
        return None;
    }
    let (fresh, rest) = packet.strip_prefix(&HERE)?.split_first_chunk::<FRESH>()?;
    let (port, rest) = rest.split_first_chunk::<2>()?;
    let theirs = rest.first_chunk::<CODE>()?;
    let peer = peers
        .into_iter()
        .find(|peer| code(peer, fresh, *port) == *theirs)?;
    Some((peer, u16::from_be_bytes(*port)))
}

fn code(node: &PeerId, fresh: &[u8; FRESH], port: [u8; 2]) -> blake3::Hash {
    let key = blake3::derive_key("imux mesh 2026-12-25 here on the lan", &node.to_bytes());
    blake3::keyed_hash(&key, &[&fresh[..], &port].concat())
}

/// A socket that hears `group` on the network of address `on` (any: the
/// one the system picks), as other nodes of this machine may too.
///
/// # Errors
///
/// When the system does not give one.
pub fn listen(group: SocketAddrV4, on: Ipv4Addr) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // Elsewhere than on Linux the address alone is not enough for two.
    #[cfg(all(unix, not(target_os = "linux")))]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.set_multicast_if_v4(&on)?;
    // The group's own address, not any: what is sent to this machine
    // alone is not from the group.
    let at = if cfg!(target_os = "linux") {
        SocketAddr::from(group)
    } else {
        SocketAddr::from((Ipv4Addr::UNSPECIFIED, group.port()))
    };
    socket.bind(&at.into())?;
    let socket = UdpSocket::from_std(socket.into())?;
    socket.join_multicast_v4(*group.ip(), on)?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Keypair;

    #[test]
    fn only_those_who_know_a_node_hear_it() {
        let [me, other]: [PeerId; 2] =
            std::array::from_fn(|_| Keypair::generate_ed25519().public().to_peer_id());
        let packet = here(&me, 4001);
        assert_eq!(heard(&packet, [other, me]), Some((me, 4001)));
        assert_eq!(heard(&packet, [other]), None);
        assert_ne!(packet, here(&me, 4001), "never the same twice");
        // Another port put in it, or a byte less.
        let mut spoilt = packet.clone();
        spoilt[4 + FRESH] ^= 1;
        assert_eq!(heard(&spoilt, [me]), None);
        assert_eq!(heard(&packet[..LENGTH - 1], [me]), None);
        // It never says who it is.
        let id = me.to_bytes();
        assert!(!packet.windows(id.len()).any(|part| part == id));
    }
}
