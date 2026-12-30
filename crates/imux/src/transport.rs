//! A session's socket: a Unix socket where there are, else (Windows) a
//! TCP port on the loopback, its number and a secret kept in the file
//! where the socket would be.
//!
//! On Windows the file says `PORT SECRET`; a client sends the secret
//! first, and a connection that does not is closed: only who can read
//! the file (its owner) reaches the session.

use std::io;
use std::path::Path;

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    /// A connection to a session.
    pub(crate) type Stream = UnixStream;

    /// A session's listening socket.
    pub(crate) struct Listener(UnixListener);

    pub(crate) fn connect(socket: &Path) -> io::Result<Stream> {
        UnixStream::connect(socket)
    }

    pub(crate) fn listen(socket: &Path) -> io::Result<Listener> {
        UnixListener::bind(socket).map(Listener)
    }

    /// A connection taken, not yet let in.
    pub(crate) struct Incoming(UnixStream);

    impl Listener {
        /// The next connection.
        pub(crate) fn accept(&self) -> io::Result<Incoming> {
            self.0.accept().map(|(stream, _)| Incoming(stream))
        }
    }

    impl Incoming {
        /// The connection: the socket's permissions already let only its
        /// owner reach it.
        #[expect(clippy::unnecessary_wraps, reason = "Windows' can fail")]
        pub(crate) fn admit(self) -> io::Result<Stream> {
            Ok(self.0)
        }

        /// Closed, told only `said` (a refusal's frame), written without
        /// waiting on a client that reads nothing.
        pub(crate) fn refuse(self, said: &[u8]) {
            use std::io::Write as _;
            let _ = self.0.set_nonblocking(true);
            let _ = (&self.0).write_all(said);
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::hash::{BuildHasher, Hasher};
    use std::io::{self, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    /// A connection to a session.
    pub(crate) type Stream = TcpStream;

    /// A session's listening port, and the secret a client must send.
    pub(crate) struct Listener {
        inner: TcpListener,
        secret: Arc<str>,
    }

    /// A connection taken, its secret not yet read.
    pub(crate) struct Incoming {
        stream: TcpStream,
        secret: Arc<str>,
    }

    /// A secret no one guesses: four hashes seeded at random.
    fn secret() -> String {
        use std::fmt::Write as _;
        let mut secret = String::new();
        for n in 0..4u64 {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(n);
            hasher.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_nanos()),
            );
            hasher.write_u32(std::process::id());
            let _ = write!(secret, "{:016x}", hasher.finish());
        }
        secret
    }

    pub(crate) fn connect(socket: &Path) -> io::Result<Stream> {
        let text = std::fs::read_to_string(socket)?;
        let (port, secret) = text
            .trim()
            .split_once(' ')
            .ok_or_else(|| io::Error::other("not a session's socket"))?;
        let port: u16 = port
            .parse()
            .map_err(|_| io::Error::other("not a session's socket"))?;
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        stream.write_all(format!("{secret}\n").as_bytes())?;
        Ok(stream)
    }

    pub(crate) fn listen(socket: &Path) -> io::Result<Listener> {
        let inner = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let secret = secret();
        let port = inner.local_addr()?.port();
        // The secret that lets a client in: its owner's alone.
        // Whole or not at all: a client never reads half of it.
        imux_kernel::dirs::write_whole(socket, format!("{port} {secret}\n").as_bytes())?;
        Ok(Listener {
            inner,
            secret: secret.into(),
        })
    }

    impl Listener {
        /// The next connection; its secret is read by [`Incoming::admit`],
        /// on its own thread, so one that sends nothing holds up no other.
        pub(crate) fn accept(&self) -> io::Result<Incoming> {
            let (stream, _) = self.inner.accept()?;
            Ok(Incoming {
                stream,
                secret: Arc::clone(&self.secret),
            })
        }
    }

    impl Incoming {
        /// The connection, if it sends the secret and a newline within
        /// five seconds; nothing past the newline is read.
        pub(crate) fn admit(self) -> io::Result<Stream> {
            let Self { stream, secret } = self;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            super::read_secret(&mut &stream, &secret)?;
            stream.set_read_timeout(None)?;
            stream.set_nodelay(true)?;
            Ok(stream)
        }

        /// Closed, told only `said` (a refusal's frame, nothing of the
        /// session's), written without waiting on a client that reads
        /// nothing.
        pub(crate) fn refuse(self, said: &[u8]) {
            let _ = self.stream.set_nonblocking(true);
            let _ = (&self.stream).write_all(said);
        }
    }
}

pub(crate) use imp::{Listener, Stream};

/// Reads a secret's line from `input` and checks it is `secret`: a byte
/// at a time and no further than the newline, as what follows is the
/// session's; a line longer than the secret is refused before it ends.
#[cfg(any(not(unix), test))]
fn read_secret(input: &mut impl io::Read, secret: &str) -> io::Result<()> {
    let mut line = Vec::with_capacity(secret.len() + 2);
    let mut byte = [0; 1];
    loop {
        input.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        if line.len() > secret.len() {
            return Err(io::Error::other("a wrong secret"));
        }
        line.push(byte[0]);
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    if same(&line, secret.as_bytes()) {
        Ok(())
    } else {
        Err(io::Error::other("a wrong secret"))
    }
}

/// Whether `a` and `b` are the same bytes, in a time that does not say
/// how much of them matched.
#[cfg(any(not(unix), test))]
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// The process at the other end of `stream`, where the system says
/// (a Unix socket's peer, on Linux): who writes a table's lines.
#[cfg(target_os = "linux")]
pub(crate) fn peer_pid(stream: &Stream) -> Option<u32> {
    let cred = rustix::net::sockopt::socket_peercred(stream).ok()?;
    u32::try_from(cred.pid.as_raw_nonzero().get()).ok()
}

/// Not known elsewhere.
#[cfg(not(target_os = "linux"))]
pub(crate) fn peer_pid(_stream: &Stream) -> Option<u32> {
    None
}

/// Whether the session has already said something on `stream`, without
/// waiting: a refusal it wrote as it took the connection, before reading
/// a word. Sent to then, a request finds the connection closed, and
/// macOS drops what it said with it.
#[cfg(unix)]
pub(crate) fn said_first(stream: &Stream) -> bool {
    use rustix::net::RecvFlags;
    let mut byte = [0_u8; 1];
    rustix::net::recv(stream, &mut byte, RecvFlags::PEEK | RecvFlags::DONTWAIT)
        .is_ok_and(|(read, _)| read > 0)
}

/// [`said_first`], on a loopback port.
#[cfg(not(unix))]
pub(crate) fn said_first(stream: &Stream) -> bool {
    let mut byte = [0_u8; 1];
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let said = stream.peek(&mut byte).is_ok_and(|read| read > 0);
    let _ = stream.set_nonblocking(false);
    said
}

/// Whether the other end of `stream` has hung up altogether (closed, its
/// process gone), waited for up to `wait`: not one that only closed its
/// writing side (`shutdown(SHUT_WR)`, a reader done writing), which a
/// Unix socket on Linux tells apart (`POLLHUP` only once both sides are
/// shut; macOS says no hang-up at all).
#[cfg(target_os = "linux")]
pub(crate) fn hung_up(stream: &Stream, wait: std::time::Duration) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec};
    let wait = Timespec::try_from(wait).unwrap_or(Timespec {
        tv_sec: 1,
        tv_nsec: 0,
    });
    // No event asked for: a hang-up or an error is said whatever is.
    let mut fds = [PollFd::new(stream, PollFlags::empty())];
    rustix::event::poll(&mut fds, Some(&wait)).is_ok_and(|_| {
        fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL)
    })
}

/// [`hung_up`] where a peer's close is not told from its writing side
/// shut (Windows' loopback port; macOS and the BSDs, whose sockets say
/// no hang-up): never said, a reader let go when a write to it fails.
#[cfg(not(target_os = "linux"))]
pub(crate) fn hung_up(_stream: &Stream, wait: std::time::Duration) -> bool {
    std::thread::sleep(wait);
    false
}

/// Connects to the session at `socket`.
pub(crate) fn connect(socket: &Path) -> io::Result<Stream> {
    imp::connect(socket)
}

/// Whether a session answers at `socket`: the one test of a session
/// running (a socket file left by a server killed is none).
pub(crate) fn answers(socket: &Path) -> bool {
    socket.exists() && connect(socket).is_ok()
}

/// Listens at `socket`; a session still answering there is refused, a
/// socket left by one gone is replaced.
pub(crate) fn bind(socket: &Path) -> io::Result<Listener> {
    // One server at a time looks and binds: two starting together would
    // each find the old socket dead and the later remove the earlier's.
    let _lock = locked(socket)?;
    if socket.exists() {
        if answers(socket) {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "a session of that name is running",
            ));
        }
        std::fs::remove_file(socket)?;
    }
    imp::listen(socket)
}

/// Removes `socket`, left by a server gone, unless one answers there by
/// now: never the socket another start has just bound.
pub(crate) fn remove_dead(socket: &Path) -> io::Result<()> {
    let _lock = locked(socket)?;
    if socket.exists() && !answers(socket) {
        std::fs::remove_file(socket)?;
    }
    Ok(())
}

/// Held by whoever looks whether `socket` is dead and takes it.
fn locked(socket: &Path) -> io::Result<std::fs::File> {
    let mut name = socket.as_os_str().to_owned();
    name.push(".lock");
    let lock = imux_kernel::dirs::private_file(
        &std::path::PathBuf::from(name),
        imux_kernel::dirs::Private::Append,
    )?;
    lock.lock()?;
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_read_to_its_newline_and_no_further() {
        let mut input: &[u8] = b"abc123\nsession bytes";
        assert!(read_secret(&mut input, "abc123").is_ok());
        assert_eq!(input, b"session bytes", "nothing past the newline read");
        let mut crlf: &[u8] = b"abc123\r\n";
        assert!(read_secret(&mut crlf, "abc123").is_ok());
    }

    #[test]
    fn a_wrong_long_or_unended_secret_is_refused() {
        assert!(read_secret(&mut &b"abc124\n"[..], "abc123").is_err());
        assert!(read_secret(&mut &b"abc\n"[..], "abc123").is_err());
        let mut endless: &[u8] = &[b'a'; 4096];
        assert!(read_secret(&mut endless, "abc123").is_err());
        assert!(endless.len() > 4000, "refused long before its end");
        assert!(
            read_secret(&mut &b"abc123"[..], "abc123").is_err(),
            "no newline"
        );
    }
}
