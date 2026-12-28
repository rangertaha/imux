//! The session's FDC3 agent on a socket of its own, for apps built on
//! i3tui-fdc3's client: the desktop-wide daemon's protocol, a JSON line
//! a message. Each pane is started with the socket's path in
//! `$I3TUI_FDC3_SOCKET`, so an app in one finds the session's agent
//! where it would look for the daemon's.
//!
//! A connection is an instance of the agent, numbered above
//! [`JOINED_BASE`], and belongs to the pane its program runs in
//! (known by the socket's peer, on Linux). What its lines do is the
//! session's (`server/fdc3_joined.rs`).
//!
//! Until an app connects there is one thread, asleep in `accept`.

use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use i3tui_fdc3::protocol::{Body, LONGEST_LINE, Message, Uuids};
use i3tui_fdc3::{InstanceId, SOCKET_VAR};

/// What every connection's instance number is above, itself above every pane's and
/// every service's ([`crate::fdc3::APP_BASE`]).
pub(crate) const JOINED_BASE: InstanceId = 1 << 33;

/// The desktop-wide agent's socket, when the session was started with
/// one named: its panes' [`SOCKET_VAR`] names the session's.
pub(crate) const DESKTOP_VAR: &str = "IMUX_FDC3_DESKTOP";

/// What the session's sockets' names start with.
const PREFIX: &str = ".fdc3-";

/// The most connections at once, as the daemon's.
const MOST_JOINED: usize = 512;

/// The most lines read and not yet handled: past it the apps wait.
const MOST_HEARD: usize = 16;

/// The most lines, and bytes of them, waiting to go to one app. One
/// further behind is hung up on.
const MOST_WAITING: usize = 4096;
const MOST_WAITING_BYTES: usize = 16 << 20;

/// How long a line written to an app may take.
const WRITE_WAIT: Duration = Duration::from_secs(10);

/// The socket of the session with id `id`, in folder `dir`: by its id,
/// which a rename does not change and a restore keeps.
pub(crate) fn socket(dir: &Path, id: &str) -> PathBuf {
    let id: String = id.chars().take(16).collect();
    dir.join(format!("{PREFIX}{id}.sock"))
}

/// Whether `path` is a session's socket, not the desktop-wide agent's.
fn is_a_sessions(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(PREFIX))
}

/// The desktop-wide agent's socket. A session started from another's
/// pane was given that one's as [`SOCKET_VAR`]: what it stood for is in
/// [`DESKTOP_VAR`], else the default.
pub(crate) fn desktop_socket() -> Option<PathBuf> {
    desktop_socket_in(
        |name| std::env::var_os(name).filter(|value| !value.is_empty()),
        imux_kernel::dirs::runtime_dir(),
    )
}

fn desktop_socket_in(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    runtime: Option<PathBuf>,
) -> Option<PathBuf> {
    [SOCKET_VAR, DESKTOP_VAR]
        .iter()
        .filter_map(|name| var(name).map(PathBuf::from))
        .find(|path| !is_a_sessions(path))
        .or_else(|| runtime.map(|dir| dir.join("i3tui/fdc3.sock")))
}

/// What the session's programs find in their environment: its socket,
/// and the desktop-wide agent's when one was named.
pub(crate) fn env(socket: &Path) -> Vec<(String, String)> {
    let mut env = vec![(SOCKET_VAR.to_owned(), socket.display().to_string())];
    let named = [SOCKET_VAR, DESKTOP_VAR]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if let Some(desktop) = desktop_socket().filter(|_| named) {
        env.push((DESKTOP_VAR.to_owned(), desktop.display().to_string()));
    }
    env
}

/// The socket bound, its file removed as the session ends.
pub(crate) struct Bound {
    listener: UnixListener,
    file: SocketFile,
}

/// The socket's file.
struct SocketFile(PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Listens at `path`, its owner's alone. One left by a session killed is
/// replaced; one still answered on is refused.
pub(crate) fn bind(path: &Path) -> io::Result<Bound> {
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(io::ErrorKind::AddrInUse.into());
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    let file = SocketFile(path.to_owned());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Bound { listener, file })
}

/// What came of connection `id`.
pub(crate) struct Heard {
    pub(crate) id: InstanceId,
    pub(crate) what: What,
}

/// What a connection did.
pub(crate) enum What {
    Joined(App),
    Line(String),
    Gone,
}

/// Lines waiting to be written to an app.
struct Lines {
    queue: SyncSender<String>,
    bytes: Arc<AtomicUsize>,
}

/// A connected app.
pub(crate) struct App {
    stream: UnixStream,
    lines: Option<Lines>,
    /// The session's terminal it runs in, when it does.
    pub(crate) terminal: Option<u64>,
}

impl App {
    /// `line` to be written, or the app hung up on when it is too far
    /// behind: its going is then heard as any other's.
    fn send(&mut self, line: String) {
        let Some(lines) = &self.lines else { return };
        let len = line.len();
        let waiting = lines.bytes.fetch_add(len, Ordering::AcqRel);
        if waiting + len > MOST_WAITING_BYTES || lines.queue.try_send(line).is_err() {
            self.lines = None;
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// An app asked which apps take an intent: the session's answer, held
/// until the desktop's comes.
pub(crate) struct Finding {
    /// The request to the desktop-wide agent.
    pub(crate) request: String,
    pub(crate) app: InstanceId,
    pub(crate) intent: String,
    pub(crate) answer: Message,
}

/// A raise an app made, to be answered as it goes.
pub(crate) struct Raised {
    /// The session's id for it.
    pub(crate) id: String,
    pub(crate) app: InstanceId,
    /// The app's request, its answers' `requestUuid`.
    pub(crate) request: Option<String>,
    /// Whether the app was told who took it: its result is next.
    pub(crate) told: bool,
}

/// The apps connected.
#[derive(Default)]
pub(crate) struct Apps {
    heard: Option<Receiver<Heard>>,
    joined: HashMap<InstanceId, App>,
    /// Raises yet to be answered whole: as many as the agent keeps.
    pub(crate) raises: Vec<Raised>,
    pub(crate) finding: Vec<Finding>,
    /// Taken away with the session.
    file: Option<SocketFile>,
    uuids: Uuids,
}

impl Apps {
    /// Takes connections on `bound` from now: `wake` is called, on
    /// threads of their own, when [`Apps::heard`] has something.
    /// `session` is the session's id, by which a program in one of its
    /// panes is told from another session's.
    pub(crate) fn serve(
        &mut self,
        bound: Bound,
        session: &str,
        wake: impl Fn() + Clone + Send + 'static,
    ) -> io::Result<()> {
        let Bound { listener, file } = bound;
        let (tell, heard) = sync_channel(MOST_HEARD);
        let session = session.to_owned();
        std::thread::Builder::new()
            .name("imux-fdc3-apps".to_owned())
            .spawn(move || accept(&listener, &session, &tell, &wake))?;
        self.heard = Some(heard);
        self.file = Some(file);
        Ok(())
    }

    /// What the apps did since, a turn's worth at most.
    pub(crate) fn heard(&self) -> Vec<Heard> {
        self.heard
            .iter()
            .flat_map(|heard| heard.try_iter().take(MOST_HEARD))
            .collect()
    }

    pub(crate) fn add(&mut self, id: InstanceId, app: App) {
        self.joined.insert(id, app);
    }

    /// Connection `id` is gone, and no one is left to hear of its raises.
    pub(crate) fn remove(&mut self, id: InstanceId) {
        self.joined.remove(&id);
        self.raises.retain(|raised| raised.app != id);
        self.finding.retain(|finding| finding.app != id);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.joined.is_empty()
    }

    /// The connections, each with the terminal it runs in.
    pub(crate) fn terminals(&self) -> impl Iterator<Item = (InstanceId, u64)> {
        self.joined
            .iter()
            .filter_map(|(id, app)| Some((*id, app.terminal?)))
    }

    /// The terminal connection `id` runs in, when it runs in one.
    pub(crate) fn terminal(&self, id: InstanceId) -> Option<u64> {
        self.joined.get(&id)?.terminal
    }

    /// Sends `message` to connection `id`.
    pub(crate) fn send(&mut self, id: InstanceId, message: &Message) {
        if let Some(app) = self.joined.get_mut(&id) {
            let mut line = message.to_line();
            line.push('\n');
            app.send(line);
        }
    }

    /// Answers connection `id`'s request `request` with `body`.
    pub(crate) fn answer(&mut self, id: InstanceId, request: Option<String>, body: Body) {
        let uuid = self.uuids.next_uuid();
        self.send(id, &Message::response(body, request, uuid));
    }
}

/// One of the connections open, counted off as it ends.
struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Takes connections, each read on a thread of its own.
fn accept(
    listener: &UnixListener,
    session: &str,
    tell: &SyncSender<Heard>,
    wake: &(impl Fn() + Clone + Send + 'static),
) {
    let open = Arc::new(AtomicUsize::new(0));
    let mut id = JOINED_BASE;
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // The next, after a breath should listening itself fail.
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        open.fetch_add(1, Ordering::AcqRel);
        let place = Place(Arc::clone(&open));
        if open.load(Ordering::Acquire) > MOST_JOINED {
            continue;
        }
        id += 1;
        let (session, tell, wake) = (session.to_owned(), tell.clone(), wake.clone());
        // No thread to be had: hung up on, as one too many is.
        let _ = std::thread::Builder::new()
            .name("imux-fdc3-app".to_owned())
            .spawn(move || {
                let _place = place;
                let say = |what| {
                    let said = tell.send(Heard { id, what }).is_ok();
                    wake();
                    said
                };
                if let Ok(app) = joined(&stream, &session)
                    && say(What::Joined(app))
                {
                    read(&stream, |line| say(What::Line(line)));
                    say(What::Gone);
                }
            });
    }
}

/// The app at the other end of `stream`, a thread writing to it.
fn joined(stream: &UnixStream, session: &str) -> io::Result<App> {
    stream.set_write_timeout(Some(WRITE_WAIT))?;
    let mut writing = stream.try_clone()?;
    let (queue, lines) = sync_channel::<String>(MOST_WAITING);
    let bytes = Arc::new(AtomicUsize::new(0));
    let left = Arc::clone(&bytes);
    std::thread::Builder::new()
        .name("imux-fdc3-write".to_owned())
        .spawn(move || {
            for line in lines {
                if writing.write_all(line.as_bytes()).is_err() {
                    let _ = writing.shutdown(std::net::Shutdown::Both);
                    return;
                }
                left.fetch_sub(line.len(), Ordering::AcqRel);
            }
        })?;
    Ok(App {
        terminal: crate::transport::peer_pid(stream).and_then(|pid| terminal_of(pid, session)),
        stream: stream.try_clone()?,
        lines: Some(Lines { queue, bytes }),
    })
}

/// The terminal of session `session` that process `pid` runs in. One in
/// another session's pane, given this socket, is in none of this one's.
fn terminal_of(pid: u32, session: &str) -> Option<u64> {
    use crate::streams::senders::environ_of;
    (environ_of(pid, "IMUX_SESSION_ID")? == session)
        .then(|| environ_of(pid, "IMUX_TERMINAL")?.parse().ok())
        .flatten()
}

/// Reads an app's lines to `say` until it hangs up, `say` is not heard,
/// or a line is longer than the protocol's.
fn read(stream: &UnixStream, say: impl Fn(String) -> bool) {
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    while let Ok(Some(true)) = imux_kernel::read::line(&mut reader, &mut line, LONGEST_LINE) {
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if !text.is_empty() && !say(text.to_owned()) {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-apps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
        dir
    }

    #[test]
    fn a_sessions_socket_is_never_taken_for_the_desktops() {
        let find = |vars: &[(&str, &str)], runtime: Option<&str>| {
            let var = |name: &str| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).into())
            };
            desktop_socket_in(var, runtime.map(PathBuf::from))
        };
        let ours = "/run/user/1/imux/.fdc3-0123456789abcdef.sock";
        let run = Some("/run/user/1");
        let default = Some(PathBuf::from("/run/user/1/i3tui/fdc3.sock"));
        let named = Some(PathBuf::from("/d.sock"));
        assert_eq!(find(&[], run), default);
        assert_eq!(find(&[(SOCKET_VAR, "/d.sock")], run), named);
        assert_eq!(find(&[(SOCKET_VAR, ours)], run), default);
        assert_eq!(
            find(&[(SOCKET_VAR, ours), (DESKTOP_VAR, "/d.sock")], run),
            named
        );
        assert_eq!(find(&[(SOCKET_VAR, ours)], None), None);
        assert!(is_a_sessions(&socket(
            Path::new("/run"),
            "0123456789abcdefXYZ"
        )));
    }

    #[test]
    fn a_dead_sessions_socket_is_replaced_and_a_live_ones_kept() {
        let dir = folder("bind");
        let path = socket(&dir, "abc");
        // Dropped, a listener leaves its file, as a session killed does.
        drop(UnixListener::bind(&path));
        let bound = bind(&path).unwrap_or_else(|e| panic!("{e}"));
        let mode = std::fs::metadata(&path).map(|meta| meta.permissions().mode() & 0o777);
        assert_eq!(mode.ok(), Some(0o600));
        assert!(bind(&path).is_err(), "one answers there");
        drop(bound);
        assert!(!path.exists(), "gone with the session");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_apps_lines_are_heard_in_order_and_one_too_long_ends_it() {
        let dir = folder("lines");
        let path = socket(&dir, "abc");
        let mut apps = Apps::default();
        bind(&path)
            .and_then(|bound| apps.serve(bound, "none", || {}))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut end = UnixStream::connect(&path).unwrap_or_else(|e| panic!("{e}"));
        end.write_all(b"one\n\ntwo\n")
            .unwrap_or_else(|e| panic!("{e}"));
        let writer = std::thread::spawn(move || {
            // Refused part way: the session hung up.
            let _ = end.write_all(&vec![b'x'; LONGEST_LINE + 2]);
            let mut rest = Vec::new();
            let _ = end.read_to_end(&mut rest);
        });
        let heard = apps.heard.as_ref().unwrap_or_else(|| panic!("served"));
        let next = || {
            heard
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|e| panic!("{e}"))
        };
        let first = next();
        assert!(first.id > JOINED_BASE);
        assert!(matches!(
            first.what,
            What::Joined(App { terminal: None, .. })
        ));
        assert!(matches!(next().what, What::Line(line) if line == "one"));
        assert!(matches!(next().what, What::Line(line) if line == "two"));
        assert!(matches!(next().what, What::Gone));
        assert!(writer.join().is_ok());
        drop(apps);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_app_that_reads_nothing_is_hung_up_on_not_queued_for() {
        let (ours, theirs) = UnixStream::pair().unwrap_or_else(|e| panic!("{e}"));
        let mut app = joined(&ours, "none").unwrap_or_else(|e| panic!("{e}"));
        let line = "x".repeat(1 << 20);
        for _ in 0..40 {
            app.send(line.clone());
        }
        assert!(app.lines.is_none(), "let go");
        drop(theirs);
    }
}
