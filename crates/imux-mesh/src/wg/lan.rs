//! Peers found on the local network (`mdns = true`): each node says now
//! and then, to everyone there, that it is there, in a way only those who
//! know its ID can read. To others it is a number that changes each time.
//!
//! It says when, and only a newer one than the last is taken, so an old one
//! sent again from elsewhere is nothing. An address made up gets a call that
//! fails: the node there has to answer as itself.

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
/// The port, and when it was said: milliseconds since the Unix epoch.
const SAID: usize = 2 + 8;
/// The whole: [`HERE`], a fresh number, what is said, the code over both.
const LENGTH: usize = 4 + FRESH + SAID + CODE;
/// How far apart two nodes' clocks may be, in milliseconds.
const SKEW_MS: u64 = 1000 * super::vouch::SKEW_S;

/// What says that node `me` takes calls at `port` here, `now_ms`.
#[must_use]
pub fn here(me: &PeerId, port: u16, now_ms: u64) -> Vec<u8> {
    let fresh: [u8; FRESH] = rand::random();
    // The time sealed with the fresh number: in the open it would tell one
    // node's packets from another's by their clocks.
    let mut said = [0; SAID];
    said[..2].copy_from_slice(&port.to_be_bytes());
    said[2..].copy_from_slice(&now_ms.to_be_bytes());
    let said = hidden(me, &fresh, said);
    let code = code(me, &fresh, &said);
    [&HERE[..], &fresh, &said, code.as_bytes()].concat()
}

/// Which of `peers` says it is there with `packet`, at which port, and
/// when it said so: about `now_ms`, or it is nothing.
pub fn heard(
    packet: &[u8],
    peers: impl IntoIterator<Item = PeerId>,
    now_ms: u64,
) -> Option<(PeerId, u16, u64)> {
    if packet.len() != LENGTH {
        return None;
    }
    let (fresh, rest) = packet.strip_prefix(&HERE)?.split_first_chunk::<FRESH>()?;
    let (said, rest) = rest.split_first_chunk::<SAID>()?;
    let theirs = rest.first_chunk::<CODE>()?;
    let peer = peers
        .into_iter()
        .find(|peer| code(peer, fresh, said) == *theirs)?;
    let said = hidden(&peer, fresh, *said);
    let (port, at) = said.split_first_chunk::<2>()?;
    let at = u64::from_be_bytes(*at.first_chunk::<8>()?);
    (at.abs_diff(now_ms) <= SKEW_MS).then_some((peer, u16::from_be_bytes(*port), at))
}

fn code(node: &PeerId, fresh: &[u8; FRESH], said: &[u8; SAID]) -> blake3::Hash {
    let key = blake3::derive_key("imux mesh 2026-12-25 here on the lan", &node.to_bytes());
    blake3::keyed_hash(&key, &[&fresh[..], said].concat())
}

/// `said` hidden from those who do not know `node`'s ID, or shown again.
fn hidden(node: &PeerId, fresh: &[u8; FRESH], mut said: [u8; SAID]) -> [u8; SAID] {
    let key = blake3::derive_key("imux mesh 2026-12-25 said on the lan", &node.to_bytes());
    let with = blake3::keyed_hash(&key, fresh);
    for (byte, with) in said.iter_mut().zip(with.as_bytes()) {
        *byte ^= with;
    }
    said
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

    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn only_those_who_know_a_node_hear_it() {
        let [me, other]: [PeerId; 2] =
            std::array::from_fn(|_| Keypair::generate_ed25519().public().to_peer_id());
        let packet = here(&me, 4001, NOW);
        assert_eq!(heard(&packet, [other, me], NOW), Some((me, 4001, NOW)));
        assert_eq!(heard(&packet, [other], NOW), None);
        assert_ne!(packet, here(&me, 4001, NOW), "never the same twice");
        // Another port put in it, or a byte less.
        let mut spoilt = packet.clone();
        spoilt[4 + FRESH] ^= 1;
        assert_eq!(heard(&spoilt, [me], NOW), None);
        assert_eq!(heard(&packet[..LENGTH - 1], [me], NOW), None);
        // Long after, or before.
        for now in [NOW + SKEW_MS + 1, NOW - SKEW_MS - 1] {
            assert_eq!(heard(&packet, [me], now), None);
        }
        // It never says who it is.
        let id = me.to_bytes();
        assert!(!packet.windows(id.len()).any(|part| part == id));
    }
}
