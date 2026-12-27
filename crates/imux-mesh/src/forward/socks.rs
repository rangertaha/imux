//! The SOCKS5 end of `imux mesh proxy` (RFC 1928): what a program asks a
//! connection for, and where on the mesh that is. CONNECT only, and no
//! password: a Unix socket is what keeps other users of the machine out.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::{Asked, Conn, Service};

/// What a node's name ends with: `web1.mesh`.
const DOMAIN: &str = ".mesh";

/// How long a program has to say where it wants to go.
const ASK_WAIT: Duration = Duration::from_secs(10);

/// The most connections a proxy has open at once: more wait to be
/// accepted.
pub const MOST: usize = 256;

const VERSION: u8 = 5;

/// How a request is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Answer {
    /// Connected: bytes both ways from here on.
    Open = 0,
    /// The node would not, or could not.
    Failed = 1,
    /// Not where this proxy goes.
    NotAllowed = 2,
    /// BIND or UDP ASSOCIATE.
    NotSupported = 7,
    /// An address of a kind there is none of.
    BadAddress = 8,
}

/// Where `host` and `port` are on the mesh: `NODE.mesh` is that node's own
/// `localhost`; any other host is reached through `via`.
///
/// # Errors
/// Not a node's, with no `via` to go through; or no name at all.
pub fn route(host: &str, port: u16, via: Option<&str>) -> Result<Asked, String> {
    let host = host.strip_suffix('.').unwrap_or(host);
    // Said on a terminal and asked of a node: a plain name or address.
    if host.is_empty() || !host.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("not a host's name".to_owned());
    }
    if port == 0 {
        return Err(format!("{host}: port 0"));
    }
    let at = host.len().saturating_sub(DOMAIN.len());
    let (node, host) = match host.split_at_checked(at) {
        Some((node, domain)) if domain.eq_ignore_ascii_case(DOMAIN) => {
            if node.is_empty() {
                return Err(format!("{host}: no node"));
            }
            (node, "localhost")
        }
        _ => match via {
            Some(via) => (via, host),
            None => return Err(format!("{host}:{port}: not a NODE.mesh, and no --via")),
        },
    };
    Ok(Asked {
        node: node.to_owned(),
        service: Service::Tcp {
            host: host.to_owned(),
            port,
        },
    })
}

/// Reads what `conn` asks for. One refused here is answered already.
///
/// # Errors
/// Not SOCKS5, too slow to ask, or somewhere the proxy does not go.
pub async fn asked(conn: &mut Conn, via: Option<&str>) -> Result<Asked, String> {
    let read = tokio::time::timeout(ASK_WAIT, request(conn)).await;
    let refused = match read {
        Ok(Ok(Ok((host, port)))) => match route(&host, port, via) {
            Ok(asked) => return Ok(asked),
            Err(why) => (Answer::NotAllowed, why),
        },
        Ok(Ok(Err(refused))) => refused,
        Ok(Err(err)) => return Err(err.to_string()),
        Err(_) => return Err("asked for nothing in time".to_owned()),
    };
    let _ = answer(conn, refused.0).await;
    Err(refused.1)
}

type Request = Result<(String, u16), (Answer, String)>;

async fn request(conn: &mut Conn) -> std::io::Result<Request> {
    let other = |why: &str| std::io::Error::other(why.to_owned());
    let mut head = [0; 2];
    conn.read_exact(&mut head).await?;
    if head[0] != VERSION {
        return Err(other("not SOCKS5"));
    }
    let mut methods = vec![0; usize::from(head[1])];
    conn.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        conn.write_all(&[VERSION, 0xff]).await?;
        conn.shutdown().await?;
        return Err(other("a password asked for: this proxy has none"));
    }
    conn.write_all(&[VERSION, 0]).await?;
    conn.flush().await?;

    let mut head = [0; 4];
    conn.read_exact(&mut head).await?;
    if head[0] != VERSION {
        return Err(other("not SOCKS5"));
    }
    let host = match head[3] {
        1 => {
            let mut at = [0; 4];
            conn.read_exact(&mut at).await?;
            Ipv4Addr::from(at).to_string()
        }
        3 => {
            let len = conn.read_u8().await?;
            let mut name = vec![0; usize::from(len)];
            conn.read_exact(&mut name).await?;
            // One that is no text is refused as a name ([`route`]).
            String::from_utf8(name).unwrap_or_default()
        }
        4 => {
            let mut at = [0; 16];
            conn.read_exact(&mut at).await?;
            Ipv6Addr::from(at).to_string()
        }
        _ => {
            return Ok(Err((
                Answer::BadAddress,
                "no such kind of address".to_owned(),
            )));
        }
    };
    let port = conn.read_u16().await?;
    if head[1] != 1 {
        return Ok(Err((
            Answer::NotSupported,
            "only CONNECT is taken (no BIND, no UDP)".to_owned(),
        )));
    }
    Ok(Ok((host, port)))
}

/// Answers a request. The address in it is none: only BIND needs one.
///
/// # Errors
/// The program is gone.
pub async fn answer(conn: &mut Conn, answer: Answer) -> std::io::Result<()> {
    conn.write_all(&[VERSION, answer as u8, 0, 1, 0, 0, 0, 0, 0, 0])
        .await?;
    conn.flush().await?;
    if answer != Answer::Open {
        conn.shutdown().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(host: &str, via: Option<&str>) -> Result<String, String> {
        route(host, 80, via).map(|asked| format!("{} {}", asked.node, asked.service.said()))
    }

    #[test]
    fn a_node_s_name_is_its_localhost_and_the_rest_goes_only_through_via() {
        let to = |text: &str| Ok(text.to_owned());
        assert_eq!(said("web1.mesh", None), to("web1 localhost:80"));
        assert_eq!(said("web1.MESH.", Some("gw")), to("web1 localhost:80"));
        assert_eq!(said("eu.web1.mesh", None), to("eu.web1 localhost:80"));
        assert_eq!(said("10.0.0.5", Some("gw")), to("gw 10.0.0.5:80"));
        assert_eq!(said("fd00::1", Some("gw")), to("gw [fd00::1]:80"));
        assert_eq!(said("notmesh", Some("gw")), to("gw notmesh:80"));
        for host in [
            "example.com",
            "web1",
            "localhost",
            "10.0.0.5",
            "web1.mesh.evil",
        ] {
            assert!(said(host, None).is_err(), "{host}");
        }
        for host in ["", ".", ".mesh", "a b", "a\x1b[2J.mesh", "é.mesh", "日本語"] {
            assert!(said(host, Some("gw")).is_err(), "{host:?}");
        }
        assert!(route("web1.mesh", 0, None).is_err(), "port 0");
    }

    /// What a program that sends `bytes` is asked for, and answered.
    async fn told(bytes: &[u8], via: Option<&str>) -> (Result<Asked, String>, Vec<u8>) {
        let (mut program, here) = tokio::io::duplex(1024);
        let mut here: Conn = Box::new(here);
        program
            .write_all(bytes)
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        program
            .shutdown()
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let asked = asked(&mut here, via).await;
        drop(here);
        let mut answered = Vec::new();
        let _ = program.read_to_end(&mut answered).await;
        (asked, answered)
    }

    fn connect(command: u8, address: &[u8]) -> Vec<u8> {
        let mut bytes = vec![5, 2, 2, 0, 5, command, 0];
        bytes.extend(address);
        bytes.extend(443u16.to_be_bytes());
        bytes
    }

    #[tokio::test]
    async fn a_request_is_read_and_one_refused_is_told_so() {
        let named = [&[3, 9][..], b"web1.mesh"].concat();
        let (asked, answered) = told(&connect(1, &named), None).await;
        assert_eq!(asked, route("web1.mesh", 443, None));
        assert_eq!(answered, [5, 0], "answered once it is connected");

        let v6 = [&[4][..], &Ipv6Addr::LOCALHOST.octets()].concat();
        let (asked, _) = told(&connect(1, &v6), Some("gw")).await;
        assert_eq!(asked, route("::1", 443, Some("gw")));

        let v4 = [1, 10, 0, 0, 5];
        for (bytes, code) in [
            (connect(1, &v4), Answer::NotAllowed),
            (connect(2, &named), Answer::NotSupported),
            (connect(3, &named), Answer::NotSupported),
            (connect(1, &[9]), Answer::BadAddress),
        ] {
            let (asked, answered) = told(&bytes, None).await;
            assert!(asked.is_err());
            assert_eq!(answered, [5, 0, 5, code as u8, 0, 1, 0, 0, 0, 0, 0, 0]);
        }
    }

    #[tokio::test]
    async fn what_is_not_socks5_is_closed() {
        for bytes in [&b"GET / HTTP/1.1\r\n\r\n"[..], &[4, 1, 0, 80], &[], &[5]] {
            let (asked, answered) = told(bytes, Some("gw")).await;
            assert!(asked.is_err() && answered.is_empty(), "{bytes:?}");
        }
        let (asked, answered) = told(&[5, 1, 2], Some("gw")).await;
        assert!(asked.is_err());
        assert_eq!(answered, [5, 0xff], "a password alone is none we take");
    }

    #[tokio::test(start_paused = true)]
    async fn a_program_that_says_nothing_is_let_go() {
        let (_program, here) = tokio::io::duplex(64);
        let mut here: Conn = Box::new(here);
        let asked = asked(&mut here, None).await;
        assert_eq!(asked, Err("asked for nothing in time".to_owned()));
    }
}
