//! A client: the person's terminal, attached to a session's server. It
//! sends the terminal's events and writes what the server draws, until it
//! is detached, the session ends, or the terminal goes.

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ratatui::crossterm::cursor::{SetCursorStyle, Show};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyEventKind, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::style::ResetColor;
use ratatui::crossterm::terminal::{
    self, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};

use crate::proto::{self, Control, Info, Reply, Request};

/// How often the input thread looks whether the client is ending.
const POLL: Duration = Duration::from_millis(50);

/// The terminal in raw mode on the alternate screen, the mouse and pastes
/// reported; put back when dropped, a panic's unwinding included. A
/// terminal that tells keys apart (kitty's keyboard protocol: kitty,
/// foot, `WezTerm`, Ghostty, Alacritty, `iTerm2`) is asked to: Shift+Space
/// is then not Space, so `$mod+Shift+space` is not `$mod+space`.
struct Raw {
    /// Whether the terminal was asked to tell keys apart: asked to stop
    /// as it is put back.
    told_apart: bool,
}

impl Raw {
    fn on() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut guard = Self { told_apart: false };
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            EnableFocusChange,
            SetCursorStyle::DefaultUserShape
        )?;
        if terminal::supports_keyboard_enhancement().unwrap_or(false) {
            execute!(
                io::stdout(),
                // The shifted key too, as the person's own layout makes it
                // (`@` for Shift+2 in the US, `"` in the UK): read as that
                // character, never guessed from a US keyboard's.
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                )
            )?;
            guard.told_apart = true;
        }
        Ok(guard)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        if self.told_apart {
            let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }
        let _ = execute!(
            io::stdout(),
            ResetColor,
            DisableFocusChange,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            SetCursorStyle::DefaultUserShape,
            Show
        );
        let _ = disable_raw_mode();
        // What was just written may be dropped with the rest by what ends a
        // stuck client ([`end_when_stuck`]), which then writes it itself.
        #[cfg(unix)]
        if ENDING.load(Ordering::Acquire) {
            std::thread::sleep(STUCK);
        }
    }
}

/// What every command says of a session `name` that is not running.
pub(crate) fn no_session(name: &str) -> String {
    format!("no session {name}: `imux ls` lists them")
}

/// Why the session at `socket` cannot be reached, worded as `attach`
/// and `kill` word it.
fn absent(socket: &Path, err: &io::Error) -> String {
    let name = socket
        .file_stem()
        .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    if err.kind() == io::ErrorKind::NotFound || err.kind() == io::ErrorKind::ConnectionRefused {
        no_session(&name)
    } else {
        format!("session {name}: {err}")
    }
}

/// Connects to the session at `socket`.
pub(crate) fn connect(socket: &Path) -> io::Result<crate::transport::Stream> {
    crate::transport::connect(socket)
}

/// How long a connection the server turned away before it did anything
/// ([`Reply::Refused`]: its connections waiting all taken, no thread for
/// one) is tried again for.
const AGAIN_FOR: Duration = Duration::from_secs(5);

/// The pause before try `tried` (from 1) again: doubled each time from
/// 20ms to at most 640ms, a part of it left to chance so that clients
/// refused together do not come back together.
fn backoff(tried: u32) -> Duration {
    use std::hash::{BuildHasher, Hasher};
    let most = 20u64 << tried.saturating_sub(1).min(5);
    let mut chance = std::collections::hash_map::RandomState::new().build_hasher();
    chance.write_u32(tried);
    Duration::from_millis(most / 2 + chance.finish() % (most / 2 + 1))
}

/// Sends `request` on a connection `connect` makes and reads the first
/// reply: the connection, and that reply as read. A send that failed
/// (the server closed the connection first) still has its reply read,
/// so a refusal waiting there is told, never a broken pipe. Turned away
/// before anything ran ([`Reply::Refused`]), it is tried again on a new
/// connection, the pauses growing, for [`AGAIN_FOR`] at most, then told
/// as an error answer ([`Reply::Control`]). Any other answer, an error
/// whatever it says (a service's own "try again"), is the request's: it
/// ran, and is never asked again.
fn ask_with(
    mut connect: impl FnMut() -> io::Result<crate::transport::Stream>,
    request: &Request,
    wait: Option<Duration>,
) -> io::Result<(crate::transport::Stream, io::Result<Option<Reply>>)> {
    let began = std::time::Instant::now();
    let mut tried = 0;
    loop {
        let mut stream = connect()?;
        // macOS refuses the option on a connection its server has closed
        // (EINVAL), whose reads never wait: what it said is still read.
        match stream.set_read_timeout(wait) {
            Err(error) if error.kind() != io::ErrorKind::InvalidInput => return Err(error),
            _ => {}
        }
        // Refused as it was taken: read, never sent into a closed
        // connection (macOS then loses the reason).
        let sent = if crate::transport::said_first(&stream) {
            Ok(())
        } else {
            proto::send_request(&mut stream, request)
        };
        let reply = proto::read_reply(&mut stream);
        match reply {
            Ok(Some(Reply::Refused(_))) if began.elapsed() < AGAIN_FOR => {
                tried += 1;
                std::thread::sleep(backoff(tried));
            }
            // Turned away for good: why, as any refusal is told.
            Ok(Some(Reply::Refused(why))) => {
                return Ok((stream, Ok(Some(Reply::Control(Err(why))))));
            }
            // A reply read: told, whatever the send said.
            Ok(Some(_)) => return Ok((stream, reply)),
            _ => return sent.map(|()| (stream, reply)),
        }
    }
}

/// [`ask_with`] the session at `socket`.
fn ask(
    socket: &Path,
    request: &Request,
    wait: Option<Duration>,
) -> io::Result<(crate::transport::Stream, io::Result<Option<Reply>>)> {
    ask_with(|| connect(socket), request, wait)
}

/// Asks the session at `socket` what it is.
pub(crate) fn info(socket: &Path) -> io::Result<Info> {
    // A session that hangs is not waited on for ever.
    let (_, reply) = ask(socket, &Request::Info, Some(Duration::from_secs(2)))?;
    match reply? {
        Some(Reply::Info(info)) => Ok(info),
        // Refused (too many connections waiting): why.
        Some(Reply::Control(Err(why))) => Err(io::Error::other(why)),
        _ => Err(io::Error::other("the session did not answer")),
    }
}

/// This program's extension token, if an extension started it (or its
/// parent): what its requests are held to.
fn extension_token() -> Option<String> {
    std::env::var("IMUX_EXTENSION_TOKEN")
        .ok()
        .filter(|token| !token.is_empty())
}

/// `request`, from an extension's program, held to its role
/// ([`Request::As`]); as it is from anyone else.
fn held(request: Request) -> Request {
    match extension_token() {
        Some(token) => Request::As {
            token,
            request: Box::new(request),
        },
        None => request,
    }
}

/// The session this program runs in: where its id (`IMUX_SESSION_ID`)
/// says its socket is now ([`crate::paths::socket_of_id`]), which a
/// rename keeps and a new session that took its old name never has; else
/// as its environment says: its
/// socket and its name (`IMUX`, `IMUX_SESSION`), as they were when the
/// program started. Renamed since, its socket is no longer there: found
/// again among the sessions beside it by its id (`IMUX_SESSION_ID`),
/// which a rename never changes. None outside a session.
pub(crate) fn here() -> Option<(std::path::PathBuf, String)> {
    let socket = std::path::PathBuf::from(std::env::var_os("IMUX")?);
    let id = std::env::var("IMUX_SESSION_ID")
        .ok()
        .filter(|id| !id.is_empty());
    if let Some(now) = id.as_deref().and_then(crate::paths::socket_of_id)
        && now.exists()
        && let Some(name) = now
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".sock"))
    {
        return Some((now.clone(), name.to_owned()));
    }
    let name = std::env::var("IMUX_SESSION").unwrap_or_default();
    if socket.exists() {
        return Some((socket, name));
    }
    let id = id?;
    let dir = socket.parent()?;
    crate::paths::sessions(dir).into_iter().find_map(|session| {
        let socket = crate::paths::socket(dir, &session);
        let metrics = control_waiting(
            &socket,
            Control::Call {
                method: "session.metrics".to_owned(),
                params: serde_json::json!({}),
            },
            Duration::from_secs(2),
        )
        .ok()?;
        (metrics["session_id"].as_str() == Some(id.as_str())).then_some((socket, session))
    })
}

/// Asks the session at `socket` to do `control`: its answer, or why not.
/// Waited for as long as it may take ([`wait_for`]).
pub(crate) fn control(socket: &Path, control: Control) -> Result<serde_json::Value, String> {
    let wait = wait_for(&control);
    control_waiting(socket, control, wait)
}

/// How long the answer to `control` is waited for: a call (`imux call`)
/// or a command line (`imux run`, an extension's command in it), which the session may route to a service, as long as the session
/// waits on that service and a little more, so its own answer (or its
/// `no answer`) arrives; anything else, ten seconds.
pub(crate) fn wait_for(control: &Control) -> Duration {
    if matches!(control, Control::Call { .. } | Control::Command(_)) {
        imux_kernel::CALL_WAIT + Duration::from_secs(5)
    } else {
        Duration::from_secs(10)
    }
}

/// [`control`], its answer waited for `wait` (a call through the session
/// to a service, which may take longer: a mesh peer, a node restarted).
pub(crate) fn control_waiting(
    socket: &Path,
    control: Control,
    wait: Duration,
) -> Result<serde_json::Value, String> {
    // From an extension's program: held to its role, as its own link is.
    let request = match extension_token() {
        Some(token) => Request::ControlAs { control, token },
        None => Request::Control(control),
    };
    let (_, reply) = ask(socket, &request, Some(wait)).map_err(|err| absent(socket, &err))?;
    match reply {
        Ok(Some(Reply::Control(answer))) => answer,
        Ok(_) => Err(NO_ANSWER.to_owned()),
        Err(err) => Err(format!("{NO_ANSWER}: {err}")),
    }
}

/// What is said of a session that closed the connection unanswered: one of
/// an older imux does, to a request it does not know.
pub(crate) const NO_ANSWER: &str = "the session gave no answer";

/// How long a session renamed meanwhile is looked for again.
pub(crate) const MOVED: Duration = Duration::from_secs(2);

/// Connects this program's stdin and stdout to stream `name` of pane
/// `pane` in the session at `socket`, until either side ends: what the
/// stream sends is written out, what is read in is sent (not to the
/// streams that are only read). The session's id, `id`, given, it is found
/// by that, and again when a rename moved its socket meanwhile.
pub(crate) fn stream(
    socket: &Path,
    id: Option<&str>,
    pane: Option<u32>,
    name: &str,
    send: bool,
    say_open: bool,
) -> Result<(), String> {
    if send && crate::streams::read_only(name) {
        return Err(format!("{name} is only read: nothing can be sent to it"));
    }
    let request = held(Request::Stream {
        pane,
        name: name.to_owned(),
        terminal: None,
        send,
    });
    let since = Instant::now();
    let (mut stream, reply) = loop {
        let now = id.and_then(crate::paths::socket_of_id);
        let at = now.as_deref().unwrap_or(socket);
        match ask(at, &request, None) {
            Err(_) if now.is_some() && !at.exists() && since.elapsed() < MOVED => {
                std::thread::sleep(Duration::from_millis(20));
            }
            reached => break reached.map_err(|err| absent(at, &err))?,
        }
    };
    let hello = match reply {
        Ok(Some(Reply::Control(Ok(hello)))) => hello,
        Ok(Some(Reply::Control(Err(why)))) => return Err(why),
        _ => return Err("the session gave no answer".to_owned()),
    };
    if say_open {
        let _ = writeln!(io::stderr(), "{}", imux_kernel::stream::OPEN);
    }
    // Written only by the pane: nothing of this program's is sent.
    let read_only = crate::streams::read_only(name);
    if send || name == crate::streams::INPUT {
        copy_in(&mut stream);
        // Its last words are waited for (a session started by an older imux
        // has none): what a pane did not take is never said to be sent.
        if hello["says_taken"] == true {
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let mut said = [0; crate::server::TAKEN.len()];
            if io::Read::read_exact(&mut stream, &mut said).is_err() {
                return Err(imux_kernel::stream::UNTAKEN.to_owned());
            }
        }
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return Ok(());
    }
    if !read_only {
        let mut sending = stream.try_clone().map_err(|err| err.to_string())?;
        std::thread::spawn(move || {
            copy_in(&mut sending);
            // Its writing ends; what it reads goes on.
            let _ = sending.shutdown(std::net::Shutdown::Write);
        });
    }
    pass_through(&mut stream)
}

/// Connects to stream `name` of terminal `terminal` (its number among
/// the session's terminals) in the session at `socket`: the connection,
/// past the session's answer.
pub(crate) fn terminal_stream(
    socket: &Path,
    terminal: u64,
    name: &str,
    send: bool,
) -> Result<crate::transport::Stream, String> {
    let (stream, reply) = ask(
        socket,
        &held(Request::Stream {
            pane: None,
            name: name.to_owned(),
            terminal: Some(terminal),
            send,
        }),
        None,
    )
    .map_err(|err| absent(socket, &err))?;
    match reply {
        Ok(Some(Reply::Control(Ok(_)))) => Ok(stream),
        Ok(Some(Reply::Control(Err(why)))) => Err(why),
        _ => Err("the session gave no answer".to_owned()),
    }
}

/// Joins the kernel of the session at `socket` as service `name`, this
/// program's stdin and stdout its messages (a JSON object a line), until
/// either side ends.
pub(crate) fn service(socket: &Path, name: &str) -> Result<(), String> {
    let mut stream = connect(socket).map_err(|err| absent(socket, &err))?;
    proto::send_request(
        &mut stream,
        &Request::Service {
            name: name.to_owned(),
            token: std::env::var("IMUX_EXTENSION_TOKEN").ok(),
        },
    )
    .map_err(|err| err.to_string())?;
    let mut sending = stream.try_clone().map_err(|err| err.to_string())?;
    std::thread::spawn(move || {
        copy_in(&mut sending);
        let _ = sending.shutdown(std::net::Shutdown::Write);
    });
    // Each message out as it comes: a pipe is not left holding it.
    pass_through(&mut stream)
}

/// Joins the kernel of the session at `socket` as a short-lived service
/// named `name`: the connection, once the kernel has welcomed it, and a
/// reader of what it says.
fn join(
    socket: &Path,
    name: &str,
) -> Result<
    (
        crate::transport::Stream,
        io::BufReader<crate::transport::Stream>,
    ),
    String,
> {
    let mut stream = connect(socket).map_err(|err| absent(socket, &err))?;
    proto::send_request(
        &mut stream,
        &Request::Service {
            name: name.to_owned(),
            token: std::env::var("IMUX_EXTENSION_TOKEN").ok(),
        },
    )
    .map_err(|err| err.to_string())?;
    let mut reader = io::BufReader::new(stream.try_clone().map_err(|err| err.to_string())?);
    match imux_kernel::wire::read_from_kernel(&mut reader) {
        Ok(Some(imux_kernel::FromKernel::Welcome { .. })) => Ok((stream, reader)),
        Ok(Some(imux_kernel::FromKernel::Refused { message, .. })) => Err(message),
        _ => Err("the session's kernel did not take this program".to_owned()),
    }
}

/// Refuses a topic of the session's own (`notice.`, `chat.`, …) from
/// `imux pub` and `imux channel`: a program in a pane joins as the
/// owner, so these keep it from passing off a message as the session's.
pub(crate) fn not_the_sessions(topic: &str) -> Result<(), String> {
    if imux_kernel::HOST_TOPICS
        .iter()
        .any(|prefix| topic.starts_with(prefix))
    {
        return Err(format!("{topic} is a topic of the session's own"));
    }
    Ok(())
}

/// Why a message is not published, past what the session reads.
pub(crate) const TOO_LONG: &str = "past 16 MiB";

/// Publishes each of `messages` under `topic` to the session at
/// `socket`, as each comes (a pipe's lines as they are written), for
/// whatever subscribes to it (`imux subscribe`, a service, an
/// extension). Refused, or a message that does not read: why.
pub(crate) fn publish(
    socket: &Path,
    topic: &str,
    messages: impl Iterator<Item = Result<serde_json::Value, String>>,
) -> Result<(), String> {
    let (stream, mut reader) = join(socket, "imux-publish")?;
    let mut unsent = 0;
    let mut writer = io::BufWriter::new(stream);
    for data in messages {
        // One too long: the rest go on, and it is an error in the end.
        if data.as_ref().is_err_and(|why| why == TOO_LONG) {
            unsent += 1;
            continue;
        }
        let message = imux_kernel::ToKernel::Publish {
            topic: topic.to_owned(),
            data: data?,
        };
        match imux_kernel::wire::write(&mut writer, &message) {
            Err(err) if err.kind() == io::ErrorKind::FileTooLarge => unsent += 1,
            wrote => wrote.map_err(|err| err.to_string())?,
        }
        writer.flush().map_err(|err| err.to_string())?;
    }
    let _ = writer.get_ref().shutdown(std::net::Shutdown::Write);
    // What the kernel said back, to its end: a refusal is an error.
    while let Some(said) = heard(&mut reader)? {
        if let imux_kernel::FromKernel::Refused { message, .. } = said {
            return Err(message);
        }
    }
    if unsent > 0 {
        return Err(format!("{unsent} not published: {TOO_LONG}"));
    }
    Ok(())
}

/// The next the session says: none once it ended, however it did.
fn heard(reader: &mut impl io::BufRead) -> Result<Option<imux_kernel::FromKernel>, String> {
    match imux_kernel::wire::read_from_kernel(reader) {
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::UnexpectedEof
            ) =>
        {
            Ok(None)
        }
        said => said.map_err(|err| format!("what the session says: {err}")),
    }
}

/// How `imux subscribe` prints what it receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Printed {
    /// Each message's data alone: text as it is, any other JSON compact.
    Data,
    /// The topic, a space, the data.
    Topic,
    /// `{"topic": …, "data": …}`, a line each.
    Json,
}

/// One message received, as `printed` prints it.
pub(crate) fn printed(printed: Printed, topic: &str, data: &serde_json::Value) -> String {
    let data_text = || match data {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    match printed {
        Printed::Data => data_text(),
        Printed::Topic => format!("{topic} {}", data_text()),
        Printed::Json => serde_json::json!({ "topic": topic, "data": data }).to_string(),
    }
}

/// The call `subscribe` makes after subscribing: its answer says the
/// subscription is in place, as the kernel takes a service's messages in
/// order.
const SUBSCRIBED: u64 = 1;

/// Subscribes to `topics` (`chat`, `build.*`, `*`) in the session at
/// `socket`, printing each message as it comes, until the session ends
/// or `count` have come. With `ready`, says `ready` on stderr once the
/// subscription is in place: what is published after that is heard.
pub(crate) fn subscribe(
    socket: &Path,
    topics: &[String],
    how: Printed,
    count: Option<usize>,
    ready: bool,
) -> Result<(), String> {
    let (mut writer, mut reader) = join(socket, "imux-subscribe")?;
    let session = crate::transport::peer_pid(&writer);
    for message in [
        imux_kernel::ToKernel::Subscribe {
            topics: topics.to_vec(),
        },
        imux_kernel::ToKernel::Call {
            id: SUBSCRIBED,
            method: "kernel.services".to_owned(),
            params: serde_json::json!({}),
            role: None,
        },
    ] {
        imux_kernel::wire::write(&mut writer, &message).map_err(|err| err.to_string())?;
    }
    let mut ready = ready;
    let mut out = io::stdout().lock();
    let mut seen = 0;
    // Whoever reads this one's output is gone.
    let mut gone = false;
    while let Some(said) = heard(&mut reader)? {
        match said {
            imux_kernel::FromKernel::Event { .. } if count == Some(0) => {}
            imux_kernel::FromKernel::Event { topic, data } => {
                if let Err(err) =
                    writeln!(out, "{}", printed(how, &topic, &data)).and_then(|()| out.flush())
                {
                    unwritten(&err)?;
                    gone = true;
                    break;
                }
                seen += 1;
                if count.is_some_and(|count| seen >= count) {
                    break;
                }
            }
            imux_kernel::FromKernel::Reply { id: SUBSCRIBED, .. } => {
                if ready {
                    imux_kernel::complain!("ready");
                    ready = false;
                }
                if count == Some(0) {
                    return Ok(());
                }
            }
            imux_kernel::FromKernel::Refused { message, .. } => return Err(message),
            _ => {}
        }
    }
    match count {
        Some(count) if seen < count => Err(format!(
            "the session stopped sending after {seen} of {count} messages"
        )),
        Some(_) => Ok(()),
        None if gone => Ok(()),
        None => still_there(socket, session),
    }
}

/// Why messages stopped coming from the session at `socket`, of process
/// `session`: it ended (another may have its name now), or it let go of
/// a reader too far behind, never taken for its end.
fn still_there(socket: &Path, session: Option<u32>) -> Result<(), String> {
    match join(socket, "imux-subscribe") {
        Ok((stream, _)) if crate::transport::peer_pid(&stream) == session => Err(
            "the session let go of this reader, too far behind: what it sent since is lost"
                .to_owned(),
        ),
        _ => Ok(()),
    }
}

/// `imux channel`: the messages under `topics` in the session at
/// `socket` printed as JSON lines, and each JSON line stdin reads
/// (`{"topic", "data"}`, its topic under one of `topics`) published, until
/// either side ends. Its own messages are not sent back to it: a channel
/// bridged both ways (two sessions over the mesh) does not echo.
pub(crate) fn channel(socket: &Path, topics: &[String]) -> Result<(), String> {
    topics
        .iter()
        .try_for_each(|topic| imux_kernel::pattern_allowed(topic))?;
    let (stream, mut reader) = join(socket, "imux-channel")?;
    let session = crate::transport::peer_pid(&stream);
    let mut writer = io::BufWriter::new(stream.try_clone().map_err(|err| err.to_string())?);
    imux_kernel::wire::write(
        &mut writer,
        &imux_kernel::ToKernel::Subscribe {
            topics: topics.to_vec(),
        },
    )
    .map_err(|err| err.to_string())?;
    writer.flush().map_err(|err| err.to_string())?;
    let topics_in = topics.to_vec();
    let done = Arc::new(AtomicBool::new(false));
    let ended = Arc::clone(&done);
    std::thread::spawn(move || {
        let input = io::BufReader::new(io::stdin().lock());
        for line in io::BufRead::split(input, b'\n').map_while(Result::ok) {
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(&line) else {
                let line = String::from_utf8_lossy(&line);
                imux_kernel::complain!("imux channel: not JSON: {line}");
                continue;
            };
            let topic = message["topic"].as_str().unwrap_or_default();
            // A line refused is said and skipped: never the channel's end.
            if let Err(why) = channel_may_publish(&topics_in, topic) {
                imux_kernel::complain!("imux channel: {why}");
                continue;
            }
            let publish = imux_kernel::ToKernel::Publish {
                topic: topic.to_owned(),
                data: message["data"].clone(),
            };
            match imux_kernel::wire::write(&mut writer, &publish).and_then(|()| writer.flush()) {
                Err(err) if err.kind() == io::ErrorKind::FileTooLarge => {
                    imux_kernel::complain!("imux channel: {topic}: {err}");
                }
                Err(_) => break,
                Ok(()) => {}
            }
        }
        // Stdin ended: so does the channel.
        ended.store(true, std::sync::atomic::Ordering::Release);
        let _ = writer.get_ref().shutdown(std::net::Shutdown::Both);
    });
    let mut out = io::stdout().lock();
    while let Ok(Some(said)) = imux_kernel::wire::read_from_kernel(&mut reader) {
        match said {
            imux_kernel::FromKernel::Event { topic, data } => {
                if let Err(err) = writeln!(out, "{}", printed(Printed::Json, &topic, &data))
                    .and_then(|()| out.flush())
                {
                    return unwritten(&err);
                }
            }
            // A publish refused (a role that may not, say) is one line
            // dropped and said: only a refusal of the channel ends it.
            imux_kernel::FromKernel::Refused {
                message,
                topic: Some(_),
            } => imux_kernel::complain!("imux channel: {message}"),
            imux_kernel::FromKernel::Refused { message, .. } => return Err(message),
            _ => {}
        }
    }
    if done.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    still_there(socket, session)
}

/// Whether a channel of `topics` may publish to `topic`: every rule the
/// session would refuse it by, asked first, so a refusal is one line
/// skipped and never the channel (or a mesh bridge over it) ended.
fn channel_may_publish(topics: &[String], topic: &str) -> Result<(), String> {
    imux_kernel::topic_allowed(topic)?;
    if !topics
        .iter()
        .any(|pattern| imux_kernel::matches(pattern, topic))
    {
        return Err(format!("{topic:?} is not one of this channel's topics"));
    }
    not_the_sessions(topic)
}

/// Sends what stdin reads to `stream` as it arrives, until either ends.
fn copy_in(stream: &mut impl Write) {
    let mut input = io::stdin().lock();
    let _ = imux_kernel::read::each_chunk(&mut input, 16 * 1024, |chunk| {
        stream
            .write_all(chunk)
            .and_then(|()| stream.flush())
            .is_ok()
    });
}

/// Writes what `stream` sends to stdout as it arrives, until it ends.
fn pass_through(stream: &mut impl io::Read) -> Result<(), String> {
    let mut out = io::stdout().lock();
    let mut wrote = Ok(());
    let _ = imux_kernel::read::each_chunk(stream, 16 * 1024, |chunk| {
        wrote = out.write_all(chunk).and_then(|()| out.flush());
        wrote.is_ok()
    });
    wrote.or_else(|err| unwritten(&err))
}

/// What a line of output not written means: its reader gone is the end of
/// it, as a shell's tools take it; a full disk is an error.
fn unwritten(err: &io::Error) -> Result<(), String> {
    if err.kind() == io::ErrorKind::BrokenPipe {
        return Ok(());
    }
    Err(format!("the output could not be written: {err}"))
}

/// Asks the session at `socket` to end: its layout forgotten, or kept
/// for `imux new` to bring back (`keep`).
pub(crate) fn kill(socket: &Path, layout: crate::server::KillLayout) -> io::Result<()> {
    let request = match layout {
        crate::server::KillLayout::Keep => Request::KillKeeping,
        crate::server::KillLayout::Forget => Request::Kill,
    };
    // A kill taken is answered by nothing (the connection closed); one
    // refused (an extension below admin) says why.
    let (_, reply) = ask(socket, &held(request), Some(Duration::from_secs(10)))?;
    match reply {
        Ok(Some(Reply::Control(Err(why)))) => Err(io::Error::other(why)),
        _ => Ok(()),
    }
}

/// Why a client was let go.
pub(crate) enum Left {
    /// Detached, the session ended: what happened.
    Because(String),
    /// What the session said as it let go: what happened, and its name as
    /// it was then.
    Told(String),
    /// To attach to this session instead.
    Switch(String),
}

/// Set when a signal asks the client to end (`kill`, a hang-up, a
/// supervisor stopping it): it ends as it does when let go, its terminal
/// put back, never killed with it raw. Registered once, for every attach.
fn stopped() -> &'static Arc<AtomicBool> {
    static STOPPED: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    STOPPED.get_or_init(|| {
        let flag = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        for signal in [
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
            signal_hook::consts::SIGQUIT,
        ] {
            let _ = signal_hook::flag::register(signal, Arc::clone(&flag));
        }
        #[cfg(unix)]
        end_when_stuck();
        flag
    })
}

/// How long a client asked to end has to put its terminal back.
#[cfg(unix)]
const STUCK: Duration = Duration::from_secs(2);

/// Set as a stuck client's end begins.
#[cfg(unix)]
static ENDING: AtomicBool = AtomicBool::new(false);

/// Ends a client asked to that is still here [`STUCK`] later: held by a
/// terminal that takes no more output (one stopped with Ctrl+S, a link
/// that hangs), it would stay for ever.
#[cfg(unix)]
fn end_when_stuck() {
    use signal_hook::consts::{SIGHUP, SIGQUIT, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGHUP, SIGQUIT]) else {
        return;
    };
    let _ = imux_kernel::process::thread(move || {
        if signals.forever().next().is_some() {
            std::thread::sleep(STUCK);
            ENDING.store(true, Ordering::Release);
            put_back_unread();
            let _ = terminal::disable_raw_mode();
            std::process::exit(1);
        }
    });
}

/// Tells a terminal that takes no output what [`Raw`] tells it as it goes:
/// what waits to be read is dropped to make room, and nothing here blocks.
/// Begun with a cancel, as what was dropped may have been cut in the
/// middle of a sequence.
#[cfg(unix)]
fn put_back_unread() {
    use rustix::fs::{Mode, OFlags};
    let mut reset = vec![0x18];
    let _ = execute!(
        reset,
        PopKeyboardEnhancementFlags,
        ResetColor,
        DisableFocusChange,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        SetCursorStyle::DefaultUserShape,
        Show
    );
    let flags = OFlags::WRONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    // Its own output, opened anew so that only this does not block, where
    // the system gives it; `/dev/tty` is none to a program with no
    // controlling terminal.
    let own = rustix::termios::isatty(io::stdout())
        .then(|| rustix::fs::open("/proc/self/fd/1", flags, Mode::empty()).ok())
        .flatten();
    let Some(tty) = own.or_else(|| rustix::fs::open("/dev/tty", flags, Mode::empty()).ok()) else {
        return;
    };
    // The write that is stuck holds the terminal, and is not woken by the
    // room made: a signal, heard already, has it look again.
    for _ in 0..50 {
        let _ = rustix::termios::tcflush(&tty, rustix::termios::QueueSelector::OFlush);
        let _ =
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::TERM);
        if rustix::io::write(&tty, &reset).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Refuses a session to be started and shown here when this is no
/// terminal: started, it would run on with no one told of it.
pub(crate) fn on_a_terminal() -> Result<(), String> {
    use std::io::IsTerminal as _;
    // Its own terminal, whatever its input and output are.
    let its = if cfg!(windows) { "CONIN$" } else { "/dev/tty" };
    let mut asked = std::fs::File::options();
    let own = asked.read(true).write(true).open(its).is_ok();
    if own || io::stdin().is_terminal() {
        return Ok(());
    }
    Err("not on a terminal, no session started: `imux new -d` starts one without".to_owned())
}

/// Attaches this terminal to the session at `socket` until it lets the
/// client go: why it did.
pub(crate) fn attach(socket: &Path, read_only: bool, view: Option<&str>) -> io::Result<Left> {
    let mut stream = connect(socket)?;
    let (cols, rows) = terminal::size()?;
    let stop = stopped();
    let raw = Raw::on()?;
    proto::send_request(
        &mut stream,
        &held(Request::Attach {
            cols,
            rows,
            read_only,
            caps: crate::caps::Caps::detect(),
            view: view.map(str::to_owned),
        }),
    )?;

    let done = Arc::new(AtomicBool::new(false));
    let input = {
        let stream = stream.try_clone()?;
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            // Made first: however the thread ends, the attach ends with it.
            let mut end = InputEnd(stream);
            let stream = &mut end.0;
            while !done.load(Ordering::Relaxed) {
                if stop.load(Ordering::Relaxed) {
                    // Asked to end: the connection closed both ways, so
                    // the replies' read ends too, and all goes as a
                    // detach goes.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return;
                }
                match event::poll(POLL) {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(_) => break,
                }
                let Ok(read) = event::read() else {
                    break;
                };
                if let Event::Key(key) = &read
                    && key.kind == KeyEventKind::Release
                {
                    continue;
                }
                let request = match read {
                    Event::Paste(text) => proto::paste_request(&text),
                    read => Request::Event(read),
                };
                if proto::send_request(stream, &request).is_err() {
                    break;
                }
            }
        })
    };

    let mut out = io::stdout().lock();
    // The terminal written to gone: the attach ends as any end does, its
    // input thread stopped and joined, then the error said.
    let mut unwritten = None;
    let why = loop {
        match proto::read_reply(&mut stream) {
            Ok(Some(Reply::Output(bytes))) => {
                if let Err(err) = out.write_all(&bytes).and_then(|()| out.flush()) {
                    unwritten = Some(err);
                    break Left::Because("the terminal went".to_owned());
                }
            }
            // Ended, or the attach refused (too many connections
            // waiting, no thread for it): why, never "the server went".
            Ok(Some(Reply::Exit(why))) => break Left::Told(why),
            Ok(Some(Reply::Control(Err(why)) | Reply::Refused(why))) => {
                break Left::Because(why);
            }
            Ok(Some(Reply::Switch(name))) => break Left::Switch(name),
            Ok(Some(Reply::Info(_) | Reply::Control(_))) => {}
            Ok(None) => break Left::Because("the server went".to_owned()),
            Err(err) => break Left::Because(format!("lost the server: {err}")),
        }
    };
    drop(out);
    done.store(true, Ordering::Relaxed);
    let faulted = input.join().is_err();
    drop(raw);
    if let Some(err) = unwritten {
        return Err(err);
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(Left::Because("the client was stopped".to_owned()));
    }
    if faulted {
        return Ok(Left::Because(
            "the client could not read its terminal's input".to_owned(),
        ));
    }
    Ok(why)
}

/// The attach's input thread's hold on the connection; let go however
/// the thread ends. Its loop left (the terminal gone, the server gone):
/// the server is told by the socket closing for writes, and answers by
/// closing, which ends the replies' read. A panic (a report from the
/// terminal its reader could not take): closed both ways, so the
/// replies' read ends at once, never left waiting on a server that
/// waits on input no thread will send, nor on a stop no thread checks
/// any more.
struct InputEnd(crate::transport::Stream);

impl Drop for InputEnd {
    fn drop(&mut self) {
        let how = if std::thread::panicking() {
            std::net::Shutdown::Both
        } else {
            std::net::Shutdown::Write
        };
        let _ = self.0.shutdown(how);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    #[test]
    fn a_call_is_waited_for_as_long_as_the_session_waits_on_its_service() {
        let call = Control::Call {
            method: "fleet.reload".to_owned(),
            params: serde_json::json!({}),
        };
        // Past the session's own wait: its answer, or its `no answer`,
        // reaches the caller, never a caller's earlier give-up.
        assert!(wait_for(&call) > imux_kernel::CALL_WAIT);
        assert_eq!(wait_for(&Control::Panes), Duration::from_secs(10));
    }

    #[test]
    fn an_input_thread_that_panics_ends_the_replies_read() {
        // A bad mouse report panicked the input thread; the main thread
        // read replies for ever, and a stop went unchecked.
        let Ok((mut ours, mut server)) = UnixStream::pair() else {
            return;
        };
        let Ok(theirs) = ours.try_clone() else {
            return;
        };
        let input = std::thread::spawn(move || {
            let _end = InputEnd(theirs);
            panic!("a report the reader could not take");
        });
        assert!(input.join().is_err());
        let mut read = [0; 1];
        assert_eq!(ours.read(&mut read).ok(), Some(0), "the replies' read ends");
        assert_eq!(server.read(&mut read).ok(), Some(0), "the server is told");
    }

    #[test]
    fn an_input_thread_that_ends_tells_the_server_and_waits_for_its_word() {
        let Ok((mut ours, mut server)) = UnixStream::pair() else {
            return;
        };
        let Ok(theirs) = ours.try_clone() else {
            return;
        };
        drop(InputEnd(theirs));
        let mut read = [0; 1];
        assert_eq!(server.read(&mut read).ok(), Some(0), "the server is told");
        assert!(server.write_all(b"x").is_ok());
        assert_eq!(ours.read(&mut read).ok(), Some(1), "its last word read");
    }

    /// A connection whose server side has said `reply` and closed.
    fn answered(reply: &Reply) -> io::Result<UnixStream> {
        let (ours, mut server) = UnixStream::pair()?;
        proto::send_reply(&mut server, reply)?;
        drop(server);
        Ok(ours)
    }

    #[test]
    fn a_refusal_waiting_is_told_never_a_broken_pipe() {
        let refused = Reply::Control(Err("pane 9: no such pane".to_owned()));
        // The server closed first: the send's pipe is broken.
        let asked = ask_with(
            || answered(&refused),
            &Request::Control(Control::Panes),
            Some(Duration::from_secs(2)),
        );
        assert!(
            matches!(&asked, Ok((_, Ok(Some(Reply::Control(Err(why))))))
                if why == "pane 9: no such pane"),
            "{:?}",
            asked.as_ref().map(|(_, reply)| reply)
        );
    }

    #[test]
    fn a_refusal_for_now_is_tried_again() {
        let mut replies = vec![
            Reply::Control(Ok(serde_json::json!("ran"))),
            Reply::Refused("too many at once: try again shortly".to_owned()),
            Reply::Refused("too many at once: try again shortly".to_owned()),
        ];
        let asked = ask_with(
            || {
                answered(
                    &replies
                        .pop()
                        .ok_or_else(|| io::Error::other("asked too often"))?,
                )
            },
            &Request::Control(Control::Panes),
            Some(Duration::from_secs(2)),
        );
        let said = asked.as_ref().map(|(_, reply)| reply);
        assert!(replies.is_empty(), "tried until answered: {said:?}");
        assert!(
            matches!(&asked, Ok((_, Ok(Some(Reply::Control(Ok(said)))))) if said == "ran"),
            "{said:?}"
        );
    }

    /// A service method's own error, however it ends ("try again
    /// shortly"), is the answer of what ran: asked once, never again.
    #[test]
    fn an_answer_saying_try_again_is_asked_once() {
        let mut asked = 0;
        let answer = ask_with(
            || {
                asked += 1;
                answered(&Reply::Control(Err(
                    "demo.charge: the card service is busy: try again shortly".to_owned(),
                )))
            },
            &Request::Control(Control::Panes),
            Some(Duration::from_secs(2)),
        );
        assert_eq!(asked, 1, "asked once");
        assert!(
            matches!(&answer, Ok((_, Ok(Some(Reply::Control(Err(why))))))
                if why.ends_with("try again shortly")),
            "{:?}",
            answer.as_ref().map(|(_, reply)| reply)
        );
    }
}
