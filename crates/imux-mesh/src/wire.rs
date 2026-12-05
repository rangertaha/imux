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
