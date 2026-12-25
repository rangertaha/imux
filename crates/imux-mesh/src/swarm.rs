//! imux's types as libp2p's, and back, for the swarm in `node`: all that
//! ties the two together, gone when libp2p is.

use std::io;
use std::net::IpAddr;

use futures::{AsyncRead, AsyncWrite};
use libp2p::multiaddr::Protocol;
use libp2p::pnet::PreSharedKey;
use libp2p::{Multiaddr, StreamProtocol, request_response};

use crate::addr::{Addr, Host, Over};
use crate::identity::{Keypair, PeerId};
use crate::netkey::NetworkKey;
use crate::wire::{self, Request, Response};

impl From<PeerId> for libp2p::PeerId {
    #[allow(clippy::expect_used, reason = "every ID of ours is one of libp2p's")]
    fn from(id: PeerId) -> Self {
        Self::from_bytes(&id.to_bytes()).expect("a peer ID is libp2p's to the byte")
    }
}

impl From<libp2p::PeerId> for PeerId {
    fn from(id: libp2p::PeerId) -> Self {
        // One that is neither a key nor a SHA-256 is no node's.
        Self::from_bytes(&id.to_bytes()).unwrap_or_else(|_| Self::nobody())
    }
}

impl TryFrom<&Keypair> for libp2p::identity::Keypair {
    type Error = String;

    fn try_from(key: &Keypair) -> Result<Self, String> {
        let bytes = key.to_protobuf_encoding().map_err(|err| err.to_string())?;
        Self::from_protobuf_encoding(&bytes).map_err(|err| err.to_string())
    }
}

impl From<&Addr> for Multiaddr {
    fn from(addr: &Addr) -> Self {
        let port = addr.port;
        let host = match &addr.host {
            Host::Ip(IpAddr::V4(ip)) => Protocol::Ip4(*ip),
            Host::Ip(IpAddr::V6(ip)) => Protocol::Ip6(*ip),
            Host::Dns(name) => Protocol::Dns(name.into()),
            Host::Dns4(name) => Protocol::Dns4(name.into()),
            Host::Dns6(name) => Protocol::Dns6(name.into()),
        };
        let base = Self::empty().with(host);
        let mut whole = match addr.over {
            Over::Quic => base.with(Protocol::Udp(port)).with(Protocol::QuicV1),
            Over::Tcp => base.with(Protocol::Tcp(port)),
            Over::Ws => base
                .with(Protocol::Tcp(port))
                .with(Protocol::Ws("/".into())),
            Over::Wss => base
                .with(Protocol::Tcp(port))
                .with(Protocol::Tls)
                .with(Protocol::Ws("/".into())),
        };
        if let Some(node) = addr.node {
            whole.push(Protocol::P2p(node.into()));
        }
        if let Some(relayed) = addr.relayed {
            whole.push(Protocol::P2pCircuit);
            if let Some(to) = relayed.to {
                whole.push(Protocol::P2p(to.into()));
            }
        }
        whole
    }
}

impl From<&NetworkKey> for PreSharedKey {
    fn from(key: &NetworkKey) -> Self {
        Self::new(*key.bytes())
    }
}

/// Reads and writes calls: [`Request`]s and [`Response`]s.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Codec;

impl request_response::Codec for Codec {
    type Protocol = StreamProtocol;
    type Request = Request;
    type Response = Response;

    async fn read_request<T>(&mut self, _: &Self::Protocol, io: &mut T) -> io::Result<Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        wire::receive(io, wire::MOST_REQUEST).await
    }

    async fn read_response<T>(&mut self, _: &Self::Protocol, io: &mut T) -> io::Result<Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        wire::receive(io, wire::MOST_RESPONSE).await
    }

    async fn write_request<T>(
        &mut self,
        _: &Self::Protocol,
        io: &mut T,
        request: Request,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        wire::write(io, &request).await
    }

    async fn write_response<T>(
        &mut self,
        _: &Self::Protocol,
        io: &mut T,
        response: Response,
    ) -> io::Result<()>
    where
        T: AsyncWrite + Unpin + Send,
    {
        wire::write(io, &response).await
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    /// Each address is the one libp2p reads in the same text.
    #[test]
    fn addresses_are_libp2ps() {
        let id = Keypair::generate_ed25519().public().to_peer_id();
        for text in [
            "/ip4/10.0.0.2/udp/4001/quic-v1".to_owned(),
            "/ip6/fd00::1/tcp/4001".to_owned(),
            "/ip4/127.0.0.1/tcp/4002/ws".to_owned(),
            "/dns/a.example/tcp/443/tls/ws".to_owned(),
            format!("/dns4/a.example/tcp/1/p2p/{id}"),
            format!("/dns6/a.example/tcp/1/p2p/{id}/p2p-circuit"),
            format!("/ip4/10.0.0.1/tcp/1/p2p/{id}/p2p-circuit/p2p/{id}"),
        ] {
            let theirs: Multiaddr = text.parse().unwrap();
            let ours: Addr = text.parse().unwrap();
            assert_eq!(Multiaddr::from(&ours), theirs, "{text}");
            assert_eq!(ours.to_string(), theirs.to_string());
        }
    }

    /// A key file libp2p reads is the same key here, and one written
    /// here the same there.
    #[test]
    fn network_keys_are_libp2ps() {
        let key = NetworkKey::generate();
        let theirs: PreSharedKey = key.to_text().parse().unwrap();
        assert_eq!(theirs, PreSharedKey::from(&key));
        assert_eq!(theirs.to_string().parse::<NetworkKey>().unwrap(), key);
    }
}
