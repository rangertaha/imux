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

/// The most a paste carries, its controls dropped: well under [`MAX`]
/// however JSON escapes it (a `"` or `\` doubled).
pub(crate) const PASTE_MOST: usize = 16 * 1024 * 1024;

/// What a paste of `text` from the person's terminal is sent as: its
/// text alone (every control but a tab and a line's end dropped, as the
/// pane would drop them), or, past [`PASTE_MOST`], its size alone, for
/// the session to say it is too large. Never cut short: half a paste could run half a
/// command.
pub(crate) fn paste_request(text: &str) -> Request {
    let text: String = text
        .chars()
        .filter(|c| matches!(c, '\t' | '\n' | '\r') || !c.is_control())
        .collect();
    if text.len() > PASTE_MOST {
        Request::PasteTooLarge(text.len())
    } else {
        Request::Event(Event::Paste(text))
    }
}

/// What a client sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Request {
    /// Attach, with the terminal's size: the screen follows.
    Attach {
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
        /// Watch only: keys and the mouse do nothing but detach.
        #[serde(default)]
        read_only: bool,
        /// What its terminal can show.
        #[serde(default)]
        caps: crate::caps::Caps,
        /// The view it arranges and sees the panes in, by name: made if
        /// new; the session's first when none.
        #[serde(default)]
        view: Option<String>,
    },
    /// A key, the mouse, a paste or a resize.
    Event(Event),
    /// A paste of so many bytes, its controls dropped, too large to
    /// send ([`PASTE_MOST`]): the session says so, worded by it, to a
    /// client that could have pasted.
    PasteTooLarge(usize),
    /// What the session is: answered with [`Reply::Info`], then closed.
    Info,
    /// End the session, every program in it, its saved layout forgotten.
    Kill,
    /// End the session as [`Request::Kill`] does, its layout kept for
    /// `imux new` to bring back (`imux kill --keep`).
    KillKeeping,
    /// Drive the session as a program would: answered with
    /// [`Reply::Control`], then closed.
    Control(Control),
    /// [`Request::Control`] from an extension's own program (its
    /// `IMUX_EXTENSION_TOKEN` set): held to the role its manifest gives
    /// it, never the owner's. A guardrail, not a wall: any program of the
    /// owner's reaches the socket.
    ControlAs {
        /// What it asks.
        control: Control,
        /// The extension's token.
        token: String,
    },
    /// Any other request from an extension's own program (a stream, an
    /// attach, a kill), held to its role as [`Request::ControlAs`] is: a
    /// stream written to takes an operator, an attach below admin only
    /// watches, a kill takes an admin.
    As {
        /// The extension's token.
        token: String,
        /// What it asks.
        request: Box<Request>,
    },
    /// Join the session's kernel as service `name`, in a process of its
    /// own: from then on the connection carries the kernel's messages,
    /// a JSON object a line each way (`imux_kernel::wire`).
    Service {
        /// The service's name.
        name: String,
        /// An extension's token (`IMUX_EXTENSION_TOKEN`): it joins with
        /// its manifest's role.
        #[serde(default)]
        token: Option<String>,
    },
    /// Connect to a terminal's stream `name` (`output`, `input`,
    /// `events`, or a channel of any other name): answered with
    /// [`Reply::Control`] (`{"pane", "terminal", "stream"}`, or why
    /// not), after which the connection carries the stream's raw bytes
    /// each way until either side closes it.
    Stream {
        /// The pane; the focused one when none.
        pane: Option<u32>,
        /// The stream.
        name: String,
        /// The terminal, by its number among the session's terminals
        /// (`IMUX_TERMINAL`), in place of the pane.
        #[serde(default)]
        terminal: Option<u64>,
        /// Only to write: nothing is read from the stream, and the
        /// connection ends when its writing does.
        #[serde(default)]
        send: bool,
    },
}

/// What a program (a script outside, an agent) asks of a session. A pane
/// is named by its number; none means the focused one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Control {
    /// The panes: number, workspace, title, kind, focus.
    Panes,
    /// What a pane shows, as text, with up to `scrollback` lines before.
    Read {
        /// The pane.
        pane: Option<u32>,
        /// Lines of scrollback before the screen.
        scrollback: usize,
    },
    /// A terminal pane's rows `from` up to (not with) `to`, counted from
    /// the first it ever showed (`pane.list`'s `status.shell.output_rows`
    /// and `top_row`), as text, with how many are no longer kept.
    ReadRows {
        /// The pane.
        pane: Option<u32>,
        /// The first row.
        from: u64,
        /// The row after the last.
        to: u64,
        /// How many columns of the last row, when not all.
        last_cols: Option<u16>,
    },
    /// Types `text` into a pane's program, as it is.
    Type {
        /// The pane.
        pane: Option<u32>,
        /// What to type.
        text: String,
    },
    /// Presses keys in a pane's program, by name (`Return`, `Ctrl+c`).
    Keys {
        /// The pane.
        pane: Option<u32>,
        /// The keys, in turn.
        keys: Vec<String>,
    },
    /// Runs a line of i3tui's command line (`split v`, `workspace 2`).
    Command(String),
    /// Opens a terminal running `command` (the shell when empty) in
    /// `cwd`, beside the focused pane: answered with its number.
    Open {
        /// The program and its arguments.
        command: Vec<String>,
        /// Where it starts.
        #[serde(default, with = "folder")]
        cwd: Option<std::path::PathBuf>,
        /// Added to its environment.
        #[serde(default)]
        env: Vec<(String, String)>,
        /// The pane stays when the program ends, showing how.
        #[serde(default)]
        hold: bool,
        /// The pane it opens beside, which takes the focus first; the
        /// focused one when none.
        #[serde(default)]
        beside: Option<u32>,
        /// The pane's name, its title.
        #[serde(default)]
        name: Option<String>,
        /// Its stdout and stderr streams apart.
        #[serde(default)]
        split: bool,
        /// It starts once its `gate` stream is written to.
        #[serde(default)]
        gate: bool,
        /// Gated, it waits at its gate still when the session is brought
        /// back from its saved layout (what opened it keeps a record and
        /// opens or closes it); else it comes back running its program.
        #[serde(default)]
        restore_gated: bool,
        /// The extension that opens or closes it then.
        #[serde(default)]
        keeper: Option<String>,
        /// Its terminal does not echo its input (fed by a program).
        #[serde(default)]
        no_echo: bool,
        /// Its terminal's size until first drawn, rows and columns: a
        /// size out of range does not read.
        #[serde(default)]
        size: Option<crate::term::PaneSize>,
        /// What kind of pane: `terminal` (the default) or `feed`, drawn
        /// by whoever writes to its `feed` stream.
        #[serde(default)]
        kind: Option<String>,
        /// With no room for it, room made as tabs: `beside`'s container
        /// laid out as tabs (beside none, the focused pane and it share
        /// one place as tabs), never refused for want of room alone.
        #[serde(default)]
        room_as_tabs: bool,
    },
    /// The panes whose programs failed since they were last cleared,
    /// and each one's errors: pane `pane`'s alone, when given.
    Errors {
        /// The pane.
        pane: Option<u32>,
    },
    /// Clears pane `pane`'s errors (every pane's, when none is given):
    /// its weight off the tree.
    ClearErrors {
        /// The pane.
        pane: Option<u32>,
    },
    /// How each pane, key chord and command is used (frecency).
    Usage,
    /// What the person's own actions show: the next action predicted,
    /// slow paths, slips, the mouse, waits.
    Operator,
    /// Posts a notice about pane `pane`, or the pane terminal `terminal`
    /// is in (a program inside it posting), or none.
    Notify {
        /// `info`, `warn` or `error`.
        level: String,
        /// Its title.
        title: Option<String>,
        /// What it says.
        text: String,
        /// The pane, by number.
        pane: Option<u32>,
        /// The terminal, by its number among the session's.
        terminal: Option<u64>,
    },
    /// The notices kept, the newest last.
    Notices,
    /// The input history: the newest entries first holding every word
    /// of `text`, of `kind` when given.
    History {
        /// The words.
        text: String,
        /// `line`, `paste`, `command` or `snippet`.
        kind: Option<String>,
        /// How many at most.
        limit: usize,
    },
    /// How the person types: speed, backspaces, pauses.
    Typing,
    /// Pastes input history entry `id` into pane `pane`.
    Replay {
        /// The entry.
        id: u64,
        /// The pane.
        pane: Option<u32>,
    },
    /// The notes holding every word of `text`, the newest saved first.
    NoteList {
        /// The words.
        text: String,
        /// How many at most.
        limit: usize,
        /// Each note whole (its text too).
        whole: bool,
    },
    /// Note `id`, whole.
    NoteRead {
        /// The note.
        id: String,
    },
    /// Note `id` written whole (a new note when none).
    NoteSave {
        /// The note.
        id: Option<String>,
        /// All of it: its first line is its title.
        text: String,
    },
    /// Note `id` taken away.
    NoteDelete {
        /// The note.
        id: String,
    },
    /// `text` said in the chat: by agent `name` when given, else by
    /// the session's person; an action (`/me`), or for `to` alone.
    ChatSend {
        /// What it says.
        text: String,
        /// The agent saying it.
        name: Option<String>,
        /// The one person it is for.
        to: Option<String>,
        /// An action.
        me: bool,
    },
    /// The chat's newest messages.
    ChatRead {
        /// How many at most.
        limit: usize,
    },
    /// Who is in the chat.
    ChatWho,
    /// Keeps `text` in the input history as a snippet.
    Snippet {
        /// The text.
        text: String,
    },
    /// Puts the focus on a pane, showing its workspace.
    Focus {
        /// The pane.
        pane: u32,
    },
    /// Sizes a terminal pane no client draws (a remote run's, as its
    /// watcher's terminal is resized); one a client draws keeps the
    /// layout's size.
    Resize {
        /// The pane.
        pane: u32,
        /// Its new size.
        size: crate::term::PaneSize,
    },
    /// Closes a pane, ending its program.
    Close {
        /// The pane.
        pane: u32,
    },
    /// Lays a pane out in a container of its own, the focus left where it
    /// is (`pane.layout`).
    Layout {
        /// The pane.
        pane: u32,
        /// The layout, as `layout` names it: `cards`, `tabbed`, `splitv`.
        layout: String,
    },
    /// Reads the config file again, and runs the scripts again.
    Reload,
    /// Reads the config file and the extensions' manifests again: the
    /// scripts, and the programs they started, go on.
    ReloadConfig,
    /// The views: names, their clients, who follows whom, their panes.
    Views,
    /// The kernel's services: names, topics, methods.
    Services,
    /// What the session costs: frames, draw and input times, bytes,
    /// memory, each pane's counters.
    Metrics,
    /// Calls kernel method `method`: a service's, else the session's.
    Call {
        /// The method.
        method: String,
        /// Its parameters.
        params: serde_json::Value,
    },
    /// A pane's terminal, by its number among the session's terminals,
    /// and its streams with readers.
    Streams {
        /// The pane.
        pane: Option<u32>,
    },
    /// Renames the session.
    Rename(String),
    /// Starts extension `name` in this session (`imux NAME start`), or
    /// stops it, until the session ends or this is said again; none, as
    /// its manifest says (`autostart`).
    Run {
        /// The extension.
        name: String,
        /// Started, stopped, or as its manifest says.
        on: Option<bool>,
    },
    /// Runs one of a terminal pane's commands in it (`clear`, `scroll`,
    /// `search`, `paste`, `send`).
    Pane {
        /// The pane.
        pane: Option<u32>,
        /// The command.
        line: String,
    },
    /// The actions the scripts registered.
    Actions,
    /// Triggers a script's action `name` with `params`.
    Trigger {
        /// The action.
        name: String,
        /// Its parameters, an object.
        params: serde_json::Value,
    },
    /// What the scripts say is in progress.
    Tasks,
    /// Opens a terminal floating over the tiling, running `command`: a
    /// popup, gone when its program ends.
    Popup {
        /// The program and its arguments.
        command: Vec<String>,
        /// Where it starts.
        #[serde(default, with = "folder")]
        cwd: Option<std::path::PathBuf>,
    },
}

impl Control {
    /// Whether it only reads (a viewer's to ask, but what was typed):
    /// nothing on the screen changes, so no client is drawn again. Every
    /// request is named here, none by default, and a call reads only when
    /// its method does ([`crate::api::reads_only`]), as `imux capture`
    /// reads.
    /// The least role that may ask it: a viewer what only reads, an
    /// admin what renames, reloads or starts and stops extensions, an
    /// operator the rest; a call as its method says (a service's own,
    /// an operator's, its provider checking it further).
    pub(crate) fn least_role(&self) -> imux_kernel::Role {
        use imux_kernel::Role;
        match self {
            // A service's method: the kernel holds the call to the role its
            // provider names (a viewer's, many are).
            Self::Call { method, .. } => {
                crate::api::find(method).map_or(Role::Viewer, |found| found.role)
            }
            Self::Reload | Self::ReloadConfig | Self::Run { .. } | Self::Rename(_) => Role::Admin,
            // What was typed, passwords too: an operator's to read, as
            // `input.history` is ([`crate::api::PRIVATE_READS`]).
            Self::History { .. } => Role::Operator,
            control if control.reads_only() => Role::Viewer,
            _ => Role::Operator,
        }
    }

    pub(crate) fn reads_only(&self) -> bool {
        match self {
            Self::Panes
            | Self::Read { .. }
            | Self::ReadRows { .. }
            | Self::Errors { .. }
            | Self::Usage
            | Self::Operator
            | Self::Notices
            | Self::History { .. }
            | Self::Typing
            | Self::NoteList { .. }
            | Self::NoteRead { .. }
            | Self::ChatRead { .. }
            | Self::ChatWho
            | Self::Views
            | Self::Services
            | Self::Metrics
            | Self::Actions
            | Self::Tasks
            | Self::Streams { .. } => true,
            Self::Call { method, .. } => crate::api::reads_only(method),
            Self::Type { .. }
            | Self::Keys { .. }
            | Self::Command(_)
            | Self::Open { .. }
            | Self::ClearErrors { .. }
            | Self::Notify { .. }
            | Self::Replay { .. }
            | Self::NoteSave { .. }
            | Self::NoteDelete { .. }
            | Self::ChatSend { .. }
            | Self::Snippet { .. }
            | Self::Focus { .. }
            | Self::Close { .. }
            | Self::Resize { .. }
            | Self::Layout { .. }
            | Self::Reload
            | Self::ReloadConfig
            | Self::Run { .. }
            | Self::Rename(_)
            | Self::Pane { .. }
            | Self::Trigger { .. }
            | Self::Popup { .. } => false,
        }
    }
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
    /// Its server's process (0 from a build that did not say): how the
    /// `imux new` that started it knows the session answering is the one
    /// it started.
    #[serde(default)]
    pub(crate) pid: u32,
    /// Its id, random, given as it started and kept through renames
    /// (empty from a build that did not say): what a session's records
    /// (dag runs, agents) are kept by, never its name, which another
    /// session may have had, nor its pid, which a later one may.
    #[serde(default)]
    pub(crate) id: String,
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
    /// What a [`Request::Control`] came to: a value, or why not.
    Control(Result<serde_json::Value, String>),
    /// The client is let go to attach to session `name` instead.
    Switch(String),
    /// The server turned the connection away before it read or did
    /// anything it asked (too many connections waiting, no thread for
    /// one): why. Asked again shortly, it may be let in; any other
    /// answer, an error too, is never asked again ([`Reply::Control`]'s
    /// came from what ran).
    Refused(String),
}

const REQUEST: u8 = 1;
const OUTPUT: u8 = 2;
const EXIT: u8 = 3;
const INFO: u8 = 4;
const CONTROL: u8 = 5;
const SWITCH: u8 = 6;
const REFUSED: u8 = 7;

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

/// Reads one frame: none at a clean end of the stream. Its payload
/// grows as its bytes come, never to the length its head claims before
/// they do: a peer that says [`MAX`] and sends nothing costs nothing.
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
    let mut payload = Vec::new();
    let read = input.take(u64::from(len)).read_to_end(&mut payload)?;
    if read < len as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(Some((head[0], payload)))
}

/// Sends `request`.
pub(crate) fn send_request(out: &mut impl Write, request: &Request) -> io::Result<()> {
    let payload = serde_json::to_vec(request).map_err(io::Error::other)?;
    write_frame(out, REQUEST, &payload)
}

/// Reads a request: none when the client has gone. One whole but not
/// known here (another imux's) is an error of `InvalidData`, and what
/// follows it can be read.
pub(crate) fn read_request(input: &mut impl Read) -> io::Result<Option<Request>> {
    match read_frame(input)? {
        None => Ok(None),
        Some((REQUEST, payload)) => serde_json::from_slice(&payload)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Some((tag, _)) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no request is tagged {tag}"),
        )),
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
        Reply::Control(answer) => {
            let payload = serde_json::to_vec(answer).map_err(io::Error::other)?;
            write_frame(out, CONTROL, &payload)
        }
        Reply::Switch(name) => write_frame(out, SWITCH, name.as_bytes()),
        Reply::Refused(why) => write_frame(out, REFUSED, why.as_bytes()),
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
        Some((CONTROL, payload)) => Some(Reply::Control(
            serde_json::from_slice(&payload).map_err(io::Error::other)?,
        )),
        Some((SWITCH, payload)) => Some(Reply::Switch(
            String::from_utf8_lossy(&payload).into_owned(),
        )),
        Some((REFUSED, payload)) => Some(Reply::Refused(
            String::from_utf8_lossy(&payload).into_owned(),
        )),
        Some((tag, _)) => return Err(io::Error::other(format!("no reply is tagged {tag}"))),
    })
}

/// A folder in JSON: its path as text, one not in UTF-8 as the system
/// has it.
pub(crate) mod folder {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer};
    use serde_json::Value;

    pub(crate) fn value(path: &Path) -> Value {
        match path.to_str() {
            Some(text) => text.into(),
            None => serde_json::to_value(path.as_os_str()).unwrap_or_default(),
        }
    }

    pub(crate) fn read(value: &Value) -> Option<PathBuf> {
        match value.as_str() {
            Some(text) => Some(text.into()),
            None => serde_json::from_value::<std::ffi::OsString>(value.clone())
                .ok()
                .map(PathBuf::from),
        }
    }

    #[expect(clippy::ref_option, reason = "as serde calls it")]
    pub(super) fn serialize<S: Serializer>(
        path: &Option<PathBuf>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        path.as_deref().map(value).serialize(to)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        from: D,
    ) -> Result<Option<PathBuf>, D::Error> {
        match Option::<Value>::deserialize(from)? {
            None => Ok(None),
            Some(value) => read(&value)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom("cwd: a folder's path")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// A peer whose frame claims the most and sends a few bytes: its
    /// payload never made that large before they come.
    #[test]
    fn a_frame_s_claimed_length_is_not_taken_before_its_bytes_come() {
        /// Ten bytes after a head claiming [`MAX`]; the largest read asked.
        struct Claims {
            sent: Vec<u8>,
            most: usize,
        }
        impl Read for Claims {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.most = self.most.max(buf.len());
                let n = buf.len().min(self.sent.len());
                buf[..n].copy_from_slice(&self.sent[..n]);
                self.sent.drain(..n);
                Ok(n)
            }
        }
        let mut sent = vec![REQUEST];
        sent.extend_from_slice(&MAX.to_be_bytes());
        sent.extend_from_slice(&[b'x'; 10]);
        let mut claims = Claims { sent, most: 0 };
        let read = read_frame(&mut claims);
        assert!(
            read.as_ref()
                .is_err_and(|err| err.kind() == io::ErrorKind::UnexpectedEof),
            "{read:?}"
        );
        assert!(claims.most < 1024 * 1024, "asked for {} bytes", claims.most);
        // One whole is read whole.
        let mut out = Vec::new();
        assert!(write_frame(&mut out, REQUEST, b"hello").is_ok());
        let read = read_frame(&mut out.as_slice()).ok().flatten();
        assert_eq!(read, Some((REQUEST, b"hello".to_vec())));
        // Past the most: refused from its head.
        let mut big = vec![REQUEST];
        big.extend_from_slice(&(MAX + 1).to_be_bytes());
        assert!(read_frame(&mut big.as_slice()).is_err());
    }

    #[test]
    fn requests_and_replies_survive_the_wire() {
        let requests = [
            Request::Attach {
                cols: 80,
                rows: 24,
                read_only: false,
                caps: crate::caps::Caps::default(),
                view: None,
            },
            Request::Event(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
            ))),
            Request::Event(Event::Paste("a\nb".to_owned())),
            Request::PasteTooLarge(PASTE_MOST + 1),
            Request::Info,
            Request::Control(Control::Keys {
                pane: Some(2),
                keys: vec!["Ctrl+c".to_owned()],
            }),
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
                pid: 7,
                id: "0123abcd".to_owned(),
            }),
            Reply::Control(Ok(serde_json::json!({"pane": 3}))),
            Reply::Control(Err("no pane 9".to_owned())),
            Reply::Refused("too many: try again shortly".to_owned()),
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

    #[test]
    fn a_paste_goes_whole_its_controls_dropped_or_is_told_too_large() {
        assert_eq!(
            paste_request("ls\x1b[201~\x01 -l\n"),
            Request::Event(Event::Paste("ls[201~ -l\n".to_owned()))
        );
        // Controls JSON writes six bytes each: dropped, so they never
        // make a frame too large.
        let controls = "\x01".repeat(PASTE_MOST + 1);
        assert_eq!(
            paste_request(&controls),
            Request::Event(Event::Paste(String::new()))
        );
        let large = "\"".repeat(PASTE_MOST + 1);
        assert_eq!(
            paste_request(&large),
            Request::PasteTooLarge(PASTE_MOST + 1),
            "a paste past the most is told, not sent"
        );
        let most = "\"".repeat(PASTE_MOST);
        assert!(
            send_request(&mut Vec::new(), &paste_request(&most)).is_ok(),
            "the most fits a frame"
        );
    }
}
