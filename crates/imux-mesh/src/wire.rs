//! What travels between nodes: a request and its answer, as Protobuf,
//! each framed by its length (four bytes, big-endian) and refused past
//! a size.

use std::io;

use futures::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite,
    AsyncWriteExt as _,
};
use libp2p::StreamProtocol;

/// The protocol a call is made over.
pub const PROTOCOL: StreamProtocol = StreamProtocol::new("/imux/mesh/call/0");

/// The protocol a pane's stream is opened over: a [`Request`] naming the
/// stream (`output`, `events`, `input`) and `{"pane"}`, a [`Response`],
/// then the stream's bytes as they are.
pub const STREAM: StreamProtocol = StreamProtocol::new("/imux/mesh/stream/0");

/// Each kind of pane stream's own protocol, so each can be limited and
/// versioned on its own: the header names the same kind.
pub const STREAM_OUTPUT: StreamProtocol = StreamProtocol::new("/imux/mesh/stream/output/1");
/// A pane's events (its program's exit), as JSON lines.
pub const STREAM_EVENTS: StreamProtocol = StreamProtocol::new("/imux/mesh/stream/events/1");
/// Typing into a pane: an operator's.
pub const STREAM_INPUT: StreamProtocol = StreamProtocol::new("/imux/mesh/stream/input/1");
/// Opening a gated pane's program.
pub const STREAM_GATE: StreamProtocol = StreamProtocol::new("/imux/mesh/stream/gate/1");

/// The protocol a command is run over (`imux mesh run`), in a pane of
/// its own there: a [`Request`] (`run`, `{"command", "cwd"?, "size"?,
/// "tty"?, "start"?}`), checked as the `pane.open` it makes; a
/// [`Response`] (`{"pane"}`) once the pane is open and its output read,
/// before its program starts; with `"start": "go"`, the peer's [`GO`]
/// then starts it (a peer that goes before saying it, or a run opened
/// again for want of an answer, starts nothing: no command runs twice);
/// without, it starts at once. Then [`frame`]s: its output ([`OUTPUT`];
/// an empty one now and then, to find a peer gone) and at last its exit
/// ([`EXIT`], `{"code"}`) from the node, what is typed ([`INPUT`]) from
/// the peer. The node does every step itself, its own session's calls,
/// so a run is one stream, not a call a step. A peer that goes (its side
/// closed or reset, a frame to it failing) closes the pane.
pub const RUN: StreamProtocol = StreamProtocol::new("/imux/mesh/run/1");

/// The protocol files are sent over (`imux cp`): a [`Request`] (`file`,
/// `{"op": "get"|"put", "path", "force"?}`), checked as `file.get` or
/// `file.put` and against the node's `[files]`; a [`Response`]; then the
/// frames of [`crate::files`], the side that receives driving.
pub const FILE: StreamProtocol = StreamProtocol::new("/imux/mesh/file/1");

/// The protocol a connection is forwarded over (`imux forward`): a
/// [`Request`] (`forward`, `{"host", "port"}`), checked as
/// `forward.connect` and against the node's `[forward]`; a [`Response`]
/// once the service took the connection (or why not); then its bytes
/// both ways, as they are.
pub const FORWARD: StreamProtocol = StreamProtocol::new("/imux/mesh/forward/1");

/// A run's frame of its program's output.
pub const OUTPUT: u8 = 1;
/// A run's last frame: `{"code"}`, its program's exit code (null: the
/// pane closed before its program ended).
pub const EXIT: u8 = 2;
/// A run's frame of what is typed into it (`--tty`).
pub const INPUT: u8 = 3;
/// A run's first frame from the peer, its answer read: start the
/// program (`"start": "go"`). A node that does not wait for it skips it.
pub const GO: u8 = 4;

/// A run's frame of the peer's terminal size, `[rows, cols]` (`--tty`),
/// as it changes: its pane sized to it while no client there draws it.
/// A node that does not know it skips it.
pub const SIZE: u8 = 5;

/// The largest frame a run takes.
pub const MOST_FRAME: usize = 1 << 20;

/// Sends a run's frame: its `tag`, the length of `bytes` (four bytes,
/// big-endian), `bytes`.
pub async fn send_frame<W: AsyncWrite + Unpin>(
    io: &mut W,
    tag: u8,
    bytes: &[u8],
) -> io::Result<()> {
    let length = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    let mut framed = Vec::with_capacity(5 + bytes.len());
    framed.push(tag);
    framed.extend_from_slice(&length.to_be_bytes());
    framed.extend_from_slice(bytes);
    io.write_all(&framed).await?;
    io.flush().await
}

/// The next frame of a run: its tag and bytes; none at the end; an error
/// for one past [`MOST_FRAME`].
pub async fn frame<R: AsyncRead + Unpin>(io: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0; 5];
    match io.read_exact(&mut head[..1]).await {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(err) => return Err(err),
    }
    io.read_exact(&mut head[1..]).await?;
    let length = usize::try_from(u32::from_be_bytes([head[1], head[2], head[3], head[4]]))
        .map_err(io::Error::other)?;
    if length > MOST_FRAME {
        return Err(io::Error::other(format!("a frame past {MOST_FRAME} bytes")));
    }
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes).await?;
    Ok(Some((head[0], bytes)))
}

/// The protocol a channel is opened over: a [`Request`] (`channel`,
/// `{"topics": […]}`), a [`Response`], then JSON lines both ways
/// (`{"topic", "data"}`): a QUIC stream of its own for each channel.
pub const CHANNEL: StreamProtocol = StreamProtocol::new("/imux/mesh/channel/1");

/// The longest line a channel takes from a peer.
pub const MOST_LINE: usize = 1 << 20;

/// The next line from a peer into `line` (cleared first), its `\n` kept:
/// none at the end; an error for one past [`MOST_LINE`], never all the
/// memory the peer likes. Every line read from a peer is read here.
pub async fn line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    line: &mut Vec<u8>,
) -> io::Result<Option<()>> {
    line.clear();
    let most = u64::try_from(MOST_LINE).unwrap_or(u64::MAX);
    if reader.take(most).read_until(b'\n', line).await? == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') && line.len() >= MOST_LINE {
        return Err(io::Error::other(format!("a line past {MOST_LINE} bytes")));
    }
    Ok(Some(()))
}

/// The protocol stream `kind` is opened over: none for no such kind.
#[must_use]
pub fn stream_protocol(kind: &str) -> Option<StreamProtocol> {
    Some(match kind {
        "output" => STREAM_OUTPUT,
        "events" => STREAM_EVENTS,
        "input" => STREAM_INPUT,
        "gate" => STREAM_GATE,
        _ => return None,
    })
}

/// The kind of pane stream protocol `protocol` is for: none for the
/// older protocol shared by all ([`STREAM`]) or any other.
#[must_use]
pub fn stream_kind(protocol: &StreamProtocol) -> Option<&'static str> {
    ["output", "events", "input", "gate"]
        .into_iter()
        .find(|kind| stream_protocol(kind).as_ref() == Some(protocol))
}

/// The largest request read: a method's parameters are small.
pub const MOST_REQUEST: usize = 1 << 20;
/// The largest answer read: a pane's screen and scrollback.
pub const MOST_RESPONSE: usize = 32 << 20;

/// A peer calling one of this node's methods.
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Request {
    /// Fresh for each request (16 random bytes): one seen before is a
    /// replay.
    #[prost(bytes = "vec", tag = "1")]
    pub id: Vec<u8>,
    /// When it was made, in milliseconds since the Unix epoch: one too
    /// old (or from the future) is refused.
    #[prost(uint64, tag = "2")]
    pub at_ms: u64,
    /// The method (`pane.list`).
    #[prost(string, tag = "3")]
    pub method: String,
    /// Its parameters, as JSON.
    #[prost(string, tag = "4")]
    pub params: String,
    /// The role to make it with, at most the peer's own here (`viewer`):
    /// empty for the peer's own.
    #[prost(string, tag = "5")]
    pub role: String,
}

/// The answer.
#[derive(Clone, PartialEq, Eq, prost::Message)]
pub struct Response {
    /// Whether the method answered.
    #[prost(bool, tag = "1")]
    pub ok: bool,
    /// Its answer as JSON when it did; why not, in words, when not.
    #[prost(string, tag = "2")]
    pub result: String,
}

/// Reads and writes [`Request`]s and [`Response`]s.
#[derive(Debug, Clone, Copy, Default)]
pub struct Codec;

/// Reads one message of at most `most` bytes.
pub async fn receive<T, M>(io: &mut T, most: usize) -> io::Result<M>
where
    T: AsyncRead + Unpin + Send,
    M: prost::Message + Default,
{
    let mut length = [0; 4];
    io.read_exact(&mut length).await?;
    let length = usize::try_from(u32::from_be_bytes(length)).unwrap_or(usize::MAX);
    if length > most {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{length} bytes: more than {most}"),
        ));
    }
    let mut bytes = vec![0; length];
    io.read_exact(&mut bytes).await?;
    M::decode(bytes.as_slice()).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

/// Writes one message, leaving the stream open.
pub async fn send<T, M>(io: &mut T, message: &M) -> io::Result<()>
where
    T: AsyncWrite + Unpin + Send,
    M: prost::Message,
{
    // The length and the message in one buffer, one write: a stream's
    // writes are not buffered, and two would be two packets.
    let length = u32::try_from(message.encoded_len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too long"))?;
    let mut bytes = Vec::with_capacity(4 + message.encoded_len());
    bytes.extend_from_slice(&length.to_be_bytes());
    message
        .encode(&mut bytes)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    io.write_all(&bytes).await?;
    io.flush().await
}

/// Writes one message and closes the stream's writing half.
async fn write<T, M>(io: &mut T, message: &M) -> io::Result<()>
where
    T: AsyncWrite + Unpin + Send,
    M: prost::Message,
{
    send(io, message).await?;
    io.close().await
}

impl libp2p::request_response::Codec for Codec {
    type Protocol = StreamProtocol;
    type Request = Request;
    type Response = Response;

    async fn read_request<T>(&mut self, _: &Self::Protocol, io: &mut T) -> io::Result<Request>
    where
        T: AsyncRead + Unpin + Send,
    {
        receive(io, MOST_REQUEST).await
    }

    async fn read_response<T>(&mut self, _: &Self::Protocol, io: &mut T) -> io::Result<Response>
    where
        T: AsyncRead + Unpin + Send,
    {
        receive(io, MOST_RESPONSE).await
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
        write(io, &request).await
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
        write(io, &response).await
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::unwrap_used, reason = "tests")]
    use super::*;

    #[test]
    fn messages_go_through_and_big_ones_are_refused() {
        futures::executor::block_on(async {
            let request = Request {
                id: vec![7; 16],
                at_ms: 1_700_000_000_000,
                method: "pane.list".into(),
                params: "{}".into(),
                role: "viewer".into(),
            };
            let mut bytes = futures::io::Cursor::new(Vec::new());
            write(&mut bytes, &request).await.unwrap();
            let mut back = futures::io::Cursor::new(bytes.into_inner());
            assert_eq!(
                receive::<_, Request>(&mut back, MOST_REQUEST)
                    .await
                    .unwrap(),
                request
            );

            // A length past the most is refused before anything is read.
            let mut huge = futures::io::Cursor::new(u32::MAX.to_be_bytes().to_vec());
            let err = receive::<_, Request>(&mut huge, MOST_REQUEST)
                .await
                .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        });
    }
}
