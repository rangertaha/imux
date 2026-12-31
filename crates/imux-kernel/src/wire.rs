//! How a service in a process of its own talks to the kernel: one JSON
//! object a line, each way (`{"subscribe":{"topics":["pane.*"]}}`).
//!
//! The messages are [`crate::ToKernel`] and [`crate::FromKernel`]; their
//! shape is the contract an external part's library is written to. A
//! binary encoding (protobuf, length-delimited) can be offered beside
//! this one, chosen in the hello, without changing the messages.

use std::io::{self, BufRead, Write};

use crate::{FromKernel, ToKernel};

/// `message` as its line. One longer than the other end reads
/// ([`crate::read::MOST_LINE`]) is an error here
/// ([`io::ErrorKind::FileTooLarge`]), nothing of it written: read there,
/// it would end the connection, and the service with it.
fn line_of<M: serde::Serialize>(message: &M) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    if line.len() > crate::read::MOST_LINE {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            format!(
                "{} bytes in one message, past the most ({})",
                line.len(),
                crate::read::MOST_LINE
            ),
        ));
    }
    Ok(line)
}

/// Writes `message` as a line into `out`, a buffered writer, without
/// flushing it: a burst of messages put, then flushed once, goes out in
/// one write, not one each.
///
/// # Errors
///
/// When it cannot be written; [`io::ErrorKind::FileTooLarge`] for one too
/// long, nothing of it written.
pub fn put<W: Write, M: serde::Serialize>(
    out: &mut io::BufWriter<W>,
    message: &M,
) -> io::Result<()> {
    out.write_all(&line_of(message)?)
}

/// Writes `message` as a line, at once.
///
/// # Errors
///
/// As [`put`]'s.
pub fn write<W: Write, M: serde::Serialize>(out: &mut W, message: &M) -> io::Result<()> {
    out.write_all(&line_of(message)?)?;
    out.flush()
}

/// Reads one message a service sent: none at the end of its stream.
pub fn read_to_kernel<R: BufRead>(input: &mut R) -> io::Result<Option<ToKernel>> {
    read(input)
}

/// Reads one message the kernel sent: none at the end of its stream.
pub fn read_from_kernel<R: BufRead>(input: &mut R) -> io::Result<Option<FromKernel>> {
    read(input)
}

fn read<R: BufRead, M: serde::de::DeserializeOwned>(input: &mut R) -> io::Result<Option<M>> {
    let mut line = Vec::new();
    loop {
        match crate::read::line(input, &mut line, crate::read::MOST_LINE)? {
            None => return Ok(None),
            Some(false) => {
                return Err(io::Error::other(format!(
                    "a message past {} bytes",
                    crate::read::MOST_LINE
                )));
            }
            // Blank lines are allowed between messages.
            Some(true) if line.trim_ascii().is_empty() => {}
            Some(true) => {
                return serde_json::from_slice(&line)
                    .map(Some)
                    .map_err(io::Error::other);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_too_long_to_be_read_is_not_written() {
        let of = |bytes: usize| ToKernel::Reply {
            id: 1,
            result: Ok("x".repeat(bytes).into()),
        };
        let around = serde_json::to_vec(&of(0)).map_or(0, |line| line.len() + 1);
        let most = crate::read::MOST_LINE - around;
        let mut out = Vec::new();
        let err = write(&mut out, &of(most + 1)).map_err(|err| err.kind());
        assert_eq!(err, Err(io::ErrorKind::FileTooLarge));
        assert_eq!(out, [] as [u8; 0]);
        assert!(write(&mut out, &of(most)).is_ok());
        assert!(matches!(
            read_to_kernel(&mut io::Cursor::new(out)),
            Ok(Some(ToKernel::Reply { .. }))
        ));
    }

    #[test]
    fn messages_go_a_line_each() {
        let mut out = Vec::new();
        let sent = ToKernel::Subscribe {
            topics: vec!["pane.*".to_owned()],
        };
        assert!(write(&mut out, &sent).is_ok());
        assert_eq!(
            String::from_utf8_lossy(&out),
            "{\"subscribe\":{\"topics\":[\"pane.*\"]}}\n"
        );
        out.extend_from_slice(b"\n");
        let call = br#"{"call":{"id":1,"method":"pane.read","params":{"pane":2}}}"#;
        out.extend_from_slice(call);
        out.push(b'\n');
        let mut input = io::Cursor::new(out);
        assert_eq!(read_to_kernel(&mut input).ok().flatten(), Some(sent));
        assert!(matches!(
            read_to_kernel(&mut input),
            Ok(Some(ToKernel::Call { id: 1, .. }))
        ));
        assert!(matches!(read_to_kernel(&mut input), Ok(None)));
    }
}
