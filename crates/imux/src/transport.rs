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

    impl Listener {
        /// The next connection.
        pub(crate) fn accept(&self) -> io::Result<Stream> {
            self.0.accept().map(|(stream, _)| stream)
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::hash::{BuildHasher, Hasher};
    use std::io::{self, BufRead, BufReader, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::path::Path;
    use std::time::Duration;

    /// A connection to a session.
    pub(crate) type Stream = TcpStream;

    /// A session's listening port, and the secret a client must send.
    pub(crate) struct Listener {
        inner: TcpListener,
        secret: String,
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
        std::fs::write(socket, format!("{port} {secret}\n"))?;
        Ok(Listener { inner, secret })
    }

    impl Listener {
        /// The next connection, if it knows the secret.
        pub(crate) fn accept(&self) -> io::Result<Stream> {
            let (stream, _) = self.inner.accept()?;
            let checked = (|| {
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                let mut line = String::new();
                // One byte at a time: what follows the secret is the
                // session's, not to be read ahead into a buffer here.
                let mut reader = BufReader::with_capacity(1, &stream);
                reader.read_line(&mut line)?;
                if line.trim_end() != self.secret {
                    return Err(io::Error::other("a wrong secret"));
                }
                stream.set_read_timeout(None)?;
                stream.set_nodelay(true)?;
                Ok(())
            })();
            checked.map(|()| stream)
        }
    }
}

pub(crate) use imp::{Listener, Stream};

/// Connects to the session at `socket`.
pub(crate) fn connect(socket: &Path) -> io::Result<Stream> {
    imp::connect(socket)
}

/// Listens at `socket`; a session still answering there is refused, a
/// socket left by one gone is replaced.
pub(crate) fn bind(socket: &Path) -> io::Result<Listener> {
    if socket.exists() {
        if connect(socket).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                "a session of that name is running",
            ));
        }
        std::fs::remove_file(socket)?;
    }
    imp::listen(socket)
}
