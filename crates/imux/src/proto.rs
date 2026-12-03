//! What a client and a session's server say over the session's socket.
//!
//! Each message is a frame: a tag byte, its payload's length (four bytes,
//! big-endian) and the payload. The client sends its size and the
//! terminal's events; the server sends bytes to write to the terminal
//! (the screen, drawn), and why it let the client go.

use std::io::{self, Read, Write};

use ratatui::crossterm::event::Event;
use serde::{Deserialize, Serialize};

/// The largest payload either side takes: a frame past it is an error.
const MAX: u32 = 64 * 1024 * 1024;

/// What a client sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Request {
    /// Attach, with the terminal's size: the screen follows.
    Attach {
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
    },
    /// A key, the mouse, a paste or a resize.
    Event(Event),
    /// What the session is: answered with [`Reply::Info`], then closed.
    Info,
    /// End the session, every program in it.
    Kill,
}

/// What a session tells of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Info {
    /// Its name.
    pub(crate) name: String,
    /// How many panes are open in it.
    pub(crate) panes: usize,
    /// How many clients are attached.
    pub(crate) clients: usize,
    /// Its size, columns by rows, while a client is attached.
    pub(crate) size: Option<(u16, u16)>,
    /// When it started, Unix seconds.
    pub(crate) started: u64,
}

/// What the server sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reply {
    /// Bytes for the client's terminal.
    Output(Vec<u8>),
    /// The client is let go: why (detached, the session ended).
    Exit(String),
    /// The session, as asked.
    Info(Info),
}

const REQUEST: u8 = 1;
const OUTPUT: u8 = 2;
const EXIT: u8 = 3;
const INFO: u8 = 4;

/// Writes one frame.
fn write_frame(out: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|len| *len <= MAX)
        .ok_or_else(|| io::Error::other("a frame too large"))?;
    let mut head = [0; 5];
    head[0] = tag;
    head[1..].copy_from_slice(&len.to_be_bytes());
    out.write_all(&head)?;
    out.write_all(payload)?;
    out.flush()
}

/// Reads one frame: none at a clean end of the stream.
fn read_frame(input: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    match input.read_exact(&mut head) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
    if len > MAX {
        return Err(io::Error::other("a frame too large"));
    }
    let mut payload = vec![0; len as usize];
    input.read_exact(&mut payload)?;
    Ok(Some((head[0], payload)))
}

/// Sends `request`.
pub(crate) fn send_request(out: &mut impl Write, request: &Request) -> io::Result<()> {
    let payload = serde_json::to_vec(request).map_err(io::Error::other)?;
    write_frame(out, REQUEST, &payload)
}

/// Reads a request: none when the client has gone.
pub(crate) fn read_request(input: &mut impl Read) -> io::Result<Option<Request>> {
    match read_frame(input)? {
        None => Ok(None),
        Some((REQUEST, payload)) => serde_json::from_slice(&payload)
            .map(Some)
            .map_err(io::Error::other),
        Some((tag, _)) => Err(io::Error::other(format!("no request is tagged {tag}"))),
    }
}

/// Sends `reply`.
pub(crate) fn send_reply(out: &mut impl Write, reply: &Reply) -> io::Result<()> {
    match reply {
        Reply::Output(bytes) => write_frame(out, OUTPUT, bytes),
        Reply::Exit(why) => write_frame(out, EXIT, why.as_bytes()),
        Reply::Info(info) => {
            let payload = serde_json::to_vec(info).map_err(io::Error::other)?;
            write_frame(out, INFO, &payload)
        }
    }
}

/// Reads a reply: none when the server has gone.
pub(crate) fn read_reply(input: &mut impl Read) -> io::Result<Option<Reply>> {
    Ok(match read_frame(input)? {
        None => None,
        Some((OUTPUT, payload)) => Some(Reply::Output(payload)),
        Some((EXIT, payload)) => Some(Reply::Exit(String::from_utf8_lossy(&payload).into_owned())),
        Some((INFO, payload)) => Some(Reply::Info(
            serde_json::from_slice(&payload).map_err(io::Error::other)?,
        )),
        Some((tag, _)) => return Err(io::Error::other(format!("no reply is tagged {tag}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn requests_and_replies_survive_the_wire() {
        let requests = [
            Request::Attach { cols: 80, rows: 24 },
            Request::Event(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            ))),
            Request::Event(Event::Paste("a\nb".to_owned())),
            Request::Info,
        ];
        let mut wire = Vec::new();
        for request in &requests {
            assert!(send_request(&mut wire, request).is_ok());
        }
        let mut input = wire.as_slice();
        for request in &requests {
            assert_eq!(
                read_request(&mut input).ok().flatten().as_ref(),
                Some(request)
            );
        }
        assert!(matches!(read_request(&mut input), Ok(None)));

        let replies = [
            Reply::Output(b"\x1b[2J".to_vec()),
            Reply::Exit("detached".to_owned()),
            Reply::Info(Info {
                name: "work".to_owned(),
                panes: 2,
                clients: 1,
                size: Some((80, 24)),
                started: 1,
            }),
        ];
        let mut wire = Vec::new();
        for reply in &replies {
            assert!(send_reply(&mut wire, reply).is_ok());
        }
        let mut input = wire.as_slice();
        for reply in &replies {
            assert_eq!(read_reply(&mut input).ok().flatten().as_ref(), Some(reply));
        }
    }
}
