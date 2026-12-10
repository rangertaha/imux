//! A client: the person's terminal, attached to a session's server. It
//! sends the terminal's events and writes what the server draws, until it
//! is detached, the session ends, or the terminal goes.

use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ratatui::crossterm::cursor::{SetCursorStyle, Show};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyEventKind,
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
/// reported; put back when dropped, a panic's unwinding included.
struct Raw;

impl Raw {
    fn on() -> io::Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            EnableFocusChange,
            SetCursorStyle::DefaultUserShape
        )?;
        Ok(guard)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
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

/// Asks the session at `socket` what it is.
pub(crate) fn info(socket: &Path) -> io::Result<Info> {
    let mut stream = connect(socket)?;
    // A session that hangs is not waited on for ever.
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    proto::send_request(&mut stream, &Request::Info)?;
    match proto::read_reply(&mut stream)? {
        Some(Reply::Info(info)) => Ok(info),
        _ => Err(io::Error::other("the session did not answer")),
    }
}

/// Asks the session at `socket` to do `control`: its answer, or why not.
pub(crate) fn control(socket: &Path, control: Control) -> Result<serde_json::Value, String> {
    control_waiting(socket, control, Duration::from_secs(10))
}

/// [`control`], its answer waited for `wait` (a call through the session
/// to a service, which may take longer: a mesh peer, a node restarted).
pub(crate) fn control_waiting(
    socket: &Path,
    control: Control,
    wait: Duration,
) -> Result<serde_json::Value, String> {
    let mut stream = connect(socket).map_err(|err| absent(socket, &err))?;
    stream
        .set_read_timeout(Some(wait))
        .map_err(|err| err.to_string())?;
    proto::send_request(&mut stream, &Request::Control(control)).map_err(|err| err.to_string())?;
    match proto::read_reply(&mut stream) {
        Ok(Some(Reply::Control(answer))) => answer,
        Ok(_) => Err("the session gave no answer".to_owned()),
        Err(err) => Err(format!("the session gave no answer: {err}")),
    }
}

/// Connects this program's stdin and stdout to stream `name` of pane
/// `pane` in the session at `socket`, until either side ends: what the
/// stream sends is written out, what is read in is sent (not to the
/// streams that are only read).
pub(crate) fn stream(
    socket: &Path,
    pane: Option<u32>,
    name: &str,
    send: bool,
) -> Result<(), String> {
    let mut stream = connect(socket).map_err(|err| absent(socket, &err))?;
    proto::send_request(
        &mut stream,
        &Request::Stream {
            pane,
            name: name.to_owned(),
            terminal: None,
            send,
        },
    )
    .map_err(|err| err.to_string())?;
    match proto::read_reply(&mut stream) {
        Ok(Some(Reply::Control(Ok(_)))) => {}
        Ok(Some(Reply::Control(Err(why)))) => return Err(why),
        _ => return Err("the session gave no answer".to_owned()),
    }
    // Written only by the pane: nothing of this program's is sent.
    let read_only = crate::streams::read_only(name);
    if send || name == crate::streams::INPUT {
        copy_in(&mut stream);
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
    pass_through(&mut stream);
    Ok(())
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
    let mut stream = connect(socket).map_err(|err| absent(socket, &err))?;
    proto::send_request(
        &mut stream,
        &Request::Stream {
            pane: None,
            name: name.to_owned(),
            terminal: Some(terminal),
            send,
        },
    )
    .map_err(|err| err.to_string())?;
    match proto::read_reply(&mut stream) {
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
    pass_through(&mut stream);
    Ok(())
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

/// Publishes each of `messages` under `topic` to the session at
/// `socket`, as each comes (a pipe's lines as they are written), for
/// whatever subscribes to it (`imux subscribe`, a service, an
/// extension). Refused, or a message that does not read: why.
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

pub(crate) fn publish(
    socket: &Path,
    topic: &str,
    messages: impl Iterator<Item = Result<serde_json::Value, String>>,
) -> Result<(), String> {
    let (stream, mut reader) = join(socket, "imux-publish")?;
    let mut writer = io::BufWriter::new(stream);
    for data in messages {
        let message = imux_kernel::ToKernel::Publish {
            topic: topic.to_owned(),
            data: data?,
        };
        imux_kernel::wire::write(&mut writer, &message).map_err(|err| err.to_string())?;
        writer.flush().map_err(|err| err.to_string())?;
    }
    let _ = writer.get_ref().shutdown(std::net::Shutdown::Write);
    // What the kernel said back, to its end: a refusal is an error.
    while let Ok(Some(said)) = imux_kernel::wire::read_from_kernel(&mut reader) {
        if let imux_kernel::FromKernel::Refused { message, .. } = said {
            return Err(message);
        }
    }
    Ok(())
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
    while let Ok(Some(said)) = imux_kernel::wire::read_from_kernel(&mut reader) {
        match said {
            imux_kernel::FromKernel::Event { .. } if count == Some(0) => {}
            imux_kernel::FromKernel::Event { topic, data } => {
                if writeln!(out, "{}", printed(how, &topic, &data))
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    break;
                }
                seen += 1;
                if count.is_some_and(|count| seen >= count) {
                    break;
                }
            }
            imux_kernel::FromKernel::Reply { id: SUBSCRIBED, .. } => {
                if ready {
                    eprintln!("ready");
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
    std::thread::spawn(move || {
        let input = io::BufReader::new(io::stdin().lock());
        for line in io::BufRead::lines(input).map_while(Result::ok) {
            let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                eprintln!("imux channel: not JSON: {line}");
                continue;
            };
            let topic = message["topic"].as_str().unwrap_or_default();
            // A line refused is said and skipped: never the channel's end.
            if let Err(why) = channel_may_publish(&topics_in, topic) {
                eprintln!("imux channel: {why}");
                continue;
            }
            let publish = imux_kernel::ToKernel::Publish {
                topic: topic.to_owned(),
                data: message["data"].clone(),
            };
            if imux_kernel::wire::write(&mut writer, &publish)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
        // Stdin ended: so does the channel.
        let _ = writer.get_ref().shutdown(std::net::Shutdown::Both);
    });
    let mut out = io::stdout().lock();
    while let Ok(Some(said)) = imux_kernel::wire::read_from_kernel(&mut reader) {
        match said {
            imux_kernel::FromKernel::Event { topic, data } => {
                if writeln!(out, "{}", printed(Printed::Json, &topic, &data))
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    break;
                }
            }
            // A publish refused (a role that may not, say) is one line
            // dropped and said: only a refusal of the channel ends it.
            imux_kernel::FromKernel::Refused {
                message,
                topic: Some(_),
            } => eprintln!("imux channel: {message}"),
            imux_kernel::FromKernel::Refused { message, .. } => return Err(message),
            _ => {}
        }
    }
    Ok(())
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
fn pass_through(stream: &mut impl io::Read) {
    let mut out = io::stdout().lock();
    let _ = imux_kernel::read::each_chunk(stream, 16 * 1024, |chunk| {
        out.write_all(chunk).and_then(|()| out.flush()).is_ok()
    });
}

/// Asks the session at `socket` to end: its layout forgotten, or kept
/// for `imux new` to bring back (`keep`).
pub(crate) fn kill(socket: &Path, layout: crate::server::KillLayout) -> io::Result<()> {
    let mut stream = connect(socket)?;
    let request = match layout {
        crate::server::KillLayout::Keep => Request::KillKeeping,
        crate::server::KillLayout::Forget => Request::Kill,
    };
    proto::send_request(&mut stream, &request)
}

/// Why a client was let go.
pub(crate) enum Left {
    /// Detached, the session ended: what happened.
    Because(String),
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
        flag
    })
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
        &Request::Attach {
            cols,
            rows,
            read_only,
            caps: crate::caps::Caps::detect(),
            view: view.map(str::to_owned),
        },
    )?;

    let done = Arc::new(AtomicBool::new(false));
    let input = {
        let mut stream = stream.try_clone()?;
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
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
                if proto::send_request(&mut stream, &request).is_err() {
                    break;
                }
            }
            // The terminal is gone, or the client ends: the server is told
            // by the socket closing.
            let _ = stream.shutdown(std::net::Shutdown::Write);
        })
    };

    let mut out = io::stdout().lock();
    let why = loop {
        match proto::read_reply(&mut stream) {
            Ok(Some(Reply::Output(bytes))) => {
                out.write_all(&bytes)?;
                out.flush()?;
            }
            Ok(Some(Reply::Exit(why))) => break Left::Because(why),
            Ok(Some(Reply::Switch(name))) => break Left::Switch(name),
            Ok(Some(Reply::Info(_) | Reply::Control(_))) => {}
            Ok(None) => break Left::Because("the server went".to_owned()),
            Err(err) => break Left::Because(format!("lost the server: {err}")),
        }
    };
    drop(out);
    done.store(true, Ordering::Relaxed);
    let _ = input.join();
    drop(raw);
    if stop.load(Ordering::Relaxed) {
        return Ok(Left::Because("the client was stopped".to_owned()));
    }
    Ok(why)
}
