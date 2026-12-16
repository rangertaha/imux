//! UDP over the mesh's streams. An association (one client's address
//! and one service) is carried as a byte stream of its datagrams, each
//! its length (2 bytes, big-endian) then its bytes, so it is forwarded
//! as a TCP connection is: a [`Conn`]. One quiet for [`IDLE`] ends.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt as _, StreamExt as _};
use tokio::io::{DuplexStream, ReadHalf};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

use super::Conn;

/// How long an association lasts with nothing sent either way.
pub const IDLE: Duration = Duration::from_secs(60);

/// The largest datagram.
const MOST_DATAGRAM: usize = 65_535;

/// What an association's stream holds before its reader takes it.
const BUFFER: usize = 256 * 1024;

/// The most clients a port listened on keeps at once: a datagram from
/// one past them is dropped.
const MOST_CLIENTS: usize = 256;

/// Datagrams framed on a stream.
fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_length(2)
        .max_frame_length(MOST_DATAGRAM)
        .new_codec()
}

/// An association with `host` port `port`: a socket of its own, connected
/// to it, its datagrams framed on the connection returned, until either
/// is quiet for [`IDLE`] or the connection ends.
///
/// A name with addresses of both kinds (`localhost`: `127.0.0.1` and
/// `::1`) is taken as its IPv4 one: UDP has no handshake to try each by,
/// as TCP does, and a datagram to the wrong one is lost unsaid.
///
/// # Errors
/// No address for `host`, or no socket.
pub async fn connect(host: &str, port: u16) -> std::io::Result<Conn> {
    let target = address(host, port).await?;
    let any = if target.is_ipv6() {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    } else {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).await?;
    socket.connect(target).await?;
    let (ours, theirs) = tokio::io::duplex(BUFFER);
    tokio::spawn(relay(socket, ours));
    Ok(Box::new(theirs))
}

/// `host`'s address, its IPv4 one where it has both (see [`connect`]).
async fn address(host: &str, port: u16) -> std::io::Result<SocketAddr> {
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    addresses
        .iter()
        .find(|address| address.is_ipv4())
        .or_else(|| addresses.first())
        .copied()
        .ok_or_else(|| std::io::Error::other("no address"))
}

/// Datagrams both ways between a connected socket and its framed stream.
async fn relay(socket: UdpSocket, ours: DuplexStream) {
    let (from_conn, to_conn) = tokio::io::split(ours);
    let mut frames = FramedRead::new(from_conn, codec());
    let mut sink = FramedWrite::new(to_conn, codec());
    let mut back = vec![0; MOST_DATAGRAM];
    loop {
        tokio::select! {
            frame = frames.next() => match frame {
                // A datagram the service refuses (nothing listening) is
                // lost, as UDP's are.
                Some(Ok(datagram)) => {
                    let _ = socket.send(&datagram).await;
                }
                _ => break,
            },
            got = socket.recv(&mut back) => {
                if let Ok(len) = got
                    && sink.send(bytes::Bytes::copy_from_slice(&back[..len])).await.is_err()
                {
                    break;
                }
            }
            () = tokio::time::sleep(IDLE) => break,
        }
    }
}

/// A UDP port listened on: each client's address an association, taken
/// as a connection.
pub struct Listen {
    at: String,
    incoming: tokio::sync::Mutex<mpsc::Receiver<Conn>>,
    task: tokio::task::JoinHandle<()>,
}

impl Listen {
    /// Bound on `host` port `port` (its IPv4 address where it has both).
    ///
    /// # Errors
    /// Taken, or not allowed.
    pub async fn bind(host: &str, port: u16) -> std::io::Result<Self> {
        let socket = Arc::new(UdpSocket::bind(address(host, port).await?).await?);
        let at = socket.local_addr()?.to_string();
        let (new, incoming) = mpsc::channel(super::WAITING);
        let task = tokio::spawn(demux(socket, new));
        Ok(Self {
            at: format!("udp:{at}"),
            incoming: tokio::sync::Mutex::new(incoming),
            task,
        })
    }

    /// The next client's association.
    ///
    /// # Errors
    /// The socket gone.
    pub async fn accept(&self) -> std::io::Result<Conn> {
        self.incoming
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| std::io::Error::other("the socket is gone"))
    }

    /// Where, as said.
    #[must_use]
    pub fn at(&self) -> String {
        self.at.clone()
    }
}

impl Drop for Listen {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Each datagram that comes to `socket` passed to its client's
/// association, a new client's made and handed to `new` (one it has no
/// room for dropped, as is a datagram past [`MOST_CLIENTS`]).
async fn demux(socket: Arc<UdpSocket>, new: mpsc::Sender<Conn>) {
    type Sink = FramedWrite<tokio::io::WriteHalf<DuplexStream>, LengthDelimitedCodec>;
    let mut clients: HashMap<SocketAddr, Sink> = HashMap::new();
    let mut buffer = vec![0; MOST_DATAGRAM];
    loop {
        let Ok((len, from)) = socket.recv_from(&mut buffer).await else {
            continue;
        };
        if !clients.contains_key(&from) {
            if clients.len() >= MOST_CLIENTS {
                continue;
            }
            let (ours, theirs) = tokio::io::duplex(BUFFER);
            if new.try_send(Box::new(theirs)).is_err() {
                continue;
            }
            let (from_conn, to_conn) = tokio::io::split(ours);
            tokio::spawn(replies(socket.clone(), from, from_conn));
            clients.insert(from, FramedWrite::new(to_conn, codec()));
        }
        let sent = match clients.get_mut(&from) {
            Some(sink) => sink
                .send(bytes::Bytes::copy_from_slice(&buffer[..len]))
                .await
                .is_ok(),
            None => true,
        };
        // Its association ended: the next datagram from it starts another.
        if !sent {
            clients.remove(&from);
        }
    }
}

/// What a client's association answers, sent back to it.
async fn replies(socket: Arc<UdpSocket>, to: SocketAddr, from_conn: ReadHalf<DuplexStream>) {
    let mut frames = FramedRead::new(from_conn, codec());
    while let Some(Ok(datagram)) = frames.next().await {
        let _ = socket.send_to(&datagram, to).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_client_s_datagrams_go_to_the_service_and_its_answers_back() {
        // The service: an echo.
        let service = UdpSocket::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let service_port = service
            .local_addr()
            .unwrap_or_else(|err| panic!("{err}"))
            .port();
        tokio::spawn(async move {
            let mut buffer = [0; 2048];
            while let Ok((len, from)) = service.recv_from(&mut buffer).await {
                let _ = service.send_to(&buffer[..len], from).await;
            }
        });
        // A port listened on, each association joined to one with the
        // service: what a forward does over the mesh, without it.
        let listen = Listen::bind("127.0.0.1", 0)
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let port: u16 = listen
            .at()
            .rsplit(':')
            .next()
            .and_then(|port| port.parse().ok())
            .unwrap_or_default();
        tokio::spawn(async move {
            while let Ok(client) = listen.accept().await {
                let there = connect("127.0.0.1", service_port)
                    .await
                    .unwrap_or_else(|err| panic!("{err}"));
                tokio::spawn(async move {
                    let (mut client_read, mut client_write) = tokio::io::split(client);
                    let (mut there_read, mut there_write) = tokio::io::split(there);
                    let _ = futures::future::join(
                        tokio::io::copy(&mut client_read, &mut there_write),
                        tokio::io::copy(&mut there_read, &mut client_write),
                    )
                    .await;
                });
            }
        });
        // Two clients, each answered alone, datagrams kept whole.
        for name in ["one", "two"] {
            let client = UdpSocket::bind("127.0.0.1:0")
                .await
                .unwrap_or_else(|err| panic!("{err}"));
            client
                .connect(("127.0.0.1", port))
                .await
                .unwrap_or_else(|err| panic!("{err}"));
            for datagram in [name.as_bytes(), &[7; 1500][..]] {
                client
                    .send(datagram)
                    .await
                    .unwrap_or_else(|err| panic!("{err}"));
                let mut back = [0; 2048];
                let len = tokio::time::timeout(Duration::from_secs(5), client.recv(&mut back))
                    .await
                    .unwrap_or_else(|err| panic!("{err}"))
                    .unwrap_or_else(|err| panic!("{err}"));
                assert_eq!(&back[..len], datagram);
            }
        }
    }
}
