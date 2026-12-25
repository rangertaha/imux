//! The tunnels' packets over TCP, for networks that let no UDP through:
//! each with its length first, on a connection to a node or a hub that
//! listens for them. Slow where packets are lost, so UDP goes first.
//!
//! A connection says nothing of who is on it: what comes over it is
//! handled as what comes over UDP is. The tunnels know it by an address
//! made up here ([`made_up`]), which no packet from outside may bear.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::task::{Context, Waker};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use super::held;

/// Connections at once, at most, and from one address.
const MOST: usize = 256;
const MOST_FROM_ONE: usize = 16;
/// Packets waiting to go out on one: more are lost, as on any network.
const QUEUE: usize = 256;
/// The longest packet: a sealed one that carries another.
const LONGEST: usize = 1500;
/// A connection nothing comes over for this long is let go.
const SILENT: Duration = Duration::from_secs(30);
/// How long connecting may take, or one packet's sending.
const WAIT: Duration = Duration::from_secs(10);
/// What came and was not taken yet, at most.
const WAITING: usize = 1024;

/// The first half of the addresses made up for connections.
const PREFIX: u64 = 0xfd69_6d75_7800_0001;

fn address(connection: u64) -> SocketAddr {
    let ip = (u128::from(PREFIX) << 64) | u128::from(connection);
    SocketAddr::from((Ipv6Addr::from(ip), 1))
}

/// Whether `at` is an address made up here, no machine's.
#[must_use]
pub fn made_up(at: &SocketAddr) -> bool {
    match at.ip() {
        IpAddr::V6(ip) => ip.octets().starts_with(&PREFIX.to_be_bytes()),
        IpAddr::V4(_) => false,
    }
}

#[derive(Debug, Default)]
struct Inner {
    next: u64,
    open: HashMap<SocketAddr, Open>,
    came: VecDeque<(SocketAddr, Vec<u8>)>,
    waker: Option<Waker>,
}

#[derive(Debug)]
struct Open {
    out: mpsc::Sender<Vec<u8>>,
    from: SocketAddr,
    task: tokio::task::AbortHandle,
}

/// The TCP connections of a node.
#[derive(Debug, Clone, Default)]
pub struct Tcp(Arc<Mutex<Inner>>);

impl Tcp {
    /// Takes connections on `listener` until the task is ended.
    pub async fn listen(self, listener: TcpListener) {
        loop {
            match listener.accept().await {
                Ok((stream, from)) => {
                    let _ = self.keep(stream, from);
                }
                // Out of files, say: not at once again.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            }
        }
    }

    /// Connects to `at`: the address the tunnels know it by.
    ///
    /// # Errors
    ///
    /// When there is no connecting there.
    pub async fn connect(&self, at: SocketAddr) -> Result<SocketAddr, String> {
        let stream = tokio::time::timeout(WAIT, TcpStream::connect(at))
            .await
            .map_err(|_| "no answer over TCP".to_owned())?
            .map_err(|err| err.to_string())?;
        self.keep(stream, at)
            .ok_or_else(|| "too many TCP connections".to_owned())
    }

    fn keep(&self, stream: TcpStream, from: SocketAddr) -> Option<SocketAddr> {
        let _ = stream.set_nodelay(true);
        let (out, packets) = mpsc::channel(QUEUE);
        let mut inner = held(&self.0);
        let from_one = inner
            .open
            .values()
            .filter(|open| open.from.ip() == from.ip());
        if inner.open.len() >= MOST || from_one.count() >= MOST_FROM_ONE {
            return None;
        }
        inner.next += 1;
        let at = address(inner.next);
        let tcp = self.clone();
        let task = tokio::spawn(async move {
            tcp.run(at, stream, packets).await;
            held(&tcp.0).open.remove(&at);
        })
        .abort_handle();
        inner.open.insert(at, Open { out, from, task });
        Some(at)
    }

    /// Carries packets both ways until either end is done, or silent.
    async fn run(&self, at: SocketAddr, stream: TcpStream, mut packets: mpsc::Receiver<Vec<u8>>) {
        let (mut read, mut write) = stream.into_split();
        let reading = async {
            loop {
                let Ok(Some(packet)) = tokio::time::timeout(SILENT, next(&mut read)).await else {
                    return;
                };
                self.took(at, packet);
            }
        };
        let writing = async {
            while let Some(packet) = packets.recv().await {
                let sent = tokio::time::timeout(WAIT, write.write_all(&packet)).await;
                if !matches!(sent, Ok(Ok(()))) {
                    return;
                }
            }
        };
        tokio::select! {
            () = reading => {}
            () = writing => {}
        }
    }

    fn took(&self, at: SocketAddr, packet: Vec<u8>) {
        let mut inner = held(&self.0);
        if inner.came.len() < WAITING {
            inner.came.push_back((at, packet));
        }
        if let Some(waker) = inner.waker.take() {
            waker.wake();
        }
    }

    /// Sends `packet` on the connection known as `at`: lost when there is
    /// none, or no room.
    pub fn send(&self, at: &SocketAddr, packet: &[u8]) {
        let Ok(length) = u16::try_from(packet.len()) else {
            return;
        };
        if let Some(open) = held(&self.0).open.get(at) {
            let _ = open
                .out
                .try_send([&length.to_be_bytes()[..], packet].concat());
        }
    }

    /// What came. None yet, `cx` is woken when something does.
    #[must_use]
    pub fn taken(&self, cx: &Context<'_>) -> VecDeque<(SocketAddr, Vec<u8>)> {
        let mut inner = held(&self.0);
        if inner.came.is_empty() {
            inner.waker = Some(cx.waker().clone());
        }
        std::mem::take(&mut inner.came)
    }

    /// Ends every connection.
    pub fn close(&self) {
        for (_, open) in held(&self.0).open.drain() {
            open.task.abort();
        }
    }
}

/// The next packet: none once the far end is done, or sends one longer
/// than any is.
async fn next(read: &mut (impl tokio::io::AsyncRead + Unpin)) -> Option<Vec<u8>> {
    let length = usize::from(read.read_u16().await.ok()?);
    if length > LONGEST {
        return None;
    }
    let mut packet = vec![0; length];
    read.read_exact(&mut packet).await.ok()?;
    Some(packet)
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    async fn came(tcp: &Tcp) -> (SocketAddr, Vec<u8>) {
        let one = std::future::poll_fn(|cx| {
            tcp.taken(cx)
                .pop_front()
                .map_or(std::task::Poll::Pending, std::task::Poll::Ready)
        });
        tokio::time::timeout(Duration::from_secs(5), one)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn packets_go_both_ways_whole() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let there = listener.local_addr().unwrap();
        let (a, b) = (Tcp::default(), Tcp::default());
        let listening = tokio::spawn(b.clone().listen(listener));
        let to_b = a.connect(there).await.unwrap();
        assert!(made_up(&to_b) && !made_up(&there));
        let long = vec![7; LONGEST];
        a.send(&to_b, &long);
        let (to_a, packet) = came(&b).await;
        assert_eq!(packet, long);
        b.send(&to_a, b"back");
        assert_eq!(came(&a).await, (to_b, b"back".to_vec()));
        listening.abort();
        b.close();
    }

    #[tokio::test]
    async fn one_address_has_only_so_many_and_too_long_a_packet_ends_one() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let there = listener.local_addr().unwrap();
        let b = Tcp::default();
        let listening = tokio::spawn(b.clone().listen(listener));
        let mut streams = Vec::new();
        for _ in 0..MOST_FROM_ONE + 4 {
            streams.push(TcpStream::connect(there).await.unwrap());
        }
        for _ in 0..50 {
            if held(&b.0).open.len() == MOST_FROM_ONE {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(held(&b.0).open.len(), MOST_FROM_ONE);
        streams[0].write_all(&[0xff; 4]).await.unwrap();
        let mut end = [0];
        assert!(!matches!(streams[0].read(&mut end).await, Ok(1..)));
        listening.abort();
        b.close();
    }
}
