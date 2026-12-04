//! How a service in a process of its own talks to the kernel: one JSON
//! object a line, each way (`{"subscribe":{"topics":["pane.*"]}}`).
//!
//! The messages are [`crate::ToKernel`] and [`crate::FromKernel`]; their
//! shape is the contract an external part's library is written to. A
//! binary encoding (protobuf, length-delimited) can be offered beside
//! this one, chosen in the hello, without changing the messages.

use std::io::{self, BufRead, Write};

use crate::{FromKernel, ToKernel};

/// Writes `message` as a line.
pub fn write<W: Write, M: serde::Serialize>(out: &mut W, message: &M) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    out.write_all(&line)?;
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
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        // Blank lines are allowed between messages.
        if !line.trim().is_empty() {
            return serde_json::from_str(&line)
                .map(Some)
                .map_err(io::Error::other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
