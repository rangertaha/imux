//! The desktop-wide FDC3 agent, i3tui's `i3tui-fdc3` daemon, when one
//! answers on its socket (`$I3TUI_FDC3_SOCKET`, else
//! `$XDG_RUNTIME_DIR/i3tui/fdc3.sock`). The session joins it as one app
//! instance, `imux`, and passes contexts both ways on the user channels:
//! what is broadcast in the session goes to the daemon's channel of that
//! id, and what the desktop broadcasts there comes in as a broadcast
//! with no pane behind it. Panes stay instances of the session's own
//! agent, which keeps what the daemon's wire has no word for (the
//! channels pane's edits, the handler chooser, `fdc3.raised`).
//!
//! Tried at the first FDC3 use, again at most every [`RETRY`] while none
//! answers. No daemon: the session's agent alone, as before.

use std::collections::HashSet;
use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use i3tui_fdc3::Context;
use i3tui_fdc3::protocol::{AddContextListenerRequest, Body, BroadcastRequest, Hello, Message};

/// The app id the session joins the daemon as.
pub(crate) const APP_ID: &str = "imux";

/// How long after a try that found no daemon the next may be.
pub(crate) const RETRY: Duration = Duration::from_secs(10);

/// The longest line read from the daemon: a context is at most 1 MiB.
const LONGEST: usize = 4 << 20;

/// How long a line written to the daemon may take.
const WRITE_WAIT: Duration = Duration::from_secs(1);

/// A broadcast the daemon sent: its channel and context.
pub(crate) type Heard = (String, Context);

/// The connection to the daemon, when there is one.
#[derive(Default)]
pub(crate) struct Daemon {
    stream: Option<UnixStream>,
    tried: Option<Instant>,
    /// The channels listened on.
    listening: HashSet<String>,
    next: u64,
}

impl Daemon {
    /// Whether it is connected.
    pub(crate) const fn connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Connected to the daemon at `path`, unless it is already or was
    /// tried less than [`RETRY`] ago: what it broadcasts goes to
    /// `heard`, on a thread of its own. Whether it is connected now.
    pub(crate) fn connect(
        &mut self,
        path: Option<&Path>,
        now: Instant,
        heard: impl Fn(Heard) + Send + 'static,
    ) -> bool {
        if self.stream.is_some() {
            return true;
        }
        if self.tried.is_some_and(|at| now.duration_since(at) < RETRY) {
            return false;
        }
        self.tried = Some(now);
        let Some(path) = path else { return false };
        let Ok(stream) = UnixStream::connect(path) else {
            return false;
        };
        let Ok(reading) = stream.try_clone() else {
            return false;
        };
        if stream.set_write_timeout(Some(WRITE_WAIT)).is_err() {
            return false;
        }
        let spawned = std::thread::Builder::new()
            .name("imux-fdc3-daemon".to_owned())
            .spawn(move || read(reading, &heard));
        if spawned.is_err() {
            return false;
        }
        self.stream = Some(stream);
        self.listening.clear();
        self.send(Body::Hello(Hello {
            app_id: APP_ID.to_owned(),
        }));
        self.connected()
    }

    /// Listens on each of `channels` not listened on yet.
    pub(crate) fn listen<'a>(&mut self, channels: impl IntoIterator<Item = &'a str>) {
        for channel in channels {
            if self.stream.is_none() || self.listening.contains(channel) {
                continue;
            }
            self.listening.insert(channel.to_owned());
            self.send(Body::AddContextListenerRequest(AddContextListenerRequest {
                channel_id: Some(channel.to_owned()),
                context_type: None,
            }));
        }
    }

    /// Broadcasts `context` on the daemon's `channel`.
    pub(crate) fn broadcast(&mut self, channel: &str, context: &Context) {
        self.send(Body::BroadcastRequest(BroadcastRequest {
            channel_id: channel.to_owned(),
            context: context.clone(),
        }));
    }

    /// Sends `body` as a request; its answer is not waited for. A
    /// connection that will not take it is dropped, tried again later.
    fn send(&mut self, body: Body) {
        let Some(stream) = self.stream.as_mut() else {
            return;
        };
        self.next += 1;
        let mut line = Message::request(body, format!("imux-{}", self.next)).to_line();
        line.push('\n');
        if stream.write_all(line.as_bytes()).is_err() {
            self.stream = None;
        }
    }
}

/// Reads the daemon's lines until it hangs up, each broadcast to it
/// handed to `heard`; the rest (answers, channel changes) let go.
fn read(stream: UnixStream, heard: &dyn Fn(Heard)) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        // One cut short is none the daemon sends: given up on.
        if !matches!(
            imux_kernel::read::line(&mut reader, &mut line, LONGEST),
            Ok(Some(true))
        ) {
            return;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        if let Ok(message) = Message::parse(text.trim_end())
            && let Body::BroadcastEvent(event) = message.body
            && let Some(channel) = event.channel_id
        {
            heard((channel, event.context));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Daemon, Heard};
    use i3tui_fdc3::Context;
    use i3tui_fdc3::protocol::{Body, BroadcastEvent, Message};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn it_joins_the_daemon_and_passes_contexts_both_ways() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("imux-fdc3-daemon-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("fdc3.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        let mut daemon = Daemon::default();
        let (tell, heard) = mpsc::channel::<Heard>();
        let now = Instant::now();
        assert!(daemon.connect(Some(&path), now, move |h| {
            let _ = tell.send(h);
        }));
        let (mut agent_side, _) = listener.accept()?;
        daemon.listen(["fdc3.channel.1", "fdc3.channel.1"]);
        let msft: Context = Context::instrument().ticker("MSFT").into();
        daemon.broadcast("fdc3.channel.1", &msft);
        let mut lines = BufReader::new(agent_side.try_clone()?).lines();
        let mut kinds = Vec::new();
        for _ in 0..3 {
            let line = lines.next().ok_or("hung up")??;
            kinds.push(Message::parse(&line).map_err(|e| e.why)?.body.kind());
        }
        assert_eq!(
            kinds,
            ["hello", "addContextListenerRequest", "broadcastRequest"],
            "a channel listened on once"
        );
        // The desktop's broadcast comes in.
        let event = Message::event(
            Body::BroadcastEvent(BroadcastEvent {
                channel_id: Some("fdc3.channel.1".to_owned()),
                context: msft.clone(),
                originating_app: None,
            }),
            "e1".to_owned(),
        );
        writeln!(agent_side, "{}", event.to_line())?;
        let (channel, context) = heard.recv_timeout(Duration::from_secs(5))?;
        assert_eq!((channel.as_str(), context), ("fdc3.channel.1", msft));
        // None answering: not connected, and not tried again at once.
        let mut none = Daemon::default();
        let gone = dir.join("none.sock");
        assert!(!none.connect(Some(&gone), now, |_| {}));
        assert!(
            !none.connect(Some(&path), now, |_| {}),
            "tried again too soon"
        );
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
