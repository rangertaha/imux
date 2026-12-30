//! UDP over the mesh's streams. An association (one client's address
//! and one service) is carried as a byte stream of its datagrams, each
//! its length (2 bytes, big-endian) then its bytes, so it is forwarded
//! as a TCP connection is: a [`Conn`]. One quiet for [`IDLE`] ends.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use futures::{SinkExt as _, StreamExt as _};
use tokio::io::{DuplexStream, WriteHalf};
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

/// The most clients a port listened on keeps at once: one past them
/// takes the place of the one quiet longest. Under what a node lets a
/// peer have ([`super::MOST_UDP`]), the one let go ending there after.
const MOST_CLIENTS: usize = 100;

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

/// A writer of datagrams to `to_conn`, of its own: handed them without
/// waiting (one it has no room for dropped, as UDP would), so a stream
/// not read stops neither the other way nor the idle clock. It ends as
/// its sender goes or a write fails; the handle aborts it.
fn writer(to_conn: WriteHalf<DuplexStream>) -> (mpsc::Sender<bytes::Bytes>, Aborted) {
    let (send, mut datagrams) = mpsc::channel::<bytes::Bytes>(WRITER_QUEUE);
    let task = tokio::spawn(async move {
        let mut sink = FramedWrite::new(to_conn, codec());
        while let Some(datagram) = datagrams.recv().await {
            if sink.send(datagram).await.is_err() {
                return;
            }
        }
    });
    (send, Aborted(task))
}

/// A task aborted as it is let go.
struct Aborted(tokio::task::JoinHandle<()>);

impl Drop for Aborted {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Hands `datagram` to `writer`: false once it ended.
fn hand(writer: &mpsc::Sender<bytes::Bytes>, datagram: bytes::Bytes) -> bool {
    !matches!(
        writer.try_send(datagram),
        Err(mpsc::error::TrySendError::Closed(_))
    )
}

/// Datagrams both ways between a connected socket and its framed stream.
async fn relay(socket: UdpSocket, ours: DuplexStream) {
    let (from_conn, to_conn) = tokio::io::split(ours);
    let mut frames = FramedRead::new(from_conn, codec());
    let (sink, _task) = writer(to_conn);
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
                    && !hand(&sink, bytes::Bytes::copy_from_slice(&back[..len]))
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
/// room for dropped; past [`MOST_CLIENTS`], the quietest let go). Each
/// association has a writer of its own, handed datagrams without waiting:
/// one slow or never taken drops its own (as UDP would), never another
/// client's. An association ends quiet for [`IDLE`] either way, or as its
/// other end does, so both ends of its stream close and are let go.
async fn demux(socket: Arc<UdpSocket>, new: mpsc::Sender<Conn>) {
    let mut clients: HashMap<SocketAddr, (mpsc::Sender<bytes::Bytes>, Heard)> = HashMap::new();
    let mut buffer = vec![0; MOST_DATAGRAM];
    loop {
        // A datagram too big, or an error the system said of an earlier
        // send (ICMP): the next is read.
        let Ok((len, from)) = socket.recv_from(&mut buffer).await else {
            continue;
        };
        let datagram = bytes::Bytes::copy_from_slice(&buffer[..len]);
        if let Some((writer, last)) = clients.get(&from) {
            last.now();
            match writer.try_send(datagram.clone()) {
                Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => continue,
                // Its association ended: this datagram starts another.
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    clients.remove(&from);
                }
            }
        }
        clients.retain(|_, (writer, _)| !writer.is_closed());
        // Taken first: none is let go for one there is no room for.
        let Ok(room) = new.try_reserve() else {
            continue;
        };
        if clients.len() >= MOST_CLIENTS {
            let quietest = clients.iter().min_by_key(|(_, (_, last))| last.at());
            if let Some(quietest) = quietest.map(|(client, _)| *client) {
                clients.remove(&quietest);
            }
        }
        let (ours, theirs) = tokio::io::duplex(BUFFER);
        room.send(Box::new(theirs));
        let last = Heard::default();
        let (writer, datagrams) = mpsc::channel(WRITER_QUEUE);
        let _ = writer.try_send(datagram);
        tokio::spawn(association(
            socket.clone(),
            (from, last.clone()),
            ours,
            datagrams,
        ));
        clients.insert(from, (writer, last));
    }
}

/// When a client's association last carried a datagram, either way.
#[derive(Clone)]
struct Heard(Arc<std::sync::Mutex<Instant>>);

impl Default for Heard {
    fn default() -> Self {
        Self(Arc::new(std::sync::Mutex::new(Instant::now())))
    }
}

impl Heard {
    fn at(&self) -> Instant {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }
}

/// Datagrams a writer holds for its association before it drops them.
const WRITER_QUEUE: usize = 64;

/// One client's association: its datagrams written to its stream, what
/// the stream answers sent back to it, until either way is quiet for
/// [`IDLE`] or the stream ends. Ending drops the stream, so the
/// connection it is ends both ways.
async fn association(
    socket: Arc<UdpSocket>,
    (to, last): (SocketAddr, Heard),
    ours: DuplexStream,
    mut datagrams: mpsc::Receiver<bytes::Bytes>,
) {
    let (from_conn, to_conn) = tokio::io::split(ours);
    let mut frames = FramedRead::new(from_conn, codec());
    let (sink, _task) = writer(to_conn);
    loop {
        tokio::select! {
            datagram = datagrams.recv() => match datagram {
                Some(datagram) => {
                    if !hand(&sink, datagram) {
                        break;
                    }
                }
                None => break,
            },
            frame = frames.next() => match frame {
                Some(Ok(datagram)) => {
                    last.now();
                    let _ = socket.send_to(&datagram, to).await;
                }
                _ => break,
            },
            () = tokio::time::sleep(IDLE) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A port full: a new client takes the place of the one quiet longest,
    /// an answer counted as a client's datagram is; and none is let go for
    /// one the port has no room to hand on.
    #[tokio::test]
    async fn a_full_port_lets_go_the_quietest_client_only_for_one_it_takes() {
        let bound = || async {
            UdpSocket::bind("127.0.0.1:0")
                .await
                .unwrap_or_else(|err| panic!("{err}"))
        };
        let short = Duration::from_millis(300);
        let port = Arc::new(bound().await);
        let at = port.local_addr().unwrap_or_else(|err| panic!("{err}"));
        let (new, mut incoming) = mpsc::channel(1);
        let task = tokio::spawn(demux(port, new));
        let mut taken = Vec::new();
        let mut clients = Vec::new();
        for _ in 0..MOST_CLIENTS {
            let client = bound().await;
            let _ = client.send_to(b"hi", at).await;
            let conn = tokio::time::timeout(CONNECT, incoming.recv()).await;
            taken.push(conn.ok().flatten().unwrap_or_else(|| panic!("taken")));
            clients.push(client);
        }
        // The first is answered, so the second is the quietest.
        let mut first = FramedWrite::new(taken.remove(0), codec());
        let _ = first.send(bytes::Bytes::from_static(b"yo")).await;
        let mut buffer = [0; 8];
        assert!(
            tokio::time::timeout(CONNECT, clients[0].recv_from(&mut buffer))
                .await
                .is_ok()
        );
        // Two more, one handed on, the other with no room to be.
        let (more, past) = (bound().await, bound().await);
        let _ = more.send_to(b"hi", at).await;
        tokio::time::sleep(short).await;
        let _ = past.send_to(b"hi", at).await;
        tokio::time::sleep(short).await;
        // The second's stream ended (after its datagram), the third's not.
        let mut second = FramedRead::new(taken.remove(0), codec());
        let mut third = FramedRead::new(taken.remove(0), codec());
        assert!(matches!(second.next().await, Some(Ok(_))));
        let ended = tokio::time::timeout(CONNECT, second.next()).await;
        assert!(matches!(ended, Ok(None)), "the quietest is let go");
        assert!(matches!(third.next().await, Some(Ok(_))));
        assert!(
            tokio::time::timeout(short, third.next()).await.is_err(),
            "no other is"
        );
        task.abort();
    }

    /// How long the test waits for what is to come.
    const CONNECT: Duration = Duration::from_secs(5);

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

    /// The port listened on, and a client socket connected to it.
    async fn listened() -> (Listen, u16) {
        let listen = Listen::bind("127.0.0.1", 0)
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let port = listen
            .at()
            .rsplit(':')
            .next()
            .and_then(|port| port.parse().ok())
            .unwrap_or_default();
        (listen, port)
    }

    async fn client(port: u16) -> UdpSocket {
        let client = UdpSocket::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        client
            .connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        client
    }

    /// An association whose stream is never read fills and drops its
    /// own datagrams; another client's still go through at once.
    #[tokio::test]
    async fn a_client_never_read_holds_up_no_other() {
        let (listen, port) = listened().await;
        let stuck = client(port).await;
        // Under macOS's most for a datagram (net.inet.udp.maxdgram, 9216).
        let big = vec![1; 8_000];
        stuck.send(&big).await.unwrap_or_else(|err| panic!("{err}"));
        let _stuck = listen.accept().await.unwrap_or_else(|err| panic!("{err}"));
        // Paced, so each is read: well past what its stream holds.
        for _ in 0..240 {
            stuck.send(&big).await.unwrap_or_else(|err| panic!("{err}"));
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let other = client(port).await;
        other
            .send(b"hello")
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let conn = tokio::time::timeout(Duration::from_secs(5), listen.accept())
            .await
            .unwrap_or_else(|_| panic!("the other client waited on the stuck one"))
            .unwrap_or_else(|err| panic!("{err}"));
        let mut frames = FramedRead::new(conn, codec());
        let datagram = tokio::time::timeout(Duration::from_secs(5), frames.next())
            .await
            .unwrap_or_else(|_| panic!("no datagram"));
        assert_eq!(
            datagram.and_then(Result::ok).as_deref(),
            Some(&b"hello"[..])
        );
    }

    /// An association whose stream is never read still ends quiet for
    /// [`IDLE`]: its writer stuck is no reason to keep it.
    #[tokio::test(start_paused = true)]
    async fn an_association_never_read_still_ends_at_its_idle() {
        let (listen, port) = listened().await;
        let stuck = client(port).await;
        let big = vec![1; 8_000];
        stuck.send(&big).await.unwrap_or_else(|err| panic!("{err}"));
        let conn = listen.accept().await.unwrap_or_else(|err| panic!("{err}"));
        // Past what its stream and its writer's queue hold.
        for _ in 0..240 {
            stuck.send(&big).await.unwrap_or_else(|err| panic!("{err}"));
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        tokio::time::sleep(IDLE * 2).await;
        // Read now: what it held, then its end.
        let mut frames = FramedRead::new(conn, codec());
        let ended = tokio::time::timeout(IDLE, async {
            while let Some(Ok(_)) = frames.next().await {}
        })
        .await;
        assert!(ended.is_ok(), "the association never ended");
    }

    /// Quiet for [`IDLE`], an association ends: its stream closes, so the
    /// forward carrying it ends too, and is let go.
    #[tokio::test(start_paused = true)]
    async fn an_association_quiet_for_its_idle_ends_and_its_stream_closes() {
        let (listen, port) = listened().await;
        let one = client(port).await;
        one.send(b"hi").await.unwrap_or_else(|err| panic!("{err}"));
        let conn = listen.accept().await.unwrap_or_else(|err| panic!("{err}"));
        let mut frames = FramedRead::new(conn, codec());
        let first = frames.next().await.and_then(Result::ok);
        assert_eq!(first.as_deref(), Some(&b"hi"[..]));
        // Nothing either way past IDLE: the stream ends (the clock is
        // paused, and moves on as every task waits).
        let ended = tokio::time::timeout(IDLE * 2, frames.next())
            .await
            .unwrap_or_else(|_| panic!("the association never ended"));
        assert!(ended.is_none(), "{ended:?}");
        // The client again: a new association.
        one.send(b"again")
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let conn = tokio::time::timeout(Duration::from_secs(5), listen.accept())
            .await
            .unwrap_or_else(|_| panic!("no new association"))
            .unwrap_or_else(|err| panic!("{err}"));
        let mut frames = FramedRead::new(conn, codec());
        assert_eq!(
            frames.next().await.and_then(Result::ok).as_deref(),
            Some(&b"again"[..])
        );
    }
}
