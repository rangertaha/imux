//! A session's server: it holds the panes, their programs and i3tui's
//! tree, and draws the screen for every client attached.
//!
//! The server lives apart from any terminal, so its programs run on while
//! no client is attached. Each client has its own ratatui terminal whose
//! output is bytes sent over its socket; each view is as large as the
//! smallest of its clients on each side (a client following another left
//! out), and a larger client shows it in its top-left.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use i3tui_data::waker::Waker;
use i3tui_tiles::{Component, Components, Config, Effect, Manager};
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{Event, KeyEventKind};
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

use crate::guarded::{guarded, in_its_place};
use crate::proto::{self, Control, Info, Reply, Request};
use crate::script::{self, Action};
use crate::shell::{self, Shell, TermEvent};
use crate::term::{self, Spawn, Terminal as TermPane};
use crate::transport::{Listener, Stream};

/// The slowest the loop looks for work (the clock, a stale pane).
const SLOW: Duration = Duration::from_millis(250);
/// How soon it draws again while something moves in steps.
const FRAME: Duration = Duration::from_millis(16);
/// How often the layout is written, when it changed.
const SAVE: Duration = Duration::from_secs(2);

/// How long after programs end a signal stopping the session is taken as
/// what ended them (the machine going down, a logout): the layout before
/// they ended kept, the last pane's end not yet the session's.
const ENDS_GRACE: Duration = Duration::from_millis(750);
/// How many replies may wait for a client before it is let go: frames
/// are kept far below it ([`IN_FLIGHT`]), so its last word always fits.
const BACKLOG: usize = 512;
/// How many frames may wait for a client: past it, it is not drawn for
/// until its writer catches up, then drawn up to date in one frame (the
/// last frame drawn for it the one the next is made against).
const IN_FLIGHT: usize = 2;
/// How long a client may take to write one frame before it is let go:
/// one that reads nothing never holds the session's clients.
const STALL: Duration = Duration::from_secs(15);
/// The most messages waiting for the loop; a thread sending one more
/// waits for room.
const QUEUE: usize = 1024;

/// The host commands imux answers: words the command line hands over.
const DETACH: &str = "detach";
const KILL_SESSION: &str = "kill-session";
const RELOAD: &str = "reload";
const RENAME: &str = "rename-session";
const SESSIONS: &str = "sessions";
/// `services`: the extensions listed, each started or stopped here as
/// picked (`services start|stop|toggle NAME`).
pub(crate) const SERVICES: &str = "services";
const SWITCH: &str = "switch";
const NEW_SESSION: &str = "new-session";
const POPUP: &str = "popup";
const FIND: &str = "find";
/// The built-in that hooks shells to say how each command ended
/// (`service shell-integration off`).
const HOOKS: &str = "shell-integration";
const PANES: &str = "panes";
const BRING: &str = "bring";
const VIEW: &str = "view";
const HIDE: &str = "hide";
/// `instrument [on|off]`: the architecture's spans recorded and
/// published (`perf.spans`), or not.
const INSTRUMENT: &str = "instrument";
/// `setting NAME VALUE`: what `:set` set, kept in the config file.
const SETTING: &str = "setting";
const REVEAL: &str = "reveal";

/// `reveal back ID`: the pane of terminal ID, floated to show a line of
/// it, put back in the tiling ([`tile_back`]).
const BACK: &str = "back";

/// The line that puts the pane of terminal `id` back in the tiling.
pub(crate) fn tile_back(id: u64) -> String {
    format!("{REVEAL} {BACK} {id}")
}
/// `input`: the input history found (as Telescope finds files), the one
/// picked pasted into the focused terminal (`input paste N`).
const TYPED: &str = "input";

/// The mode in which what is typed is the pane's.
const INPUT: &str = "input";
/// `note [TITLE]`: a new note, in the editor; `note open ID`, `note
/// delete ID`.
const NOTE: &str = "note";
/// What a pane's `edit` leaves the session to do, a token after it
/// ([`Session::edit_held`]): not a command to type, and nothing when it is.
pub(crate) const EDIT: &str = "edit-scrollback";
/// `notes`: the notes found, their titles and the one on beside them.
const NOTES: &str = "notes";
/// `chat`: the chat's pane, opened or gone to.
const CHAT: &str = "chat";
/// `uname NAME`: the name this session goes by in the chat.
const UNAME: &str = "uname";
/// `status WORD`: what this session says it is in the chat.
const STATUS: &str = "status";
/// `who`: who is in the chat.
const WHO: &str = "who";
/// `me TEXT`: an action said in the chat.
const ME: &str = "me";
/// `msg NAME TEXT`: a message for one person in the chat.
const MSG: &str = "msg";
/// i3's `exec` in a binding: the line run in a pane of its own.
const EXEC: &str = "exec";
/// The menu's button on the bar: the icon i3tui's menus have.
pub(crate) const MENU: &str = "≡";
/// `export-layout FILE`: the layout written to a file, each pane's
/// program, directory, name, description and startup script with it.
const EXPORT_LAYOUT: &str = "export-layout";
/// `import-layout FILE`: a layout file's workspaces added to the free
/// ones, its panes started (their startup scripts run).
const IMPORT_LAYOUT: &str = "import-layout";
/// `trigger NAME key=value …`: a script's action triggered.
const TRIGGER: &str = "trigger";
/// i3's name for `import-layout`.
const APPEND_LAYOUT: &str = "append_layout";
/// Host commands a service's command line runs only as an admin: a file
/// read or written as the session (a layout, the config: `set` and
/// `setting` keep a value in it, `editor` a command run as the owner)
/// among them.
const ADMIN_ONLY: [&str; 12] = [
    SETTING,
    "set",
    KILL_SESSION,
    SERVICES,
    RELOAD,
    RENAME,
    NEW_SESSION,
    SWITCH,
    DETACH,
    EXPORT_LAYOUT,
    IMPORT_LAYOUT,
    APPEND_LAYOUT,
];

/// A call's keys as imux names them (tmux's `C-c`, `BSpace` too): each
/// a key, or an error naming the one that is not, none pressed: never a
/// success that pressed nothing.
fn keys_of_call(keys: &[String]) -> Result<Vec<String>, String> {
    if keys.is_empty() {
        return Err("pane.keys needs \"keys\"".to_owned());
    }
    keys.iter()
        .map(|word| {
            crate::keys::key_word(word)
                .map(|chord| chord.to_string())
                .map_err(|_| format!("\"keys\": no key {word:?} (text goes by pane.type)"))
        })
        .collect()
}

/// `exec`'s line with its quotes taken off when it is one quoted word
/// (`"make; make test"`); words quoted each (`"echo" "hi"`) are the
/// shell's to read.
fn exec_line(line: &str) -> &str {
    // The one rule of a quoted whole, the command line's own.
    i3tui_tiles::unquoted(line)
}

/// Whether a caller of role `role` may run command line `line`: the one
/// check, made when a call runs a line and when a call leaves one to run
/// later (a key binding runs with no caller: what binds it is checked
/// for it, as it binds). Each command of the line (`;` between them),
/// `host` or not, is checked.
fn may_run(role: imux_kernel::Role, line: &str) -> Result<(), String> {
    if role >= imux_kernel::Role::Admin {
        return Ok(());
    }
    for command in line.split(';') {
        let mut words = command.split_whitespace();
        let word = match words.next() {
            Some("host") => words.next(),
            word => word,
        };
        if let Some(word) = word.filter(|word| ADMIN_ONLY.contains(word)) {
            return Err(format!("host {word} needs the admin role"));
        }
    }
    Ok(())
}

/// Parameter `key` of `call`, read strictly (a value of the wrong type
/// is an error), and one line: what is put in the config is never more
/// than a line.
fn line_param(call: &imux_kernel::HostCall, key: &str) -> Result<Option<String>, String> {
    let text = imux_kernel::params::text(&call.params, key)?;
    if text
        .as_deref()
        .is_some_and(|text| text.chars().any(char::is_control))
    {
        return Err(format!(
            "\"{key}\": a control character (a line of its own?)"
        ));
    }
    Ok(text)
}

/// [`line_param`], which `call` must give.
fn needed_line(call: &imux_kernel::HostCall, key: &str) -> Result<String, String> {
    line_param(call, key)?.ok_or_else(|| format!("{} needs \"{key}\"", call.method))
}

/// Setting `name`'s value in `config`, as `:set NAME` says it.
fn setting_value(config: &i3tui_tiles::Config, name: &str) -> Option<String> {
    config
        .settings()
        .into_iter()
        .find(|setting| setting.name == name)
        .map(|setting| setting.value)
}

/// Whether `command`, as parsed, runs any host line (a host command, a
/// script's or an extension's), now or later: what a key runs as the
/// owner when pressed, whoever bound it.
///
/// Every kind of command is named here, none by a wildcard: a kind added
/// later does not compile until it is said here whether it runs one.
fn runs_host(command: &i3tui_tiles::Command) -> bool {
    use i3tui_tiles::Command as C;
    match command {
        // A pane's own command (`pane NAME`, as `define` made it) may be
        // a host line.
        C::Host(_) | C::Pane(_) => true,
        // A timer's own line, run when it is done as `host exec LINE`;
        // without one, the config's (the owner's).
        C::Timer(i3tui_tiles::TimerArg::Start { exec, .. }) => exec.is_some(),
        C::Chain(commands) => commands.iter().any(runs_host),
        C::PaneBind(_, command) | C::PaneDefine(_, command) => runs_host(command),
        C::Timer(i3tui_tiles::TimerArg::Cancel)
        | C::Focus(_)
        | C::Move(_)
        | C::MoveToWorkspace(_)
        | C::Workspace(_)
        | C::RenameWorkspace(_)
        | C::Split(_)
        | C::Layout(_)
        | C::Kill
        | C::Resize(..)
        | C::ResizeEven
        | C::FloatingToggle
        | C::FloatingBack
        | C::FullscreenToggle
        | C::Mode(_)
        | C::ModeOnce(_)
        | C::Pass
        | C::Open(_)
        | C::Program(_)
        | C::Collapse
        | C::Expand
        | C::FoldToggle
        | C::FoldAll(_)
        | C::Undo
        | C::Yank
        | C::Delete
        | C::Scroll(..)
        | C::Put(_)
        | C::Restore
        | C::Label(_)
        | C::Describe(_)
        | C::Startup(_)
        | C::Picker(_)
        | C::Map
        | C::Settings
        | C::ConfigIssues
        | C::Explode(_)
        | C::Set(_)
        | C::Help
        | C::Tour(_)
        | C::Stats
        | C::Metrics
        | C::Monitor
        | C::Leader
        | C::CommandLine(_)
        | C::Menu
        | C::WorkspaceMenu
        | C::CloseWorkspace
        | C::Tab(_)
        | C::StatusBar
        | C::Numbers(_)
        | C::Errors(_)
        | C::Watch(_)
        | C::Notify { .. }
        | C::Notices(_)
        | C::Matches(_)
        | C::Rank { .. }
        | C::PaneUnbind(_)
        | C::PaneCommandLine(_)
        | C::Lock
        | C::Exit
        | C::Nop
        | C::Explore => false,
    }
}

/// [`may_run`] for a command as parsed, the way it will run: each `host`
/// line in it (its chain walked) checked, so what is checked is what
/// runs, not the text it was made from.
fn may_run_parsed(role: imux_kernel::Role, command: &i3tui_tiles::Command) -> Result<(), String> {
    match command {
        i3tui_tiles::Command::Host(said) => may_run(role, said),
        i3tui_tiles::Command::Chain(commands) => commands
            .iter()
            .try_for_each(|command| may_run_parsed(role, command)),
        // What a pane's key or name will run later, with no caller to
        // hold it to: held to this one's role now.
        i3tui_tiles::Command::PaneBind(_, command)
        | i3tui_tiles::Command::PaneDefine(_, command) => may_run_parsed(role, command),
        // Lets the clients go, as detach does.
        i3tui_tiles::Command::Exit if role < imux_kernel::Role::Admin => {
            Err("exit needs the admin role".to_owned())
        }
        // Keeps a value in the owner's config (`editor`: a command run
        // as the owner), as `setting` does.
        // Read (`set hints`, no value), anyone may.
        i3tui_tiles::Command::Set(setting)
            if role < imux_kernel::Role::Admin && setting.split_whitespace().nth(1).is_some() =>
        {
            Err("set needs the admin role".to_owned())
        }
        _ => Ok(()),
    }
}

/// The steps `command` runs now, a chain's walked: what a pane's key or
/// name will run later is not among them.
fn flat_steps<'a>(command: &'a i3tui_tiles::Command, steps: &mut Vec<&'a i3tui_tiles::Command>) {
    match command {
        i3tui_tiles::Command::Chain(commands) => {
            for command in commands {
                flat_steps(command, steps);
            }
        }
        i3tui_tiles::Command::PaneBind(..) | i3tui_tiles::Command::PaneDefine(..) => {}
        step => steps.push(step),
    }
}

/// Whether i3tui's command `step` closes panes: the last of them closed,
/// the session ends.
const fn closes_panes(step: &i3tui_tiles::Command) -> bool {
    matches!(
        step,
        i3tui_tiles::Command::Kill
            | i3tui_tiles::Command::CloseWorkspace
            | i3tui_tiles::Command::Delete
    )
}

/// The file `command` (`export-layout`, `import-layout`) was given,
/// `~` the home folder, a relative one in `base` (the focused pane's
/// folder), never the server's.
fn layout_path(command: &str, rest: &str, base: Option<&Path>) -> Result<PathBuf, String> {
    let rest = rest.trim().trim_matches('"');
    if rest.is_empty() {
        return Err(format!("{command} FILE: the layout's file"));
    }
    imux_kernel::dirs::path_in(rest, base).ok_or_else(|| {
        format!("{rest}: no home folder for ~, or no folder to find it in: give the whole path")
    })
}

/// The most a layout file may hold: far more than any session's layout,
/// short of what would hold the session up reading it.
const LAYOUT_MAX: u64 = 4 << 20;

/// Layout file `path`'s text, a link followed (none when there is no
/// file). Only a regular file is read, and one of [`LAYOUT_MAX`] at
/// most: a FIFO, a device or a huge file is refused, never read on the
/// session's loop (it would wait, and every client with it). The kind
/// is asked before opening (opening a FIFO waits for a writer) and again
/// of what was opened, in case the name changed meanwhile.
fn read_layout_file(path: &Path) -> std::io::Result<Option<String>> {
    let not_regular = || std::io::Error::other("not a regular file");
    match std::fs::metadata(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
        Ok(meta) if !meta.is_file() => return Err(not_regular()),
        Ok(_) => {}
    }
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    let too_big = || std::io::Error::other(format!("larger than {} MiB", LAYOUT_MAX >> 20));
    if meta.len() > LAYOUT_MAX {
        return Err(too_big());
    }
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::Read::take(file, LAYOUT_MAX + 1), &mut text)?;
    if text.len() as u64 > LAYOUT_MAX {
        return Err(too_big());
    }
    Ok(Some(text))
}

/// Why `export-layout` leaves a file as it is.
const NOT_A_LAYOUT: &str =
    "holds something other than a layout: not written over (remove it, or name another file)";

/// Whether `text`, what a file `export-layout` would write holds, may be
/// written over: nothing (or only blanks), or a layout (a JSON session,
/// its tree and panes). Anything else (a dotfile a mistyped path names)
/// is the person's, refused ([`NOT_A_LAYOUT`]).
fn layout_or_nothing(text: &str) -> bool {
    text.trim().is_empty()
        || serde_json::from_str::<serde_json::Value>(text)
            .is_ok_and(|doc| doc.get("tree").is_some() && doc.get("panes").is_some())
}

/// `layout`, made to share (`export-layout`): no pane's environment
/// variables (`pane.open`'s `env`: tokens, keys), which a layout file,
/// meant to be passed on, must not carry. The session's own saved
/// layout keeps them: it is private (0600), its owner's, and a pane
/// brought back by it runs as it did. No gate either: a pane imported
/// runs its program, nothing being there to open its gate.
fn shareable(layout: &mut i3tui_tiles::state::State) {
    shareable_panes(layout.panes.values_mut());
}

/// Each of `panes` that is a terminal, its environment and its gate left
/// out ([`shareable`], [`ungated_panes`]).
fn shareable_panes<'a>(panes: impl Iterator<Item = &'a mut i3tui_tiles::PaneState>) {
    for pane in panes {
        no_draft(pane);
        if pane.component == term::NAME
            && let Some(saved) = pane.state.as_object_mut()
        {
            saved.remove("env");
            saved.remove("ask");
            saved.remove("gate");
            saved.remove("restore_gated");
            saved.remove("keeper");
            saved.remove("brought_back");
            saved.remove(term::ALONE);
        }
    }
}

/// `layout`'s terminal panes with no gate (`import-layout`): nothing
/// that would open one opened them, so each runs its program as it
/// starts, never waiting for ever.
fn ungated(layout: &mut i3tui_tiles::state::State) {
    ungated_panes(layout.panes.values_mut());
}

/// Each of `panes` that is a terminal, its gate left out ([`ungated`]).
fn ungated_panes<'a>(panes: impl Iterator<Item = &'a mut i3tui_tiles::PaneState>) {
    for pane in panes {
        no_draft(pane);
        if pane.component == term::NAME
            && let Some(saved) = pane.state.as_object_mut()
        {
            saved.remove("ask");
            saved.remove("gate");
            saved.remove("restore_gated");
            saved.remove("keeper");
            saved.remove("brought_back");
            saved.remove(term::ALONE);
        }
    }
}

/// A chat pane's line not sent yet left out: its writer's, never passed
/// on in a layout's file nor taken from one.
fn no_draft(pane: &mut i3tui_tiles::PaneState) {
    if pane.component == crate::chat::NAME
        && let Some(saved) = pane.state.as_object_mut()
    {
        saved.remove(crate::chat::UNSENT);
    }
}

/// `state`'s panes that ran a command asked about before they run it
/// again: a deploy done, or a mail sent, is not done twice because the
/// machine started again. A shell alone comes back as one, a port
/// forwarded is forwarded again, and a pane at its gate waits there for
/// what opened it.
fn ask_first(state: &mut i3tui_tiles::State) {
    for pane in state.panes.values_mut() {
        if pane.component != term::NAME {
            continue;
        }
        // What opened it opens its gate again, as the session comes back.
        if let Some(saved) = pane.state.as_object_mut() {
            saved.remove(term::ALONE);
        }
        let spawn = Spawn::from_saved(Some(&pane.state));
        if !spawn.gate
            && spawn.done_twice()
            && let Some(saved) = pane.state.as_object_mut()
        {
            saved.insert("ask".to_owned(), true.into());
        }
    }
}

/// What a session killed does with its saved layout: said by every way
/// a session is killed (`imux kill`, `kill-session`, an agent's tool),
/// never a default one of them takes unawares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KillLayout {
    /// Kept, for `new` to bring back (`imux kill --keep`).
    Keep,
    /// Forgotten: ended on purpose.
    Forget,
}

impl KillLayout {
    /// As `imux kill`'s `--keep` says.
    pub(crate) const fn kept(keep: bool) -> Self {
        if keep { Self::Keep } else { Self::Forget }
    }
}

/// What a session starts with.
pub(crate) struct Options {
    /// The process it ends with, by its ID (`--die-with`).
    pub(crate) die_with: Option<u32>,
    /// Its name.
    pub(crate) name: String,
    /// Its socket.
    pub(crate) socket: PathBuf,
    /// What its first pane runs.
    pub(crate) first: Spawn,
    /// i3tui's config.
    pub(crate) config: Config,
    /// The lines of scrollback each terminal keeps.
    pub(crate) scrollback: usize,
    /// The Rune scripts to run as it starts.
    pub(crate) scripts: Vec<PathBuf>,
    /// Where its layout is saved, and restored from: none, not kept.
    pub(crate) saved: Option<PathBuf>,
    /// Start afresh: a saved layout is forgotten, not restored.
    pub(crate) fresh: bool,
    /// Reads the config again (`reload`): the defaults and the file.
    pub(crate) reload: Box<dyn Fn(crate::BadLines) -> Result<Reloaded, String> + Send>,
    /// The config file, watched: it is read again when it changes.
    pub(crate) watch: Option<PathBuf>,
    /// The extensions to start and keep running.
    pub(crate) extensions: Vec<crate::ext::Manifest>,
    /// The view the session starts in: its first pane's.
    pub(crate) view: String,
    /// How long a pane no view shows is kept (`set $unshown_ttl 24h`):
    /// none, for ever.
    pub(crate) unshown_ttl: Option<Duration>,
    /// The proxy new panes' programs use (`set $mesh_proxy`).
    pub(crate) mesh_proxy: Option<String>,
    /// The built-ins switched off (`service finder off`).
    pub(crate) off: Vec<String>,
    /// What the config said that did not read and was left out.
    pub(crate) warnings: Vec<String>,
    /// The config's lines that did not read, left out: a notice each.
    pub(crate) skipped: Vec<String>,
}

/// Who a notice of what was said in the chat is from.
const CHAT_NOTICE: &str = "chat";

/// The most config lines left out that are said a notice each.
const MOST_SKIPPED: usize = 5;

/// What reading the config again gives.
pub(crate) struct Reloaded {
    /// i3tui's config.
    pub(crate) config: Config,
    /// The extensions.
    pub(crate) extensions: Vec<crate::ext::Manifest>,
    /// The built-ins switched off.
    pub(crate) off: Vec<String>,
    /// The lines of scrollback a terminal opened from now on keeps.
    pub(crate) scrollback: usize,
    /// How long a pane no view shows is kept.
    pub(crate) unshown_ttl: Option<Duration>,
    /// The proxy new panes' programs use (`set $mesh_proxy`).
    pub(crate) mesh_proxy: Option<String>,
    /// What the config said that did not read and was left out (a
    /// manifest, a service shadowed): said, the rest applied.
    pub(crate) warnings: Vec<String>,
    /// The config's lines that did not read, left out.
    pub(crate) skipped: Vec<String>,
}

/// The components a session opens: terminals, and the scripts' panes.
struct Parts {
    shell: Arc<Shell>,
    /// A shell started early for a pane likely to open.
    warm: crate::speculate::Warm,
}

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        // A feed shows what an extension draws, a table what a source
        // fills: theirs to open, by `pane.open`, never launched empty
        // from the picker.
        // An iterm is a terminal's way of showing: offered beside it.
        let mut names: Vec<String> = pane_kinds()
            .into_iter()
            .filter(|kind| !FED_PANES.contains(&kind.as_str()))
            .collect();
        names.insert(1.min(names.len()), crate::iterm::KIND.to_owned());
        names
    }

    fn default_name(&self) -> String {
        term::NAME.to_owned()
    }

    fn variant(&self, name: &str) -> Option<(String, serde_json::Value)> {
        // An iterm is a terminal shown another way: its pane a terminal's,
        // as every reader of one (streams, waits, layouts) takes it.
        match name {
            crate::iterm::KIND | "--iterm" => Some((
                term::NAME.to_owned(),
                serde_json::json!({ "kind": crate::iterm::KIND }),
            )),
            "--terminal" => Some((term::NAME.to_owned(), serde_json::json!({}))),
            _ => None,
        }
    }

    fn segment(&self, name: &str, pane: &i3tui_tiles::SegmentPane<'_>) -> Option<String> {
        script::segment_text(name, pane)
    }

    fn menu(&self) -> Vec<(String, Vec<i3tui_tiles::MenuEntry>)> {
        crate::shell::session_menu()
    }

    fn commands(&self) -> Vec<String> {
        let mut commands: Vec<String> = Self::host_commands()
            .iter()
            .map(|&name| name.to_owned())
            .collect();
        commands.extend(script::commands());
        commands.extend(self.registered());
        commands
    }

    fn title(&self, name: &str) -> Option<String> {
        if name == term::NAME {
            return Some("term".to_owned());
        }
        if name == crate::iterm::KIND {
            return Some("iterm".to_owned());
        }
        if name == crate::chat::NAME {
            return Some("chat".to_owned());
        }
        script::panes()
            .into_iter()
            .find(|(known, _)| known == name)
            .map(|(_, title)| title)
    }

    fn leaves(&self, line: &str) -> bool {
        line.trim() == DETACH
    }

    fn text_commands(&self) -> Vec<String> {
        [
            NOTE,
            CHAT,
            UNAME,
            STATUS,
            ME,
            MSG,
            RENAME,
            EXPORT_LAYOUT,
            IMPORT_LAYOUT,
            APPEND_LAYOUT,
        ]
        .iter()
        .map(|&name| name.to_owned())
        // An extension's too (`fleet run a,b uptime`, `agent PROMPT`).
        .chain(self.registered())
        .collect()
    }

    fn command_about(&self, name: &str) -> Option<String> {
        host_command_about(name).map(str::to_owned)
    }

    fn complete(&self, line: &str) -> Vec<(String, String)> {
        let typed = line.trim_start();
        match typed.split_once(' ') {
            Some((TRIGGER, rest)) => script::complete(TRIGGER, rest),
            _ => Vec::new(),
        }
    }

    fn last_pane(&self) -> Option<String> {
        Some("ending the session and forgetting its layout".to_owned())
    }

    fn hidden_commands(&self) -> Vec<String> {
        HIDDEN_COMMANDS
            .iter()
            .map(|&name| name.to_owned())
            .collect()
    }

    fn single(&self, name: &str) -> bool {
        name == crate::chat::NAME
    }

    fn typed_in(&self, name: &str) -> bool {
        name == crate::chat::NAME
    }

    fn describe(&self, name: &str) -> Option<String> {
        if name == term::NAME {
            Some("a new shell pane".to_owned())
        } else if name == crate::iterm::KIND {
            Some("a new shell pane, typed into from a box below".to_owned())
        } else if name == crate::chat::NAME {
            Some("the operators' chat".to_owned())
        } else {
            self.title(name).map(|_| "a script's pane".to_owned())
        }
    }

    fn create(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        if name == crate::feed::NAME {
            let named = saved.and_then(|saved| saved["name"].as_str());
            return Some(Box::new(crate::feed::Feed::new(named, &self.shell)));
        }
        if name == crate::chat::NAME {
            return Some(Box::new(crate::chat::ChatPane::new(saved, &self.shell)));
        }
        if name == crate::tutor::NAME {
            return Some(Box::new(crate::tutor::TutorPane::new(saved, &self.shell)));
        }
        if name == crate::table::NAME {
            return Some(Box::new(crate::table::TablePane::new(saved, &self.shell)));
        }
        if name == CANDLES {
            return Some(Box::new(crate::fed_widget::CandlesPane::new(
                saved,
                &self.shell,
            )));
        }
        if name == LADDER {
            return Some(Box::new(crate::fed_widget::LadderPane::new(
                saved,
                &self.shell,
            )));
        }
        if name == crate::nu::NAME {
            return Some(Box::new(crate::nu::NuPane::new(saved, &self.shell)));
        }
        if name == crate::fdc3_pane::NAME {
            return Some(Box::new(crate::fdc3_pane::ChannelsPane::new(
                saved,
                &self.shell,
            )));
        }
        if name != term::NAME {
            // Saved, but defined by no script now (one that does not run,
            // say): its place kept, drawn once they run again and define it.
            let pane = script::ScriptPane::new(name)
                .or_else(|| saved.map(|saved| script::ScriptPane::saved(name, saved)))?;
            script::emit("pane-open", name);
            return Some(Box::new(pane));
        }
        let mut spawn = Spawn::from_saved(saved).alone(saved);
        // Its note's file anew: the copy went with the editor before.
        if let Some(id) = &spawn.note
            && let Err(why) = crate::notes::Notes::default().for_editor(id)
        {
            // Deleted since: a shell in its place, never the panes closed
            // with it refused, nor its editor on an empty file.
            imux_kernel::complain!("imux: {why}");
            spawn = Spawn::default();
        }
        // A warm shell is any plain one's: an iterm's too, shown so.
        let plain = Spawn {
            iterm: false,
            ..spawn.clone()
        };
        if let Some(mut pane) = self.warm.take(&plain, &self.shell) {
            pane.set_iterm(spawn.iterm);
            script::emit("pane-open", &spawn.program());
            return Some(Box::new(pane));
        }
        match TermPane::spawn(spawn.clone(), &self.shell) {
            Ok(pane) => {
                script::emit("pane-open", &spawn.program());
                Some(Box::new(pane))
            }
            Err(why) => {
                imux_kernel::complain!("imux: {why}");
                self.shell.not_started(Some(why));
                None
            }
        }
    }

    /// A shell opened from a pane starts in that pane's folder, unless
    /// it was told where, or what to run.
    fn create_from(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
        from: Option<&dyn Component>,
    ) -> Option<Box<dyn Component>> {
        // Why another before it was not started is not this one's.
        let _ = self.shell.not_started(None);
        let shell = name == term::NAME || name == crate::nu::NAME;
        let told = saved.is_some_and(|saved| {
            !saved["cwd"].is_null()
                || saved["command"]
                    .as_array()
                    .is_some_and(|line| !line.is_empty())
        });
        if !shell || told {
            return self.create(name, saved);
        }
        let Some(cwd) = from.and_then(Component::cwd) else {
            return self.create(name, saved);
        };
        let mut saved = saved
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        saved.insert("cwd".to_owned(), crate::proto::folder::value(&cwd));
        self.warm.opened_in(cwd);
        self.create(name, Some(&saved.into()))
    }

    fn speculate(&mut self, guesses: &[(String, f64)]) {
        self.warm.speculate(guesses, &self.shell);
        if guesses
            .iter()
            .any(|(action, _)| crate::prefetch::FIND_ACTIONS.contains(&action.as_str()))
        {
            self.shell
                .find_likely
                .store(true, std::sync::atomic::Ordering::Relaxed);
            self.shell.waker.wake();
        }
    }

    fn settle(&mut self) {
        self.warm.settle(&self.shell);
    }
}

/// A view a client follows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Follow {
    /// The view.
    view: String,
    /// Whether its keys go to that view (pair work), or only watch.
    typing: bool,
}

/// The key of client `asker`'s follow question.
fn follow_key(asker: u64) -> String {
    format!("Follow:{asker}")
}

/// A request to follow a view, shown to that view's people to answer.
struct FollowAsk {
    /// The client asking, its view's name, and whether it would type.
    asker: u64,
    from: String,
    typing: bool,
}

impl i3tui_tiles::ChooserSource for FollowAsk {
    /// The asker's own: closed when they go or ask again, never
    /// another asker's question.
    fn key(&self) -> String {
        follow_key(self.asker)
    }

    fn title(&self) -> String {
        let how = if self.typing {
            "and type into it"
        } else {
            "read-only"
        };
        format!("{} asks to follow your view ({how})", self.from)
    }

    fn rows(&mut self, _: &str) -> Vec<i3tui_tiles::Choice> {
        // Refusing first: a key meant for the shell (Enter) lets no one
        // in.
        [("no", "Refuse"), ("yes", "Let them follow")]
            .into_iter()
            .map(|(id, label)| i3tui_tiles::Choice {
                id: id.to_owned(),
                label: label.to_owned(),
                note: String::new(),
                ticked: false,
                tone: i3tui_tiles::Tone::Plain,
                chip: String::new(),
            })
            .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> i3tui_tiles::Outcome {
        let yes = ids.first().is_some_and(|id| id == "yes");
        i3tui_tiles::Outcome::Host(format!(
            "{VIEW} answer {} {}",
            self.asker,
            if yes { "yes" } else { "no" }
        ))
    }
}

/// A control request whose line ran extensions' commands: answered once
/// each of them has answered.
struct Told {
    replies: mpsc::SyncSender<Reply>,
    /// How many have yet to answer.
    left: usize,
    /// What the line itself came to, and what the last command said.
    said: serde_json::Value,
    /// Why the first of them that failed did.
    failed: Option<String>,
}

impl Told {
    /// One of its commands answered.
    fn answered(&mut self, answer: &Result<serde_json::Value, String>) {
        match answer {
            Ok(serde_json::Value::Null) => {}
            Ok(said) => {
                let said = said
                    .as_str()
                    .map_or_else(|| said.to_string(), str::to_owned);
                self.said = serde_json::json!({ "said": said });
            }
            Err(why) => {
                self.failed.get_or_insert_with(|| why.clone());
            }
        }
        self.left = self.left.saturating_sub(1);
        if self.left == 0 {
            let answer = self.failed.take().map_or_else(|| Ok(self.said.take()), Err);
            let _ = self.replies.try_send(Reply::Control(answer));
        }
    }
}

/// A call the host made through the kernel, waiting for its answer.
enum Pending {
    /// A control request's: the answer goes back to it.
    Control(mpsc::SyncSender<Reply>),
    /// An extension command's run: its answer is said, and told to the
    /// request that ran it, if one did.
    Command(String, Option<Arc<std::sync::Mutex<Told>>>),
    /// A script's call (`imux::call`, a program's `call`), by the number
    /// its answer is waited for by ([`script::answer`]).
    Script(u64),
    /// The store's commands, read for an iterm's Up
    /// ([`Session::recall_commands`]).
    Recall,
}

/// A script's program's name in `:services`: its own and its number
/// (`deploy#3`), so two of one name are told apart; one word, as
/// `services stop NAME` reads it.
fn program_row_name(program: &script::ProgramRow) -> String {
    format!(
        "{}#{}",
        program.name.replace(char::is_whitespace, "-"),
        program.id
    )
}

/// Whether `name` is one of imux's own commands or i3tui's (`kill`,
/// `split`), which neither an extension (`command.register`) nor a
/// script (`imux::define`) may take: the command line would run theirs.
pub(crate) fn own_command(name: &str) -> bool {
    Parts::host_commands().contains(&name)
        || HIDDEN_COMMANDS.contains(&name)
        || i3tui_tiles::command::is_word(name)
}

/// The host's words a person never types (a script's bound key runs as
/// `rune-bind N`): read by the host all the same, so no one may take them.
/// What the host command `name` does, in a few words, as the command
/// line's menu shows it beside the name.
fn host_command_about(name: &str) -> Option<&'static str> {
    Some(match name {
        DETACH => "leave, the session runs on",
        KILL_SESSION => "end this session",
        RELOAD => "read the config again",
        RENAME => "rename this session",
        SESSIONS => "list the sessions",
        SERVICES => "start and stop services",
        TRIGGER => "trigger a script's action",
        SWITCH => "go to another session",
        NEW_SESSION => "start another session",
        POPUP => "a floating shell",
        FIND => "find a pane",
        PANES => "list the panes",
        BRING => "bring a pane here",
        REVEAL => "show a hidden pane",
        TYPED => "find what you typed",
        NOTE => "write a note",
        NOTES => "find your notes",
        CHAT => "the operators' chat",
        crate::tutor::NAME => "learn imux by doing",
        UNAME => "your name in the chat",
        STATUS => "your status in the chat",
        WHO => "who is in the chat",
        ME => "an action in the chat",
        MSG => "message one person",
        EXEC => "run a line in a pane",
        VIEW => "switch views",
        HIDE => "hide this pane",
        INSTRUMENT => "record timings on/off",
        EXPORT_LAYOUT => "write the layout to a file",
        IMPORT_LAYOUT | APPEND_LAYOUT => "add a layout from a file",
        _ => return None,
    })
}

/// `setting` is `:set`'s own step, keeping what it set: never typed.
const HIDDEN_COMMANDS: [&str; 2] = [script::BIND, SETTING];

/// Whether `name` is one word the command line reads back as written:
/// letters, digits, -, _ and . (a command's or a pane's name).
fn a_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Why `name` may not name a command an extension (`command.register`)
/// or a script (`imux::define`) adds, if it may not: one rule for both,
/// so every command added is one the command line can run.
pub(crate) fn command_name_refused(name: &str) -> Option<String> {
    let valid = a_name(name);
    if !valid {
        return Some(format!(
            "{name:?} is no command name: letters, digits, -, _ and ."
        ));
    }
    own_command(name).then(|| format!("{name} is imux's own command"))
}

/// Why `name` may not name a segment a script (`imux::segment`) or an
/// extension (`bar.set`) adds, if it may not: one word, none of i3tui's own
/// (`git`, `mode`), one rule for both.
pub(crate) fn segment_name_refused(name: &str) -> Option<String> {
    (!matches!(
        i3tui_tiles::Segment::named(name),
        Some(i3tui_tiles::Segment::Own(_))
    ))
    .then(|| format!("{name:?}: a segment is one word, none of i3tui's own"))
}

/// Why `name` may not name a kind of pane a script (`imux::pane`) adds,
/// if it may not: a word `:open NAME` reads back (letters, digits, -, _
/// and .), none of imux's own.
pub(crate) fn pane_name_refused(name: &str) -> Option<String> {
    let word = a_name(name);
    if !word {
        Some(format!(
            "{name:?} is no pane name: letters, digits, -, _ and ."
        ))
    } else if OWN_PANES.contains(&name) {
        Some(format!("{name:?} is imux's own"))
    } else {
        None
    }
}

/// The kinds of pane imux makes itself: no script's pane may take one's
/// name (`:open chat` would open imux's).
pub(crate) const OWN_PANES: [&str; 8] = [
    term::NAME,
    crate::chat::NAME,
    crate::feed::NAME,
    crate::table::NAME,
    CANDLES,
    LADDER,
    crate::nu::NAME,
    crate::fdc3_pane::NAME,
];

/// The candlestick chart's and the depth ladder's kinds of pane.
const CANDLES: &str = <crate::fed_widget::CandleFeed as crate::fed_widget::Fed>::NAME;
const LADDER: &str = <crate::fed_widget::LadderFeed as crate::fed_widget::Fed>::NAME;

/// The panes a source fills (by `pane.open` and its `feed` stream):
/// never launched empty from the picker.
const FED_PANES: [&str; 4] = [crate::feed::NAME, crate::table::NAME, CANDLES, LADDER];

/// Every kind of pane there is, imux's own then the scripts': the one list
/// `:open`, the menu and `pane.open` read.
pub(crate) fn pane_kinds() -> Vec<String> {
    let mut kinds: Vec<String> = OWN_PANES.iter().map(|&kind| kind.to_owned()).collect();
    kinds.extend(script::panes().into_iter().map(|(name, _)| name));
    kinds
}

impl Parts {
    /// The commands extensions registered, by name.
    fn registered(&self) -> Vec<String> {
        self.shell
            .commands
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|registered| registered.name.clone())
            .collect()
    }

    /// imux's own commands, which an extension may not take.
    const fn host_commands() -> &'static [&'static str] {
        &[
            DETACH,
            KILL_SESSION,
            RELOAD,
            RENAME,
            SESSIONS,
            SWITCH,
            NEW_SESSION,
            POPUP,
            FIND,
            PANES,
            BRING,
            REVEAL,
            TYPED,
            NOTE,
            NOTES,
            CHAT,
            crate::tutor::NAME,
            UNAME,
            STATUS,
            WHO,
            ME,
            MSG,
            EXEC,
            VIEW,
            HIDE,
            SERVICES,
            TRIGGER,
            INSTRUMENT,
            EXPORT_LAYOUT,
            IMPORT_LAYOUT,
            APPEND_LAYOUT,
        ]
    }
}

/// What wakes the loop.
enum Msg {
    /// A client attached, `cols` by `rows`; `replies` reaches it.
    Attach {
        id: u64,
        cols: u16,
        rows: u16,
        read_only: bool,
        view: Option<String>,
        caps: crate::caps::Caps,
        /// Its connection: its replies, how many frames wait in them, a
        /// way to close it.
        link: Link,
    },
    /// A client's terminal sent an event.
    Event { id: u64, event: Event },
    /// Client `id`'s person pasted `bytes`, too many to send.
    PasteTooLarge { id: u64, bytes: usize },
    /// A client went.
    Gone { id: u64 },
    /// Someone asked what the session is.
    Info { replies: mpsc::SyncSender<Reply> },
    /// Someone asked the session to end, its layout kept (`imux kill
    /// --keep`) or forgotten; told why not, if it is refused.
    Kill {
        layout: KillLayout,
        replies: Option<mpsc::SyncSender<Reply>>,
    },
    /// A program drives the session.
    Control {
        control: Control,
        replies: mpsc::SyncSender<Reply>,
    },
    /// The role extension token `token` gives (a token none holds: a
    /// viewer's).
    RoleOf {
        token: String,
        replies: mpsc::SyncSender<imux_kernel::Role>,
    },
    /// An extension's program drives the session, held to its role.
    ControlAs {
        control: Control,
        token: String,
        replies: mpsc::SyncSender<Reply>,
    },
    /// A pane's program wrote.
    Data,
    /// A service in another process joins: its messages go to `link`;
    /// its number comes back on `id`.
    Join {
        name: String,
        /// An extension's token: its manifest's role.
        token: Option<String>,
        link: mpsc::SyncSender<Arc<imux_kernel::FromKernel>>,
        /// The bytes its connection carries, counted as they pass.
        traffic: Arc<crate::host::Traffic>,
        /// Its number, or why it was refused.
        id: mpsc::SyncSender<Result<imux_kernel::ServiceId, String>>,
    },
    /// Service `id` says `message`.
    Says {
        id: imux_kernel::ServiceId,
        message: imux_kernel::ToKernel,
    },
    /// Service `id`'s connection closed.
    Left { id: imux_kernel::ServiceId },
}

impl Msg {
    /// Whether handling it may change what clients see: a question that
    /// only reads (the panes, a pane's text, the views, metrics) does
    /// not, so a program polling the session does not redraw it.
    /// Its phase's name, for [`crate::metrics::Phases`].
    const fn phase(&self) -> &'static str {
        match self {
            Self::Attach { .. } => "imux.msg.attach",
            Self::Event { .. } => "imux.msg.input",
            Self::Data => "imux.msg.data",
            Self::Control { .. } => "imux.msg.control",
            Self::Says { .. } => "imux.msg.says",
            _ => "imux.msg.other",
        }
    }

    fn changes_the_screen(&self) -> bool {
        match self {
            Self::Info { .. } | Self::RoleOf { .. } => false,
            Self::Control { control, .. } | Self::ControlAs { control, .. } => {
                !control.reads_only()
            }
            _ => true,
        }
    }
}

/// How often the Sessions list asks the other sessions again while it
/// is open: each may take [`crate::client::info`]'s two seconds to answer.
const SESSIONS_AGAIN: Duration = Duration::from_secs(2);

/// What another session said it is, as the Sessions list last heard.
#[derive(Clone)]
enum Heard {
    /// Not answered yet.
    Asking,
    /// What it said.
    Is(Info),
    /// It did not answer: not listed.
    Silent,
}

/// The other sessions as last gathered, off the session thread, in the
/// order their sockets were found.
#[derive(Default)]
struct SessionsHeard {
    sessions: Vec<(String, Heard)>,
    /// When the last gathering began.
    asked_at: Option<Instant>,
    /// Whether a gathering is running.
    asking: bool,
}

/// The running sessions, to choose one to switch to; typing a name no
/// session has starts one.
///
/// What each says it is ([`crate::client::info`]) is asked on a thread of its
/// own, never the session's: a session that hangs takes seconds to give
/// up on, and the list is read each frame. Each frame shows what was
/// heard last, asked again [`SESSIONS_AGAIN`] after.
struct Sessions {
    dir: PathBuf,
    current: String,
    heard: Arc<std::sync::Mutex<SessionsHeard>>,
    /// Wakes the loop to draw what was heard.
    waker: Waker,
}

impl Sessions {
    fn new(dir: PathBuf, current: String, waker: Waker) -> Self {
        Self {
            dir,
            current,
            heard: Arc::default(),
            waker,
        }
    }

    /// What was heard, a gathering begun when the last is old.
    fn heard(&self) -> Vec<(String, Heard)> {
        let mut heard = self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let due = heard
            .asked_at
            .is_none_or(|at| at.elapsed() >= SESSIONS_AGAIN);
        if due && !heard.asking {
            heard.asking = true;
            heard.asked_at = Some(Instant::now());
            let (dir, current) = (self.dir.clone(), self.current.clone());
            let (into, waker) = (Arc::clone(&self.heard), self.waker.clone());
            let gathering = std::thread::Builder::new()
                .name("imux-sessions".to_owned())
                .spawn(move || gather_sessions(&dir, &current, &into, &waker));
            // No thread: asked again next time.
            if gathering.is_err() {
                heard.asking = false;
            }
        }
        heard.sessions.clone()
    }
}

/// Asks each session in `dir` but `current` what it is, into `kept`:
/// the names found first, each answer as it comes, the loop woken for
/// each. A session heard before keeps what it said until it answers
/// again.
fn gather_sessions(
    dir: &Path,
    current: &str,
    kept: &std::sync::Mutex<SessionsHeard>,
    waker: &Waker,
) {
    let lock = || {
        kept.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let names = crate::paths::sessions(dir);
    {
        let mut heard = lock();
        let before = std::mem::take(&mut heard.sessions);
        heard.sessions = names
            .iter()
            .map(|name| {
                let was = before
                    .iter()
                    .find(|(seen, _)| seen == name)
                    .map_or(Heard::Asking, |(_, was)| was.clone());
                (name.clone(), was)
            })
            .collect();
    }
    waker.wake();
    for name in names.iter().filter(|name| *name != current) {
        let said = match crate::client::info(&crate::paths::socket(dir, name)) {
            Ok(info) => Heard::Is(info),
            Err(_) => Heard::Silent,
        };
        if let Some((_, heard)) = lock().sessions.iter_mut().find(|(seen, _)| seen == name) {
            *heard = said;
        }
        waker.wake();
    }
    lock().asking = false;
}

impl i3tui_tiles::ChooserSource for Sessions {
    fn title(&self) -> String {
        "Sessions".to_owned()
    }

    fn rows(&mut self, text: &str) -> Vec<i3tui_tiles::Choice> {
        // Found as every list finds: the one fuzzy matcher, best first.
        i3tui_tiles::fuzzy::filter(text.trim(), self.heard(), |(name, _)| name.as_str())
            .into_iter()
            .map(|(row, _)| row)
            .filter_map(|(name, heard)| {
                // Not this session's own: its server is the one asking.
                let note = if name == self.current {
                    "this one".to_owned()
                } else {
                    match heard {
                        Heard::Asking => "…".to_owned(),
                        Heard::Silent => return None,
                        Heard::Is(info) => {
                            let attached = if info.clients > 0 {
                                format!(", {} attached", info.clients)
                            } else {
                                String::new()
                            };
                            format!(
                                "{} {}{attached}",
                                info.panes,
                                if info.panes == 1 { "pane" } else { "panes" }
                            )
                        }
                    }
                };
                Some(i3tui_tiles::Choice {
                    id: name.clone(),
                    label: name,
                    note,
                    ticked: false,
                    tone: i3tui_tiles::Tone::Plain,
                    chip: String::new(),
                })
            })
            .collect()
    }

    fn pick(&mut self, ids: Vec<String>) -> i3tui_tiles::Outcome {
        ids.first().map_or(i3tui_tiles::Outcome::Handled, |name| {
            i3tui_tiles::Outcome::Host(format!("{SWITCH} {name}"))
        })
    }

    fn can_create(&self) -> bool {
        true
    }

    fn create(&mut self, text: &str) -> i3tui_tiles::Outcome {
        i3tui_tiles::Outcome::Host(format!("{NEW_SESSION} {}", text.trim()))
    }
}

/// Where a client's terminal writes: the bytes of a frame, taken after.
#[derive(Clone, Default)]
struct Sink(Rc<RefCell<Vec<u8>>>);

impl Sink {
    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Two Escapes at most this far apart leave INPUT.
const DOUBLE_ESCAPE: Duration = Duration::from_millis(300);

/// Whether the key pressed at `now` is the second of two Escapes, `last`
/// when the first was. A third in a row begins again; any other key
/// between them ends it.
fn second_escape(last: &mut Option<Instant>, escape: bool, now: Instant) -> bool {
    let first = last.take();
    if !escape {
        return false;
    }
    if first.is_some_and(|first| now.duration_since(first) <= DOUBLE_ESCAPE) {
        return true;
    }
    *last = Some(now);
    false
}

/// An attached client.
struct Client {
    /// When Escape was last typed into a pane, nothing typed since
    /// ([`second_escape`]).
    escaped: Option<Instant>,
    /// Its terminal's size, columns by rows.
    size: (u16, u16),
    /// Whether its terminal has the focus, as it reports (taken so until
    /// it says otherwise).
    focused: bool,
    replies: mpsc::SyncSender<Reply>,
    /// The frames in `replies` its writer has not written yet.
    unsent: Arc<AtomicUsize>,
    /// Since when it has been passed over, still writing: let go past
    /// [`STALL`].
    waited: Option<Instant>,
    /// A copy for its clipboard, kept while it is behind.
    copied: Option<Vec<u8>>,
    /// Its connection: closed when it is let go, whatever its queue.
    closer: crate::transport::Stream,
    sink: Sink,
    /// What draws for it, at its view's size.
    terminal: Terminal<CrosstermBackend<Sink>>,
    /// The size it draws at now.
    area: Rect,
    /// It only watches: its keys do nothing but detach.
    read_only: bool,
    /// The view it arranges and sees the panes in.
    view: String,
    /// Another view it follows: shown instead of its own, typed into
    /// when `typing`.
    following: Option<Follow>,
    /// What its terminal can show: each frame is made to fit.
    caps: crate::caps::Caps,
}

impl Client {
    /// A terminal drawing into `sink`, `area` large, with nothing drawn:
    /// its screen is cleared first, so the next frame draws whole.
    fn terminal(sink: &Sink, area: Rect) -> io::Result<Terminal<CrosstermBackend<Sink>>> {
        sink.0
            .borrow_mut()
            .extend_from_slice(b"\x1b[0m\x1b[H\x1b[2J");
        Terminal::with_options(
            CrosstermBackend::new(sink.clone()),
            TerminalOptions {
                viewport: Viewport::Fixed(area),
            },
        )
    }

    /// The view it shows: the one it follows, else its own.
    fn shown(&self) -> &str {
        self.following
            .as_ref()
            .map_or(self.view.as_str(), |follow| follow.view.as_str())
    }

    /// Sends `reply`: false when the client is gone or too far behind.
    /// A frame is counted until its writer has written it.
    fn send(&self, reply: Reply) -> bool {
        let frame = matches!(reply, Reply::Output(_));
        if frame {
            self.unsent.fetch_add(1, Ordering::AcqRel);
        }
        let sent = self.replies.try_send(reply).is_ok();
        if frame && !sent {
            self.unsent.fetch_sub(1, Ordering::AcqRel);
        }
        sent
    }

    /// Whether what it types reaches a pane: not when it only watches,
    /// attached so or following a view to watch it. Every way input
    /// comes in asks this one ([`Session::event`], a paste too large).
    fn may_input(&self) -> bool {
        !self.read_only && self.following.as_ref().is_none_or(|follow| follow.typing)
    }

    /// Whether a copy made in `view` goes on its terminal's clipboard: it
    /// shows that view and works in it ([`Session::copy`]).
    fn takes_copy(&self, view: &str) -> bool {
        self.shown() == view && self.may_input()
    }

    /// Whether a frame may be drawn for it now: its writer is not still
    /// busy with [`IN_FLIGHT`] of them.
    fn ready(&self) -> bool {
        self.unsent.load(Ordering::Acquire) < IN_FLIGHT
    }

    /// What was copied last sent to its clipboard, once it is ready.
    fn give_copy(&mut self) {
        if self.ready()
            && let Some(osc) = self.copied.take()
        {
            let _ = self.send(Reply::Output(osc));
        }
    }

    /// The client let go, `last` its last word: its connection closes
    /// however it stands. With `last` queued, its writer closes it after
    /// sending it; with no room for it (a client too far behind, its
    /// writer stuck on a full socket) or none to send, it is closed here,
    /// so a let-go client is never left connected, its keys unheard.
    fn close(self, last: Option<Reply>) {
        // Stalled, its writer stuck on a socket no one reads: its last
        // word would wait for ever behind the frame being written.
        let stalled = self.waited.is_some_and(|since| since.elapsed() >= STALL);
        let queued = !stalled && last.is_some_and(|last| self.send(last));
        if !queued {
            let _ = self.closer.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// The most columns a client's terminal is drawn at: past any real
/// screen's, short of a size whose screens alone would take the
/// server's memory.
const MOST_COLS: u16 = 1000;
/// The most rows a client's terminal is drawn at (see [`MOST_COLS`]).
const MOST_ROWS: u16 = 500;

/// A size a client's terminal reported, as one to draw at: a side it
/// does not know (0: a serial console, a pty just made, `docker exec`
/// before it sizes one) is a terminal's usual, never one cell that would
/// shrink every view it shares; a side past [`MOST_COLS`] or
/// [`MOST_ROWS`] is drawn at the most (a client's word is never memory
/// the server must find). Every size a client sends passes through here.
fn usable((cols, rows): (u16, u16)) -> (u16, u16) {
    (
        if cols == 0 { 80 } else { cols.min(MOST_COLS) },
        if rows == 0 { 24 } else { rows.min(MOST_ROWS) },
    )
}

/// A client's connection as the loop holds it: its replies, how many
/// frames in them wait to be written, and a way to close it.
struct Link {
    replies: mpsc::SyncSender<Reply>,
    unsent: Arc<AtomicUsize>,
    closer: crate::transport::Stream,
}

/// The extensions a session knows, and those started or stopped in it
/// over what their manifests say.
#[derive(Default)]
struct Runs {
    /// Those started, each with a token: the role a program joining with
    /// it gets.
    kept: Vec<(crate::ext::Manifest, String)>,
    /// Every extension known, running or not (imux's own among them).
    known: Vec<crate::ext::Manifest>,
    /// Extensions started (`true`) or stopped in this session
    /// (`imux NAME start`, `stop`).
    run: BTreeMap<String, bool>,
    /// The services the Rune plugins declared, joined to the kernel as
    /// the session starts.
    plugins: Vec<crate::script_service::ServiceDef>,
    /// Panes services opened as their own (`pane.open`'s `owned`): each
    /// closed when its service's connection ends ([`Session::forget`]).
    owned: Vec<(imux_kernel::ServiceId, u32)>,
    /// The service hearing the topics the scripts listen to, and those
    /// topics ([`Session::listen_topics`]).
    listening: (
        Option<imux_kernel::ServiceId>,
        std::collections::BTreeSet<String>,
    ),
    /// The scripts' tasks as the monitor was last given them: how many,
    /// how many times one was set ([`script::tasks_changed`]).
    tasks_seen: (usize, u64),
}

/// The view whose size each pane's program has, by name.
#[derive(Default)]
struct Sizers {
    /// The one the pane was last focused or typed in.
    worked_in: HashMap<i3tui_tiles::PaneId, String>,
    /// The one that sizes each pane now that several views are drawn.
    now: HashMap<i3tui_tiles::PaneId, String>,
}

/// A pane as one of the views drawn shows it.
struct Seen {
    /// Too small to use: drawn compact, its program not sized.
    small: bool,
    /// By clients that only watch.
    watched: bool,
    view: String,
}

/// The width and height a pane is drawn whole from, not compact.
const USABLE: (u16, u16) = (16, 4);

/// The session: its tree, its clients, and whether it is ending.
struct Session {
    name: String,
    manager: Manager,
    clients: BTreeMap<u64, Client>,
    /// The pane focused, as the scripts were last told.
    focused: Option<i3tui_tiles::PaneId>,
    /// Each view's size, agreed by its clients: the smallest of each side.
    areas: HashMap<String, Rect>,
    /// The views not in the manager now, by name.
    views: HashMap<String, i3tui_tiles::View>,
    /// The view in the manager now.
    active: String,
    /// The view an attach naming none comes to: the starter's.
    home: String,
    /// Whose size each pane's program has.
    sizers: Sizers,
    /// Follow requests waiting for an answer, by the client asking: the
    /// one record of consent asked for, which an answer takes away.
    pending: HashMap<u64, Follow>,
    /// Since when each pane no view shows has been so, and whether its
    /// closing was warned of.
    unshown: HashMap<i3tui_tiles::PaneId, (Instant, bool)>,
    /// How long a pane no view shows is kept: none, for ever.
    unshown_ttl: Option<Duration>,
    /// What the session costs.
    metrics: crate::metrics::Metrics,
    /// The desktop, told of notices no one is looking at.
    desktop: crate::desktop::Desktop,
    /// The notes, and when they were last looked at.
    notes: crate::notes::Notes,
    notes_at: Instant,
    /// What `find` lists, kept while the same, made early when `find`
    /// is likely.
    find: crate::prefetch::Find,
    /// The FDC3 desktop agent: channels' contexts, intents
    /// ([`crate::fdc3`], told by `fdc3_host`).
    fdc3: crate::fdc3::Desk,
    started: u64,
    ending: Option<String>,
    /// Whether a pane was open at the last turn: the session ends when
    /// the last goes, however it went (its program ended, kill, :q, the
    /// unshown panes' sweep).
    had_panes: bool,
    /// The layout as it was before panes' programs began to end (taken
    /// when the first of them ends, again past [`ENDS_GRACE`]): what a
    /// signal stopping the session soon after keeps, as the machine
    /// going down ends the programs first.
    before_ends: Option<(Instant, i3tui_tiles::State)>,
    /// When the last pane's program ended: the session ends
    /// [`ENDS_GRACE`] later, unless stopped meanwhile.
    emptied_at: Option<Instant>,
    /// Whether a signal stopped it.
    stopped: bool,
    /// The role of the service whose call runs now; none: a person.
    caller: Option<imux_kernel::Role>,
    /// Why the call running now was refused part way (a host command
    /// above its caller's role).
    refused: Option<String>,
    /// Where its layout is saved, and what keeps it there.
    saved: Option<PathBuf>,
    saver: saver::LayoutSaver,
    /// Whether the saved layout outlives the session: it was stopped
    /// (a signal, the machine going down), not ended.
    keep: bool,
    /// Its socket: renamed with the session.
    socket: PathBuf,
    /// What its terminals share: the environment they start with.
    shell: Arc<Shell>,
    /// Reads the config again.
    reload: Box<dyn Fn(crate::BadLines) -> Result<Reloaded, String>>,
    /// What a bad line does to the config read again: left out while the
    /// one in use has some left out too; one that read whole is only
    /// replaced by another that does.
    bad_lines: crate::BadLines,
    /// Whether a layout is saved under its name that did not read, left as
    /// it is ([`Start::Unsaved`]): what is said of it.
    unread: Option<Unread>,
    /// The extensions: those known, those started (each with a token:
    /// the role a program joining with it gets), those started or
    /// stopped here.
    runs: Runs,
    /// The services list while it is open, and when it was last given
    /// the services as they are.
    services_open: Option<(std::sync::Weak<crate::services::Slot>, std::time::Instant)>,
    /// The built-ins switched off.
    off: Vec<String>,
    /// The config lines the scripts added as the session started.
    script_config: Vec<String>,
    /// What did not read and was left out, to say at the turn's end
    /// with the scripts' errors ([`Session::warn`]).
    warnings: Vec<String>,
    /// The key bindings services made (`keys.bind`), in the order made,
    /// by mode and key as the config holds it (`Alt+k` and `$mod+k` one
    /// key while `$mod` is Alt): one binding a key, the last made, so a
    /// reload reads them back to what they meant live, and what it
    /// replays is bounded by the bindings, not by how often a service
    /// (one restarted, say) bound them.
    bound: BoundKeys,
    /// How many of the scripts' watched patterns the shell was given.
    watched: usize,
    /// The config file watched, and when it last changed.
    watch: Option<(PathBuf, Option<FileSeen>)>,
    /// The client that typed last in each view, gone since or not.
    typists: HashMap<String, u64>,
    /// The kernel: the session's services and the messages between them.
    kernel: imux_kernel::Kernel,
    /// How the session was at the kernel's last look.
    seen: crate::host::Seen,
    /// The tutor's lessons, while one of its panes is open.
    tutor: Option<(i3tui_tiles::PaneId, crate::tutor::Tutor)>,
    /// Control requests waiting on a service's answer, by call number.
    calls: std::collections::HashMap<u64, Pending>,
    /// Bar segments extensions set: by name, whose and what.
    segments: BTreeMap<String, (imux_kernel::ServiceId, String)>,
    /// In debug mode, where the loop's time went, for the bar.
    profile: Option<String>,
    /// The clock, as the bar shows it now.
    clock: String,
    next_call: u64,
    /// The services' programs, kept running.
    supervisor: imux_kernel::Supervisor,
    /// Sessions `new-session` is starting, off the session's thread (a
    /// server's start takes seconds): the client to switch there, when
    /// one asked, and the answer to come.
    starting: Vec<(Option<u64>, Starting)>,
}

/// A session `new-session` is starting: its name once it answers, or why
/// not.
type Starting = mpsc::Receiver<Result<String, String>>;

impl Session {
    /// The size view `view`'s clients agree on: the smallest of each side.
    /// A client that only watches (`attach -r`, a viewer's extension)
    /// sizes nothing while one that takes part is there: it sees the
    /// view cropped, as a follower does, never shrinking the person's
    /// panes. A view with none of its own there is its followers', all of
    /// them: never each one's in turn, its panes resized at every frame.
    fn agreed(&self, view: &str) -> Option<Rect> {
        let own = |client: &Client| client.view == view && client.following.is_none();
        let theirs = self.clients.values().any(own);
        let on = |client: &&Client| {
            if theirs {
                own(client)
            } else {
                client.shown() == view
            }
        };
        let watching_only = !self
            .clients
            .values()
            .any(|client| on(&client) && !client.read_only);
        let sizes = || {
            self.clients
                .values()
                .filter(|client| on(client) && (watching_only || !client.read_only))
                .map(|client| client.size)
        };
        let cols = sizes().map(|size| size.0).min()?;
        let rows = sizes().map(|size| size.1).min()?;
        Some(Rect::new(0, 0, cols, rows))
    }

    /// Sizes each view to its clients, a view's clients redrawn whole when
    /// that changes it.
    fn fit(&mut self) {
        let views: std::collections::BTreeSet<String> = self
            .clients
            .values()
            .map(|client| client.shown().to_owned())
            .collect();
        self.areas.retain(|view, _| views.contains(view));
        for view in views {
            if let Some(area) = self.agreed(&view) {
                self.areas.insert(view, area);
            }
        }
        // Each client draws at the size of the view it shows, cropped to
        // its own (a follower smaller than the view it follows sees its
        // top left, never frames bigger than its terminal).
        // One whose terminal cannot be made at its size is let go as any
        // client goes (told, the scripts and services too): a client is
        // taken away only by let_go.
        let mut failed = Vec::new();
        for (id, client) in &mut self.clients {
            let (cols, rows) = client.size;
            let own = Rect::new(0, 0, cols, rows);
            let area = self
                .areas
                .get(client.shown())
                .map_or(own, |area| area.intersection(own));
            if area == client.area {
                continue;
            }
            client.area = area;
            match Client::terminal(&client.sink, area) {
                Ok(terminal) => client.terminal = terminal,
                Err(err) => failed.push((*id, err.to_string())),
            }
        }
        if !failed.is_empty() {
            for (id, err) in failed {
                self.let_go(id, Some(self.parting(&format!("the terminal: {err}"))));
            }
            // The views it shared are sized again without it.
            self.fit();
        }
    }

    /// The view a call names (`view`) entered, for it to act in: one
    /// that is not there is an error, never the call acted out in
    /// another.
    fn enter_named(&mut self, params: &serde_json::Value) -> Result<(), String> {
        match imux_kernel::params::text(params, VIEW)? {
            None => Ok(()),
            Some(view) if self.active == view || self.views.contains_key(&view) => {
                self.enter(&view);
                Ok(())
            }
            Some(view) => Err(format!("{view}: no such view")),
        }
    }

    /// Puts view `name` in the manager (made, empty, if new), the one there
    /// kept by its name.
    fn enter(&mut self, name: &str) {
        if self.active == name {
            return;
        }
        let mut view = self
            .views
            .remove(name)
            .unwrap_or_else(|| self.manager.new_view());
        self.manager.swap_view(&mut view);
        let left = std::mem::replace(&mut self.active, name.to_owned());
        self.views.insert(left, view);
        // What the others show, for a kill here never to end it.
        let views: Vec<&i3tui_tiles::View> = self.views.values().collect();
        self.manager.shown_elsewhere(&views);
    }

    /// `view leave`: client `by` back in its own view, where it is told.
    fn view_leave(&mut self, by: Option<u64>) -> Result<String, String> {
        let id = by.ok_or("view leave: from a client")?;
        if let Some(client) = self.clients.get_mut(&id) {
            client.following = None;
            let own = client.view.clone();
            self.enter(&own);
        }
        self.areas.clear();
        self.fit();
        Ok("back in your own view".to_owned())
    }

    /// `view follow NAME [type]`, `view copy NAME`, `view leave`, `view
    /// answer CLIENT yes|no`: client `by` follows, copies or leaves another
    /// view, or a followed view's person answers.
    fn view_command(&mut self, by: Option<u64>, rest: &str) -> Result<String, String> {
        let mut words = rest.split_whitespace();
        let verb = words.next().unwrap_or_default();
        let name = words.next().unwrap_or_default().to_owned();
        let own = by
            .and_then(|id| self.clients.get(&id))
            .map(|client| client.view.clone());
        let exists =
            |session: &Self, name: &str| session.active == name || session.views.contains_key(name);
        match verb {
            "follow" | "copy" if name.is_empty() => Err(format!("view {verb} NAME: which view?")),
            "follow" | "copy" if !exists(self, &name) => Err(format!("no view {name}")),
            "follow" | "copy" if own.as_deref() == Some(name.as_str()) => {
                Err("that is your own view".to_owned())
            }
            "follow" => {
                let id = by.ok_or("view follow: from a client")?;
                // An ask of theirs still open (elsewhere, or here) goes:
                // one question an asker.
                if let Some(old) = self.pending.remove(&id) {
                    self.forget_ask(&old.view, id);
                }
                let typing = words.next() == Some("type");
                let from = own.unwrap_or_default();
                // One who only looks on cannot answer.
                let mut clients = self.clients.values();
                let asked = clients.any(|client| client.view == name && !client.read_only);
                let mut clients = self.clients.values();
                let sees = |client: &Client| client.view == name && client.shown() == name;
                if asked && !clients.any(|client| sees(client) && !client.read_only) {
                    return Err(format!("{name} follows another view: ask again later"));
                }
                if asked {
                    // The followed view's people are asked first: never
                    // over what they have open (their `:` line, a y/n
                    // question), which the question would close.
                    // Then back in the asker's, where the answer is said.
                    let back = self.active.clone();
                    self.enter(&name);
                    if self.manager.overlay_open() {
                        self.enter(&back);
                        return Err(format!("{name} is busy: ask again in a moment"));
                    }
                    self.pending.insert(
                        id,
                        Follow {
                            view: name.clone(),
                            typing,
                        },
                    );
                    self.manager.choose(Box::new(FollowAsk {
                        asker: id,
                        from,
                        typing,
                    }));
                    self.enter(&back);
                    Ok(format!("asked {name} to let you follow"))
                } else {
                    self.follow(
                        id,
                        Follow {
                            view: name.clone(),
                            typing,
                        },
                    );
                    Ok(format!("following {name}"))
                }
            }
            "answer" => self.view_answer(by, &name, words.next() == Some("yes")),
            "copy" => {
                let theirs = if self.active == name {
                    self.manager.arrangement()
                } else {
                    self.views
                        .get(&name)
                        .map(i3tui_tiles::View::arrangement)
                        .unwrap_or_default()
                };
                if let Some(own) = own {
                    self.enter(&own);
                }
                self.manager.take_arrangement(theirs);
                Ok(format!("your view is arranged as {name}'s"))
            }
            "leave" => self.view_leave(by),
            _ => Err("view follow NAME [type] | copy NAME | leave".to_owned()),
        }
    }

    /// `view answer CLIENT yes|no`, from client `by`. Only an ask still
    /// open is answered, and only by someone in the view it asked, or who
    /// types in it (the question is before them too, and closed once they
    /// answer): the answer takes it away.
    fn view_answer(&mut self, by: Option<u64>, asker: &str, yes: bool) -> Result<String, String> {
        let asker: u64 = asker.parse().map_err(|_| "view answer: which client?")?;
        let client = by.and_then(|by| self.clients.get(&by));
        let open = self
            .pending
            .get(&asker)
            .filter(|open| {
                client.is_some_and(|client| {
                    client.view == open.view || client.may_input() && client.shown() == open.view
                })
            })
            .cloned()
            .ok_or_else(|| format!("view answer: client {asker} asks nothing of your view"))?;
        self.pending.remove(&asker);
        if yes {
            self.follow(asker, open);
            Ok("they follow your view".to_owned())
        } else {
            Ok("refused".to_owned())
        }
    }

    /// Whether a view a client shows has something new to draw: the one in
    /// the manager, or one swapped out (a pane only it shows, its
    /// explorer's read). One no client shows (left at a detach, or its
    /// person following another) is drawn by none, and would ask for ever.
    fn stale(&self) -> bool {
        let shown = |view: &str| self.clients.values().any(|client| client.shown() == view);
        let others = self
            .views
            .iter()
            .filter(|(name, _)| shown(name))
            .map(|(_, view)| view);
        self.manager.any_stale(shown(&self.active), others)
    }

    /// Closes client `asker`'s follow question in `view`, if it is
    /// still open there: no one asks it any more.
    fn forget_ask(&mut self, view: &str, asker: u64) {
        if self.active != view && !self.views.contains_key(view) {
            return;
        }
        let back = self.active.clone();
        self.enter(view);
        self.manager.close_chooser(&follow_key(asker));
        self.enter(&back);
    }

    /// Client `id` follows `follow`: drawn at that view's size.
    fn follow(&mut self, id: u64, follow: Follow) {
        self.pending.remove(&id);
        if let Some(client) = self.clients.get_mut(&id) {
            client.following = Some(follow);
        }
        self.areas.clear();
        self.fit();
    }

    /// Decides which of `views`, those drawn, sizes each pane: a program
    /// has one size, however many show it. Of the views that show it large
    /// enough to use, the one it was worked in last; else the one that
    /// sized it before, one someone works in before one only watched.
    /// Asked of them all before any is drawn, so that none is drawn by
    /// what another showed the frame before.
    fn share_sizes(&mut self, views: &[String]) {
        let before = std::mem::take(&mut self.sizers.now);
        if views.len() < 2 {
            return;
        }
        let compact = self.manager.config().compact;
        let mut seen: HashMap<i3tui_tiles::PaneId, Vec<Seen>> = HashMap::new();
        for view in views {
            let Some(area) = self.areas.get(view).copied() else {
                continue;
            };
            self.enter(view);
            let mut clients = self.clients.values();
            let watched = !clients.any(|client| client.shown() == view && client.may_input());
            let tree = self.manager.tree();
            for (place, area) in self.manager.shown(area) {
                // As i3tui draws them: a float is never compact, nor the
                // tiled pane with its workspace's focus.
                let small = compact
                    && (area.width < USABLE.0 || area.height < USABLE.1)
                    && tree.leaf(place).is_some()
                    && tree.workspace_of(place).and_then(|n| tree.focused_tiled(n)) != Some(place);
                let pane = self.manager.shown_pane(place);
                seen.entry(pane).or_default().push(Seen {
                    small,
                    watched,
                    view: view.clone(),
                });
            }
        }
        for (pane, views) in seen {
            let worked_in = self.sizers.worked_in.get(&pane);
            let had = before.get(&pane);
            let sizer = views.into_iter().min_by_key(|seen| {
                let view = Some(&seen.view);
                (seen.small, view != worked_in, seen.watched, view != had)
            });
            if let Some(sizer) = sizer {
                self.sizers.now.insert(pane, sizer.view);
            }
        }
    }

    /// The panes the view in the manager sizes ([`Session::share_sizes`]).
    fn sizing(&self) -> std::collections::HashSet<i3tui_tiles::PaneId> {
        let mut places = self.manager.tree().panes();
        places.retain(|place| {
            let sizer = self.sizers.now.get(&self.manager.shown_pane(*place));
            sizer.is_none_or(|view| *view == self.active)
        });
        places.into_iter().collect()
    }

    /// Where the view in the manager has pane `id`: itself or a place
    /// showing it (`y` then `p`), one on the screen before one that is not.
    fn placed(&self, id: i3tui_tiles::PaneId) -> Option<i3tui_tiles::PaneId> {
        let mut places = self.manager.tree().panes();
        places.retain(|place| self.manager.shown_pane(*place) == id);
        places
            .into_iter()
            .min_by_key(|place| (!self.manager.pane_shown(*place), *place != id))
    }

    /// The workspace pane `id` is on, itself or a place showing it.
    fn workspace_of(&self, id: i3tui_tiles::PaneId) -> Option<u16> {
        self.manager.tree().workspace_of(self.placed(id)?)
    }

    /// Whether pane `id`, or a place showing it, is on the screen.
    fn on_screen(&self, id: i3tui_tiles::PaneId) -> bool {
        self.placed(id)
            .is_some_and(|place| self.manager.pane_shown(place))
    }

    /// Whether `view` has pane `id`, itself or a place showing it.
    fn has(&self, view: &i3tui_tiles::View, id: i3tui_tiles::PaneId) -> bool {
        let mut places = view.tree().panes().into_iter();
        places.any(|place| self.manager.shown_pane(place) == id)
    }

    /// The views that show pane `id`, by name.
    fn views_of(&self, id: i3tui_tiles::PaneId) -> Vec<String> {
        let mut views: Vec<String> = self
            .views
            .iter()
            .filter(|(_, view)| self.has(view, id))
            .map(|(name, _)| name.clone())
            .collect();
        if self.placed(id).is_some() {
            views.push(self.active.clone());
        }
        views.sort();
        views
    }

    fn attach(
        &mut self,
        id: u64,
        (cols, rows): (u16, u16),
        (read_only, view): (bool, Option<String>),
        caps: crate::caps::Caps,
        link: Link,
    ) {
        let Link {
            replies,
            closer,
            unsent,
        } = link;
        let view = view.unwrap_or_else(|| self.home.clone());
        let known = view == self.active || self.views.contains_key(&view);
        // A new view's name is a word the :view commands can name (one a
        // saved layout already has, from an older build, is let be); one
        // only watching changes nothing, so makes no view.
        let refused = if !known && !crate::paths::valid_name(&view) {
            Some(format!(
                "view {view:?}: a name is letters, digits, -, _ and ., up to 64"
            ))
        } else if read_only && !known {
            Some(format!("no view {view} to watch: `imux views` lists them"))
        } else {
            None
        };
        if let Some(why) = refused {
            let _ = replies.try_send(self.parting(&why));
            return;
        }
        // A view new to the session starts with a shell of its own; the
        // other views' panes are a search away.
        if !known {
            self.enter(&view);
            let first = Spawn {
                iterm: self.iterm_by_default(),
                ..Spawn::default()
            };
            let _ = self.manager.open_saved(term::NAME, &first.to_saved());
        }
        let sink = Sink::default();
        let (cols, rows) = usable((cols, rows));
        let area = Rect::new(0, 0, cols, rows);
        let terminal = match Client::terminal(&sink, area) {
            Ok(terminal) => terminal,
            Err(err) => {
                // Never attached: told so, not left waiting.
                let _ = replies.try_send(self.parting(&format!("the terminal: {err}")));
                return;
            }
        };
        self.clients.insert(
            id,
            Client {
                escaped: None,
                size: (cols, rows),
                focused: true,
                replies,
                unsent,
                waited: None,
                copied: None,
                closer,
                sink,
                terminal,
                // Unset: its first frame is drawn whole.
                area: Rect::default(),
                read_only,
                view: view.clone(),
                following: None,
                caps,
            },
        );
        self.fit();
        self.note_presence();
        script::emit("attach", &self.clients.len().to_string());
        if self.kernel.heard("client.attached") {
            let clients = self.clients.len();
            self.publish(
                "client.attached",
                serde_json::json!({ "clients": clients }),
                None,
            );
        }
    }

    /// What a client let go is told: why, and the session's name as it is
    /// now, which may not be the one attached to.
    fn parting(&self, why: &str) -> Reply {
        Reply::Exit(format!("{why} (session {})", self.name))
    }

    /// Lets client `id` go, telling it why.
    fn detach(&mut self, id: u64, why: &str) {
        self.let_go(id, Some(self.parting(why)));
        self.fit();
    }

    /// Whether anyone is there, for the panes' use: a client whose
    /// terminal has the focus.
    fn note_presence(&mut self) {
        // A client that only watches (`attach -r`) is no one using it.
        let away = !self
            .clients
            .values()
            .any(|client| client.focused && !client.read_only);
        self.manager.set_away(away);
    }

    /// Takes client `id` away, sending it `last` first, and tells the
    /// scripts and the services: however it goes (detached, gone of
    /// itself, switched to another session). Whether it was there.
    fn let_go(&mut self, id: u64, last: Option<Reply>) -> bool {
        if let Some(asked) = self.pending.remove(&id) {
            // No one left to answer: the question goes too.
            self.forget_ask(&asked.view, id);
        }
        let Some(client) = self.clients.remove(&id) else {
            return false;
        };
        client.close(last);
        self.note_presence();
        script::emit("detach", &self.clients.len().to_string());
        if self.kernel.heard("client.detached") {
            let clients = self.clients.len();
            self.publish(
                "client.detached",
                serde_json::json!({ "clients": clients }),
                None,
            );
        }
        true
    }

    /// Hands `event` from client `id` to the tree.
    /// Client `id`'s paste of `bytes` was too large to send: said, in
    /// the session's words, where its person looks (the view it is
    /// shown), unless it could not have pasted (watching only).
    fn paste_too_large(&mut self, id: u64, bytes: usize) {
        let Some(client) = self.clients.get(&id).filter(|client| client.may_input()) else {
            return;
        };
        let view = client.shown().to_owned();
        self.enter(&view);
        self.manager.say(format!(
            "nothing pasted: {} MiB, past the {} MiB a paste may be",
            bytes.div_ceil(1024 * 1024),
            proto::PASTE_MOST / (1024 * 1024)
        ));
    }

    fn event(&mut self, id: u64, event: Event) {
        self.metrics.input();
        let handed = match event {
            Event::Resize(cols, rows) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.size = usable((cols, rows));
                }
                self.fit();
                return;
            }
            Event::Key(key) if key.kind == KeyEventKind::Release => return,
            // As its system's terminal meant it (a Mac's Option, when
            // `option_as_alt` and the key it makes is bound now).
            Event::Key(key) => {
                self.typist(id);
                let config = self.manager.config();
                let os = self
                    .clients
                    .get(&id)
                    .map_or(crate::caps::Os::Nix, |client| client.caps.os(config));
                let mode = self.manager.mode();
                let bound = |pressed: &ratatui::crossterm::event::KeyEvent| {
                    i3tui_tiles::input::chord(pressed).is_some_and(|chord| {
                        let chord = match config.modkey {
                            i3tui_tiles::ModKey::Alt if chord.alt => i3tui_tiles::Chord {
                                alt: false,
                                ..chord
                            }
                            .under_mod(),
                            _ => chord,
                        };
                        config.mode_binding(mode, &chord).is_some()
                    })
                };
                i3tui_tiles::Event::Key(crate::os_keys::read(os, config.option_as_alt, key, bound))
            }
            Event::Mouse(mouse) => {
                use ratatui::crossterm::event::MouseEventKind as Kind;
                // A press or a turn of the wheel is a key too.
                if matches!(
                    mouse.kind,
                    Kind::Down(_) | Kind::ScrollUp | Kind::ScrollDown
                ) {
                    self.typist(id);
                }
                i3tui_tiles::Event::Mouse(mouse)
            }
            Event::Paste(text) => i3tui_tiles::Event::Paste(text),
            Event::FocusGained | Event::FocusLost => {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.focused = matches!(event, Event::FocusGained);
                }
                self.note_presence();
                return;
            }
        };
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        // One that only watches: its Escape or `q` is its way out, as its
        // help says (attached to watch: let go; following to watch: back
        // to its own view); nothing else it sends reaches a pane.
        if !client.may_input() {
            let out = matches!(
                &handed,
                i3tui_tiles::Event::Key(key) if matches!(
                    key.code,
                    ratatui::crossterm::event::KeyCode::Esc
                        | ratatui::crossterm::event::KeyCode::Char('q')
                )
            );
            if out && client.read_only {
                self.detach(id, "detached");
            } else if out {
                let _ = self.view_command(Some(id), "leave");
            }
            return;
        }
        // Typed into the view it shows: one it follows to type, else its own.
        let view = client.shown().to_owned();
        self.enter(&view);
        // Escape twice leaves INPUT, for the terminals whose $mod+Escape
        // arrives as Escape alone: the program has had the first. Not where
        // INPUT is home (`keys simple`): there is nowhere to go, and both
        // are the program's.
        let typing = self.manager.mode() == INPUT
            && self.manager.config().home != INPUT
            && !self.manager.overlay_open();
        let escape = typing
            && matches!(
                &handed,
                i3tui_tiles::Event::Key(key)
                    if key.code == ratatui::crossterm::event::KeyCode::Esc && key.modifiers.is_empty()
            );
        // The mouse moved between them is nothing typed.
        let mouse = matches!(&handed, i3tui_tiles::Event::Mouse(_));
        let twice = self
            .clients
            .get_mut(&id)
            .filter(|_| !mouse)
            .is_some_and(|client| second_escape(&mut client.escaped, escape, Instant::now()));
        let effects = if twice {
            self.manager.command("mode \"home\"").unwrap_or_default()
        } else {
            self.manager.update(handed)
        };
        // The pane worked in takes this view's size.
        if let Some(focused) = self.focused_pane() {
            self.sizers.worked_in.insert(focused, self.active.clone());
        }
        self.effects(Some(id), effects);
    }

    /// Client `id`'s key or press, about to be read: in the mode of the
    /// view it types into, not the view swapped in last (another
    /// client's), and another's key waiting there ended first.
    fn typist(&mut self, id: u64) {
        let Some(view) = self
            .clients
            .get(&id)
            .filter(|client| client.may_input())
            .map(|client| client.shown().to_owned())
        else {
            return;
        };
        self.enter(&view);
        let waits = !self.manager.pending_keys().is_empty();
        let before = self.typists.insert(view, id);
        self.end_waiting_key(before.filter(|before| waits && *before != id));
    }

    /// Ends the wait of a key client `theirs` typed, before another's: what
    /// it runs is its own client's.
    fn end_waiting_key(&mut self, theirs: Option<u64>) {
        if theirs.is_some() {
            let effects = self.manager.end_waiting_keys();
            self.effects(theirs, effects);
        }
    }

    /// Does what i3tui asked of the host, after client `by`'s key (none: a
    /// script's or a program's command).
    fn effects(&mut self, by: Option<u64>, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                // `exit` and `qa` leave, as detach does: the session runs
                // on, and only kill-session ends it. An admin's, as detach
                // is: from a call below it they do nothing.
                Effect::Exit => {
                    if let Some(role) = self.caller
                        && let Err(why) = may_run_parsed(role, &i3tui_tiles::Command::Exit)
                    {
                        self.refused = Some(why);
                        continue;
                    }
                    self.host(by, DETACH);
                }
                Effect::Copy(text) => {
                    self.copy(&text);
                    if let Some(line) = self.shell.takes_tiling() {
                        let _ = self.reveal(line.trim_start_matches(REVEAL).trim());
                    }
                }
                Effect::Host(line) => {
                    // A person's key ran it: what it opens takes the focus.
                    self.manager.set_person(by.is_some());
                    self.host(by, &line);
                    self.manager.set_person(false);
                }
                _ => {}
            }
        }
    }

    /// Runs one of imux's own commands, typed by client `by` (none: every
    /// client is meant).
    /// `instrument [on|off]`: the architecture's spans recorded and
    /// published, or not; alone, the other way from how it is.
    fn instrument(&mut self, line: &str) {
        let words: Vec<&str> = line.split_whitespace().skip(1).collect();
        let on = match words.as_slice() {
            ["on"] => true,
            ["off"] => false,
            [] => !i3tui_tiles::trace::on(),
            _ => {
                let other = words.join(" ");
                self.manager
                    .fail(format!("instrument is on or off, not {other}"));
                return;
            }
        };
        i3tui_tiles::trace::set_on(on);
        self.manager.say(if on {
            "instrumentation on: its spans published as perf.spans"
        } else {
            "instrumentation off"
        });
    }

    fn host(&mut self, by: Option<u64>, line: &str) {
        // No line in the span: a command's arguments are a person's text
        // (`pane send …`); the command run under it says its action.
        let _span = i3tui_tiles::trace::span("imux.host");
        self.host_line(by, line);
    }

    /// Runs `line` if it is a command a script or an extension added:
    /// whether it was one (a script's bound key gone since fails).
    fn added_command(&mut self, line: &str) -> bool {
        // A script's command runs as the line's caller: what it asks for
        // is held to that role, however late it is done.
        match script::host(line, self.caller) {
            Some(Ok(())) => true,
            Some(Err(why)) => {
                self.manager.fail(why);
                true
            }
            None => self.extension_command(line),
        }
    }

    /// `sessions`: the sessions listed, the one picked gone to.
    fn choose_session(&mut self) {
        let list = Sessions::new(self.dir(), self.name.clone(), self.shell.waker.clone());
        self.manager.choose(Box::new(list));
    }

    /// Runs host command `line`, from client `by`.
    fn host_line(&mut self, by: Option<u64>, line: &str) {
        // What only an admin's call does (`session.rename`, `.reload`),
        // a service below it does not do by a command line either.
        if let Some(role) = self.caller
            && let Err(why) = may_run(role, line)
        {
            self.refused = Some(why);
            return;
        }
        if self.added_command(line) {
            return;
        }
        match line.trim() {
            line if line.split_whitespace().next() == Some(INSTRUMENT) => self.instrument(line),
            line if line.split_whitespace().next() == Some(SETTING) => self.keep_setting(line),
            line if line.starts_with(EDIT) => self.edit_held(line, by.is_some()),
            DETACH => {
                let ids: Vec<u64> = match by {
                    Some(id) => vec![id],
                    None => self.clients.keys().copied().collect(),
                };
                for id in ids {
                    self.detach(id, "detached");
                }
            }
            KILL_SESSION => {
                let _ = self.kill(KillLayout::Forget);
            }
            RELOAD => {
                let said = match self.reload(true) {
                    Ok(said) => said,
                    Err(why) => {
                        self.manager.fail(why);
                        return;
                    }
                };
                self.manager.say(said);
            }
            HIDE => self.hide_here(),
            FIND if self.switched_off("finder") => {}
            SESSIONS if self.switched_off("sessions") => {}
            FIND => {
                let finder = crate::find::Finder::new(self.findings());
                self.manager.choose(Box::new(finder));
            }
            SESSIONS => self.choose_session(),
            line => {
                let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
                let rest = rest.trim();
                let said = match word {
                    RENAME => self
                        .rename(rest)
                        .map(|()| format!("the session is {} now", self.name)),
                    SWITCH => self.switch(by, rest),
                    REVEAL => self.reveal(rest).map(|()| String::new()),
                    FIND if self.switched_off("finder") => Ok(String::new()),
                    FIND if rest == PANES => {
                        let finder = crate::find::PaneFinder::new(self.pane_findings());
                        self.manager.choose(Box::new(finder));
                        Ok(String::new())
                    }
                    PANES if self.switched_off("panes") => Ok(String::new()),
                    PANES => {
                        let list = crate::status::Panes::new(self.rows(), rest == BRING);
                        self.manager.choose(Box::new(list));
                        Ok(String::new())
                    }
                    BRING => self.bring(rest),
                    TYPED => self.typed_command(rest),
                    NOTE => self.note_command(rest),
                    NOTES => self.notes_finder(),
                    crate::tutor::NAME => self.tutor_command(rest),
                    CHAT | UNAME | STATUS | WHO | ME | MSG => self.chat_command(word, rest),
                    VIEW => self.view_command(by, rest),
                    SERVICES => self.services_command(rest),
                    TRIGGER => self.trigger_command(rest),
                    NEW_SESSION => self.new_session(by, rest),
                    EXEC => self.exec(rest),
                    EXPORT_LAYOUT | IMPORT_LAYOUT | APPEND_LAYOUT => self.layout_file(word, rest),
                    POPUP => {
                        let spawn = if rest.is_empty() {
                            Ok(Spawn::default())
                        } else {
                            self.spawn_here(rest)
                        };
                        spawn
                            .and_then(|spawn| self.pop_up(&spawn))
                            .map(|_| String::new())
                    }
                    // Claimed as the host's, never left unsaid.
                    FIND => Err(format!("{FIND} takes nothing, or {PANES}")),
                    DETACH | KILL_SESSION | RELOAD | HIDE | SESSIONS => {
                        Err(format!("{word} takes nothing after it"))
                    }
                    _ => Err(i3tui_tiles::command::CommandError(line.to_owned()).to_string()),
                };
                match said {
                    Ok(said) if said.is_empty() => {}
                    Ok(said) => self.manager.say(said),
                    // Said, and the caller that ran it told it failed.
                    Err(why) => self.manager.fail(why),
                }
            }
        }
    }

    /// As time passes: a mode with a timeout ends, an overlay with
    /// something to do by now does it (a timer done runs its line).
    /// Whether anything changed.
    fn tick(&mut self) -> bool {
        self.shell.drop_scratch();
        self.refresh_services();
        let started = self.started();
        // Every client's view keeps time, not only the last one used: a
        // `]` half typed elsewhere runs its own binding when it waits.
        let mut changed = false;
        let waiting: Vec<String> = self
            .views
            .iter()
            .filter(|(_, view)| self.manager.view_waits(view))
            .map(|(name, _)| name.clone())
            .collect();
        if !waiting.is_empty() {
            let active = self.active.clone();
            for name in waiting {
                self.enter(&name);
                let (ticked, effects) = self.manager.tick_view();
                self.due_effects(effects);
                changed |= ticked;
            }
            self.enter(&active);
        }
        let expired = self.manager.expire_mode() || changed;
        let (ticked, effects) = self.manager.tick();
        self.due_effects(effects);
        expired || ticked || started
    }

    /// Does what came due with time in the view in (a key that waited for
    /// another, a timer's line): a key's is that of whoever typed there last
    /// (gone since: nobody's), never everyone's.
    fn due_effects(&mut self, effects: Vec<Effect>) {
        let typist = self.typists.get(&self.active).copied();
        for effect in effects {
            // `exec` is what a timer runs: what it opens takes no focus.
            let runs = matches!(&effect, Effect::Host(line) if line.starts_with("exec "));
            self.effects(typist.filter(|_| !runs), vec![effect]);
        }
    }

    /// `exec LINE`: `LINE` (its quotes taken off) run by the shell in a
    /// pane of its own, as i3's exec opens a window.
    fn exec(&mut self, line: &str) -> Result<String, String> {
        let line = exec_line(line);
        if line.trim().is_empty() {
            return Err("exec: what to run".to_owned());
        }
        let spawn = self.spawn_here(line)?;
        self.manager
            .open_saved(term::NAME, &spawn.to_saved())
            .map(|_| String::new())
            .ok_or_else(|| format!("exec: {}", self.not_opened()))
    }

    /// `line` run by the shell where the focused pane runs: on its host
    /// over ssh, else in its directory.
    fn spawn_here(&self, line: &str) -> Result<Spawn, String> {
        let focused = self.manager.tree().focused();
        let remote = focused.and_then(|id| self.manager.pane_remote(id));
        Ok(match remote {
            // ssh as the pane's was run, its user, port and options kept.
            Some(mut command) => Spawn {
                command: {
                    command.insert(1, "-t".to_owned());
                    command.push(line.to_owned());
                    command
                },
                ..Spawn::default()
            },
            None => Spawn {
                command: crate::shell::script(line),
                cwd: self.folder_of(focused)?,
                ..Spawn::default()
            },
        })
    }

    /// The folder pane `id` is in, for a command to run in: refused when
    /// it was deleted, never run elsewhere (the terminal would start it
    /// in the home folder).
    fn folder_of(&self, id: Option<i3tui_tiles::PaneId>) -> Result<Option<PathBuf>, String> {
        let cwd = id.and_then(|id| self.manager.pane_cwd(id));
        folder(cwd)
    }

    /// The panes as the pane search lists them, in the tree's order:
    /// each one's program, folder and screen.
    fn pane_findings(&self) -> Vec<crate::find::PaneEntry> {
        self.manager
            .all_panes()
            .into_iter()
            .map(|id| {
                let report = self.manager.pane_report(id);
                let said = |key: &str| {
                    report
                        .as_ref()
                        .and_then(|report| report.get(key))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                };
                let dir = self
                    .manager
                    .pane_cwd(id)
                    .map(|dir| dir.display().to_string())
                    .or_else(|| said("cwd"))
                    .map(|dir| home_short(&dir))
                    .unwrap_or_default();
                let title = self.manager.pane_title(id).unwrap_or_default();
                crate::find::PaneEntry {
                    pane: id.get(),
                    name: self.manager.pane_name(id),
                    program: said("running")
                        .or_else(|| said("program"))
                        .unwrap_or_else(|| title.clone()),
                    title,
                    workspace: self.workspace_of(id).unwrap_or(0),
                    dir,
                    used: self.manager.pane_usage(id),
                    screen: self
                        .manager
                        .pane_text(id, 0)
                        .map(|text| text.lines().map(str::to_owned).collect())
                        .unwrap_or_default(),
                }
            })
            .collect()
    }

    /// What the finder searches: the panes, each terminal's output, and
    /// the shell's history.
    fn findings(&mut self) -> Vec<crate::find::Entry> {
        use crate::find::{Entry, Found};
        let began = Instant::now();
        // The most used first: the order of equal matches.
        let mut panes = self.manager.all_panes();
        panes.sort_by(|a, b| {
            self.manager
                .pane_usage(*b)
                .total_cmp(&self.manager.pane_usage(*a))
        });
        let mut entries: Vec<Entry> = panes
            .iter()
            .map(|&id| {
                let name = self.manager.pane_name(id);
                let title = self.manager.pane_title(id).unwrap_or_default();
                // The title its program set: shown, and searched.
                let note = crate::find::pane_note(
                    &name,
                    &title,
                    id.get(),
                    self.workspace_of(id).unwrap_or(0),
                );
                Entry {
                    found: Found::Pane(id.get()),
                    text: name,
                    note,
                }
            })
            .collect();
        // Each pane's lines, and the history: kept while the same.
        let (mut kept_n, mut read_n) = (0u32, 0u32);
        let mut count = |kept: bool| {
            if kept {
                kept_n += 1;
            } else {
                read_n += 1;
            }
        };
        for &id in &panes {
            let title = self.manager.pane_title(id).unwrap_or_default();
            let key = self.manager.pane_text_key(id);
            let manager = &self.manager;
            let (lines, kept) = self
                .find
                .outputs
                .lines(id.get(), key, &title, || manager.pane_text(id, usize::MAX));
            count(kept);
            entries.extend(lines);
        }
        let numbers: Vec<u32> = panes.iter().map(|id| id.get()).collect();
        self.find.outputs.keep_only(&numbers);
        let (history, kept) = self.find.history.entries();
        count(kept);
        entries.extend(history);
        let ms = u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX);
        let prefetched = std::mem::take(&mut self.find.prefetched);
        let mut stats = self
            .shell
            .speculation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        stats.found(kept_n, read_n, prefetched, ms);
        entries
    }

    /// When `find` is a likely next action (speculation): the history
    /// read on a thread of its own, the panes whose lines changed queued;
    /// then each turn, one queued pane's lines made, so a key never waits
    /// for more than one.
    fn tell_prefetch(&mut self) {
        if self
            .shell
            .find_likely
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            let started = self.find.history.prefetch();
            let stale: Vec<u32> = self
                .manager
                .all_panes()
                .into_iter()
                .filter(|&id| {
                    let title = self.manager.pane_title(id).unwrap_or_default();
                    !self
                        .find
                        .outputs
                        .fresh(id.get(), self.manager.pane_text_key(id), &title)
                })
                .map(i3tui_tiles::PaneId::get)
                .collect();
            if started || !stale.is_empty() {
                self.find.prefetched = true;
                let mut stats = self
                    .shell
                    .speculation
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                stats.finds_prefetched += 1;
            }
            self.find.outputs.queue(stale);
        }
        let Some(pane) = self.find.outputs.next_queued() else {
            return;
        };
        let Some(id) = self
            .manager
            .all_panes()
            .into_iter()
            .find(|id| id.get() == pane)
        else {
            return;
        };
        let _span = i3tui_tiles::trace::span("imux.prefetch.pane");
        let title = self.manager.pane_title(id).unwrap_or_default();
        let key = self.manager.pane_text_key(id);
        let manager = &self.manager;
        let _ = self
            .find
            .outputs
            .lines(pane, key, &title, || manager.pane_text(id, usize::MAX));
        // The next pane the next turn, the loop woken for it.
        if self.find.outputs.has_queued() {
            self.shell.waker.wake();
        }
    }

    /// `hide`: the focused pane out of this view only; it runs on, and
    /// stays in the other views that show it.
    fn hide_here(&mut self) {
        if let Some(id) = self.manager.tree().focused()
            && self.manager.hide_pane(id)
        {
            let elsewhere = self.views.values().any(|view| view.shows(id));
            self.manager.say(if elsewhere {
                format!("pane {id} hidden here; other views show it")
            } else {
                let key = "host panes"
                    .parse::<i3tui_tiles::Command>()
                    .ok()
                    .and_then(|panes| self.manager.key_of(&panes))
                    .unwrap_or_else(|| ":panes".to_owned());
                format!("pane {id} hidden: it runs on, findable ({key})")
            });
        }
    }

    /// The notes saved and taken away since the folder was last looked
    /// at (each second), published for the store; the config's editor
    /// and `iterm_editor` kept for the panes that open from now on.
    fn tell_notes(&mut self) {
        if self.notes_at.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.notes_at = Instant::now();
        share_editors(self.manager.config(), &self.shell);
        // The changes only: a store reads every note when it comes
        // (note.list whole), so no one else is told them all again.
        self.notes_found();
        self.notes.editors_open(&self.manager.all_panes());
        let (saved, gone) = self.notes.changes();
        if !self.kernel.heard("note.saved") && !self.kernel.heard("note.deleted") {
            return;
        }
        for note in saved {
            self.publish("note.saved", serde_json::json!(note), None);
        }
        for id in gone {
            self.publish("note.deleted", serde_json::json!({ "id": id }), None);
        }
    }

    /// The editors of notes in panes made again (an undo, a session
    /// brought back), each known by its note's name as one just opened is.
    fn notes_found(&mut self) {
        for pane in self.manager.all_panes() {
            if self.notes.editors.values().any(|open| *open == pane) {
                continue;
            }
            if let Some(id) = self
                .manager
                .pane_report(pane)
                .and_then(|report| report["note"].as_str().map(str::to_owned))
            {
                self.notes.editors.entry(id).or_insert(pane);
            }
        }
    }

    /// Note `id` in the editor, in a pane of its own: each save kept.
    fn open_note(&mut self, id: &str) -> Result<String, String> {
        self.notes_found();
        // Open already: gone to, typing into it, as the chat is.
        if let Some(&pane) = self.notes.editors.get(id)
            && self.manager.all_panes().contains(&pane)
        {
            return self
                .manager
                .type_into(pane)
                .map(|()| String::new())
                .map_err(|why| format!("note: {why}"));
        }
        let path = self.notes.for_editor(id)?;
        let title = self
            .notes
            .read(id)
            .map_or_else(|_| "new note".to_owned(), |note| note.title);
        // As the config has it now, not as last looked at.
        share_editors(self.manager.config(), &self.shell);
        let editor = self.shell.editor();
        let shown = path.display().to_string();
        let command = if cfg!(windows) {
            crate::shell::script(&format!("{editor} \"{shown}\""))
        } else {
            let mut command = crate::shell::script(&format!("{editor} \"$1\""));
            command.extend(["sh".to_owned(), shown]);
            command
        };
        let spawn = Spawn {
            command,
            cwd: path.parent().map(std::path::Path::to_path_buf),
            name: Some(format!("note · {title}")),
            note: Some(id.to_owned()),
            ..Spawn::default()
        };
        let pane = self
            .manager
            .open_saved(term::NAME, &spawn.to_saved())
            .ok_or_else(|| format!("note: the editor: {}", self.not_opened()))?;
        self.notes.editors.insert(id.to_owned(), pane);
        // An editor is typed into: INPUT, as the chat opens in.
        self.manager
            .type_into(pane)
            .map(|()| String::new())
            .map_err(|why| format!("note: {why}"))
    }

    /// `export-layout FILE`, `import-layout FILE` (`append_layout`).
    fn layout_file(&mut self, word: &str, rest: &str) -> Result<String, String> {
        if word == EXPORT_LAYOUT {
            self.export_layout(rest)
        } else {
            self.import_layout(rest)
        }
    }

    /// `export-layout FILE`: the layout (every workspace of this view,
    /// each pane's program, directory, name, description and startup
    /// script; nothing learned from using it) written to `FILE`, `~` the
    /// home folder.
    fn export_layout(&mut self, rest: &str) -> Result<String, String> {
        let path = layout_path(EXPORT_LAYOUT, rest, self.focused_cwd().as_deref())?;
        let shown = |err: std::io::Error| format!("{}: {err}", path.display());
        // What is there first, read as a layout is (a regular file, not
        // too big: never a FIFO waited on): only a layout, or nothing, is
        // written over.
        let replaceable = |there: &str| {
            if layout_or_nothing(there) {
                Ok(())
            } else {
                Err(format!("{}: {NOT_A_LAYOUT}", path.display()))
            }
        };
        if let Some(there) = read_layout_file(&path).map_err(shown)? {
            replaceable(&there)?;
        }
        let mut layout = self.manager.layout();
        shareable(&mut layout);
        let text = layout
            .to_json()
            .ok_or_else(|| "a pane saved what a layout file cannot hold".to_owned())?;
        // Whole or not at all: a write cut short leaves the file as it was.
        // Checked again on what it reads, in case it changed meanwhile; a
        // new file is 0600.
        let mut there_then = String::new();
        let written = imux_kernel::dirs::edit_theirs(&path, |there| {
            there.clone_into(&mut there_then);
            layout_or_nothing(there).then_some(text)
        })
        .map_err(shown)?;
        if !written {
            replaceable(&there_then)?;
        }
        let count = layout.panes.len();
        Ok(format!(
            "layout exported to {}: {count} pane{}",
            path.display(),
            if count == 1 { "" } else { "s" }
        ))
    }

    /// `import-layout FILE` (i3's `append_layout FILE`): a layout file's
    /// workspaces added to the free ones, the first shown, each pane
    /// started again (its startup script run).
    fn import_layout(&mut self, rest: &str) -> Result<String, String> {
        let path = layout_path(IMPORT_LAYOUT, rest, self.focused_cwd().as_deref())?;
        let text = read_layout_file(&path)
            .and_then(|text| text.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound)))
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let mut layout = i3tui_tiles::state::State::from_json(&text)
            .map_err(|why| format!("{}: {why}", path.display()))?;
        // A saved pane no script defines is kept waiting in a session's own
        // layout: in a file it is a kind misspelt, or a script not here.
        let known = |kind: &str| {
            [
                crate::iterm::KIND,
                crate::tutor::NAME,
                i3tui_tiles::STATS,
                i3tui_tiles::METRICS,
                i3tui_tiles::programs::PROGRAM,
            ]
            .contains(&kind)
                || pane_kinds().iter().any(|is| is == kind)
        };
        if let Some(pane) = layout.panes.values().find(|pane| !known(&pane.component)) {
            return Err(format!(
                "{}: no kind of pane is named {}",
                path.display(),
                pane.component
            ));
        }
        ungated(&mut layout);
        let made = self
            .manager
            .add_layout(&layout)
            .map_err(|why| format!("{}: {why}", path.display()))?;
        let list: Vec<String> = made.iter().map(u16::to_string).collect();
        Ok(format!(
            "layout imported: workspace{} {}",
            if made.len() == 1 { "" } else { "s" },
            list.join(", ")
        ))
    }

    /// `note [TITLE]`: a new note in the editor; `note open ID`;
    /// `note delete ID`; `note new TITLE`, whatever the title starts with.
    fn note_command(&mut self, rest: &str) -> Result<String, String> {
        match rest.split_once(' ').unwrap_or((rest, "")) {
            // One that is not there is refused, as `note.read` refuses
            // it, rather than made under that name.
            ("open", id) => {
                let id = id.trim();
                if id.is_empty() {
                    return Err("note open ID opens note ID".to_owned());
                }
                self.notes.read(id)?;
                self.open_note(id)
            }
            // A title that starts with open or delete is made this way.
            ("new", title) => {
                let id = self.notes.create(title)?;
                self.open_note(&id)
            }
            ("delete", id) => {
                if id.trim().is_empty() {
                    return Err("note delete ID takes note ID away".to_owned());
                }
                let title = self.notes.read(id.trim()).ok().map(|note| note.title);
                self.notes.delete(id.trim())?;
                Ok(format!("note deleted: {}", title.unwrap_or_default()))
            }
            _ => {
                let id = self.notes.create(rest)?;
                self.open_note(&id)
            }
        }
    }

    /// The chat's pane, focused (opened when there is none), in INPUT:
    /// as `open chat` does, the chat being one a session and typed in.
    fn open_chat(&mut self) -> Result<String, String> {
        match self.manager.open(Some(crate::chat::NAME)) {
            Some(_) => Ok(String::new()),
            None => Err(self.not_opened()),
        }
    }

    /// The tutor's pane, when there is one.
    fn tutor_pane(&self) -> Option<i3tui_tiles::PaneId> {
        self.manager
            .all_panes()
            .into_iter()
            .find(|&pane| self.manager.pane_component(pane) == Some(crate::tutor::NAME))
    }

    /// `tutor`: the lessons opened beside a terminal, or gone to; `tutor
    /// next`, `tutor back`, `tutor stop`.
    fn tutor_command(&mut self, rest: &str) -> Result<String, String> {
        let pane = self.tutor_pane();
        match (rest, pane) {
            // Hidden, or in another view alone: shown here again.
            ("", Some(pane)) => self.manager.bring_into_view(pane)?,
            ("", None) => {
                // A session just started is all for it; else a workspace
                // of its own, what is open left as it is.
                if self.manager.all_panes().len() != 1 {
                    self.manager
                        .command("workspace new")
                        .map_err(|err| err.to_string())?;
                }
                if self.manager.open(Some(crate::tutor::NAME)).is_none() {
                    return Err(self.not_opened());
                }
            }
            ("next" | "back" | "stop", None) => return Err("no tutor is open: tutor".to_owned()),
            ("stop", Some(pane)) => self.manager.close_pane(pane),
            (step @ ("next" | "back"), Some(pane)) => {
                // Not judged first: the line this was typed at would pass
                // for the menu opened and closed, and two lessons go by.
                if self.tutor.as_ref().is_none_or(|(of, _)| *of != pane) {
                    self.tutor_turn();
                }
                let now = self.tutor_now(pane);
                let on = step == "next";
                let moved = self
                    .tutor
                    .as_mut()
                    .is_some_and(|(_, tutor)| tutor.step(on, now));
                if moved {
                    self.tutor_shows(pane);
                } else if on {
                    self.manager.close_pane(pane);
                }
            }
            _ => return Err("tutor, tutor next, tutor back or tutor stop".to_owned()),
        }
        Ok(String::new())
    }

    /// The session as the lesson of tutor pane `pane` looks at it: none
    /// in a view without the pane, another person's.
    fn tutor_now(&self, pane: i3tui_tiles::PaneId) -> Option<crate::tutor::Now> {
        let tree = self.manager.tree();
        tree.panes()
            .contains(&pane)
            .then(|| crate::tutor::Now::of(&self.manager))
    }

    /// The lesson looked at: the next shown once it is done. Nothing
    /// while no tutor is open.
    fn tutor_turn(&mut self) {
        if self.shell.tutors.load(Ordering::Relaxed) == 0 {
            self.tutor = None;
            return;
        }
        let pane = match &self.tutor {
            Some((pane, _)) if self.manager.pane_component(*pane).is_some() => *pane,
            _ => {
                let Some(pane) = self.tutor_pane() else {
                    return;
                };
                let lesson = self
                    .manager
                    .pane_report(pane)
                    .and_then(|report| report["lesson"].as_u64())
                    .and_then(|lesson| usize::try_from(lesson).ok())
                    .unwrap_or(0);
                let simple = self.manager.config().home == INPUT;
                let now = self.tutor_now(pane);
                self.tutor = Some((
                    pane,
                    crate::tutor::Tutor::new(pane.get(), lesson, simple, now),
                ));
                self.tutor_shows(pane);
                return;
            }
        };
        let Some(now) = self.tutor_now(pane) else {
            return;
        };
        if let Some((_, tutor)) = &mut self.tutor
            && tutor.done(&now)
        {
            tutor.step(true, Some(now));
            self.tutor_shows(pane);
        }
    }

    /// The tutor's page put in its pane.
    fn tutor_shows(&mut self, pane: i3tui_tiles::PaneId) {
        if let Some((_, tutor)) = &self.tutor {
            let line = tutor.line(&self.manager, &self.name);
            self.tell_pane(pane, &line);
        }
    }

    /// `chat`, `uname NAME`, `status WORD`, `who`, `me TEXT`, `msg NAME
    /// TEXT`.
    fn chat_command(&mut self, name: &str, rest: &str) -> Result<String, String> {
        let now = crate::term::now_ms();
        let rest = rest.trim();
        if name == CHAT && rest.is_empty() {
            return self.open_chat();
        }
        let word = if name == CHAT { "" } else { name };
        self.shell.chat().command(word, rest, now)
    }

    /// The chat's presence said, its messages published, and a notice
    /// for each naming this session's person or for them alone.
    fn tell_chat(&mut self) {
        let outs = {
            let mut chat = self.shell.chat();
            chat.tick(crate::term::now_ms());
            chat.take_out()
        };
        if outs.is_empty() {
            return;
        }
        let pane = self
            .manager
            .all_panes()
            .into_iter()
            .find(|&pane| self.manager.pane_component(pane) == Some(crate::chat::NAME));
        for out in outs {
            match out {
                crate::chat::Out::Publish(topic, data) => self.publish(topic, data, None),
                crate::chat::Out::Notice(message) => {
                    let (level, title) = if message.to.is_some() {
                        (
                            i3tui_tiles::Level::Warn,
                            format!("chat: {} to you", message.name),
                        )
                    } else {
                        (i3tui_tiles::Level::Info, format!("chat: {}", message.name))
                    };
                    self.manager
                        .notify(level, Some(title), &message.text, pane, CHAT_NOTICE);
                }
            }
        }
    }

    /// `notes`: the finder over the notes.
    fn notes_finder(&mut self) -> Result<String, String> {
        let notes = self.notes.all()?;
        if notes.is_empty() {
            return Ok("no notes yet: :note TITLE writes one".to_owned());
        }
        let finder = crate::notes::Finder::new(notes, crate::term::now_ms());
        self.manager.choose(Box::new(finder));
        Ok(String::new())
    }

    /// `note.*`: the notes listed, read, written, taken away.
    fn control_notes(&mut self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match control {
            Control::NoteList { text, limit, whole } => {
                // Whole, for a store to keep only these: never an empty
                // list for a folder that cannot be read.
                if whole && self.notes.all_ids().is_none() {
                    return Err("the notes cannot be read".to_owned());
                }
                let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
                // The texts that fit in one message with room to spare.
                let mut room = imux_kernel::read::MOST_LINE / 2;
                let notes: Vec<serde_json::Value> = self
                    .notes
                    .all()?
                    .into_iter()
                    .filter(|note| {
                        let lower = note.text.to_lowercase();
                        words.iter().all(|word| lower.contains(word.as_str()))
                    })
                    .take(limit)
                    .map(|note| {
                        let lines = note.text.lines().count();
                        if whole {
                            let note = json!(note);
                            let left = room.checked_sub(note.to_string().len());
                            room = left.unwrap_or(room);
                            if left.is_some() {
                                return note;
                            }
                        }
                        json!({ "id": note.id, "title": note.title, "at_ms": note.at_ms, "lines": lines })
                    })
                    .collect();
                Ok(json!({ "notes": notes }))
            }
            Control::NoteRead { id } => {
                let note = self.notes.read(&id)?;
                Ok(json!(note))
            }
            Control::NoteSave { id, text } => {
                let id = if let Some(id) = id {
                    id
                } else {
                    self.notes.create("")?
                };
                self.notes.write(&id, &text)?;
                Ok(json!({ "id": id, "title": crate::notes::title_of(&text) }))
            }
            Control::NoteDelete { id } => {
                self.notes.delete(&id)?;
                Ok(json!({ "id": id }))
            }
            _ => Ok(json!({})),
        }
    }

    /// `chat.*`: said in the chat, read, who is in it.
    fn control_chat(&self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        let now = crate::term::now_ms();
        let mut chat = self.shell.chat();
        match control {
            Control::ChatSend { text, name, to, me } => {
                let id = chat.send(&text, me, to.as_deref(), name.as_deref(), now)?;
                Ok(json!({ "id": id }))
            }
            Control::ChatRead { limit } => Ok(json!({
                "me": chat.name(),
                "messages": chat.recent_for(
                    limit,
                    self.caller.is_none_or(|role| role >= imux_kernel::Role::Operator),
                ),
            })),
            Control::ChatWho => Ok(json!({ "me": chat.name(), "members": chat.who(now) })),
            _ => Ok(json!({})),
        }
    }

    /// `input`: the finder over the input history; `input paste N`:
    /// entry `N` pasted into the focused terminal, in INPUT, for Enter
    /// to run.
    /// `text` put back on the focused terminal's prompt, the one way every
    /// finder does it: a paste (bracketed where the program asks), so a
    /// line in it is never run before Enter; then INPUT, to edit or run it.
    /// A program that asked for no bracketed paste would take a line's end
    /// in it as Enter: only its first line is put back then, and the bar
    /// says how many were not.
    ///
    /// Into terminal `pane` when one is named (`input.replay`): the one
    /// way an API call puts text back too. A terminal in copy mode takes
    /// it, leaving copy mode as typing does; INPUT only for the focused
    /// pane, the person's.
    /// What was said of it, and the text put back (its first line
    /// alone when the rest would have run).
    fn put_back_into(
        &mut self,
        text: &str,
        pane: Option<i3tui_tiles::PaneId>,
    ) -> Result<(String, String), String> {
        let text = on_the_prompt(text);
        let focused = self.manager.tree().focused();
        let pane = pane
            .or(focused)
            .filter(|pane| self.manager.pane_takes_paste(*pane))
            .ok_or("no pane here takes a paste")?;
        // Not a terminal (no such state): nothing there runs a line.
        let bracketed = self
            .manager
            .pane_report(pane)
            .and_then(|report| report["bracketed_paste"].as_bool())
            .unwrap_or(true);
        let (text, left) = put_back_safely(text, bracketed);
        if !self.manager.paste_into(pane, text) {
            return Err("no pane here takes a paste".to_owned());
        }
        // Not taken (its program has ended): said, never as pasted.
        if let Some(why) = self.manager.take_failure() {
            return Err(why);
        }
        if Some(pane) == focused {
            self.command("mode input")?;
        }
        let said = if left > 0 {
            format!(
                "put back its first line only: the other {left} line{} would run before Enter here (the program takes no bracketed paste)",
                if left == 1 { "" } else { "s" }
            )
        } else if text.contains('\n') {
            format!("pasted {} lines", text.lines().count())
        } else {
            "pasted: Enter runs it".to_owned()
        };
        Ok((said, text.to_owned()))
    }

    fn put_back(&mut self, text: &str) -> Result<String, String> {
        self.put_back_into(text, None).map(|(said, _)| said)
    }

    fn typed_command(&mut self, rest: &str) -> Result<String, String> {
        // `input put TEXT`, TEXT a JSON string: a finder's pick put back.
        if let Some(text) = rest.trim_start().strip_prefix("put ") {
            let text: String = serde_json::from_str(text.trim())
                .map_err(|_| "input put takes its text as a JSON string".to_owned())?;
            return self.put_back(&text);
        }
        let words: Vec<&str> = rest.split_whitespace().collect();
        match words.as_slice() {
            [] => {
                // Each text once in each tab, never hidden from one by a
                // newer entry of another kind (a snippet pasted again).
                let mut entries: Vec<crate::typed::Entry> = {
                    let typed = self.shell.typed();
                    crate::typed::Kind::ALL
                        .iter()
                        .flat_map(|kind| typed.search("", Some(*kind), usize::MAX))
                        .cloned()
                        .collect()
                };
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.id));
                if entries.is_empty() {
                    return Ok(if self.manager.config().input_history {
                        "nothing typed yet: i, and type into a terminal".to_owned()
                    } else {
                        "the input history is off (input-history on keeps it)".to_owned()
                    });
                }
                let panes = panes_of_terminals(&self.manager);
                let found = entries
                    .into_iter()
                    .map(|entry| {
                        let pane = entry
                            .terminal
                            .and_then(|terminal| panes.get(&terminal))
                            .map(|pane| pane.get());
                        crate::typed_finder::Found { entry, pane }
                    })
                    .collect();
                let finder = crate::typed_finder::Finder::new(found, crate::term::now_ms());
                self.manager.choose(Box::new(finder));
                Ok(String::new())
            }
            // An iterm's Up past this session's commands: every session's,
            // as the store keeps them, read for the next Up.
            ["recall"] => {
                self.recall_commands();
                Ok(String::new())
            }
            ["paste", n] => {
                let id: u64 = n
                    .parse()
                    .map_err(|_| format!("input paste {n}: which entry?"))?;
                let text = self
                    .shell
                    .typed()
                    .entry(id)
                    .map(|entry| entry.text.clone())
                    .ok_or_else(|| format!("no input history entry {id}"))?;
                self.put_back(&text)
            }
            _ => Err("input opens the input history; input paste N pastes entry N".to_owned()),
        }
    }

    /// Shows pane `number` (`reveal 3`): focused, on its workspace; with
    /// a line of its output after (`reveal 3 error: …`), floating in the
    /// middle of the screen in copy mode on that line, until copy mode
    /// is left.
    fn reveal(&mut self, rest: &str) -> Result<(), String> {
        let (number, line) = rest.split_once(' ').unwrap_or((rest, ""));
        if number == BACK {
            self.tile(line);
            return Ok(());
        }
        // `terminal:ID`: the pane its terminal is (a table's source's).
        let id = if let Some(terminal) = number.strip_prefix("terminal:") {
            terminal
                .parse()
                .ok()
                .and_then(|terminal| self.pane_of_terminal(terminal))
                .ok_or_else(|| format!("reveal: no pane has terminal {terminal}"))?
        } else {
            let number: u32 = number
                .parse()
                .map_err(|_| format!("reveal: {number} is no pane number"))?;
            self.pane(Some(number))?
        };
        self.manager.bring_into_view(id)?;
        // Only a terminal has a copy mode to show a line in: any other
        // pane (a script's, a feed, the chat) is gone to.
        if line.is_empty() || !self.is_program(id) {
            return Ok(());
        }
        // Floated for the line only when it floats now and did not: a
        // locked pane stays where it is, and copy mode's end then floats
        // nothing back.
        let place = self.placed(id).unwrap_or(id);
        let floated_before = self.manager.tree().float(place).is_some();
        if !floated_before {
            let _ = self.command("floating toggle");
        }
        let float = !floated_before && self.manager.tree().float(place).is_some();
        self.in_pane(id, &crate::term::reveal_command(float, line))
            .map(drop)
    }

    /// The pane of terminal `id`, floated to show a line of it, tiled
    /// again: unless it was since, by hand.
    fn tile(&mut self, id: &str) {
        let pane = id.parse().ok().and_then(|id| self.pane_of_terminal(id));
        let focused = self.manager.tree().focused();
        if let Some(focused) = focused
            && Some(self.manager.shown_pane(focused)) == pane
            && self.manager.tree().float(focused).is_some()
        {
            let _ = self.command("floating back");
        }
    }

    /// Whether pane `id` is a terminal, a program running in it.
    fn is_program(&self, id: i3tui_tiles::PaneId) -> bool {
        self.manager
            .pane_report(id)
            .is_some_and(|report| report["terminal"].is_u64() && report.get("kind").is_none())
    }

    /// Every pane as the list of panes shows it.
    fn rows(&self) -> Vec<crate::status::Row> {
        let focused = self.focused_pane();
        self.manager
            .all_panes()
            .into_iter()
            .map(|id| crate::status::Row {
                views: self.views_of(id),
                pane: id.get(),
                title: self.manager.pane_name(id),
                workspace: self.workspace_of(id),
                focused: Some(id) == focused,
                shown: self.on_screen(id),
                report: self.manager.pane_report(id),
            })
            .collect()
    }

    /// Brings panes (`bring 3 5`) to the focused one as a deck of cards.
    fn bring(&mut self, numbers: &str) -> Result<String, String> {
        let panes = numbers
            .split_whitespace()
            .map(|number| {
                let n = number
                    .parse()
                    .map_err(|_| format!("bring: {number} is no pane number"))?;
                self.pane(Some(n))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let tree = self.manager.tree();
        let focused = tree.focused();
        let nowhere = "bring: nothing to bring here (focus a tiled pane)";
        // Before any is shown: refused, nothing has moved.
        let leaf = focused.and_then(|pane| tree.leaf(pane));
        if leaf.is_none_or(|leaf| tree.lock_of(leaf).is_some()) {
            return Err(nowhere.to_owned());
        }
        // Panes from other views come into this one first.
        for &id in &panes {
            let here = self.manager.tree().leaf(id).is_some();
            if !here {
                self.manager.show_pane(id, false);
            }
        }
        if let Some(focused) = focused {
            self.manager.focus_pane(focused);
        }
        if self.manager.bring(&panes) {
            Ok(String::new())
        } else {
            Err(nowhere.to_owned())
        }
    }

    /// The folder of the focused pane's program, where a relative path
    /// the person gives is found.
    fn focused_cwd(&self) -> Option<PathBuf> {
        self.manager
            .tree()
            .focused()
            .and_then(|pane| self.manager.pane_cwd(pane))
    }

    /// The folder the session's socket is in, with every other's.
    fn dir(&self) -> PathBuf {
        self.socket
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    /// Sends client `by` (every client, when none) to session `to`.
    fn switch(&mut self, by: Option<u64>, to: &str) -> Result<String, String> {
        if to.is_empty() {
            return Err("switch NAME goes to session NAME".to_owned());
        }
        if to == self.name {
            return Ok(String::new());
        }
        // Running, not only its socket there: a client sent to a server
        // killed would be left with nothing.
        if !crate::paths::valid_name(to)
            || !crate::transport::answers(&crate::paths::socket(&self.dir(), to))
        {
            return Err(crate::client::no_session(to));
        }
        let ids: Vec<u64> = match by {
            Some(id) => vec![id],
            None => self.clients.keys().copied().collect(),
        };
        for id in ids {
            self.let_go(id, Some(Reply::Switch(to.to_owned())));
        }
        self.fit();
        Ok(String::new())
    }

    /// Starts session `name` (the first free number when empty), detached,
    /// on a thread of its own: the session's thread never waits for a
    /// server to come up. Client `by` is switched there once it answers
    /// ([`Self::started`]).
    fn new_session(&mut self, by: Option<u64>, name: &str) -> Result<String, String> {
        let exe = imux_kernel::process::this_program()?;
        let mut command = imux_kernel::process::command(exe);
        // With the config this session read (named, or the usual one).
        if let Some((config, _)) = &self.watch
            && config.is_file()
        {
            command.arg("--config").arg(config);
        }
        command.args(["new", "-d"]);
        if !name.is_empty() {
            command.arg(format!("--session={name}"));
        }
        let dir = self.dir();
        command
            .env("IMUX_DIR", &dir)
            .env_remove("IMUX")
            .env_remove("IMUX_SESSION_ID")
            .stdin(std::process::Stdio::null());
        let (answer, answered) = mpsc::channel();
        let waker = self.shell.waker.clone();
        let name = name.to_owned();
        std::thread::Builder::new()
            .name("imux-new-session".to_owned())
            .spawn(move || {
                let before = crate::paths::sessions(&dir);
                let started = command
                    .output()
                    .map_err(|err| format!("new-session: {err}"))
                    .and_then(|done| {
                        if done.status.success() {
                            return Ok(());
                        }
                        // Said as the session's own words, not the CLI's
                        // again.
                        let said = String::from_utf8_lossy(&done.stderr);
                        let said = said.trim();
                        Err(said.strip_prefix("imux: ").unwrap_or(said).to_owned())
                    })
                    .and_then(|()| {
                        if !name.is_empty() {
                            return Ok(name);
                        }
                        crate::paths::sessions(&dir)
                            .into_iter()
                            .find(|made| !before.contains(made))
                            .ok_or_else(|| "the new session is not to be found".to_owned())
                    });
                let _ = answer.send(started);
                waker.wake();
            })
            .map_err(|err| format!("new-session: {err}"))?;
        self.starting.push((by, answered));
        Ok(String::new())
    }

    /// The sessions `new-session` started that answered since: each asker
    /// switched there, or told why not. Whether anything changed.
    fn started(&mut self) -> bool {
        if self.starting.is_empty() {
            return false;
        }
        let mut done = Vec::new();
        self.starting
            .retain(|(by, answered)| match answered.try_recv() {
                Ok(started) => {
                    done.push((*by, started));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    done.push((*by, Err("new-session: its starter went".to_owned())));
                    false
                }
            });
        let changed = !done.is_empty();
        for (by, started) in done {
            match started.and_then(|name| self.switch(by, &name)) {
                Ok(said) if said.is_empty() => {}
                Ok(said) => self.manager.say(said),
                Err(why) => self.manager.fail(why),
            }
        }
        changed
    }

    /// Opens a terminal running `command` floating over the tiling: its
    /// pane.
    fn popup(
        &mut self,
        command: Vec<String>,
        cwd: Option<PathBuf>,
    ) -> Result<i3tui_tiles::PaneId, String> {
        // Told no folder, a command runs in the focused pane's (a shell
        // alone does already, however it is opened).
        let cwd = match folder(cwd)? {
            None if !command.is_empty() => self.folder_of(self.manager.tree().focused())?,
            told => told,
        };
        self.pop_up(&Spawn {
            command,
            cwd,
            ..Spawn::default()
        })
    }

    /// `spawn` in a floating pane.
    fn pop_up(&mut self, spawn: &Spawn) -> Result<i3tui_tiles::PaneId, String> {
        self.manager
            .open_saved_floating(term::NAME, &spawn.to_saved())
            .ok_or_else(|| self.not_opened())
    }

    /// Why the pane the manager was asked for did not open, as it said
    /// (no room, could not be made): the one reason every opener gives.
    fn not_opened(&mut self) -> String {
        // Its program not started says more than that it did not open.
        let failed = self.manager.take_failure();
        let why = self.shell.not_started(None);
        match (failed, why) {
            (Some(failed), Some(why)) if failed.ends_with("could not be opened") => why,
            (Some(failed), _) => failed,
            (None, _) => "the pane did not open".to_owned(),
        }
    }

    /// Whether a new shell pane is an iterm: the config's `default_pane`
    /// says so (`default_pane iterm`).
    fn iterm_by_default(&self) -> bool {
        self.manager
            .config()
            .default_pane
            .as_deref()
            .is_some_and(|kind| matches!(kind, crate::iterm::KIND | "--iterm"))
    }

    /// `pane.open`'s pane of `component`, made from `saved`, opened
    /// beside `beside` (where `open` puts one, with none): with no room
    /// and `room_as_tabs`, opened again as a tab beside `beside` (beside
    /// none, the focused tiled pane), in one step that either opens it or
    /// leaves the tree exactly as it was, the focus never moved first
    /// ([`i3tui_tiles::Manager::open_saved_as_tabs`]). The one place an extension
    /// opening panes (fleet, dag) finds room.
    fn open_called(
        &mut self,
        component: &str,
        saved: &serde_json::Value,
        beside: Option<i3tui_tiles::PaneId>,
        room_as_tabs: bool,
    ) -> Result<i3tui_tiles::PaneId, String> {
        let opened = match beside {
            Some(id) => self.manager.open_saved_beside(component, saved, id),
            None => self.manager.open_saved(component, saved),
        };
        if let Some(id) = opened {
            return Ok(id);
        }
        let why = self.not_opened();
        if !(room_as_tabs && why.contains("no room")) {
            return Err(why);
        }
        self.manager
            .open_saved_as_tabs(component, saved, beside)
            .ok_or_else(|| format!("{why}; as tabs: {}", self.not_opened()))
    }

    /// The pane a new one is to open beside, the focus left where it is:
    /// one that has gone is said, nothing opened elsewhere in its stead.
    fn beside(&self, number: Option<u32>) -> Result<Option<i3tui_tiles::PaneId>, String> {
        number
            .map(|number| self.pane(Some(number)))
            .transpose()
            .map(|id| id.map(|id| self.placed(id).unwrap_or(id)))
            .map_err(|why| format!("beside: {why}"))
    }

    /// `pane.layout`: pane `pane` laid out in a container of its own of
    /// `layout` (a word `layout` takes), the focus and a pane shown
    /// fullscreen as they were: what an extension lays out of the panes
    /// it names, never of whatever has the focus.
    fn layout_called(&mut self, pane: u32, layout: &str) -> Result<serde_json::Value, String> {
        let id = self.pane(Some(pane))?;
        let line = format!("layout {layout}");
        let Ok(i3tui_tiles::Command::Layout(i3tui_tiles::LayoutArg::Set(layout))) =
            line.parse::<i3tui_tiles::Command>()
        else {
            return Err(format!(
                "no layout {layout:?}: cards, carousel, tabbed, stacking, splitv or splith"
            ));
        };
        let id = self.placed(id).unwrap_or(id);
        self.manager.lay_out_pane(id, layout)?;
        Ok(serde_json::json!({ "pane": pane }))
    }

    /// `config` the session's from now: every view's, not only the one
    /// swapped in (another client's workspaces named, its mode checked).
    fn apply_config(&mut self, config: i3tui_tiles::Config) {
        self.fdc3.set_launchers(&config.intents);
        // The config's channels, taken now unless the session changed its
        // own: then they're what a reset goes back to.
        let were = self.fdc3_defined();
        let effects = self
            .fdc3
            .agent
            .set_starting_channels(config.starting_channels());
        self.fdc3_deliver(effects, None, Instant::now());
        self.manager.set_config(config);
        share_editors(self.manager.config(), &self.shell);
        // Its keys said again, as they are now.
        self.tutor = None;
        // The panes on a channel no longer there leave it; one that never
        // was yet (the store brings the session's own as it starts) is
        // waited for.
        self.fdc3_left(&were);
        self.fdc3_channels_shown(false);
        for view in self.views.values_mut() {
            self.manager.reconfigure_view(view);
        }
    }

    /// Reads the config again: keys, theme, workspace names, extensions,
    /// built-ins and how long an unshown pane is kept change; terminals
    /// opened from now on keep the scrollback it says; the scripts run
    /// again ([`Self::rerun_scripts`]).
    ///
    /// What is said of it: read again, or what did not read with it.
    /// Reads the config again; with `scripts`, the Rune scripts run again
    /// too (`:reload`), what they held let go. A setting changed (`:set`)
    /// or the config file edited reads the config alone: the scripts'
    /// programs, timers and progress go on.
    fn reload(&mut self, scripts: bool) -> Result<String, String> {
        let reloaded = (self.reload)(self.bad_lines)?;
        self.bad_lines = crate::BadLines::after(&reloaded.skipped);
        let mut config = reloaded.config;
        let mut warnings = reloaded.warnings;
        warnings.extend(reloaded.skipped);
        // The scripts run again, what they held let go first: their lines
        // are read below as the new ones.
        let stopped = scripts.then(|| self.rerun_scripts());
        // The scripts' lines and the keys bound since, read as at start
        // (imux's own lines too), over what the file says now.
        let mut own = crate::Own {
            services: Vec::new(),
            off: reloaded.off,
            scrollback: reloaded.scrollback,
            unshown_ttl: reloaded.unshown_ttl,
            mesh_proxy: reloaded.mesh_proxy,
        };
        let added: Vec<String> = self
            .script_config
            .iter()
            .chain(self.bound.lines())
            .cloned()
            .collect();
        for (line, why) in added_lines(&mut config, &added, &mut own, &self.shell) {
            // Said, never dropped unsaid: what it bound is gone now.
            warnings.push(format!("{line:?} no longer reads: {why}"));
        }
        self.apply_config(config);
        let mut extensions = reloaded.extensions;
        extensions.extend(own.manifests());
        let extensions = crate::one_a_name(extensions, &mut warnings);
        // The plugins' services as at start, each joined again unless it
        // was stopped (`imux NAME stop`); the scripts not run again, theirs
        // run on as they are.
        if let Some(stopped) = stopped {
            let plugins = plugins_named_apart(script::services(), &extensions, &mut warnings);
            for def in &plugins {
                if !stopped.contains(&def.name) {
                    self.kernel.add_local(script_service_maker(def.clone()));
                }
            }
            self.runs.plugins = plugins;
        }
        // One namespace: a plugin's service running here keeps its name.
        let extensions = manifests_named_apart(extensions, &self.runs.plugins, &mut warnings);
        self.off = own.off;
        self.unshown_ttl = own.unshown_ttl;
        self.extensions(extensions);
        Ok(Self::warn(&warnings).map_or_else(
            || "the config was read again".to_owned(),
            |said| format!("the config was read again, but {said}"),
        ))
    }

    /// The scripts run again (`:reload`), as at start but for
    /// `imux::restored()`, true: the session has its panes. What they held
    /// is let go first, so their memory comes back ([`script::start`]):
    /// their plugins' services leave the kernel, their watches go, and
    /// their panes open now are drawn by what they define now. Their
    /// config lines are kept for the reload to read; the names of the
    /// plugins' services that were stopped (`imux NAME stop`) come back,
    /// to stay stopped.
    fn rerun_scripts(&mut self) -> Vec<String> {
        let mut stopped = Vec::new();
        for def in std::mem::take(&mut self.runs.plugins) {
            let waiting = self.kernel.forget_restart(&def.name);
            let running = self
                .kernel
                .services()
                .into_iter()
                .find(|about| !about.remote && about.name == def.name)
                .map(|about| about.id);
            match running {
                Some(id) => self.kernel.remove(id),
                None if !waiting => stopped.push(def.name.clone()),
                None => {}
            }
        }
        self.shell.unwatch();
        self.watched = 0;
        let files = crate::config_dir()
            .map(|dir| script::scripts(&dir))
            .unwrap_or_default();
        self.script_config = script::start(&self.name, &files, true);
        stopped
    }

    /// Keeps `extensions` running, as their manifests say: started (or
    /// started again, changed) with tokens, the ones gone or switched off
    /// stopped.
    fn extensions(&mut self, extensions: Vec<crate::ext::Manifest>) {
        self.runs.known.clone_from(&extensions);
        let wanted: Vec<crate::ext::Manifest> = extensions
            .into_iter()
            // One switched off never starts: no process, nothing spent.
            .filter(|manifest| {
                self.extension_off(&manifest.name).is_none()
                    && self
                        .runs
                        .run
                        .get(&manifest.name)
                        .copied()
                        .unwrap_or(manifest.autostart)
            })
            .collect();
        let kept = std::mem::take(&mut self.runs.kept);
        for (manifest, token) in kept {
            if wanted.iter().any(|wanted| wanted.runs_as(&manifest)) {
                self.runs.kept.push((manifest, token));
            } else {
                self.supervisor.remove(&manifest.name);
            }
        }
        for manifest in wanted {
            if self
                .runs
                .kept
                .iter()
                .any(|(kept, _)| kept.runs_as(&manifest))
            {
                continue;
            }
            let token = crate::ext::token(&manifest.name);
            let log = crate::paths::extension_log(&self.dir(), &self.name, &manifest.name);
            self.supervisor.add(
                &manifest.name,
                crate::ext::runnable(manifest.command.clone()),
                vec![
                    ("IMUX_EXTENSION".to_owned(), manifest.name.clone()),
                    ("IMUX_EXTENSION_TOKEN".to_owned(), token.clone()),
                ],
                Some(log),
            );
            self.runs.kept.push((manifest, token));
        }
    }

    /// Extension `name` started (`on`), stopped, or run as its manifest
    /// says (none), as `imux NAME start|stop` asks; a start refused while
    /// the config switches it off, which is said either way.
    fn run_extension(&mut self, name: &str, on: Option<bool>) -> Result<serde_json::Value, String> {
        if !self.runs.known.iter().any(|manifest| manifest.name == name) {
            return Err(self.no_service(name));
        }
        let off = self.extension_off(name);
        if let (Some(why), Some(true)) = (&off, on) {
            return Err(why.clone());
        }
        match on {
            Some(on) => self.runs.run.insert(name.to_owned(), on),
            None => self.runs.run.remove(name),
        };
        self.extensions(self.runs.known.clone());
        let started = self.runs.kept.iter().any(|(kept, _)| kept.name == name);
        Ok(serde_json::json!({ "extension": name, "started": started, "off": off }))
    }

    /// Why imux's own extension `name` may not run, when the config
    /// switched it off (`service dag off`, dag's default): every program
    /// joining under its name is refused, its own runs (`imux dag PLAN`)
    /// too. Asked as one joins or starts, never on a hot path.
    fn extension_off(&self, name: &str) -> Option<String> {
        (crate::ext::own(name).is_some() && self.off.iter().any(|off| off == name)).then(|| {
            format!("{name} is switched off: `service {name} on` in the config turns it on")
        })
    }

    /// The name and role a program joining with `token` gets: its
    /// extension's; a token no extension holds (stale, or made up) only
    /// a viewer's; any other program on the owner's socket is an admin.
    fn joining(&self, name: String, token: Option<&str>) -> (String, imux_kernel::Role) {
        let Some(token) = token else {
            return (name, imux_kernel::Role::Admin);
        };
        self.runs
            .kept
            .iter()
            .find(|(_, kept)| kept == token)
            .map_or_else(
                // A token no extension holds: a viewer, never under an
                // extension's name (its row, its meter, its switches).
                || {
                    let an_extension = self.runs.known.iter().any(|manifest| manifest.name == name)
                        || crate::ext::own(&name).is_some();
                    let name = if an_extension {
                        format!("{name}?")
                    } else {
                        name
                    };
                    (name, imux_kernel::Role::Viewer)
                },
                |(manifest, _)| (manifest.name.clone(), manifest.role),
            )
    }

    /// Tells pane `id`'s component `line`, a word of the session's own to
    /// it: no command of the person's, so what the bar says stays.
    fn tell_pane(&mut self, id: i3tui_tiles::PaneId, line: &str) {
        let said = self.manager.message().map(str::to_owned);
        let _ = self.manager.pane_run(id, line);
        if let Some(said) = said {
            self.manager.say(said);
        }
    }

    /// What came to the panes a source feeds taken in: a frame does it,
    /// and with no client, or out of sight, they are given none.
    fn take_fed(&mut self) {
        for id in self.manager.all_panes() {
            let fed = [
                crate::table::NAME,
                <crate::fed_widget::CandleFeed as crate::fed_widget::Fed>::NAME,
                <crate::fed_widget::LadderFeed as crate::fed_widget::Fed>::NAME,
                // Its line run again for a context that came meanwhile.
                crate::nu::NAME,
            ];
            if self
                .manager
                .pane_component(id)
                .is_some_and(|name| fed.contains(&name))
            {
                self.tell_pane(id, crate::table::TAKE_FED);
            }
        }
    }

    /// Closes the panes no view has shown for `$unshown_ttl`, warning of
    /// each a tenth of the time before (at least a minute), and forgets
    /// the views panes closed since were worked in last.
    fn sweep(&mut self) {
        // However a pane or a place closed: what the session kept by it
        // goes with it; an open place's is kept.
        let manager = &self.manager;
        let worked_in = &mut self.sizers.worked_in;
        worked_in.retain(|id, _| manager.is_open(*id));
        let views: Vec<&i3tui_tiles::View> = self.views.values().collect();
        // A view gone or changed while swapped out since: said again.
        self.manager.shown_elsewhere(&views);
        let now: Vec<i3tui_tiles::PaneId> = self.manager.unshown(&views);
        self.unshown.retain(|id, _| now.contains(id));
        let start = Instant::now();
        for id in &now {
            self.unshown.entry(*id).or_insert((start, false));
        }
        let Some(ttl) = self.unshown_ttl else {
            return;
        };
        let warn = (ttl / 10).max(Duration::from_secs(60)).min(ttl);
        let mut closing = Vec::new();
        for (id, (since, warned)) in &mut self.unshown {
            let shown_for = since.elapsed();
            if shown_for >= ttl {
                closing.push(*id);
            } else if !*warned && shown_for + warn >= ttl {
                *warned = true;
                let left = ttl.saturating_sub(shown_for).as_secs() / 60;
                self.shell.waker.wake();
                let name = self.manager.pane_name(*id);
                self.manager.say(format!(
                    "pane {id} ({name}) is shown nowhere: it closes in {left} min unless brought back"
                ));
            }
        }
        for id in closing {
            self.unshown.remove(&id);
            self.manager.kill_pane(id);
            self.shell.waker.wake();
        }
    }

    /// `services`: the extensions listed; `services start|stop|toggle
    /// NAME`: one started or stopped in this session, the list shown
    /// again as it is now.
    fn services_command(&mut self, rest: &str) -> Result<String, String> {
        let mut words = rest.split_whitespace();
        let said = match (words.next(), words.next(), words.next()) {
            (None, ..) => None,
            (Some(verb), Some(name), None)
                if [crate::services::TOGGLE, "start", "stop"].contains(&verb) =>
            {
                Some(self.switch_service(verb, name)?)
            }
            _ => {
                return Err(format!(
                    "{SERVICES} takes nothing, or start|stop|toggle NAME"
                ));
            }
        };
        let services = self.service_rows();
        let fresh = crate::services::Fresh::default();
        self.services_open = Some((std::sync::Arc::downgrade(&fresh), std::time::Instant::now()));
        self.manager
            .choose(Box::new(crate::services::Services::new(services, fresh)));
        Ok(said.unwrap_or_default())
    }

    /// A Rune plugin's service started or stopped, as `:services` does it;
    /// `on` none (`imux ext enable|disable`, `imux NAME enable|disable`):
    /// back to as it is configured, never switched by a manifest (none
    /// may take a plugin's name): its script declares it, so it runs.
    fn run_plugin(&mut self, name: &str, on: Option<bool>) -> Result<serde_json::Value, String> {
        let configured = true;
        let verb = if on.unwrap_or(configured) {
            "start"
        } else {
            "stop"
        };
        self.switch_service(verb, name)?;
        let started = self
            .kernel
            .services()
            .iter()
            .any(|about| !about.remote && about.name == name);
        Ok(serde_json::json!({ "service": name, "started": started }))
    }

    /// Why service `name` cannot be started or stopped, neither an
    /// extension nor a plugin's: the session's own (chat, scripts), which
    /// runs as long as the session, or none of that name.
    fn no_service(&self, name: &str) -> String {
        let own = self
            .kernel
            .services()
            .iter()
            .any(|about| !about.remote && about.name == name);
        if own {
            format!(
                "{name} is the session's own: it runs as long as the session, never stopped or started"
            )
        } else {
            format!("no service {name}")
        }
    }

    /// Starts service `name` in this session (`verb` start), stops it, or
    /// does whichever it is not (toggle): an extension, or a Rune
    /// plugin's service.
    fn switch_service(&mut self, verb: &str, name: &str) -> Result<String, String> {
        // A script's program: stopped, never started again from here.
        if let Some(program) = script::programs()
            .into_iter()
            .find(|program| program_row_name(program) == name)
        {
            if verb == "start" {
                return Err(format!("{name}: a script's program, started by its script"));
            }
            // Nothing of it left running, or ending already: not stopped
            // by this.
            if !script::stop_program(program.id) {
                return Err(format!("{name}: not running: ended, or ending already"));
            }
            return Ok(format!("{name} stopped"));
        }
        if let Some(why) = self.extension_off(name).filter(|_| verb != "stop") {
            return Err(why);
        }
        let plugin = self
            .runs
            .plugins
            .iter()
            .find(|def| def.name == name)
            .cloned();
        let local = |kernel: &imux_kernel::Kernel| {
            kernel
                .services()
                .into_iter()
                .find(|about| !about.remote && about.name == name)
                .map(|about| about.id)
        };
        let started = match &plugin {
            Some(_) => local(&self.kernel).is_some(),
            None if self.runs.known.iter().any(|manifest| manifest.name == name) => {
                self.runs.kept.iter().any(|(kept, _)| kept.name == name)
            }
            None => return Err(self.no_service(name)),
        };
        let on = match verb {
            "start" => true,
            "stop" => false,
            _ => !started,
        };
        match plugin {
            // One failed and waiting to be made again is made now, once.
            Some(def) if on && !started => {
                self.kernel.forget_restart(name);
                self.kernel.add_local(script_service_maker(def));
            }
            // Stopped: and not made again if it failed meanwhile.
            Some(_) if !on => {
                self.kernel.forget_restart(name);
                if let Some(id) = local(&self.kernel) {
                    self.kernel.remove(id);
                }
            }
            Some(_) => {}
            None => {
                self.runs.run.insert(name.to_owned(), on);
                self.extensions(self.runs.known.clone());
            }
        }
        Ok(format!("{name} {}", if on { "started" } else { "stopped" }))
    }

    /// The services list, while it is open, given the services as they
    /// are now, once a second.
    fn refresh_services(&mut self) {
        let Some((open, told)) = self.services_open.as_mut() else {
            return;
        };
        let Some(fresh) = open.upgrade() else {
            self.services_open = None;
            return;
        };
        if told.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        *told = std::time::Instant::now();
        let rows = self.service_rows();
        *fresh
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rows);
    }

    /// The services as `:services` lists them: the extensions, then the
    /// Rune plugins' services, each with what the kernel measured.
    fn service_rows(&self) -> Vec<crate::services::Service> {
        let dir = self.dir();
        let abouts = self.kernel.services();
        let meter = |name: &str, remote: bool| {
            abouts
                .iter()
                .find(|about| about.remote == remote && about.name == name)
                .map(|about| about.meter.clone())
        };
        let extensions = self
            .runs
            .known
            .iter()
            .map(|manifest| crate::services::Service {
                name: manifest.name.clone(),
                description: manifest.description.clone(),
                role: manifest.role.name().to_owned(),
                command: manifest.command.clone(),
                kind: if crate::ext::own(&manifest.name).is_some() {
                    crate::services::Kind::Own
                } else {
                    crate::services::Kind::Extension
                },
                enabled: manifest.autostart,
                started: self
                    .runs
                    .kept
                    .iter()
                    .any(|(kept, _)| kept.name == manifest.name),
                stats: self.supervisor.stats(&manifest.name),
                waiting: self.supervisor.waiting(&manifest.name),
                failing: self.supervisor.failing(&manifest.name),
                meter: meter(&manifest.name, true),
                log: crate::paths::extension_log(&dir, &self.name, &manifest.name),
                program: None,
            });
        let plugins = self.runs.plugins.iter().map(|def| {
            let meter = meter(&def.name, false);
            crate::services::Service {
                name: def.name.clone(),
                description: "a Rune plugin's service".to_owned(),
                role: imux_kernel::Role::Operator.name().to_owned(),
                command: def
                    .methods
                    .iter()
                    .map(|(method, _)| method.clone())
                    .collect(),
                kind: crate::services::Kind::Plugin,
                enabled: true,
                started: meter.is_some(),
                stats: None,
                waiting: None,
                failing: false,
                meter,
                log: std::path::PathBuf::new(),
                program: None,
            }
        });
        // The scripts' programs, each named with its number: `deploy#3`.
        let programs = script::programs()
            .into_iter()
            .map(|program| crate::services::Service {
                name: program_row_name(&program),
                description: format!("a program script {} started", program.script),
                role: String::new(),
                command: program.command.clone(),
                kind: crate::services::Kind::Program,
                enabled: false,
                started: true,
                stats: None,
                waiting: None,
                failing: false,
                meter: None,
                log: std::path::PathBuf::new(),
                program: Some(program),
            });
        extensions.chain(plugins).chain(programs).collect()
    }

    /// Whether built-in `name` is switched off: said if so.
    fn switched_off(&mut self, name: &str) -> bool {
        let off = self.off.iter().any(|off| off == name);
        if off {
            self.manager
                .say(format!("the {name} is switched off (service {name} off)"));
        }
        off
    }

    /// `line`, [`EDIT`] and a token: the scrollback a `pane edit` wrote to
    /// a file and holds by that token, opened in the editor the config names now (a `set editor`
    /// before it on its line taken), typed into when a person asked
    /// (`typed`).
    fn edit_held(&mut self, line: &str, typed: bool) {
        let token = line[EDIT.len()..].trim().parse().ok();
        let edit = token.and_then(|owns| self.shell.take_edit(owns));
        let Some(edit) = edit else { return };
        let saved = edit.saved(&self.shell.editor());
        if let Some(pane) = self.manager.open_saved(term::NAME, &saved)
            && typed
        {
            let _ = self.manager.type_into(pane);
        }
    }

    /// `setting NAME VALUE` (`:set` ran): the line written into the
    /// config file, in place of the setting's own line there or at its
    /// end, then the file read again (the watch told it is read).
    fn keep_setting(&mut self, line: &str) {
        // For what the same line does next (`set editor vi; pane edit`),
        // kept in a file or not.
        share_editors(self.manager.config(), &self.shell);
        let Some((name, value)) = line
            .trim()
            .strip_prefix(SETTING)
            .map(str::trim)
            .and_then(|rest| rest.split_once(char::is_whitespace))
        else {
            self.manager.fail("setting NAME VALUE".to_owned());
            return;
        };
        // Only a setting, and a value it reads, is ever written: never a
        // line the next start would refuse, nor any other config line
        // (`exec-service`).
        let wanted = match self.manager.config().with_setting(name, value.trim()) {
            Ok(config) => setting_value(&config, name),
            Err(why) => {
                self.manager.fail(why);
                return;
            }
        };
        let Some(path) = self.watch.as_ref().map(|(path, _)| path.clone()) else {
            self.manager.fail(format!(
                "{name} {value}: for this session (no config file to keep it in)"
            ));
            return;
        };
        // A config linked from elsewhere (dotfiles) is written where the
        // link leads, the link kept; whole or not at all, and one that
        // cannot be read is left alone, never taken for empty.
        let written = imux_kernel::dirs::edit_theirs(&path, |text| {
            Some(with_setting_line(text, name, value.trim()))
        });
        if let Err(err) = written {
            self.manager.fail(format!(
                "{name} {value}: not kept in {}: {err}",
                path.display()
            ));
            return;
        }
        // Read here, so the watch does not read it again, and says a
        // failed reading once.
        if let Some((_, seen)) = &mut self.watch {
            *seen = FileSeen::of(&path);
        }
        if let Err(why) = self.reload(false) {
            self.manager.fail(why);
            return;
        }
        // Kept, but read over by what comes after it (an `os` block, read
        // last, or a file included): said, never "kept" for a value the
        // session does not have.
        let now = setting_value(self.manager.config(), name);
        if now != wanted {
            let over = setting_read_over(&path, name)
                .unwrap_or_else(|| "a later line (an os block?)".to_owned());
            self.manager.fail(format!(
                "{name} {}: kept in {}, but read over by {over}: {name} is {}",
                value.trim(),
                path.display(),
                now.unwrap_or_default()
            ));
            return;
        }
        self.manager.say(format!(
            "{name} {}: kept in {}",
            value.trim(),
            path.display()
        ));
    }

    /// Reads the config again if its file changed since it was last read.
    fn watch(&mut self) {
        let Some((path, seen)) = &mut self.watch else {
            return;
        };
        let now = FileSeen::of(path);
        if now == *seen {
            return;
        }
        *seen = now;
        // Drawn by a turn of its own: nothing else may come in.
        self.shell.waker.wake();
        let said = match self.reload(false) {
            Ok(said) => format!(
                "the config changed: {}",
                said.trim_start_matches("the config was ")
            ),
            Err(why) => why,
        };
        self.manager.say(said);
    }

    /// Renames the session to `to`: its socket, log and saved layout
    /// move, and the programs it starts from now are told the new name.
    fn rename(&mut self, to: &str) -> Result<(), String> {
        crate::session_name(to)?;
        if to == self.name {
            return Ok(());
        }
        let dir = self
            .socket
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let state = self.saved.as_ref().and_then(|saved| saved.parent());
        let from = crate::paths::Owned::of(&dir, state, &self.name);
        let to_files = crate::paths::Owned::of(&dir, state, to);
        // A name whose socket could not be reached is no name to move to.
        crate::paths::socket_fits(&to_files.socket, to)?;
        if let Some(why) = to_files.taken(to) {
            return Err(why);
        }
        // Kept nowhere, it would have a name whose saved layout is not its.
        if state.is_none()
            && let Ok(state) = crate::paths::state_dir()
            && let Some(why) = crate::paths::Owned::of(&dir, Some(&state), to).taken(to)
        {
            return Err(why);
        }
        // Each file moved never over one there: a name taken since the
        // check refuses the move, nothing written over.
        crate::paths::move_new(&self.socket, &to_files.socket).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => format!("there is a session {to} already"),
            _ => format!("rename: {err}"),
        })?;
        // An ended session's log there goes, as a start writes over it;
        // the extensions' logs move with the session's, every one (those
        // stopped and rotated too), never left under a name no longer its.
        let _ = std::fs::remove_file(&to_files.log);
        let _ = crate::paths::move_new(&from.log, &to_files.log);
        for stale in crate::ext::logs_of(&dir, to) {
            let _ = std::fs::remove_file(stale);
        }
        let from_prefix = format!("{}+", self.name);
        for was in crate::ext::logs_of(&dir, &self.name) {
            let Some(rest) = was
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix(&from_prefix))
            else {
                continue;
            };
            let _ = crate::paths::move_new(&was, &dir.join(format!("{to}+{rest}")));
        }
        for name in self.supervisor.names() {
            self.supervisor
                .set_log(&name, &crate::paths::extension_log(&dir, to, &name));
        }
        // Moved whole, never deleted before its copy exists (a one-off:
        // a kill between the two lost it); written again at the next save.
        // A write begun before is done first: never one to the old name
        // after the move.
        self.saver.settle();
        if let (Some(saved), Some(moved)) = (self.saved.clone(), to_files.saved) {
            match crate::layouts::rename(&saved, &moved) {
                Ok(()) => {
                    self.saved = Some(moved);
                    self.saver.unmoved = None;
                    self.saver.forget();
                }
                // Saved under the old name still: said, a session begun by
                // that name would take it for its own.
                Err(why) => {
                    self.saver.unmoved = Some(moved);
                    let why = format!("the layout is still saved as {}: {why}", self.name);
                    imux_kernel::complain!("imux: rename: {why}");
                    let error = i3tui_tiles::Level::Error;
                    self.manager.notify(error, None, &why, None, "imux");
                }
            }
        }
        if let Some(unread) = self.unread.as_mut() {
            let under = unread.under.get_or_insert_with(|| self.name.clone());
            if under != to {
                let why = format!(
                    "the saved layout that could not be read stays saved as {under}: \
                     `imux new -s` that name brings it back"
                );
                self.manager
                    .notify(i3tui_tiles::Level::Warn, None, &why, None, "imux");
            }
        }
        let socket = to_files.socket;
        {
            let mut env = self
                .shell
                .env
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (key, value) in env.iter_mut() {
                match key.as_str() {
                    "IMUX" => *value = socket.display().to_string(),
                    "IMUX_SESSION" => to.clone_into(value),
                    _ => {}
                }
            }
        }
        tell_socket(&socket);
        self.socket = socket;
        to.clone_into(&mut self.name);
        self.kernel.rename(to);
        self.extensions_renamed(to);
        script::rename(to);
        Ok(())
    }

    /// The extensions told the session's new name `to`: each took the
    /// old one at its start (`IMUX_SESSION`, what its `imux -t` calls
    /// reach the session by). One that listens for `session.renamed`
    /// goes on as it is, told (dag's runs and agents run on, never cut
    /// off by a rename); one that does not is started again, at once,
    /// under the new name, so none calls a session no longer there.
    fn extensions_renamed(&mut self, to: &str) {
        self.publish("session.renamed", serde_json::json!({ "name": to }), None);
        let told: std::collections::BTreeSet<String> = self
            .kernel
            .services()
            .into_iter()
            .filter(|about| {
                about.remote && about.topics.iter().any(|topic| topic == "session.renamed")
            })
            .map(|about| about.name)
            .collect();
        let dir = self.dir();
        for (manifest, token) in &self.runs.kept {
            if told.contains(&manifest.name) {
                continue;
            }
            // Kept as it was, its process ended and started again.
            self.supervisor.add(
                &manifest.name,
                crate::ext::runnable(manifest.command.clone()),
                vec![
                    ("IMUX_EXTENSION".to_owned(), manifest.name.clone()),
                    ("IMUX_EXTENSION_TOKEN".to_owned(), token.clone()),
                ],
                Some(crate::paths::extension_log(&dir, to, &manifest.name)),
            );
        }
    }

    /// Goes to a view a timer is up in, when none is in the one in.
    fn enter_timed(&mut self) {
        let was = self.active.clone();
        let waits = |view| self.manager.view_waits(view);
        let views = self.views.iter().filter(|(_, view)| waits(view));
        let names: Vec<String> = views.map(|(name, _)| name.clone()).collect();
        for name in std::iter::once(was.clone()).chain(names) {
            self.enter(&name);
            if self.manager.chip() == "TIMER" {
                return;
            }
        }
        self.enter(&was);
    }

    /// Runs `line` on i3tui's command line for a script or a program.
    fn command(&mut self, line: &str) -> Result<(), String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let was = self.active.clone();
        let timer = matches!(words[..], ["timer", "cancel" | "stop"]);
        if timer {
            self.enter_timed();
        }
        let effects = self.manager.command(line).map_err(|err| err.to_string())?;
        self.effects(None, effects);
        if timer {
            self.enter(&was);
        }
        Ok(())
    }

    /// The pane numbered `number`, or the focused one.
    fn pane(&self, number: Option<u32>) -> Result<i3tui_tiles::PaneId, String> {
        let panes = self.manager.all_panes();
        match number {
            Some(n) => panes
                .into_iter()
                .find(|id| id.get() == n)
                .ok_or_else(|| format!("no pane {n}")),
            None => self
                .focused_pane()
                .ok_or_else(|| "no pane has the focus".to_owned()),
        }
    }

    /// The pane with the focus: the one a second place of it (`y` then
    /// `p`) shows, by the number every list gives it, never the place's.
    fn focused_pane(&self) -> Option<i3tui_tiles::PaneId> {
        let focused = self.manager.tree().focused()?;
        Some(self.manager.shown_pane(focused))
    }

    /// Does what a program asked.
    /// A call's command line: checked as it will run, before it runs (a
    /// bind or define in it as well as what runs now); one that could not
    /// be done fails the call, as one that does not parse does, never an
    /// exit 0 that did nothing.
    fn control_command(&mut self, line: &str) -> Result<serde_json::Value, String> {
        if let Some(role) = self.caller {
            let parsed = self.manager.resolve(line).map_err(|err| err.to_string())?;
            self.may_run_here(role, &parsed)?;
        }
        self.command(line)?;
        match self.manager.take_failure() {
            Some(why) => Err(why),
            None => Ok(serde_json::json!({ "said": self.manager.message() })),
        }
    }

    /// A pane's text: what it shows ([`Control::Read`]) or some of its
    /// rows ([`Control::ReadRows`]).
    fn read_pane(&self, control: &Control) -> Result<serde_json::Value, String> {
        match control {
            Control::Read { pane, scrollback } => {
                let id = self.pane(*pane)?;
                let text = self
                    .manager
                    .pane_text(id, *scrollback)
                    .ok_or_else(|| format!("pane {id} shows no text"))?;
                // On the alternate screen (vim, less, htop), the text is
                // that screen's, with no scrollback: said, so a reader
                // (search) does not take the scrollback for gone.
                let alternate = self
                    .manager
                    .pane_report(id)
                    .and_then(|report| report["shell"]["alternate"].as_bool())
                    .unwrap_or(false);
                Ok(serde_json::json!({ "pane": id.get(), "text": text, "alternate": alternate }))
            }
            Control::ReadRows {
                pane,
                from,
                to,
                last_cols,
            } => {
                let id = self.pane(*pane)?;
                let (text, lost) = self
                    .manager
                    .pane_text_rows(id, *from, *to, *last_cols)
                    .ok_or_else(|| format!("pane {id} keeps no rows"))?;
                Ok(serde_json::json!({ "pane": id.get(), "text": text, "lost": lost }))
            }
            _ => Err("not a read".to_owned()),
        }
    }

    fn control(&mut self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match control {
            Control::Panes => Ok(self.pane_list()),
            Control::Read { .. } | Control::ReadRows { .. } => self.read_pane(&control),
            Control::Type { pane, text } => {
                let id = self.typed_into(pane, "send")?;
                self.in_pane(id, &format!("send {}", shell::escape(&text)))
            }
            Control::Keys { pane, keys } => {
                let id = self.typed_into(pane, "key")?;
                let keys = keys_of_call(&keys)?;
                self.in_pane(id, &format!("key {}", keys.join(" ")))
            }
            Control::Command(line) => self.control_command(&line),
            Control::Open {
                command,
                cwd,
                env,
                hold,
                beside,
                name,
                split,
                gate,
                restore_gated,
                keeper,
                no_echo,
                size,
                kind,
                room_as_tabs,
            } => {
                let spawn = Spawn {
                    command,
                    cwd: folder(cwd)?,
                    env,
                    hold,
                    name,
                    split,
                    gate,
                    restore_gated,
                    keeper,
                    brought_back: false,
                    no_echo,
                    size,
                    ask: false,
                    // A file to own is the session's to give, never a
                    // caller's.
                    owns: None,
                    note: None,
                    iterm: kind.as_deref() == Some(crate::iterm::KIND),
                };
                term::runnable(&spawn)?;
                let (component, saved) = match kind.as_deref() {
                    None | Some(term::NAME | crate::iterm::KIND) => (term::NAME, spawn.to_saved()),
                    Some(crate::feed::NAME) => (crate::feed::NAME, json!({ "name": spawn.name })),
                    Some(fed @ (crate::table::NAME | CANDLES | LADDER)) => {
                        (fed, json!({ "name": spawn.name }))
                    }
                    Some(crate::nu::NAME) => (
                        crate::nu::NAME,
                        json!({
                            "name": spawn.name,
                            "cwd": spawn.cwd.as_deref().map(proto::folder::value),
                        }),
                    ),
                    Some(other) => match pane_kinds().into_iter().find(|kind| kind == other) {
                        Some(_) => (other, serde_json::Value::Null),
                        None => {
                            return Err(format!(
                                "no kind of pane {other}: {}",
                                pane_kinds().join(", ")
                            ));
                        }
                    },
                };
                let beside = self.beside(beside)?;
                let id = self.open_called(component, &saved, beside, room_as_tabs)?;
                Ok(json!({ "pane": id.get() }))
            }
            Control::Focus { pane } => {
                let id = self.pane(Some(pane))?;
                self.manager.bring_into_view(id)?;
                Ok(json!({ "pane": pane }))
            }
            Control::Close { pane } => self.close_called(pane),
            Control::Resize { pane, size } => self.resize_called(pane, size),
            Control::Layout { pane, layout } => self.layout_called(pane, &layout),
            other => self.control_session(other),
        }
    }

    /// `pane.list`: every pane, wherever it is shown.
    fn pane_list(&self) -> serde_json::Value {
        let focused = self.focused_pane();
        self.manager
            .all_panes()
            .into_iter()
            .map(|id| {
                serde_json::json!({
                    "pane": id.get(),
                    "workspace": self.workspace_of(id),
                    "title": self.manager.pane_title(id),
                    "name": self.manager.pane_name(id),
                    "description": self.manager.pane_description(id),
                    "kind": self.manager.pane_component(id),
                    "focused": Some(id) == focused,
                    "shown": self.on_screen(id),
                    "views": self.views_of(id),
                    "status": self.manager.pane_report(id),
                })
            })
            .collect()
    }

    /// `pane.close` of pane `pane`. The last pane closed ends the
    /// session: an admin's to do (as kill-session is), never an
    /// extension's below it.
    /// `pane.resize`: pane `pane` sized to `size`, unless a client draws
    /// it, whose layout gives it its size at every frame.
    fn resize_called(
        &mut self,
        pane: u32,
        size: crate::term::PaneSize,
    ) -> Result<serde_json::Value, String> {
        let id = self.typed_into(Some(pane), "size")?;
        if self.drawn(id) {
            return Ok(serde_json::json!({ "pane": pane, "sized": false }));
        }
        self.in_pane(id, &format!("size {} {}", size.rows(), size.cols()))?;
        Ok(serde_json::json!({ "pane": pane, "sized": true }))
    }

    /// Whether a client draws pane `id`: shown on its view's workspace,
    /// the view in the manager; in its view at all, another's.
    fn drawn(&self, id: i3tui_tiles::PaneId) -> bool {
        self.clients.values().any(|client| {
            if client.shown() == self.active {
                self.on_screen(id)
            } else {
                self.views
                    .get(client.shown())
                    .is_some_and(|view| self.has(view, id))
            }
        })
    }

    fn close_called(&mut self, pane: u32) -> Result<serde_json::Value, String> {
        let id = self.pane(Some(pane))?;
        if self
            .caller
            .is_some_and(|role| role < imux_kernel::Role::Admin)
            && self.manager.all_panes() == [id]
        {
            return Err(format!(
                "pane {pane} is the session's last: closing it ends the session, which needs the admin role"
            ));
        }
        self.manager.close_pane(id);
        Ok(serde_json::json!({ "pane": pane }))
    }

    /// [`may_run_parsed`] for a command about to run now, for a caller
    /// of role `role`: besides what its role allows, one below admin
    /// never ends the session by closing its last panes (`kill`,
    /// `close workspace`, `delete`, `q`), as [`Self::close_called`]
    /// holds `pane.close`. What a closing command takes is reckoned from
    /// the session as it is: refused only when it takes every pane in
    /// the pool (a hidden pane, or one only another view shows, keeps the
    /// session). One after other steps of a chain (which could move the
    /// focus, or the panes, first), or a second one, is refused unless
    /// some pane this view shows is out of every step's reach. A guard on
    /// command lines only: an operator typing into a shell can end it.
    fn may_run_here(
        &self,
        role: imux_kernel::Role,
        command: &i3tui_tiles::Command,
    ) -> Result<(), String> {
        may_run_parsed(role, command)?;
        if role >= imux_kernel::Role::Admin {
            return Ok(());
        }
        let mut steps = Vec::new();
        flat_steps(command, &mut steps);
        let closing: Vec<usize> = steps
            .iter()
            .enumerate()
            .filter(|(_, step)| closes_panes(step))
            .map(|(at, _)| at)
            .collect();
        let Some(&first) = closing.first() else {
            return Ok(());
        };
        let tree = self.manager.tree();
        let shown = tree.panes();
        let pool = self.manager.all_panes();
        let single = first == 0 && closing.len() == 1;
        let taken: Vec<i3tui_tiles::PaneId> = if single {
            let current = tree.current();
            let workspace: Vec<i3tui_tiles::PaneId> = shown
                .iter()
                .copied()
                .filter(|pane| tree.workspace_of(*pane) == Some(current))
                .collect();
            match &steps[0] {
                i3tui_tiles::Command::CloseWorkspace => workspace,
                // A kill or a delete in a locked group takes the group:
                // reckoned as the whole workspace.
                _ if tree.focused_lock().is_some() => workspace,
                _ => match tree.scope() {
                    Some(i3tui_tiles::Focus::Floating(pane)) => vec![pane],
                    Some(i3tui_tiles::Focus::Node(node)) => tree.panes_under(node),
                    None => Vec::new(),
                },
            }
        } else {
            shown.clone()
        };
        let ends = if single {
            // One step, reckoned from the session as it is: it ends the
            // session only when the panes it takes (a place by the pane
            // it shows) are every pane in the pool. A hidden pane, one
            // only another view shows, or one only places show lives on.
            let gone: Vec<i3tui_tiles::PaneId> = taken
                .iter()
                .map(|place| self.manager.shown_pane(*place))
                .collect();
            pool.iter().all(|pane| gone.contains(pane))
        } else {
            // Steps before could bring any pane here: one this view does
            // not show is counted as closed too.
            pool.iter()
                .all(|pane| taken.contains(pane) || !shown.contains(pane))
        };
        if ends {
            let what = steps[first].to_string();
            return Err(if single {
                format!(
                    "{what} would close the session's last panes, ending it, which needs the admin role"
                )
            } else {
                format!(
                    "{what} after other steps could close the session's last panes, ending it, which needs the admin role: run the steps as calls of their own"
                )
            });
        }
        Ok(())
    }

    /// `pane.errors` and `pane.clear_errors`: the panes' weights, read
    /// or cleared.
    fn control_errors(&mut self, control: &Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match *control {
            Control::Errors { pane } => {
                let ids = match pane {
                    Some(n) => vec![self.pane(Some(n))?],
                    None => self.manager.all_panes(),
                };
                let panes: Vec<serde_json::Value> = ids
                    .into_iter()
                    // Every pane something weighs on, as its lines show it.
                    .filter(|id| pane.is_some() || self.manager.pane_weighed(*id))
                    .map(|id| {
                        json!({
                            "pane": id.get(),
                            "errors": self.manager.pane_errors(id),
                            "notices": self.manager.pane_notices(id),
                            "matches": self.manager.pane_matches(id),
                            "workspace": self.workspace_of(id),
                        })
                    })
                    .collect();
                let total: u64 = panes
                    .iter()
                    .filter_map(|pane| pane["errors"].as_u64())
                    .sum();
                Ok(json!({ "panes": panes, "total": total }))
            }
            Control::ClearErrors { pane } => {
                let ids = match pane {
                    Some(n) => vec![self.pane(Some(n))?],
                    None => self.manager.all_panes(),
                };
                let cleared: u64 = ids
                    .into_iter()
                    .map(|id| self.manager.clear_pane_errors(id))
                    .sum();
                Ok(json!({ "cleared": cleared }))
            }
            _ => Ok(json!({})),
        }
    }

    /// What the person is told and what they typed: `notice.*`,
    /// `input.*`.
    fn control_told(&mut self, control: Control) -> Result<serde_json::Value, String> {
        match control {
            Control::Notify { .. } | Control::Notices => self.control_notices(control),
            Control::NoteList { .. }
            | Control::NoteRead { .. }
            | Control::NoteSave { .. }
            | Control::NoteDelete { .. } => self.control_notes(control),
            Control::ChatSend { .. } | Control::ChatRead { .. } | Control::ChatWho => {
                self.control_chat(control)
            }
            control => self.control_typed(control),
        }
    }

    /// An input history entry as it is told: its pane named, from
    /// `panes` ([`panes_of_terminals`], read once for all).
    fn typed_json(
        entry: &crate::typed::Entry,
        panes: &HashMap<u64, i3tui_tiles::PaneId>,
    ) -> serde_json::Value {
        let mut value = serde_json::to_value(entry).unwrap_or_default();
        value["pane"] = entry
            .terminal
            .and_then(|terminal| panes.get(&terminal))
            .map(|pane| pane.get())
            .into();
        value
    }

    /// `input.*`: the input history searched, how the person types, an
    /// entry pasted again, a snippet kept.
    fn control_typed(&mut self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match control {
            Control::History { text, kind, limit } => {
                let kind = kind
                    .map(|kind| crate::typed::Kind::named(&kind))
                    .transpose()?;
                let found: Vec<crate::typed::Entry> = self
                    .shell
                    .typed()
                    .search(&text, kind, limit)
                    .into_iter()
                    .cloned()
                    .collect();
                let panes = panes_of_terminals(&self.manager);
                let entries: Vec<serde_json::Value> = found
                    .iter()
                    .map(|entry| Self::typed_json(entry, &panes))
                    .collect();
                Ok(json!({ "entries": entries }))
            }
            Control::Typing => Ok(self.shell.typed().report()),
            Control::Replay { id, pane } => {
                let text = self
                    .shell
                    .typed()
                    .entry(id)
                    .map(|entry| entry.text.clone())
                    .ok_or_else(|| format!("no input history entry {id}"))?;
                let pane = self.pane(pane)?;
                let (said, text) = self.put_back_into(&text, Some(pane))?;
                Ok(json!({ "pane": pane.get(), "text": text, "said": said }))
            }
            Control::Snippet { text } => {
                let id = self
                    .shell
                    .typed()
                    .snippet(None, &text, crate::term::now_ms());
                let id = id.ok_or("nothing kept: no text, or input-history off")?;
                Ok(json!({ "id": id }))
            }
            _ => Ok(json!({})),
        }
    }

    /// The input history's entries added or changed since the last turn,
    /// published (`input.history`); whether it keeps anything, as the
    /// config says.
    fn tell_typed(&mut self) {
        let on = self.manager.config().input_history;
        let posted = {
            let mut typed = self.shell.typed();
            typed.set_on(on);
            typed.take_posted()
        };
        if posted.is_empty() || !self.kernel.heard("input.history") {
            return;
        }
        let panes = panes_of_terminals(&self.manager);
        // Each in the cause it was kept or changed in ([`typed::Entry`]'s
        // `cause`: a script's call keeping a snippet, what started a
        // command), never what is in effect when it is told: a command a
        // script typed, a snippet a listener kept, is heard one deeper in
        // its chain, so a listener keeping or typing what it hears stops.
        // One publish a cause, in order.
        let mut by_cause: Vec<(Option<script::Chain>, Vec<serde_json::Value>)> = Vec::new();
        for entry in &posted {
            let cause = entry.cause;
            let json = Self::typed_json(entry, &panes);
            match by_cause.iter_mut().find(|(of, _)| *of == cause) {
                Some((_, entries)) => entries.push(json),
                None => by_cause.push((cause, vec![json])),
            }
        }
        for (cause, entries) in by_cause {
            self.publish(
                "input.history",
                serde_json::json!({ "session": self.name, "entries": entries }),
                cause,
            );
        }
    }

    /// How the person types, as `stats` shows it.
    fn typing_stats(&mut self) {
        let charts = {
            let typed = self.shell.typed();
            (typed.report()["stats"]["keys"].as_u64().unwrap_or(0) > 0).then(|| typed.charts())
        };
        let level = |level: &str, charts| i3tui_tiles::LevelStats {
            level: level.to_owned(),
            steps: 0,
            states: 0,
            tried: 0,
            hit: 0,
            from: None,
            next: Vec::new(),
            most: Vec::new(),
            actions: Vec::new(),
            charts,
        };
        let mut levels: Vec<i3tui_tiles::LevelStats> = charts
            .map(|charts| level("typing · input history", charts))
            .into_iter()
            .collect();
        let shells = *self
            .shell
            .speculation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if shells.finds > 0 {
            let avg =
                u32::try_from(shells.finds_ms / u64::from(shells.finds.max(1))).unwrap_or(u32::MAX);
            levels.push(level(
                "speculation · find made early",
                vec![(
                    "find".to_owned(),
                    vec![
                        ("opened".to_owned(), shells.finds),
                        ("ms (avg)".to_owned(), avg),
                        ("made early".to_owned(), shells.finds_prefetched),
                        ("opened ready".to_owned(), shells.finds_ready),
                        ("lines kept".to_owned(), shells.lines_kept),
                        ("lines read".to_owned(), shells.lines_read),
                    ],
                )],
            ));
        }
        if shells.started > 0 {
            let ms = u32::try_from(shells.saved_ms).unwrap_or(u32::MAX);
            levels.push(level(
                "speculation · shells started early",
                vec![(
                    "shells".to_owned(),
                    vec![
                        ("started".to_owned(), shells.started),
                        ("used".to_owned(), shells.used),
                        ("wasted".to_owned(), shells.wasted),
                        ("ms saved".to_owned(), ms),
                        ("held off".to_owned(), shells.held_off),
                    ],
                )],
            ));
        }
        self.manager.set_host_stats(levels);
    }

    /// A notice posted however it is asked for (`notice.send`, a
    /// script's `imux::notice`): its level named, its text not empty.
    fn post_notice(
        &mut self,
        level: &str,
        title: Option<String>,
        text: &str,
        pane: Option<i3tui_tiles::PaneId>,
        from: &str,
    ) -> Result<u64, String> {
        let level = i3tui_tiles::Level::named(level)
            .ok_or_else(|| format!("no level {level}: info, warn or error"))?;
        if text.trim().is_empty() {
            return Err("a notice needs its text".to_owned());
        }
        Ok(self.manager.notify(level, title, text, pane, from))
    }

    /// `notice.send` and `notice.list`: a notice posted, or those kept.
    fn control_notices(&mut self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match control {
            Control::Notify {
                level,
                title,
                text,
                pane,
                terminal,
            } => {
                let pane = match (pane, terminal) {
                    (Some(n), _) => Some(self.pane(Some(n))?),
                    (None, Some(terminal)) => self.pane_of_terminal(terminal),
                    (None, None) => None,
                };
                let from = if self.caller.is_some() {
                    "service"
                } else {
                    "cli"
                };
                let id = self.post_notice(&level, title, &text, pane, from)?;
                Ok(json!({ "id": id }))
            }
            Control::Notices => {
                // The chat's are of what was said to the person, some of it
                // to them alone: a viewer reads what it may by `chat.read`.
                let all = self
                    .caller
                    .is_none_or(|role| role >= imux_kernel::Role::Operator);
                let notices: Vec<serde_json::Value> = self
                    .manager
                    .notices()
                    .iter()
                    .filter(|notice| all || notice.from != CHAT_NOTICE)
                    .map(|notice| {
                        json!({
                            "id": notice.id,
                            "level": notice.level.name(),
                            "title": notice.title,
                            "text": notice.text,
                            "pane": notice.pane.map(i3tui_tiles::PaneId::get),
                            "from": notice.from,
                            "at_ms": notice.at_ms,
                            "seen": notice.seen,
                        })
                    })
                    .collect();
                Ok(json!({ "notices": notices, "unseen": self.manager.unseen_notices().0 }))
            }
            _ => Ok(json!({})),
        }
    }

    /// The control requests about the session rather than a pane: its
    /// `Control::Services`: the kernel's services, the programs run, the
    /// extensions known (each with how it runs), the built-ins.
    fn services_report(&self) -> serde_json::Value {
        use serde_json::json;
        let services = self.kernel.services();
        json!({
            "services": &services,
            "programs": self.supervisor.names(),
            "extensions": self.runs.known.iter().map(|manifest| {
                let started = self.runs.kept.iter().any(|(kept, _)| kept.name == manifest.name);
                let running = self.supervisor.running(&manifest.name);
                let failing = self.supervisor.failing(&manifest.name);
                let waiting = self.supervisor.waiting(&manifest.name);
                let joined = services
                    .iter()
                    .any(|service| service.remote && service.name == manifest.name);
                json!({
                    "name": manifest.name,
                    "role": manifest.role,
                    "description": manifest.description,
                    "command": manifest.command,
                    "autostart": manifest.autostart,
                    "line": manifest.line,
                    "started": started,
                    "running": running,
                    // running, starting, failing or stopped, as :services.
                    // Running once its process is up and it has joined, as
                    // :services says it.
                    "state": crate::services::state(started, running && joined, failing),
                    "ends": waiting.as_ref().map(|waiting| waiting.ends),
                    "next_start_ms": waiting.as_ref().map(|waiting| {
                        u64::try_from(waiting.next.as_millis()).unwrap_or(u64::MAX)
                    }),
                    "last_exit": waiting.and_then(|waiting| waiting.last),
                    "log": crate::paths::extension_log(&self.dir(), &self.name, &manifest.name),
                })
            }).collect::<Vec<_>>(),
            "built_ins": crate::ext::BUILT_INS.iter().map(|name| json!({
                "name": name,
                "on": !self.off.iter().any(|off| off == name),
            })).collect::<Vec<_>>(),
        })
    }

    /// kernel, its config, its name.
    fn control_session(&mut self, control: Control) -> Result<serde_json::Value, String> {
        use serde_json::json;
        match control {
            control @ (Control::Errors { .. } | Control::ClearErrors { .. }) => {
                self.control_errors(&control)
            }
            Control::Usage => Ok(self.manager.usage_report()),
            Control::Operator => {
                let mut report = self.manager.operator_report();
                let shells = *self
                    .shell
                    .speculation
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                report["speculation"]["shells"] = serde_json::json!(shells);
                Ok(report)
            }
            control @ (Control::Notify { .. }
            | Control::Notices
            | Control::History { .. }
            | Control::Typing
            | Control::Replay { .. }
            | Control::Snippet { .. }
            | Control::NoteList { .. }
            | Control::NoteRead { .. }
            | Control::NoteSave { .. }
            | Control::NoteDelete { .. }
            | Control::ChatSend { .. }
            | Control::ChatRead { .. }
            | Control::ChatWho) => self.control_told(control),
            Control::Pane { pane, line } => {
                let id = self.pane(pane)?;
                self.in_pane(id, &line)?;
                let said = self.manager.message().map(str::to_owned);
                Ok(json!({ "pane": id.get(), "said": said }))
            }
            Control::Popup { command, cwd } => {
                Ok(json!({ "pane": self.popup(command, cwd)?.get() }))
            }
            Control::Streams { pane } => {
                let id = self.pane(pane)?;
                let terminal = self
                    .manager
                    .pane_report(id)
                    .and_then(|report| report["terminal"].as_u64())
                    .ok_or_else(|| format!("pane {id} is not a terminal"))?;
                let open: Vec<serde_json::Value> = self
                    .shell
                    .streams
                    .names(terminal)
                    .into_iter()
                    .map(|(name, readers)| json!({ "stream": name, "readers": readers }))
                    .collect();
                Ok(json!({ "pane": id.get(), "terminal": terminal, "open": open }))
            }
            Control::Views => Ok(self.views_report()),
            Control::Metrics => Ok(self.metrics_reply()),
            Control::Services => Ok(self.services_report()),
            Control::Actions => Ok(json!({ "actions": script::actions() })),
            // Asked by a script's imux::call, as deep as that script is;
            // from anyone else, a chain of its own.
            Control::Trigger { name, params } => {
                self.trigger_at(&name, params, self.caller, script::chain())
            }
            Control::Tasks => Ok(json!({
                "tasks": script::tasks()
                    .into_iter()
                    .map(|(script, name, value, text, age)| json!({
                        "script": script,
                        "name": name,
                        "value": value,
                        "text": text,
                        "age_ms": u64::try_from(age.as_millis()).unwrap_or(u64::MAX),
                    }))
                    .collect::<Vec<_>>(),
            })),
            // Answered in `handle`, where a service's answer can wait.
            Control::Call { method, .. } => Err(format!("{method}: no answer here")),
            Control::Reload => Ok(json!({ "said": self.reload(true)? })),
            Control::ReloadConfig => Ok(json!({ "said": self.reload(false)? })),
            // A plugin's service: started or stopped as `:services` does.
            Control::Run { name, on } if self.runs.plugins.iter().any(|def| def.name == name) => {
                self.run_plugin(&name, on)
            }
            Control::Run { name, on } => self.run_extension(&name, on),
            Control::Rename(to) => {
                self.rename(&to)?;
                // Said as the command line says it.
                Ok(
                    json!({ "session": self.name, "said": format!("the session is {} now", self.name) }),
                )
            }
            _ => Err("not a session request".to_owned()),
        }
    }

    /// The views: each one's clients, who follows it, its panes.
    fn views_report(&self) -> serde_json::Value {
        use serde_json::json;
        let mut names: Vec<String> = self.views.keys().cloned().collect();
        names.push(self.active.clone());
        names.sort();
        let views: Vec<serde_json::Value> = names
            .iter()
            .map(|name| {
                let panes: Vec<u32> = if *name == self.active {
                    self.manager.tree().panes()
                } else {
                    self.views[name].tree().panes()
                }
                .into_iter()
                .map(|place| self.manager.shown_pane(place).get())
                .fold(Vec::new(), |mut panes, pane| {
                    if !panes.contains(&pane) {
                        panes.push(pane);
                    }
                    panes
                });
                let clients = self.clients.values().filter(|client| client.view == *name);
                let followers: Vec<&str> = self
                    .clients
                    .values()
                    .filter(|client| {
                        client
                            .following
                            .as_ref()
                            .is_some_and(|follow| follow.view == *name)
                    })
                    .map(|client| client.view.as_str())
                    .collect();
                json!({
                    "view": name,
                    "clients": clients.count(),
                    "followed_by": followers,
                    "panes": panes,
                })
            })
            .collect();
        json!(views)
    }

    /// Runs `line` in pane `id`'s terminal.
    /// Runs `line` in pane `id` for a program, as a call's command line
    /// runs ([`Self::control_command`]): a pane's own command checked
    /// against the caller first, what it leaves to do done now, while the
    /// caller is known, and its failure the call's.
    /// The pane a call types into (`pane.type` by `send`, `pane.keys`
    /// and `imux send-keys` by `key`): one whose component has that
    /// command (a terminal, a feed), said in the call's words otherwise,
    /// never as the `:` line would.
    fn typed_into(&self, pane: Option<u32>, word: &str) -> Result<i3tui_tiles::PaneId, String> {
        let id = self.pane(pane)?;
        if self.manager.pane_has_command(id, word) {
            Ok(id)
        } else {
            Err(format!("pane {id} takes no typing"))
        }
    }

    fn in_pane(
        &mut self,
        id: i3tui_tiles::PaneId,
        line: &str,
    ) -> Result<serde_json::Value, String> {
        if let Some(role) = self.caller
            && let Some(command) = self.manager.pane_line_command(id, line)
        {
            self.may_run_here(role, &command)?;
        }
        let (effects, ran) = self.manager.pane_line(id, line);
        self.effects(None, effects);
        ran?;
        match self.manager.take_failure() {
            Some(why) => Err(why),
            None => Ok(serde_json::json!({ "pane": id.get() })),
        }
    }

    /// Puts `text` on the clipboard of every client attached to the view
    /// it was copied in (the one in the manager), by OSC 52 through its
    /// terminal: whichever of them the person copies from. Never one
    /// that only watches, nor one on another view: their terminals are
    /// not the copier's. Past [`CLIPBOARD_MOST`], on none: said, the
    /// paste buffer keeping it whole.
    fn copy(&mut self, text: &str) {
        let osc = match clipboard_frame(text) {
            Ok(osc) => osc,
            Err(why) => {
                self.manager.say(why);
                return;
            }
        };
        // Held to the frames' bound: a client behind on what it was sent
        // is given no copy to queue, each up to a megabyte and more, but
        // the newest once it catches up.
        for client in self.clients.values_mut() {
            if client.takes_copy(&self.active) {
                client.copied = Some(osc.clone());
                client.give_copy();
            }
        }
    }

    /// Writes the layout to its file, when it changed since it was last
    /// written: serialised only when something may have changed it
    /// ([`saver::LayoutSaver::touch`]), written off the session's thread.
    fn persist(&mut self) -> Result<(), String> {
        // How the writes handed over before went.
        if let Some(why) = self.saver.heard() {
            self.tell_unsaved(&why);
        }
        // Nothing changed since: not serialised again.
        if !self.saver.take_changed() {
            return Ok(());
        }
        self.persist_with(Wait::No)
    }

    /// [`Self::persist`] whether or not anything changed, written before
    /// it returns: how it went.
    fn persist_now(&mut self) -> Result<(), String> {
        self.persist_with(Wait::Yes)
    }

    fn persist_with(&mut self, wait: Wait) -> Result<(), String> {
        // No pane: nothing that reads back (the session ends, or is about
        // to; the layout before is the one kept).
        if self.saved.is_none() || self.manager.all_panes().is_empty() {
            return Ok(());
        }
        self.move_layout();
        self.leave_out_gone();
        let state = self.layout();
        self.write_layout(&state, wait)
    }

    /// The layout a rename could not move, moved now if it can be. One
    /// another session has taken over since is left to it.
    fn move_layout(&mut self) {
        let (Some(saved), Some(moved)) = (self.saved.clone(), self.saver.unmoved.clone()) else {
            return;
        };
        self.saver.settle();
        let theirs = saved.file_stem().is_some_and(|name| {
            let mut socket = name.to_owned();
            socket.push(".sock");
            crate::transport::answers(&self.socket.with_file_name(socket))
        });
        if theirs || crate::layouts::rename(&saved, &moved).is_ok() {
            self.saved = Some(moved);
            self.saver.unmoved = None;
            self.saver.forget();
        }
    }

    /// The layout to keep: every view, the one in the manager among them.
    fn layout(&self) -> i3tui_tiles::State {
        let mut state = self.manager.state();
        // The session's id: the same session when it is brought back.
        state.id = Some(session_id().to_owned());
        // Every named view, the one in the manager among them.
        state.view = Some(self.active.clone());
        state.home = Some(self.home.clone());
        state.views = self
            .views
            .iter()
            .map(|(name, view)| (name.clone(), view.arrangement()))
            .collect();
        state.views_sized = self
            .views
            .iter()
            .map(|(name, view)| (name.clone(), view.sizes()))
            .filter(|(_, sizes)| !sizes.is_empty())
            .collect();
        // Shown by a view, itself or by a place showing it.
        let places = state.places.clone();
        for view in self.views.values() {
            state.unshown.retain(|id| {
                !view.shows(*id)
                    && !places
                        .iter()
                        .any(|(place, pane)| pane == id && view.shows(*place))
            });
        }
        // What was deleted, as what is unshown: never a pane a view shows.
        let unshown = state.unshown.clone();
        state.deleted =
            i3tui_tiles::keeping_shapes(std::mem::take(&mut state.deleted), &mut |id| {
                unshown.contains(&id)
            });
        state
    }

    /// Writes layout `state` to its file, when it changed since: on the
    /// saver's thread, waited for when `wait` says. Why not, when it
    /// could not be (written, or made JSON at all): logged, and told on
    /// the bar (once for the same reason, until a write works again);
    /// one not waited for is heard at the next save.
    fn write_layout(&mut self, state: &i3tui_tiles::State, wait: Wait) -> Result<(), String> {
        let Some(path) = self.saved.clone() else {
            return Ok(());
        };
        let json = match serde_json::to_string_pretty(state) {
            Ok(json) => json,
            Err(err) => {
                let why = format!("{}: the layout is not JSON: {err}", path.display());
                if let Some(why) = self.saver.failed(why.clone()) {
                    self.tell_unsaved(&why);
                }
                return Err(why);
            }
        };
        match wait {
            Wait::No => {
                self.saver.save(&path, json);
                Ok(())
            }
            Wait::Yes => self.saver.save_now(&path, json).inspect_err(|why| {
                if let Some(why) = self.saver.failed(why.clone()) {
                    self.tell_unsaved(&why);
                }
            }),
        }
    }

    /// `why` the layout could not be saved: logged, and told on the bar.
    fn tell_unsaved(&mut self, why: &str) {
        imux_kernel::complain!("imux: {why}");
        self.manager.notify(
            i3tui_tiles::Level::Error,
            Some("the layout is not saved".to_owned()),
            why,
            None,
            "imux",
        );
    }

    /// Ends the session, as `imux kill` and `:kill-session` do: ended on
    /// purpose, its saved layout forgotten, unless `keep` (`imux kill
    /// --keep`, as `make run` restarts one) keeps it for `imux new -s
    /// NAME` to bring back. Kept is written first: one that cannot be
    /// (no state folder, one not writable, a full disk) leaves the
    /// session running, why on the bar, never ended with its layout
    /// lost: why, for the one who asked (`imux kill` says it and fails).
    fn kill(&mut self, layout: KillLayout) -> Result<(), String> {
        if layout == KillLayout::Keep {
            let kept = if self.saved.is_some() {
                self.persist_now()
            } else if self.unread.is_some() {
                // The one kept is there as it was: this session's was never
                // to be saved over it.
                Ok(())
            } else {
                Err(
                    "this session's layout is saved nowhere (started with a command over a saved \
                     layout, which stays as it is, or with no state folder)"
                        .to_owned(),
                )
            };
            if let Err(why) = kept {
                self.manager.notify(
                    i3tui_tiles::Level::Error,
                    Some("not killed: the layout could not be kept".to_owned()),
                    &format!("{why}; imux kill without --keep ends it"),
                    None,
                    "imux",
                );
                return Err(format!(
                    "not killed: the layout could not be kept: {why}; imux kill without --keep ends it"
                ));
            }
        }
        self.ending = Some("the session was killed".to_owned());
        self.keep = layout == KillLayout::Keep;
        Ok(())
    }

    /// Keeps the layout to come back to if the session was stopped (a
    /// signal, the machine going down, its server gone) or killed with
    /// `--keep`; forgets it when it was ended on purpose (killed, quit)
    /// or its last pane closed.
    fn finish(&mut self) {
        // What the notes' editors wrote last.
        self.notes_found();
        self.notes.editors_open(&[]);
        // The scripts' programs end with the session, given their grace.
        for ending in script::end_programs() {
            let _ = ending.join();
        }
        if self.kernel.heard("session.ending") {
            let why = self.ending.clone().unwrap_or_default();
            self.publish("session.ending", serde_json::json!({ "why": why }), None);
        }
        // Stopped by a signal just after programs ended (the machine going
        // down ends them first): the layout before they ended.
        let before = self
            .before_ends
            .take()
            .filter(|(at, _)| self.stopped && at.elapsed() < ENDS_GRACE * 2);
        // A failure is logged by the write (no bar is left to show it).
        if let Some((_, state)) = before.filter(|_| self.keep) {
            let _ = self.write_layout(&state, Wait::Yes);
        } else if self.keep {
            let _ = self.persist_now();
        } else {
            // A write begun before is done first: never one that brings
            // the file back after it is taken away.
            self.saver.settle();
            if let Some(path) = &self.saved
                && let Err(why) = crate::layouts::remove(path)
            {
                imux_kernel::complain!("imux: the layout is not forgotten: {why}");
            }
            // Ended on purpose: its extensions' logs go with its layout,
            // and what they kept by its id.
            forget_logs(&self.socket, &self.name);
            forget_records(session_id());
            if ID_LOCK.get().is_some() {
                let_go_id(session_id());
            }
        }
    }

    /// Does what woke the loop.
    fn handle(&mut self, msg: Msg) {
        self.metrics.handled();
        match msg {
            Msg::Attach {
                id,
                cols,
                rows,
                read_only,
                view,
                caps,
                link,
            } => self.attach(id, (cols, rows), (read_only, view), caps, link),
            Msg::Event { id, event } => self.event(id, event),
            Msg::PasteTooLarge { id, bytes } => self.paste_too_large(id, bytes),
            Msg::Gone { id } => {
                self.let_go(id, None);
                self.fit();
            }
            Msg::Info { replies } => {
                let _ = replies.try_send(Reply::Info(self.info()));
            }
            Msg::Kill { layout, replies } => {
                // Refused: said to the one who asked, the last word on its
                // connection; ended: its connection closes with the rest.
                if let (Err(why), Some(replies)) = (self.kill(layout), replies) {
                    let _ = replies.try_send(Reply::Control(Err(why)));
                }
            }
            Msg::Control {
                control: Control::Call { method, params },
                replies,
            } => self.call(&method, &params, replies),
            Msg::Control { control, replies } => {
                self.control_for(control, replies);
            }
            Msg::ControlAs {
                control,
                token,
                replies,
            } => self.control_as(control, &token, replies),
            Msg::RoleOf { token, replies } => {
                let _ = replies.try_send(self.joining(String::new(), Some(&token)).1);
            }
            Msg::Data => {}
            Msg::Join {
                name,
                token,
                link,
                traffic,
                id,
            } => {
                // Switched off: refused here, the one door every program
                // of its name comes in by, told why.
                if let Some(why) = self.extension_off(&name) {
                    let _ = id.try_send(Err(why));
                } else {
                    let (name, role) = self.joining(name, token.as_deref());
                    let remote = crate::host::Remote(link, traffic);
                    let joined = self.kernel.add_remote(&name, Box::new(remote), role);
                    // Joined only if it hears so: one gone since is let go,
                    // never left in the kernel with no link.
                    if id.try_send(Ok(joined)).is_err() {
                        self.kernel.remove(joined);
                        self.forget(joined);
                    }
                }
            }
            Msg::Says { id, message } => self.kernel.take(id, message),
            Msg::Left { id } => {
                self.kernel.remove(id);
                self.forget(id);
            }
        }
    }

    /// Calls kernel method `method` for a control request: a service's
    /// answer comes later, through [`Session::kernel_turn`]; the host's
    /// at once.
    /// `control` from an extension's program, its `token` naming it: held
    /// to the role its manifest gives it (a token none holds: a
    /// viewer's), as its own link is. An admin's runs as the owner's.
    fn control_as(&mut self, control: Control, token: &str, replies: mpsc::SyncSender<Reply>) {
        let (_, role) = self.joining(String::new(), Some(token));
        if role >= imux_kernel::Role::Admin {
            match control {
                Control::Call { method, params } => self.call(&method, &params, replies),
                control => self.control_for(control, replies),
            }
            return;
        }
        let needs = control.least_role();
        if role < needs {
            let _ = replies.try_send(Reply::Control(Err(format!(
                "needs the {} role; this extension is {}",
                needs.name(),
                role.name()
            ))));
            return;
        }
        if let Control::Call { method, params } = control {
            self.next_call += 1;
            let id = self.next_call;
            if self.kernel.call_as(id, &method, params.clone(), Some(role)) {
                self.calls.insert(id, Pending::Control(replies));
                return;
            }
            let host = imux_kernel::HostCall {
                from: imux_kernel::HOST,
                id,
                method: method.clone(),
                params,
                role,
            };
            let answer = crate::api::allowed(&method, role)
                .and_then(|()| self.answer_host_call(&host, Some(role)));
            let _ = replies.try_send(Reply::Control(answer));
            return;
        }
        // Its command lines (`imux run`) held to its role as a call's are.
        let before = self.caller.replace(role);
        self.control_for(control, replies);
        self.caller = before;
    }

    /// `control` done and answered: at once, but a command line that ran
    /// an extension's command, once the extension has said how it went
    /// (`imux run "dag x"` fails when the plan is refused).
    fn control_for(&mut self, control: Control, replies: mpsc::SyncSender<Reply>) {
        let line = matches!(control, Control::Command(_));
        let before = self.next_call;
        let answer = self.control(control);
        let ran: Vec<u64> = self
            .calls
            .iter()
            .filter(|(id, call)| line && **id > before && matches!(call, Pending::Command(..)))
            .map(|(id, _)| *id)
            .collect();
        let said = match answer {
            Ok(said) if !ran.is_empty() => said,
            answer => {
                let _ = replies.try_send(Reply::Control(answer));
                return;
            }
        };
        let told = Arc::new(std::sync::Mutex::new(Told {
            replies,
            left: ran.len(),
            said,
            failed: None,
        }));
        for id in ran {
            if let Some(Pending::Command(_, waits)) = self.calls.get_mut(&id) {
                *waits = Some(Arc::clone(&told));
            }
        }
    }

    fn call(&mut self, method: &str, params: &serde_json::Value, replies: mpsc::SyncSender<Reply>) {
        if let Err(why) = crate::host::an_object(method, params) {
            let _ = replies.try_send(Reply::Control(Err(why)));
            return;
        }
        self.next_call += 1;
        let id = self.next_call;
        if self.kernel.call(id, method, params.clone()) {
            self.calls.insert(id, Pending::Control(replies));
        } else {
            // The host's own method, answered as an extension's call is
            // (its view entered, keys.bind and the like): one path. From
            // the session's own user, the host's role; its command lines
            // run as the command line's.
            let call = imux_kernel::HostCall {
                from: imux_kernel::HOST,
                id,
                method: method.to_owned(),
                params: params.clone(),
                role: imux_kernel::Role::Admin,
            };
            let answer = self.answer_host_call(&call, None);
            let _ = replies.try_send(Reply::Control(answer));
        }
    }

    /// A call of the host's own methods answered, whoever made it: the
    /// view it names entered, an extension's method (`keys.bind`) or a
    /// control; a command line it runs held to `caller`'s role (none:
    /// the command line's own).
    fn answer_host_call(
        &mut self,
        call: &imux_kernel::HostCall,
        caller: Option<imux_kernel::Role>,
    ) -> Result<serde_json::Value, String> {
        self.enter_named(&call.params)?;
        if let Some(answer) = self.extension_method(call) {
            return answer;
        }
        let owner = owner_of(call)?;
        // The panes open before: a pane asked to be owned is the
        // service's only when it is made now, never one there already
        // (the one chat pane `pane.open` answers with).
        let before = owner.map(|_| self.open_panes());
        let mut answer = crate::host::control_of(&call.method, &call.params).and_then(|control| {
            self.caller = caller;
            let answer = self.control(control);
            self.caller = None;
            let answer = self.refused.take().map_or(answer, Err);
            // What a script it ran asked for (`imux::command` in a command
            // or key of a script) is done now, each held to the role it was
            // queued with (the caller's).
            self.script_actions();
            answer
        });
        if let (Some(owner), Some(before), Ok(opened)) = (owner, &before, &mut answer)
            && let Some(pane) = made_now(opened, before)
        {
            self.own_pane(owner, pane);
        }
        answer
    }

    /// The panes open now, by number.
    fn open_panes(&self) -> std::collections::HashSet<u32> {
        self.manager
            .all_panes()
            .into_iter()
            .map(i3tui_tiles::PaneId::get)
            .collect()
    }

    /// Pane `pane` service `owner`'s: closed when its connection ends,
    /// whatever became of the service (killed, stopped). Those already
    /// closed are let go of here.
    fn own_pane(&mut self, owner: imux_kernel::ServiceId, pane: u32) {
        let open = self.open_panes();
        self.runs.owned.retain(|(_, pane)| open.contains(pane));
        self.runs.owned.push((owner, pane));
    }

    /// What changed since the last look published (`pane.focused`,
    /// `pane.opened`, ...): once a turn, and around a script's command
    /// and call, so that what one causes is heard in its chain
    /// ([`script::causing`]).
    fn observe(&mut self) {
        let manager = &self.manager;
        let focused = self.focused_pane().map(i3tui_tiles::PaneId::get);
        // The count first: a title set after it is found next turn.
        let retitled = self.shell.retitled.load(Ordering::Acquire);
        let panes = || {
            let mut panes: Vec<u32> = manager
                .all_panes()
                .into_iter()
                .map(i3tui_tiles::PaneId::get)
                .collect();
            panes.sort_unstable();
            panes
        };
        self.seen.observe(
            &mut self.kernel,
            (panes, retitled),
            || {
                manager
                    .all_panes()
                    .into_iter()
                    .map(|id| crate::host::Now {
                        pane: id.get(),
                        title: manager.pane_title(id).unwrap_or_default(),
                        kind: manager.pane_component(id).unwrap_or_default().to_owned(),
                    })
                    .collect()
            },
            (&self.active, focused),
        );
    }

    /// The kernel's turn, after the session's: what changed published,
    /// the calls for the host answered, the answers for control requests
    /// sent, failed services made again, services' programs kept up.
    fn kernel_turn(&mut self) {
        self.observe();
        // An answer may bring another call: as deep as this, no deeper.
        for _ in 0..16 {
            let calls = self.kernel.take_host_calls();
            if calls.is_empty() {
                break;
            }
            for call in calls {
                // A command line it runs is held to its role.
                let answer = crate::api::allowed(&call.method, call.role)
                    .and_then(|()| self.answer_host_call(&call, Some(call.role)));
                self.kernel.answer(&call, answer);
            }
        }
        for (id, answer) in self.kernel.take_host_replies() {
            match self.calls.remove(&id) {
                Some(Pending::Control(replies)) => {
                    let _ = replies.try_send(Reply::Control(answer));
                }
                Some(Pending::Script(id)) => script::answer(id, answer),
                Some(Pending::Recall) => self.recalled(answer),
                Some(Pending::Command(name, told)) => {
                    if let Some(told) = told {
                        told.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .answered(&answer);
                    }
                    match answer {
                        Ok(serde_json::Value::Null) => {}
                        Ok(serde_json::Value::String(said)) => self.manager.say(said),
                        Ok(said) => self.manager.say(said.to_string()),
                        Err(why) => self.manager.say(format!("{name}: {why}")),
                    }
                }
                None => {}
            }
        }
        let now = Instant::now();
        self.kernel.tick(now);
        let mut said = self.kernel.take_faults();
        let env = self
            .shell
            .env
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        said.extend(self.supervisor.poll(now, &env));
        drop(env);
        for line in &said {
            imux_kernel::complain!("imux: {line}");
        }
        if let Some(last) = said.last() {
            self.manager.say(last.clone());
        }
    }

    /// `keys.bind`: `keys` bound to `command` (in `mode`), typed and
    /// checked before anything changes, kept only when the reload takes.
    fn bind_keys(&mut self, call: &imux_kernel::HostCall) -> Result<serde_json::Value, String> {
        let text = |key: &str| line_param(call, key);
        let keys = needed_line(call, "keys")?;
        let command = needed_line(call, "command")?;
        // Typed before anything is made of them: one chord, one
        // command as i3tui parses it, checked as it will run (run
        // later with no caller: held to the binder's role now),
        // and the config line written from them, not the text.
        let chord: i3tui_tiles::Chord = keys
            .parse()
            .map_err(|_| format!("\"keys\": {keys}: not one chord ($mod+k)"))?;
        // Read as the command line reads it (the host's commands, an
        // extension's or a script's, then i3tui's), no pane's own: it runs
        // wherever the focus is when the key is pressed.
        let parsed = self
            .manager
            .resolve_anywhere(&command)
            .map_err(|_| format!("\"command\": {command}: not a command"))?;
        // What is checked is what is kept: the line written, read back as
        // the config will read it. A line whose host command takes the
        // rest (`msg bob hi; exit`) would read back as a chain, so it is
        // refused rather than bound to mean something else.
        let line = parsed.to_string();
        let stored: i3tui_tiles::Command = line
            .parse()
            .map_err(|_| format!("\"command\": {command}: not a command"))?;
        if stored != parsed {
            return Err(format!(
                "\"command\": {command}: a key's line would read it otherwise ({stored})"
            ));
        }
        may_run_parsed(call.role, &stored)?;
        // Pressed, a key runs as the owner: one bound below admin runs
        // i3tui's own commands only, never a host line (a trigger, a
        // script's or an extension's command) its binder could not.
        if call.role < imux_kernel::Role::Admin && runs_host(&stored) {
            return Err(format!(
                "\"command\": {command}: a key bound below admin runs the session's own commands only (it runs as the owner)"
            ));
        }
        let held = self.manager.config().binding_chord(chord)?.to_string();
        let (keys, command) = (chord.to_string(), line);
        // In a mode of its own (made when there is none), or the
        // default one.
        let mode = text("mode")?;
        if mode.as_deref().is_some_and(|mode| mode.contains('"')) {
            return Err("\"mode\": a quote in a mode's name".to_owned());
        }
        // As the config names it: `command` is `default`, so one key
        // bound through either is one binding, the later winning.
        let mode = match mode.as_deref() {
            None | Some("command") => "default".to_owned(),
            Some(mode) => mode.to_owned(),
        };
        let line = if mode == "default" {
            format!("bindsym {keys} {command}")
        } else {
            format!("mode \"{mode}\" {{\nbindsym {keys} {command}\n}}")
        };
        // Over the config as it is now, never read again from disk (a
        // config file with an error since is no reason to refuse it);
        // kept for the reloads after.
        // For its key of its mode: a key bound again takes the place of
        // the line kept before, in the config as in `bound`.
        let mut config = self.manager.config().clone();
        config
            .extend_lines_for(&format!("{mode} {held}"), &line)
            .map_err(|err| format!("{line}: {err}"))?;
        self.bound.keep(mode, held, line);
        self.apply_config(config);
        Ok(serde_json::json!({ "keys": keys, "command": command }))
    }

    /// The host's methods for extensions themselves: registering
    /// commands, binding keys, setting bar segments. None for another.
    fn extension_method(
        &mut self,
        call: &imux_kernel::HostCall,
    ) -> Option<Result<serde_json::Value, String>> {
        use serde_json::json;
        let text = |key: &str| line_param(call, key);
        let needs = |key: &str| needed_line(call, key);
        // A command or a segment is its service's: one asked for from no
        // service (`imux call`, MCP) would be no one's, run by no one,
        // and would keep an extension from its own name.
        if call.from == imux_kernel::HOST
            && matches!(call.method.as_str(), "command.register" | "bar.set")
        {
            return Some(Err(format!(
                "{}: an extension's to call, for its own command or segment",
                call.method
            )));
        }
        if call.method.starts_with("fdc3.") {
            let app = call.params.get("app").and_then(serde_json::Value::as_str);
            let new = app.filter(|app| !self.fdc3.has_app(app));
            let answer = self.control_fdc3(&call.method, &call.params);
            // A service's own, not one `imux call` or MCP made.
            if let Some(app) = new
                && call.from != imux_kernel::HOST
            {
                self.fdc3.owned(app, call.from);
            }
            return Some(answer);
        }
        Some(match call.method.as_str() {
            "command.register" => needs("name").and_then(|name| {
                if let Some(why) = command_name_refused(&name) {
                    return Err(why);
                }
                // Every parameter read before anything changes: a bad
                // one leaves the commands as they were.
                let method = text("method")?.unwrap_or_else(|| format!("command.{name}"));
                let help = text("help")?.unwrap_or_default();
                let mut commands = self
                    .shell
                    .commands
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // Another service's command stays its own (the kernel's
                // rule for methods, the same one).
                // A script's command is the person's own config: no
                // extension's to take (the scripts' run first, by name).
                if script::commands().contains(&name) {
                    return Err(format!("{name} is a script's command"));
                }
                let holder = commands
                    .iter()
                    .find(|registered| registered.name == name)
                    .map(|registered| registered.service);
                if !imux_kernel::may_claim(holder, call.from, call.role) {
                    return Err(format!("{name} is another service's command"));
                }
                commands.retain(|registered| registered.name != name);
                commands.push(shell::Registered {
                    name: name.clone(),
                    service: call.from,
                    method: method.clone(),
                    help,
                });
                Ok(json!({ "command": name, "method": method }))
            }),
            "keys.bind" => self.bind_keys(call),
            "bar.set" => needs("segment").and_then(|segment| {
                if let Some(why) = segment_name_refused(&segment) {
                    return Err(why);
                }
                // Another service's segment stays its own, as a command
                // does (the one owner rule).
                let holder = self.segments.get(&segment).map(|(from, _)| *from);
                if !imux_kernel::may_claim(holder, call.from, call.role) {
                    return Err(format!("{segment} is another service's segment"));
                }
                match text("text")?.filter(|text| !text.is_empty()) {
                    Some(text) => {
                        self.segments.insert(segment.clone(), (call.from, text));
                    }
                    None => {
                        self.segments.remove(&segment);
                    }
                }
                self.show_status();
                Ok(json!({ "segment": segment }))
            }),
            _ => return None,
        })
    }

    /// Runs extension command `line` if its first word is one an
    /// extension registered: its method is called, its answer said.
    fn extension_command(&mut self, line: &str) -> bool {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let found = self
            .shell
            .commands
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|registered| registered.name == word)
            .cloned();
        let Some(registered) = found else {
            return false;
        };
        // A command runs into its own service's method only: the host
        // calls it, so one naming another's method would call that with
        // the host's role.
        if self.kernel.provider(&registered.method) != Some(registered.service) {
            self.manager.fail(format!(
                "{word}: {} is not its extension's",
                registered.method
            ));
            return true;
        }
        self.next_call += 1;
        let id = self.next_call;
        // The folder of the pane it was typed in, for what the words
        // name (a plan's file, an agent's repository).
        let cwd = self
            .manager
            .tree()
            .focused()
            .and_then(|pane| self.manager.pane_cwd(pane));
        let cwd = cwd.as_deref().map(proto::folder::value);
        let params = serde_json::json!({ "args": rest.trim(), "cwd": cwd });
        // Run for a service (`command.run`): with its role, never the
        // host's, so a command is no way round a method's least role.
        if self
            .kernel
            .call_as(id, &registered.method, params, self.caller)
        {
            self.calls
                .insert(id, Pending::Command(registered.name, None));
        } else {
            self.manager.fail(format!("{word}: its extension is gone"));
        }
        true
    }

    /// Forgets what service `id` registered: its commands, its segments;
    /// closes the panes it opened as its own.
    fn forget(&mut self, id: imux_kernel::ServiceId) {
        // Its own panes closed: a program it ran for someone (a peer's
        // run) does not outlive what was to read it.
        let (its, others) = std::mem::take(&mut self.runs.owned)
            .into_iter()
            .partition::<Vec<_>, _>(|(of, _)| *of == id);
        self.runs.owned = others;
        for (_, pane) in its {
            if let Ok(pane) = self.pane(Some(pane)) {
                self.manager.close_pane(pane);
            }
        }
        self.shell
            .commands
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|registered| registered.service != id);
        let effects = self.fdc3.forget_apps(id);
        if !effects.is_empty() {
            self.fdc3_deliver(effects, None, Instant::now());
        }
        let before = self.segments.len();
        self.segments.retain(|_, (of, _)| *of != id);
        if self.segments.len() != before {
            self.show_status();
        }
    }

    /// The bar's right end: the extensions' segments, then the clock.
    fn show_status(&mut self) {
        let status: Vec<&str> = self
            .segments
            .values()
            .map(|(_, text)| text.as_str())
            .collect();
        let mut status = status.join(" · ");
        if let Some(profile) = &self.profile {
            if !status.is_empty() {
                status.push_str(" · ");
            }
            status.push_str(profile);
        }
        self.manager.set_status(status);
        self.manager.set_clock(self.clock.clone());
    }

    /// What the scripts are told and asked for after the session's work:
    /// the terminals' events, a new focus, then the scripts' actions
    /// (which may tell them more), and what went wrong, said.
    fn scripts(&mut self, shell: &Shell) {
        // Each terminal's pane looked up once a turn, however many
        // notices it told (a lookup reads every pane's report).
        let mut panes: HashMap<u64, Option<i3tui_tiles::PaneId>> = HashMap::new();
        // What a terminal a script opened or typed into does is heard in
        // that one's chain ([`Self::in_cause`]).
        for event in shell.take_events() {
            match event {
                TermEvent::Output {
                    id,
                    program,
                    pattern,
                    line,
                } => self.in_cause(self.terminal_cause(id), |_| {
                    script::output(&pattern, &line, &program);
                }),
                // In the cause of what typed it: a script's, heard one
                // deeper in its chain.
                TermEvent::Fdc3 {
                    pane,
                    method,
                    params,
                } => self.fdc3_from_pane(pane, method, params),
                TermEvent::Key { pane, key, cause } => {
                    if self.kernel.heard("pane.key") {
                        self.publish(
                            "pane.key",
                            serde_json::json!({ "pane": pane, "key": key }),
                            cause,
                        );
                    }
                }
                TermEvent::Failed {
                    id,
                    program,
                    code,
                    from,
                } => {
                    if self.kernel.heard("pane.failed") {
                        self.in_cause(self.terminal_cause(id), |session| {
                            session.failed(id, &program, code, &from);
                        });
                    }
                }
                TermEvent::Notice {
                    id,
                    level,
                    title,
                    text,
                    from,
                } => {
                    let pane = *panes.entry(id).or_insert_with(|| self.pane_of_terminal(id));
                    self.in_cause(self.terminal_cause(id), |session| {
                        session.manager.notify(level, title, &text, pane, &from);
                    });
                }
                TermEvent::Built { id, line } => {
                    let pane = *panes.entry(id).or_insert_with(|| self.pane_of_terminal(id));
                    self.built(pane, &line);
                }
                TermEvent::Exited {
                    id,
                    program,
                    code,
                    signal,
                } => {
                    let cause = self.terminal_cause(id);
                    self.shell.causes.forget(id);
                    self.in_cause(cause, |session| {
                        script::emit("pane-exit", &program);
                        if session.kernel.heard("pane.exited") {
                            session.exited(id, &program, code, signal.as_deref());
                        }
                    });
                }
            }
        }
        // The timers due, and what the scripts' programs wrote: lines
        // left for the next turn wake it.
        script::run_timers();
        if script::programs_turn() {
            self.shell.waker.wake();
        }
        // Lines a flood brought past the most that wait: counted, said.
        for (pattern, n) in shell.take_skipped() {
            script::skipped(&pattern, n);
        }
        self.focus_hooks();
        self.script_actions();
        self.listen_topics();
        // Only the patterns new since the last turn: the shell's list is
        // written (a lock the pane readers wait on) only when it grows.
        for pattern in script::patterns_from(self.watched) {
            self.watched += 1;
            shell.watch(pattern);
        }
        self.tell_notices();
        self.tell_typed();
        self.tell_notes();
        self.tell_chat();
        self.tell_prefetch();
        // Every publish of the scripts' services was routed by now: one
        // not heard (refused, dropped) leaves no mark on the next turn.
        script::turn_over();
        let mut warnings = std::mem::take(&mut self.warnings);
        warnings.extend(
            script::take_errors()
                .into_iter()
                .map(|error| format!("script: {error}")),
        );
        if let Some(said) = Self::warn(&warnings) {
            self.manager.say(said);
        }
    }

    /// The config's lines left out as the session started, a notice each
    /// (the first [`MOST_SKIPPED`]), and all in the log; a saved layout
    /// that did not read, too.
    fn say_skipped(&mut self, skipped: &[String]) {
        if let Some(why) = self.unread.as_ref().map(|unread| unread.why) {
            self.tell_unsaved(why);
        }
        let warn = i3tui_tiles::Level::Warn;
        for line in skipped {
            imux_kernel::complain!("imux: {line} (left out)");
        }
        for line in skipped.iter().take(MOST_SKIPPED) {
            self.manager
                .notify(warn, None, &format!("left out: {line}"), None, "config");
        }
        if let Some(more) = skipped.len().checked_sub(MOST_SKIPPED).filter(|n| *n > 0) {
            let text = format!("{more} more config lines left out: the session's log lists them");
            self.manager.notify(warn, None, &text, None, "config");
        }
    }

    /// The one way what did not read is told: each to the log, the last
    /// one's first line as what is said on screen, given back.
    fn warn(warnings: &[String]) -> Option<String> {
        for warning in warnings {
            imux_kernel::complain!("imux: {warning}");
        }
        let last = warnings.last()?;
        let first = last.lines().next().unwrap_or(last);
        Some(if warnings.len() > 1 {
            format!("{first} (and {} more in the log)", warnings.len() - 1)
        } else {
            first.to_owned()
        })
    }

    /// The notices posted since the last turn: published
    /// (`notice.posted`), and told to the desktop when no one is looking.
    fn tell_notices(&mut self) {
        let posted = self.manager.take_posted();
        if posted.is_empty() {
            return;
        }
        let looking = self
            .clients
            .values()
            .any(|client| client.focused && !client.read_only);
        for notice in &posted {
            let title = notice.pane.and_then(|pane| self.manager.pane_title(pane));
            if self.kernel.heard("notice.posted") {
                self.publish(
                    "notice.posted",
                    serde_json::json!({
                        "id": notice.id,
                        "level": notice.level.name(),
                        "title": notice.title,
                        "text": notice.text,
                        "pane": notice.pane.map(i3tui_tiles::PaneId::get),
                        "pane_title": title,
                        "from": notice.from,
                        "at_ms": notice.at_ms,
                    }),
                    None,
                );
            }
            if !looking && !notice.seen && self.manager.config().desktop_notices {
                let heading = notice
                    .title
                    .clone()
                    .or(title)
                    .unwrap_or_else(|| format!("imux {}", self.name));
                self.desktop.tell(notice.level, &heading, &notice.text);
            }
        }
    }

    /// The pane terminal `id` is in.
    /// Build `line` ended well in `pane`: its tests warmed in its folder
    /// when speculation is on and the person has mostly run them next.
    fn built(&self, pane: Option<i3tui_tiles::PaneId>, line: &str) {
        if !self.manager.config().speculate {
            return;
        }
        let (Some(warmup), Some(cwd)) = (
            crate::warmup::Warmup::of(line),
            pane.and_then(|pane| self.manager.pane_cwd(pane)),
        ) else {
            return;
        };
        let (seen, followed) = self
            .shell
            .typed()
            .followed(line, |next| warmup.runs_tests(next));
        if crate::warmup::trusted(seen, followed) {
            crate::warmup::start(&warmup, &cwd, &self.shell);
        }
    }

    fn pane_of_terminal(&self, id: u64) -> Option<i3tui_tiles::PaneId> {
        self.manager.all_panes().into_iter().find(|pane| {
            self.manager
                .pane_report(*pane)
                .is_some_and(|report| crate::nu::runs_as(&report) == Some(id))
        })
    }

    /// Publishes that something terminal `id` runs failed with `code`
    /// (`from` the hooked shell or the program's exit), naming its pane
    /// and the weight it has now.
    fn failed(&mut self, id: u64, program: &str, code: u32, from: &str) {
        let pane = self.pane_of_terminal(id);
        self.publish(
            "pane.failed",
            serde_json::json!({
                "pane": pane.map(i3tui_tiles::PaneId::get),
                "terminal": id,
                "program": program,
                "code": code,
                "from": from,
                "errors": pane.map(|pane| self.manager.pane_errors(pane)),
                "workspace": pane.and_then(|pane| self.workspace_of(pane)),
            }),
            None,
        );
    }

    /// Publishes that terminal `id`'s program `program` ended with exit
    /// code `code`, naming its pane.
    fn exited(&mut self, id: u64, program: &str, code: Option<u32>, signal: Option<&str>) {
        let pane = self.pane_of_terminal(id);
        let title = pane.and_then(|pane| self.manager.pane_title(pane));
        self.publish(
            "pane.exited",
            serde_json::json!({
                "pane": pane.map(i3tui_tiles::PaneId::get),
                "terminal": id,
                "program": program,
                "code": code,
                "signal": signal,
                "title": title,
            }),
            None,
        );
    }

    /// Does what the scripts asked, each held to the role it was queued
    /// with. An action may run a script that asks for more: done in the
    /// same turn, up to [`script::MOST_A_TURN`] in all; what is left
    /// waits for the next turn, in order, its role kept, the loop woken
    /// for it.
    fn script_actions(&mut self) {
        let mut left = script::MOST_A_TURN;
        while left > 0 {
            let actions = script::take_some(left);
            if actions.is_empty() {
                break;
            }
            left -= actions.len();
            // Run by a timer, with nothing else come in: drawn, and the
            // layout saved, by a turn of their own.
            // Not for what changes nothing here: a read, an extension's.
            let asks = |action: &Action| match action {
                Action::Call { method, .. } => {
                    crate::api::find(method).is_none() || crate::api::reads_only(method)
                }
                Action::Publish(..) => true,
                _ => false,
            };
            if !actions.iter().all(|(action, _)| asks(action)) {
                self.shell.waker.wake();
            }
            for (action, role) in actions {
                self.act(action, role);
            }
        }
    }

    /// Does what a script asked, as `role` (none: the session's own): a
    /// caller's script never does more than its caller may, done now or
    /// later.
    fn act(&mut self, action: Action, role: Option<imux_kernel::Role>) {
        if let Some(role) = role {
            // A call is held to its method's own least role, as any
            // caller's is.
            let needs = match action {
                Action::Say(_) | Action::Call { .. } => imux_kernel::Role::Viewer,
                _ => imux_kernel::Role::Operator,
            };
            if role < needs {
                let why = format!(
                    "script: {} needs the {} role; its caller is {}",
                    action.what(),
                    needs.name(),
                    role.name()
                );
                // A call refused is still answered: its function hears why.
                if let Action::Call { id, .. } = action {
                    script::answer(id, Err(why.clone()));
                }
                self.manager.say(why);
                return;
            }
        }
        let (caller, refused) = (self.caller, self.refused.take());
        self.caller = role;
        // What it runs (a script's command) acts as the same role.
        script::acting(role, || self.act_as(action, role));
        if let Some(why) = self.refused.take() {
            self.manager.say(format!("script: {why}"));
        }
        (self.caller, self.refused) = (caller, refused);
    }

    fn act_as(&mut self, action: Action, role: Option<imux_kernel::Role>) {
        match action {
            // Checked as a call's command line is, before it runs: what it
            // binds or defines runs later with no caller to hold it to.
            Action::Command(line, _)
                if let Some(role) = role
                    && let Err(why) = self
                        .manager
                        .resolve(&line)
                        .map_err(|err| err.to_string())
                        .and_then(|parsed| self.may_run_here(role, &parsed)) =>
            {
                self.manager.say(format!("script: {why}"));
            }
            // In the chain it was asked in: a `trigger` in it is as deep,
            // and so is what it changes (`focus right`'s `pane.focused`),
            // heard one deeper, so listeners answering it stop.
            Action::Command(line, chain) => {
                if let Err(err) = self.caused(chain, |session| session.command(&line)) {
                    self.manager.say(format!("script: {err}"));
                }
            }
            Action::Open(command, cwd, hold, chain) => self.caused(chain, |session| {
                let spawn = Spawn {
                    command,
                    cwd,
                    hold,
                    ..Spawn::default()
                };
                if session
                    .manager
                    .open_saved(term::NAME, &spawn.to_saved())
                    .is_none()
                {
                    let why = session.not_opened();
                    session.manager.say(format!("script: {why}"));
                    // A task's, its end told as any's.
                    if hold {
                        let said = format!("task not started: {why}");
                        let _ = session.post_notice("error", None, &said, None, "script");
                    }
                }
            }),
            // What the terminal does next (its output, its exit) is heard
            // in the chain: the terminal keeps it, as it does whatever
            // types into it ([`Self::terminal_cause`]).
            Action::Send(text, chain) => self.caused(chain, |session| {
                let _ = session
                    .manager
                    .command(&format!("pane send {}", shell::escape(&text)));
            }),
            Action::Say(text) => self.manager.say(text),
            // Its `notice.posted` heard one deeper in the chain.
            Action::Notice(level, text, chain) => self.caused(chain, |session| {
                if let Err(err) = session.post_notice(&level, None, &text, None, "script") {
                    session.manager.say(format!("script: {err}"));
                }
            }),
            // As the session, but never under its own topics: a script
            // tells of its own things.
            Action::Publish(topic, ..)
                if imux_kernel::HOST_TOPICS
                    .iter()
                    .any(|prefix| topic.starts_with(prefix)) =>
            {
                self.manager
                    .say(format!("script: {topic} is the session's own topic"));
            }
            // Heard one deeper in the chain it was published in: only
            // here, where it goes out, so one refused or dropped leaves no
            // mark on the next of its topic.
            Action::Publish(topic, data, chain) => self.publish(&topic, data, Some(chain)),
            Action::Call {
                method,
                params,
                id,
                chain,
            } => self.caused(chain, |session| {
                session.script_call(&method, params, id, role);
            }),
            Action::Trigger(name, params, chain) => {
                if let Err(why) = self.trigger_at(&name, params, role, chain) {
                    self.manager.say(format!("script: {why}"));
                }
            }
        }
    }

    /// `run` done for a script, in the chain it asked in: what it
    /// changes in the session is published in that chain, its listeners
    /// one deeper ([`script::causing`]); what changed before it, a
    /// person's doing, is published first, outside it.
    fn caused<T>(&mut self, chain: script::Chain, run: impl FnOnce(&mut Self) -> T) -> T {
        self.in_cause(Some(chain), |session| {
            script::in_chain(chain, || run(session))
        })
    }

    /// The one way the session tells the kernel and the scripts what
    /// happened in a chain: `run` done as caused by `cause`, a script's
    /// chain, if one caused it (none: a person's doing, the session's
    /// own, or whatever cause is in effect around it). Everything it
    /// publishes meanwhile, every script hook and watcher it runs, is
    /// heard one deeper in that chain ([`script::causing`]), so a
    /// listener answering what it hears stops at [`script::MOST_DEPTH`]:
    ///
    /// - what was left to tell later before it (a person's notice, the
    ///   focus a person moved) is told first, outside it;
    /// - what it leaves to tell later (the notices it posted, its chat
    ///   lines, the panes it opened and the focus it moved) is told
    ///   before it ends, in it ([`Self::tell_deferred`]): a queue of what
    ///   to tell later belongs in there, or what fills it in a chain is
    ///   heard in none, and a listener answering it never stops;
    /// - the terminals it opens are kept with it: their output and their
    ///   exit, however late, are heard in it ([`Self::terminal_cause`]).
    ///
    /// Every publish goes through [`Self::publish`], which goes through
    /// here: none calls the kernel's own (a test holds it so).
    fn in_cause<T>(&mut self, cause: Option<script::Chain>, run: impl FnOnce(&mut Self) -> T) -> T {
        let Some(chain) = cause else {
            return run(self);
        };
        self.tell_deferred();
        let before = self.open_panes();
        script::causing(chain, || {
            let done = run(self);
            self.tell_deferred();
            self.terminals_opened(chain, &before);
            done
        })
    }

    /// What the session keeps to tell later, told now, in whatever cause
    /// is in effect ([`Self::in_cause`]): what changed (`pane.focused`,
    /// `pane.opened`, ...), the `focus` hooks, the notices posted, the
    /// chat's lines.
    fn tell_deferred(&mut self) {
        self.observe();
        self.focus_hooks();
        self.tell_notices();
        self.tell_chat();
    }

    /// The session publishes `topic`, caused by `cause` ([`Self::in_cause`]).
    /// The only call of the kernel's `publish`.
    fn publish(&mut self, topic: &str, data: serde_json::Value, cause: Option<script::Chain>) {
        self.in_cause(cause, |session| session.kernel.publish(topic, data));
    }

    /// The panes open now and not `before` (opened in `chain`): their
    /// terminals kept with it.
    fn terminals_opened(&self, chain: script::Chain, before: &std::collections::HashSet<u32>) {
        for pane in self.manager.all_panes() {
            if !before.contains(&pane.get())
                && let Some(terminal) = self.terminal_of(pane)
            {
                self.shell.causes.opened(terminal, chain);
            }
        }
    }

    /// The terminal pane `pane` shows, by number.
    fn terminal_of(&self, pane: i3tui_tiles::PaneId) -> Option<u64> {
        self.manager.pane_report(pane)?["terminal"].as_u64()
    }

    /// The chain what terminal `id` does now is caused in, if a script
    /// caused it: kept by the terminal, whatever typed into it
    /// ([`crate::term::Causes::of`]).
    fn terminal_cause(&self, id: u64) -> Option<script::Chain> {
        self.shell.causes.of(id)
    }

    /// Asks the store for the commands every session ran, for an iterm's
    /// Up ([`crate::shell::Shell::recalled`]): none while the input
    /// history is off or the store is not running.
    fn recall_commands(&mut self) {
        if !self.manager.config().input_history {
            return;
        }
        self.next_call += 1;
        let call = self.next_call;
        let params = serde_json::json!({ "kind": "command", "limit": RECALLED });
        if self.kernel.call(call, "store.typed", params) {
            self.calls.insert(call, Pending::Recall);
        }
    }

    /// The store's answer to [`Self::recall_commands`]: its commands, the
    /// newest first, kept for the iterms' Up.
    fn recalled(&self, answer: Result<serde_json::Value, String>) {
        let Ok(serde_json::Value::Array(rows)) = answer else {
            return;
        };
        let commands = rows
            .iter()
            .filter_map(|row| row.get("text").and_then(serde_json::Value::as_str))
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .collect();
        self.shell.set_recalled(commands);
    }

    /// The scripts' `focus` hooks told when the focus moved since they
    /// were last: in the chain of what moved it, when a script did.
    fn focus_hooks(&mut self) {
        let focused = self.manager.tree().focused();
        if focused != self.focused {
            self.focused = focused;
            if let Some(title) = focused.and_then(|id| self.manager.pane_title(id)) {
                script::emit("focus", &title);
            }
        }
    }

    /// A script's call of kernel method `method` (`imux::call`, a
    /// program's `call`), as `role` (none: the session's own, an
    /// admin's): a service's answer handed back when it comes, the
    /// host's at once, by the number `id` the script waits for it by.
    fn script_call(
        &mut self,
        method: &str,
        params: serde_json::Value,
        id: u64,
        role: Option<imux_kernel::Role>,
    ) {
        self.next_call += 1;
        let call = self.next_call;
        if self.kernel.call_as(call, method, params.clone(), role) {
            self.calls.insert(call, Pending::Script(id));
            return;
        }
        // The host's own, answered as `imux call` answers it, held to the
        // method's least role and its command lines to the caller's.
        let host = imux_kernel::HostCall {
            from: imux_kernel::HOST,
            id: call,
            method: method.to_owned(),
            params,
            role: role.unwrap_or(imux_kernel::Role::Admin),
        };
        let answer = crate::api::allowed(method, host.role)
            .and_then(|()| self.answer_host_call(&host, role));
        script::answer(id, answer);
    }

    /// Action `name` triggered with `params`, as `role` (none: the
    /// session's own): it needs an operator (an action runs code), its
    /// parameters are checked, `action.NAME` is published with them for
    /// the kernel's services, and the scripts' listeners hear it.
    fn trigger(
        &mut self,
        name: &str,
        params: serde_json::Value,
        role: Option<imux_kernel::Role>,
    ) -> Result<serde_json::Value, String> {
        // As deep as the script asking, if one is (its command line, its
        // call): 0, a chain of its own, from anyone else.
        self.trigger_at(name, params, role, script::chain())
    }

    /// [`Self::trigger`], in `chain`: what its listeners trigger is one
    /// deeper in it ([`script::Action::Trigger`]).
    fn trigger_at(
        &mut self,
        name: &str,
        params: serde_json::Value,
        role: Option<imux_kernel::Role>,
        chain: script::Chain,
    ) -> Result<serde_json::Value, String> {
        if chain.depth >= script::MOST_DEPTH {
            return Err(format!(
                "{name}: refused {} triggers deep (a listener triggering what it hears?)",
                script::MOST_DEPTH
            ));
        }
        let params = script::may_trigger(name, params, role)?;
        let topic = format!("action.{name}");
        // Heard one deeper in its chain, as its listeners are.
        if self.kernel.heard(&topic) {
            self.publish(
                &topic,
                serde_json::Value::Object(params.clone()),
                Some(chain),
            );
        }
        let heard = script::fire(name, &params, role, chain);
        Ok(serde_json::json!({ "action": name, "listeners": heard }))
    }

    /// `trigger NAME key=value …`: action NAME triggered, its parameters
    /// read as their types.
    fn trigger_command(&mut self, rest: &str) -> Result<String, String> {
        let (name, words) = rest.split_once(' ').unwrap_or((rest, ""));
        if name.is_empty() {
            let names: Vec<String> = script::actions()
                .iter()
                .filter_map(|action| action["name"].as_str().map(str::to_owned))
                .collect();
            return Err(if names.is_empty() {
                format!("{TRIGGER} NAME key=value …: no script registered an action")
            } else {
                format!("{TRIGGER} NAME key=value …: {}", names.join(", "))
            });
        }
        let params = script::words_of(name, words)?;
        let answer = self.trigger(name, serde_json::Value::Object(params), self.caller)?;
        Ok(format!(
            "{name} triggered ({} listening)",
            answer["listeners"].as_u64().unwrap_or(0)
        ))
    }

    /// The kernel's topics the scripts listen to, subscribed: by a
    /// service of their own (a viewer's, which hears all a viewer may),
    /// made again when they change.
    fn listen_topics(&mut self) {
        let wanted = script::topics();
        if wanted == self.runs.listening.1 {
            return;
        }
        if let Some(id) = self.runs.listening.0.take() {
            self.kernel.remove(id);
        }
        if !wanted.is_empty() {
            self.runs.listening.0 = self.kernel.add_local(Box::new(|| {
                Box::new(crate::script_service::Listening::new(script::topics()))
            }));
        }
        self.runs.listening.1 = wanted;
    }

    /// The scripts' tasks given to the monitor: whether they changed.
    /// Copied only when they did.
    fn show_tasks(&mut self) -> bool {
        let Some(tasks) = script::tasks_changed(&mut self.runs.tasks_seen) else {
            return false;
        };
        let tasks = tasks
            .into_iter()
            .map(|(script, name, value, text, _)| i3tui_tiles::Task {
                chip: if name == script {
                    script
                } else {
                    format!("{script}:{name}")
                },
                text,
                progress: value.map_or(i3tui_tiles::Progress::Busy, |value| {
                    // Held to 0..=100 when it was set.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    i3tui_tiles::Progress::Percent(value.round() as u8)
                }),
            })
            .collect();
        self.manager.set_tasks(tasks)
    }

    fn info(&self) -> Info {
        Info {
            name: self.name.clone(),
            panes: self.manager.all_panes().len(),
            clients: self.clients.len(),
            size: self
                .areas
                .get(&self.active)
                .or_else(|| self.areas.values().next())
                .map(|area| (area.width, area.height)),
            started: self.started,
            pid: std::process::id(),
            id: session_id().to_owned(),
        }
    }

    /// The metrics now, each pane's counters with them.
    fn sample(&mut self, publish: bool) -> serde_json::Value {
        let panes = self
            .manager
            .all_panes()
            .into_iter()
            .map(|pane| (pane.get(), self.manager.pane_metrics(pane)))
            .collect();
        self.metrics.sample(panes, self.clients.len(), publish)
    }

    /// `session.metrics`' answer: a sample, the session's id with it
    /// (what its records, dag runs and agents, are kept by), and its name
    /// now (what `imux -t` reaches it by, after a rename too).
    fn metrics_reply(&mut self) -> serde_json::Value {
        let mut sample = self.sample(false);
        sample["session_id"] = serde_json::Value::from(session_id());
        sample["session"] = serde_json::Value::from(self.name.as_str());
        sample
    }

    /// Publishes a metrics sample, when one is due.
    fn sample_due(&mut self) {
        if self.metrics.due() {
            let sample = self.sample(true);
            self.publish("metrics.sample", sample, None);
            self.typing_stats();
            // How each pane, key and command is used, for the store: when
            // it changed, never the same again each ten seconds.
            if self.kernel.heard("usage.panes") {
                let usage = self.manager.usage_report();
                if self.seen.usage_changed(&usage) {
                    self.publish("usage.panes", usage, None);
                }
            } else {
                // Heard again later: told at once.
                self.seen.forget_usage();
            }
            // The person's actions since the last, for the store: never
            // what is typed into a program.
            if self.kernel.heard("operator.events") {
                let events = self.manager.take_operator_events();
                if !events.is_empty() {
                    let report = self.manager.operator_report();
                    self.publish(
                        "operator.events",
                        serde_json::json!({ "events": events, "next": report["next"], "accuracy": report["accuracy"] }),
                        None,
                    );
                }
            }
        }
        if let Some(spans) = self.metrics.spans_due(&self.name) {
            self.publish("perf.spans", spans, None);
        }
    }

    /// The work after a turn's messages: the scripts, the kernel, the
    /// terminals' ticks, panes ended taken away; in debug mode, each
    /// timed, and where the time went put on the bar each second.
    /// Whether the screen changed.
    fn turn_end(&mut self, shell: &Shell, profiled_at: &mut Instant) -> bool {
        let phase = self.metrics.phases.start("imux.scripts");
        self.scripts(shell);
        self.metrics.phases.add(phase);
        self.sample_due();
        let phase = self.metrics.phases.start("imux.kernel");
        self.kernel_turn();
        self.metrics.phases.add(phase);
        // A program's end is told before its pane is seen to end: what
        // came since is heard now, while its pane is still there.
        let phase = self.metrics.phases.start("imux.scripts");
        self.scripts(shell);
        self.metrics.phases.add(phase);
        let phase = self.metrics.phases.start("imux.tick");
        self.tutor_turn();
        let mut dirty = self.tick();
        self.fdc3_channel_changes();
        self.metrics.phases.add(phase);
        // Two phases: the panes ended now, then what their programs told
        // before they were seen to end (a terminal queues its exit before
        // it says it ended), heard while they are still there, then those
        // panes closed. A program ending between a drain and a reap
        // closed its pane first, its exit told with no pane to name.
        let phase = self.metrics.phases.start("imux.reap");
        let ended = self.manager.ended_panes();
        if !ended.is_empty() {
            self.scripts(shell);
            if self
                .before_ends
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() >= ENDS_GRACE)
            {
                self.leave_out_gone();
                self.before_ends = Some((Instant::now(), self.layout()));
            }
        }
        let reaped = self.manager.reap_these(ended);
        self.leave_out_gone();
        self.metrics.phases.add(phase);
        if reaped {
            dirty = true;
        }
        let has_panes = !self.manager.all_panes().is_empty();
        if self.had_panes && !has_panes {
            if reaped {
                // Its program ended: ended by a signal coming next?
                self.emptied_at = Some(Instant::now());
            } else if self.ending.is_none() {
                self.ending = Some("the last pane closed".to_owned());
            }
        }
        if has_panes {
            self.emptied_at = None;
        } else if self.emptied_at.is_some_and(|at| at.elapsed() >= ENDS_GRACE)
            && self.ending.is_none()
        {
            self.ending = Some("the last pane closed".to_owned());
        }
        self.had_panes = has_panes;
        self.tell_focus();
        // In debug mode, where the time went, on the bar each second.
        if self.metrics.phases.shown() && profiled_at.elapsed() >= Duration::from_secs(1) {
            let line = self.metrics.phases.line(profiled_at.elapsed());
            *profiled_at = Instant::now();
            self.profile = Some(line);
            self.show_status();
            dirty = true;
        }
        dirty | self.show_tasks()
    }

    /// Tells the programs that asked whether their pane has the focus: it
    /// is the one a person types in, their own terminal's window focused.
    fn tell_focus(&self) {
        if !self.shell.focus_heard() {
            return;
        }
        let typists = self.clients.values();
        let focused: Vec<u64> = typists
            .filter(|client| client.focused && client.may_input())
            .filter_map(|client| {
                let view = client.shown();
                let tree = if view == self.active {
                    self.manager.tree()
                } else {
                    self.views.get(view)?.tree()
                };
                let pane = self.manager.shown_pane(tree.focused()?);
                crate::nu::runs_as(&self.manager.pane_report(pane)?)
            })
            .collect();
        self.shell.tell_focus(&focused);
    }

    /// The panes closed by any way left out of every view no client has
    /// in the manager: never listed nor saved in one, so a saved layout
    /// always reads back.
    fn leave_out_gone(&mut self) {
        for view in self.views.values_mut() {
            self.manager.leave_out_gone(view);
        }
    }

    /// The bar's clock, read when its minute has turned (`next`, then
    /// moved to the next one) or the config's `timezone` is another than
    /// the one it was read in: whether it changed.
    fn clock_turn(&mut self, (next, read_in): &mut (Instant, String)) -> bool {
        let zone = self.manager.config().timezone;
        let name = zone.name();
        if Instant::now() < *next && *read_in == name {
            return false;
        }
        *read_in = name;
        let now = zone.now();
        let left = 60 - u64::from(chrono::Timelike::second(&now).min(59));
        *next = Instant::now() + Duration::from_secs(left);
        let clock = now.format("%H:%M").to_string();
        if clock == self.clock {
            return false;
        }
        self.clock = clock;
        self.show_status();
        true
    }

    /// The terminals just opened given the size of the place they have,
    /// before their programs have asked for it: the view laid out at once,
    /// not at the next frame. Left as they are with no client, which alone
    /// says how big the screen is.
    fn size_new(&mut self) {
        let full = self.areas.get(&self.active).copied();
        let sized = full.filter(|_| !self.clients.is_empty());
        self.shell
            .sizes_new
            .store(sized.is_some(), Ordering::Relaxed);
        if !self.shell.opened_new() {
            return;
        }
        if let Some(full) = sized {
            self.lay_out(full);
        }
        self.shell.go_on_new();
    }

    /// The view laid out in `full`, each pane given its size, drawn on no
    /// screen.
    fn lay_out(&mut self, full: Rect) {
        let sizing = self.sizing();
        self.manager.set_sizing(Some(sizing));
        // A bug in what it shows is said as the screen is drawn.
        let _ = guarded(|| {
            let mut whole = ratatui::buffer::Buffer::empty(full);
            let _ = self.manager.render(full, &mut whole);
        });
    }

    /// Draws the screen for every client whose writer is ready for a
    /// frame; one too far behind is let go. Whether one was passed over,
    /// to be drawn for once it is ready.
    fn draw(&mut self) -> bool {
        let began = Instant::now();
        let mut sent = 0;
        let mut owed = false;
        let mut views: Vec<String> = self
            .clients
            .values()
            .map(|client| client.shown().to_owned())
            .collect();
        views.sort();
        views.dedup();
        // Drawing is no use of a view: the view used last stays the one
        // a call without a view acts in. Drawn last, it is back in the
        // manager with no swap more.
        let was = self.active.clone();
        if let Some(at) = views.iter().position(|view| *view == was) {
            let last = views.len() - 1;
            views.swap(last, at);
        }
        self.share_sizes(&views);
        let mut behind = Vec::new();
        let mut panicked = Vec::new();
        for view in views {
            self.enter(&view);
            let full = self.areas.get(&view).copied();
            let sizing = self.sizing();
            self.manager.set_sizing(Some(sizing));
            let manager = &mut self.manager;
            let phases = &mut self.metrics.phases;
            for (id, client) in self
                .clients
                .iter_mut()
                .filter(|(_, client)| client.shown() == view)
            {
                // Still writing the frames before: drawn for when they are
                // written, up to date then, never a queue of old frames.
                if !client.ready() {
                    let since = *client.waited.get_or_insert_with(Instant::now);
                    if since.elapsed() >= STALL {
                        behind.push(*id);
                    } else {
                        owed = true;
                    }
                    continue;
                }
                client.waited = None;
                client.give_copy();
                let caps = client.caps;
                let glyphs = caps.default_glyphs(manager.config());
                let phase = phases.start("imux.draw.render");
                // A bug in what this screen shows ends no session: the
                // client is told in its place, and the next change draws
                // again.
                let drawn = guarded(|| {
                    let drawn = client.terminal.draw(|frame| {
                        match full.filter(|full| *full != frame.area()) {
                            Some(full) => cropped(manager, full, frame),
                            None => manager.view(frame),
                        }
                        caps.fit(frame.buffer_mut(), glyphs);
                    });
                    drawn.is_ok()
                })
                .unwrap_or_else(|bug| {
                    let drawn = client.terminal.draw(|frame| {
                        in_its_place(&bug.why, frame.area(), frame.buffer_mut());
                    });
                    let ok = drawn.is_ok();
                    if bug.new {
                        panicked.push(bug.why);
                    }
                    ok
                });
                phases.add(phase);
                if !drawn {
                    behind.push(*id);
                    continue;
                }
                let bytes = caps.sixteen(client.sink.take());
                sent += bytes.len();
                if !bytes.is_empty() && !client.send(Reply::Output(bytes)) {
                    behind.push(*id);
                }
            }
        }
        if self.active != was {
            self.enter(&was);
        }
        self.metrics.drawn(began, sent);
        for why in panicked {
            let text = format!("a screen could not be drawn, a bug in imux: {why}");
            let error = i3tui_tiles::Level::Error;
            self.manager.notify(error, None, &text, None, "imux");
        }
        for id in behind {
            self.detach(id, "the client fell behind");
        }
        owed
    }
}

/// The view drawn at its size, `full`, and as much of it as `frame`
/// holds shown: a client smaller than the view it shows (following)
/// sees its top left, the panes sized as the view has them.
fn cropped<A: i3tui_tiles::App>(
    manager: &mut i3tui_tiles::Manager<A>,
    full: Rect,
    frame: &mut ratatui::Frame<'_>,
) {
    let mut whole = ratatui::buffer::Buffer::empty(full);
    let cursor = manager.render(full, &mut whole);
    let shown = frame.area();
    let buf = frame.buffer_mut();
    for y in shown.top()..shown.bottom() {
        for x in shown.left()..shown.right() {
            if let (Some(from), Some(to)) = (whole.cell((x, y)), buf.cell_mut((x, y))) {
                *to = from.clone();
            }
        }
    }
    if let Some(cursor) = cursor.filter(|cursor| shown.contains(*cursor)) {
        frame.set_cursor_position(cursor);
    }
}

/// `request`, from an extension's program with `token`, held to the role
/// its manifest gives it (a token none holds: a viewer's): a stream
/// written to, or read waiting ([`crate::streams::WAIT`]: its pane held
/// back while it is behind), takes an operator; an attach below admin
/// only watches; a kill takes an admin (refused, said); a control is
/// checked as [`Request::ControlAs`]; a service joins with this token,
/// whatever token the request inside names.
/// None: refused (said, where the request waits for an answer).
fn held_to_role(
    request: Request,
    token: String,
    msgs: &mpsc::SyncSender<Msg>,
    stream: &mut Stream,
) -> Option<Request> {
    use imux_kernel::Role;
    let (replies, answer) = mpsc::sync_channel(1);
    msgs.send(Msg::RoleOf {
        token: token.clone(),
        replies,
    })
    .ok()?;
    let role = answer.recv_timeout(Duration::from_secs(10)).ok()?;
    let mut refused = |why: String| {
        let _ = proto::send_reply(stream, &Reply::Control(Err(why)));
        None
    };
    match request {
        // The envelope's token, never one the request inside names: no
        // service joins, nor control runs, as another extension (or, a
        // token left out, as the owner).
        Request::Service { name, .. } => Some(Request::Service {
            name,
            token: Some(token),
        }),
        Request::Control(control) | Request::ControlAs { control, .. } if role < Role::Admin => {
            Some(Request::ControlAs { control, token })
        }
        request if role >= Role::Admin => Some(request),
        Request::Stream { name, send, .. }
            if role < Role::Operator
                && (send
                    || !crate::streams::read_only(&name)
                    || name.ends_with(crate::streams::WAIT)) =>
        {
            let what = if send || !crate::streams::read_only(&name) {
                format!("writing to a pane's {name}")
            } else {
                format!("reading a pane's {name} (its pane held back while behind)")
            };
            refused(format!(
                "{what} needs the operator role; this extension is {}",
                role.name()
            ))
        }
        Request::Kill | Request::KillKeeping => refused(format!(
            "ending the session needs the admin role; this extension is {}",
            role.name()
        )),
        // An envelope in an envelope: refused.
        Request::As { .. } => None,
        Request::Attach {
            cols,
            rows,
            caps,
            view,
            ..
        } => Some(Request::Attach {
            cols,
            rows,
            read_only: true,
            caps,
            view,
        }),
        request => Some(request),
    }
}

/// Writes connection `writer`'s replies as they come, a frame counted off
/// `written` as it goes, until the last word of a question (its answer)
/// or a write that fails: then the connection is closed.
fn write_replies(writer: &mut Stream, outbox: &mpsc::Receiver<Reply>, written: &AtomicUsize) {
    for reply in outbox {
        let last = matches!(
            reply,
            Reply::Exit(_) | Reply::Info(_) | Reply::Control(_) | Reply::Switch(_)
        );
        let frame = matches!(reply, Reply::Output(_));
        let sent = proto::send_reply(writer, &reply).is_ok();
        if frame {
            written.fetch_sub(1, Ordering::AcqRel);
        }
        if !sent || last {
            break;
        }
    }
    let _ = writer.shutdown(std::net::Shutdown::Both);
}

/// How long a connection has, all told, to send its first request: one
/// that sends nothing, or trickles it a byte at a time, holds its thread
/// no longer.
const FIRST_REQUEST_WAIT: Duration = Duration::from_secs(10);

/// A connection read until `until`, all told: each read waits only as
/// long as is left, so no read's bytes put the end off.
struct ByDeadline<'a> {
    stream: &'a Stream,
    until: Instant,
}

impl io::Read for ByDeadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        #[expect(
            clippy::disallowed_methods,
            reason = "a Read passed on; its reader (read_exact) reads an interrupted read again"
        )]
        io::Read::read(&mut &*self.stream, buf)
    }
}

/// The first request on `stream`, sent whole within `wait` (none: the
/// client gone first); the stream waiting on reads as long as they take
/// again after.
fn first_request(stream: &Stream, wait: Duration) -> io::Result<Option<Request>> {
    let asked = proto::read_request(&mut ByDeadline {
        stream,
        until: Instant::now() + wait,
    });
    stream.set_read_timeout(None)?;
    asked
}

/// What a connection turned away before anything it asked was read or
/// done is told, as its first reply: the reason, as a refusal of its own
/// ([`Reply::Refused`]), so a client asks again only then, never after
/// an answer of what ran.
fn refusal(why: &str) -> Vec<u8> {
    let mut frame = Vec::new();
    let _ = proto::send_reply(&mut frame, &Reply::Refused(why.to_owned()));
    frame
}

/// Serves connection `stream` as client `id`: its replies written on a
/// thread of their own, its requests read here and handed to the loop.
///
/// Its first request is what the connection is for: a question (answered,
/// then closed), a kill, a stream, a service, or an attach, after which
/// it carries that client's keys, mouse and resizes and nothing else.
/// Nothing later on it asks for more than its first did: a request held
/// to an extension's role, or an attach that only watches, is never
/// followed by a kill or a control with the owner's rights.
///
/// Until that first request, it holds `waiting`, a place among the
/// connections yet to say what they are for; given up once it has, so a
/// connection that lasts (a client, a stream, a service) never keeps
/// another out.
fn serve(id: u64, stream: Stream, waiting: Waiting, msgs: &mpsc::SyncSender<Msg>, shell: &Shared) {
    let mut reader = stream;
    let asked = match first_request(&reader, FIRST_REQUEST_WAIT) {
        // An extension's program: held to its role first.
        Ok(Some(Request::As { token, request })) => {
            let Some(request) = held_to_role(*request, token, msgs, &mut reader) else {
                return;
            };
            Ok(Some(request))
        }
        asked => asked,
    };
    drop(waiting);
    // A stream's connection is the stream's from its first request on.
    let first = match asked {
        Ok(Some(Request::Stream {
            pane,
            name,
            terminal,
            send,
        })) => {
            connect_stream(reader, (pane, terminal, send), &name, msgs, shell);
            return;
        }
        Ok(Some(Request::Service { name, token })) => {
            connect_service(reader, name, token, msgs);
            return;
        }
        Ok(Some(first)) => first,
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            let why = format!(
                "this session's imux ({}) does not know that request: started by another \
                 version, it takes the new one once it is started again",
                env!("CARGO_PKG_VERSION")
            );
            let _ = proto::send_reply(&mut reader, &Reply::Control(Err(why)));
            return;
        }
        Ok(None) | Err(_) => return,
    };
    let Ok(mut writer) = reader.try_clone() else {
        return;
    };
    let (replies, outbox) = mpsc::sync_channel::<Reply>(BACKLOG);
    let unsent = Arc::new(AtomicUsize::new(0));
    let written = Arc::clone(&unsent);
    // No thread to write its replies (the system out of them): the
    // connection told so and closed, never the server ended.
    if std::thread::Builder::new()
        .spawn(move || write_replies(&mut writer, &outbox, &written))
        .is_err()
    {
        let _ = io::Write::write_all(&mut reader, &refusal(NO_THREAD));
        return;
    }
    let msg = match first {
        Request::Attach {
            cols,
            rows,
            read_only,
            caps,
            view,
        } => {
            let Ok(closer) = reader.try_clone() else {
                return;
            };
            Msg::Attach {
                id,
                cols,
                rows,
                read_only,
                view,
                caps,
                link: Link {
                    replies: replies.clone(),
                    unsent: Arc::clone(&unsent),
                    closer,
                },
            }
        }
        // A question and its answer are a connection of their own (the
        // answer its last word, closing it): nothing after it is read.
        Request::Info => Msg::Info { replies },
        Request::Kill => Msg::Kill {
            layout: KillLayout::Forget,
            replies: Some(replies),
        },
        Request::KillKeeping => Msg::Kill {
            layout: KillLayout::Keep,
            replies: Some(replies),
        },
        Request::Control(control) => Msg::Control { control, replies },
        Request::ControlAs { control, token } => Msg::ControlAs {
            control,
            token,
            replies,
        },
        // An attached client's own (an event, a paste too large) with no
        // attach before it, or an envelope in an envelope: nothing.
        _ => return,
    };
    let attached = matches!(msg, Msg::Attach { .. });
    if msgs.send(msg).is_err() || !attached {
        return;
    }
    serve_attached(id, &mut reader, msgs);
}

/// Serves attached client `id`'s connection past its attach: its keys,
/// mouse, pastes and resizes alone (a question asked on it is not taken,
/// never answered by cutting the client off; a kill or a second attach
/// is not its to send), until it ends.
fn serve_attached(id: u64, reader: &mut Stream, msgs: &mpsc::SyncSender<Msg>) {
    loop {
        let msg = match proto::read_request(reader) {
            Ok(Some(Request::Event(event))) => Msg::Event { id, event },
            Ok(Some(Request::PasteTooLarge(bytes))) => Msg::PasteTooLarge { id, bytes },
            Ok(Some(_)) => continue,
            // Another imux's event, not known here: left out.
            Err(err) if err.kind() == io::ErrorKind::InvalidData => continue,
            Ok(None) | Err(_) => break,
        };
        if msgs.send(msg).is_err() {
            return;
        }
    }
    let _ = msgs.send(Msg::Gone { id });
}

/// The session's side of its terminals, once it is made: what a
/// stream's connection reads and writes through.
type Shared = Arc<std::sync::OnceLock<Arc<Shell>>>;

/// A channel's reader done writing (`reading`, its bytes sent by
/// `sender` on `connection`), let go as soon as its connection is gone
/// altogether (its client ended, where the system tells:
/// [`crate::transport::hung_up`]): never listed as reading
/// (`pane.streams`) until the channel next carries a word. Watched until
/// then, its sender ends, or terminal `terminal` goes.
fn let_go_when_gone(
    reading: &mut Option<crate::streams::Reading<'_>>,
    sender: &std::thread::JoinHandle<()>,
    connection: &Stream,
    streams: &crate::streams::Hub,
    terminal: u64,
) {
    while reading.is_some() && !sender.is_finished() && streams.has(terminal) {
        if crate::transport::hung_up(connection, HANG_UP_LOOK) {
            drop(reading.take());
        }
    }
}

/// How long a channel's reader done writing is watched at a time for its
/// connection's end ([`crate::transport::hung_up`]): between looks, its
/// pane gone or its sender ended is seen.
const HANG_UP_LOOK: Duration = Duration::from_millis(500);

/// Pane `pane`'s terminal (the focused one's with none), found by the
/// loop, or `terminal` itself while it runs: its pane as said, and it.
fn terminal_of(
    pane: Option<u32>,
    terminal: Option<u64>,
    msgs: &mpsc::SyncSender<Msg>,
    shell: &Shared,
) -> Result<(serde_json::Value, u64), String> {
    let found = if let Some(terminal) = terminal {
        // Named by its terminal: no pane to look up.
        if shell.get().is_some_and(|shell| shell.streams.has(terminal)) {
            Ok(serde_json::json!({ "pane": null, "terminal": terminal }))
        } else {
            Err(format!("no terminal {terminal}"))
        }
    } else {
        let (replies, answer) = mpsc::sync_channel(1);
        let asked = msgs.send(Msg::Control {
            control: Control::Streams { pane },
            replies,
        });
        match (asked, answer.recv_timeout(Duration::from_secs(10))) {
            (Ok(()), Ok(Reply::Control(found))) => found,
            _ => Err("the session did not answer".to_owned()),
        }
    };
    found.and_then(|found| {
        let terminal = found["terminal"]
            .as_u64()
            .ok_or_else(|| "no terminal".to_owned())?;
        Ok((found["pane"].clone(), terminal))
    })
}

/// Sent to a writer of a pane's `input` or `feed` once it has sent all it had, and
/// all of it was taken.
pub(crate) const TAKEN: &[u8] = b"\x06";

/// Serves a connection to pane `pane`'s stream `name`: the terminal found
/// by the loop, the answer sent, then bytes each way.
fn connect_stream(
    stream: Stream,
    (pane, terminal, send): (Option<u32>, Option<u64>, bool),
    name: &str,
    msgs: &mpsc::SyncSender<Msg>,
    shell: &Shared,
) {
    let found = terminal_of(pane, terminal, msgs, shell);
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    // Who writes a table's lines: known by the socket's other end.
    let feeding = (send && name == "feed")
        .then(|| crate::transport::peer_pid(&stream))
        .flatten();
    let (pane, terminal) = match (found, shell.get()) {
        (Ok(found), Some(_)) => found,
        (Err(why), _) => {
            let _ = proto::send_reply(&mut writer, &Reply::Control(Err(why)));
            return;
        }
        (_, None) => return,
    };
    let Some(shell) = shell.get().map(Arc::clone) else {
        return;
    };
    let streams = &shell.streams;
    // A split pane's stdout or stderr, written by its wrapper: held open
    // past the pane's end until this writer ends, taken before it is
    // answered, so nothing it sends is lost to its program ending.
    let split = send && matches!(name, "stdout" | "stderr");
    let writing = if split {
        streams.writer(terminal, name)
    } else {
        None
    };
    // Every stream but `input` is read: its reader claimed before it is
    // answered (as a writer is), so nothing published between the answer
    // and the claim is lost, nor the stream's end.
    let subscribed =
        (name != crate::streams::INPUT && !send).then(|| streams.subscribe(terminal, name));
    let typed = matches!(name, crate::streams::INPUT | "feed");
    let hello = serde_json::json!({
        "pane": pane, "terminal": terminal, "stream": name,
        // Told at its end whether all of it was taken ([`TAKEN`]).
        "says_taken": typed,
    });
    if proto::send_reply(&mut writer, &Reply::Control(Ok(hello))).is_err() {
        return;
    }
    // Its bytes sent as they come.
    let mut sender = None;
    let mut reading = subscribed.map(|(reading, chunks)| {
        let mut writer = writer;
        let sending = imux_kernel::process::thread(move || {
            for chunk in chunks {
                if writer
                    .write_all(&chunk)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
            let _ = writer.shutdown(std::net::Shutdown::Both);
        });
        // None to be had: its end closed, as the pane's would be.
        if sending.is_err() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        sender = sending.ok();
        reading
    });
    // Known by a number (its reader's, if it reads); its unended input line goes with it.
    let conn = streams.inputting(terminal, reading.as_ref());
    // Listed on its table's menu while it writes.
    let _sending =
        feeding.map(|pid| streams.sending(terminal, crate::streams::senders::Sender::of(pid)));
    let left = typed.then(|| streams.input_left(terminal)).flatten();
    let mut reader = stream;
    let mut taken = true;
    let read = imux_kernel::read::each_chunk(&mut reader, 16 * 1024, |chunk| {
        match name {
            // A feed pane's screen is what its input draws.
            crate::streams::INPUT | "feed" => {
                // A connection of its own: it waits for room, so nothing
                // it is sent is lost to a program slow to read.
                if !streams.input_waiting(terminal, conn.id, chunk) {
                    taken = false;
                    return false;
                }
            }
            // What the pane writes (its output, its events, a split
            // pane's stdout and stderr, `:wait` said or not): not written
            // to by its readers. Only a split pane's own writer (`send`,
            // which takes an operator: its wrapper) writes stdout, stderr.
            _ if crate::streams::read_only(name) && !split => {}
            _ => streams.publish(terminal, name, chunk, Some(conn.id)),
        }
        // A split stream's writer is read to its end, and what is typed
        // until some is not taken; the rest stop with their pane.
        writing.is_some() || typed || streams.has(terminal)
    });
    if typed
        && taken
        && read.is_ok()
        && left.is_none_or(|left| streams.input_taken(terminal, &left))
    {
        let _ = reader.write_all(TAKEN);
    }
    // A read-only stream's reader never closes its side while it reads:
    // its connection ended, it is gone, let go now, not when the pane
    // next prints. A channel's reader done writing reads on, until the
    // pane goes or the reader.
    if crate::streams::read_only(name) {
        drop(reading.take());
    }
    if let Some(sender) = &sender {
        let_go_when_gone(&mut reading, sender, &reader, streams, terminal);
    }
    if let Some(sender) = sender
        && (reading.is_none() || streams.has(terminal))
    {
        let _ = sender.join();
    }
    drop(reading);
    // A split pane's stdout or stderr ends when its writer (the wrapper)
    // does, after the last of it, as this thread published it: the last
    // writer dropped ends it.
    drop(writing);
    let _ = reader.shutdown(std::net::Shutdown::Both);
}

/// `message` is too long for service `id` to read (`why`): an answer to
/// it is an error in its place, a call brought to it is answered with one
/// for it, and an event is said in the log and passed over.
fn too_long(
    writer: &mut io::BufWriter<impl io::Write>,
    message: &imux_kernel::FromKernel,
    why: &io::Error,
    id: imux_kernel::ServiceId,
    msgs: &mpsc::SyncSender<Msg>,
) -> io::Result<()> {
    use imux_kernel::{FromKernel, ToKernel};
    match message {
        FromKernel::Reply { id, .. } => {
            let result = Err(format!("the answer is too long: {why}"));
            imux_kernel::wire::put(writer, &FromKernel::Reply { id: *id, result })
        }
        FromKernel::Call { id: call, .. } => {
            let message = ToKernel::Reply {
                id: *call,
                result: Err(format!("the call is too long: {why}")),
            };
            msgs.send(Msg::Says { id, message })
                .map_err(io::Error::other)
        }
        FromKernel::Event { topic, .. } => {
            imux_kernel::complain!("imux: {topic} not told to service {id}: {why}");
            Ok(())
        }
        FromKernel::Welcome { .. } | FromKernel::Refused { .. } => Ok(()),
    }
}

/// Serves a service in another process: it joins the kernel, then its
/// messages are a JSON object a line each way until either side ends.
fn connect_service(
    stream: Stream,
    name: String,
    token: Option<String>,
    msgs: &mpsc::SyncSender<Msg>,
) {
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let (link, outbox) = mpsc::sync_channel(crate::host::BACKLOG);
    let (ids, joined) = mpsc::sync_channel(1);
    let traffic = Arc::new(crate::host::Traffic::default());
    if msgs
        .send(Msg::Join {
            name,
            token,
            link,
            traffic: Arc::clone(&traffic),
            id: ids,
        })
        .is_err()
    {
        return;
    }
    // Waited for as long as the loop takes: it answers every join it
    // takes, or ends (and this with it). Refused: told why, then let go.
    let id = match joined.recv() {
        Ok(Ok(id)) => id,
        Ok(Err(why)) => {
            let refused = imux_kernel::FromKernel::Refused {
                message: why,
                topic: None,
            };
            let _ = imux_kernel::wire::write(&mut { writer }, &refused);
            return;
        }
        Err(_) => return,
    };
    let counted = |inner, from| crate::host::Counted {
        inner,
        traffic: Arc::clone(&traffic),
        from,
    };
    let writer = counted(writer, false);
    let answering = msgs.clone();
    let writing = imux_kernel::process::thread(move || {
        let mut writer = io::BufWriter::new(writer);
        // What waits goes out together: one write a burst, not a
        // message.
        'writing: for message in &outbox {
            let mut message = Some(message);
            while let Some(next) = message {
                match imux_kernel::wire::put(&mut writer, &*next) {
                    Err(err) if err.kind() == io::ErrorKind::FileTooLarge => {
                        if too_long(&mut writer, &next, &err, id, &answering).is_err() {
                            break 'writing;
                        }
                    }
                    Err(_) => break 'writing,
                    Ok(()) => {}
                }
                message = outbox.try_recv().ok();
            }
            if writer.flush().is_err() {
                break;
            }
        }
        let _ = writer.get_ref().inner.shutdown(std::net::Shutdown::Both);
    });
    if writing.is_err() {
        // Nothing could be said to it: gone again.
        let _ = msgs.send(Msg::Left { id });
        return;
    }
    let mut reader = io::BufReader::new(counted(stream, true));
    // A message that does not read ends the connection, as its end does.
    while let Ok(Some(message)) = imux_kernel::wire::read_to_kernel(&mut reader) {
        if msgs.send(Msg::Says { id, message }).is_err() {
            return;
        }
    }
    let _ = msgs.send(Msg::Left { id });
}

/// The folder a pane is asked to start in, when one is: refused when it
/// is not one, rather than started elsewhere (the terminal would start
/// it in the home folder) as if it were.
fn folder(cwd: Option<PathBuf>) -> Result<Option<PathBuf>, String> {
    match cwd {
        Some(cwd) if !cwd.is_dir() => Err(format!("no such folder: {}", cwd.display())),
        cwd => Ok(cwd),
    }
}

/// The service a `pane.open` makes its pane's owner (`"owned": true`):
/// none but a service's own call does (a pane of no one's connection is
/// no one's to close).
fn owner_of(call: &imux_kernel::HostCall) -> Result<Option<imux_kernel::ServiceId>, String> {
    if call.method != "pane.open" {
        return Ok(None);
    }
    match call.params.get("owned") {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(false)) => Ok(None),
        Some(serde_json::Value::Bool(true)) if call.from != imux_kernel::HOST => {
            Ok(Some(call.from))
        }
        Some(serde_json::Value::Bool(true)) => {
            Err("\"owned\": a service's, for a pane of its own".to_owned())
        }
        Some(_) => Err("\"owned\": true or false".to_owned()),
    }
}

/// The pane a `pane.open` answered with (`opened`) when it was made by
/// it, not open `before`. One open before (a pane of which there is one,
/// as the chat) is said in the answer to be no one's own: `"owned":
/// false, "existing": true`.
fn made_now(
    opened: &mut serde_json::Value,
    before: &std::collections::HashSet<u32>,
) -> Option<u32> {
    let pane = opened["pane"]
        .as_u64()
        .and_then(|pane| u32::try_from(pane).ok())?;
    if before.contains(&pane) {
        if let Some(fields) = opened.as_object_mut() {
            fields.insert("owned".to_owned(), false.into());
            fields.insert("existing".to_owned(), true.into());
        }
        return None;
    }
    Some(pane)
}

/// The most connections at once yet to send their first request: one
/// past them is refused, so many that never say anything (each a thread,
/// for [`FIRST_REQUEST_WAIT`] at most) never take the server's memory or
/// threads, nor its socket from the rest. A connection that has said
/// what it is for (an attached client, a stream, a service) is not
/// counted, however many there are and however long they last.
const MOST_WAITING: usize = 128;

/// What a connection refused for [`MOST_WAITING`] is told.
const TOO_MANY: &str = "too many connections are yet to say what they are for: try again shortly";

/// What a connection no thread could be made for is told.
const NO_THREAD: &str = "the server could start no thread for this connection: try again shortly";

/// One of the connections yet to send their first request, counted off
/// when it has (or ends).
struct Waiting(Arc<AtomicUsize>);

impl Waiting {
    /// A place among the connections counted by `count`, if one is free.
    fn take(count: &Arc<AtomicUsize>) -> Option<Self> {
        count
            .try_update(Ordering::AcqRel, Ordering::Acquire, |now| {
                (now < MOST_WAITING).then_some(now + 1)
            })
            .ok()
            .map(|_| Self(Arc::clone(count)))
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Takes connections on `listener`, each served on a thread of its own:
/// one past [`MOST_WAITING`], or one no thread can be made for, is told
/// why and closed, and the next taken (this thread never ends while the
/// server runs, or its socket would answer no one).
fn accept(listener: Listener, msgs: mpsc::SyncSender<Msg>, shell: Shared) {
    std::thread::spawn(move || {
        let waiting = Arc::new(AtomicUsize::new(0));
        let mut next = 0;
        loop {
            let Ok(incoming) = listener.accept() else {
                // A connection that failed: the next, after a breath
                // should listening itself fail.
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            let Some(place) = Waiting::take(&waiting) else {
                incoming.refuse(&refusal(TOO_MANY));
                continue;
            };
            next += 1;
            let id = next;
            let msgs = msgs.clone();
            let shell = Arc::clone(&shell);
            // Handed over through a slot, so that, no thread made, it is
            // still here to be told why.
            let slot = Arc::new(std::sync::Mutex::new(Some(incoming)));
            let taken = Arc::clone(&slot);
            // Let in (on Windows, its secret read) on its own thread.
            let made = std::thread::Builder::new().spawn(move || {
                let incoming = taken.lock().ok().and_then(|mut slot| slot.take());
                if let Some(stream) = incoming.and_then(|incoming| incoming.admit().ok()) {
                    serve(id, stream, place, &msgs, &shell);
                }
            });
            if made.is_err()
                && let Some(incoming) = slot.lock().ok().and_then(|mut slot| slot.take())
            {
                incoming.refuse(&refusal(NO_THREAD));
            }
        }
    });
}

/// Removes the socket however the server ends, and its log when it
/// said nothing.
struct Bound(PathBuf);

impl Drop for Bound {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        // Where the id said it is: gone with it, when it is this socket.
        if let Some(id) = SESSION_ID.get()
            && crate::paths::socket_of_id(id).as_deref() == Some(self.0.as_path())
            && let Some(said) = crate::paths::id_socket(id)
        {
            let _ = std::fs::remove_file(said);
        }
        let log = crate::paths::log_of(&self.0);
        if std::fs::metadata(&log).is_ok_and(|meta| meta.len() == 0) {
            let _ = std::fs::remove_file(log);
        }
        // The panes `imux mcp` claimed for a command: named for this
        // server's process, never the session's name, which a rename
        // changes (`.imux-PID.mcp-pane-N`).
        let Some(dir) = self.0.parent() else {
            return;
        };
        let prefix = crate::mcp::claims_prefix(std::process::id());
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let file = entry.file_name();
            let claimed = file.to_str().and_then(|file| file.strip_prefix(&prefix));
            if claimed.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Binds `socket`: an old socket nobody answers on is taken over; one a
/// live session answers on is an error.
pub(crate) fn bind(socket: &Path) -> io::Result<Listener> {
    crate::transport::bind(socket)
}

/// The most text a copy puts on a client's clipboard (OSC 52): more,
/// as base64 in one frame, could pass what a frame may carry and cost
/// the client its connection, and many terminals drop it anyway.
const CLIPBOARD_MOST: usize = 1024 * 1024;

/// The OSC 52 that puts `text` on a terminal's clipboard, or, past
/// [`CLIPBOARD_MOST`], why it is not put there: never cut short, half a
/// copy pasted could run half a command.
fn clipboard_frame(text: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    if text.len() > CLIPBOARD_MOST {
        return Err(format!(
            "not on the clipboard: {} MiB, past the {} MiB it takes; the paste buffer keeps it",
            text.len().div_ceil(1024 * 1024),
            CLIPBOARD_MOST / (1024 * 1024)
        ));
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    Ok(format!("\x1b]52;c;{encoded}\x07").into_bytes())
}

/// Each terminal's pane in `manager`, read once (a lookup reads every
/// pane's report): for naming the panes of many entries at a time.
fn panes_of_terminals(manager: &Manager) -> HashMap<u64, i3tui_tiles::PaneId> {
    manager
        .all_panes()
        .into_iter()
        .filter_map(|pane| {
            let terminal = crate::nu::runs_as(&manager.pane_report(pane)?)?;
            Some((terminal, pane))
        })
        .collect()
}

/// `text` as it is put back on a prompt, never run: a whole-line copy's
/// line end taken off (a snippet `V` kept ends in one), so not even a
/// program that reads no bracketed paste runs it before Enter.
fn on_the_prompt(text: &str) -> &str {
    // A line end is `\n`, `\r\n` or (a terminal's paste) a lone `\r`.
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix(['\n', '\r']))
        .unwrap_or(text)
}

/// What of `text` (already [`on_the_prompt`]) can be put back on a
/// prompt without a line of it run: all of it when the program asked for
/// bracketed paste (`bracketed`) or it is one line; else its first line
/// with text (a line's end, `\n` or `\r`, would be Enter: the ones
/// before it are skipped), and how many lines were left out.
fn put_back_safely(text: &str, bracketed: bool) -> (&str, usize) {
    if bracketed {
        return (text, 0);
    }
    let text = text.trim_start_matches(['\n', '\r']);
    match text.find(['\n', '\r']) {
        None => (text, 0),
        Some(end) => {
            let left = text[end..]
                .split(['\n', '\r'])
                .filter(|line| !line.is_empty())
                .count();
            (&text[..end], left)
        }
    }
}

/// The key bindings services made (`keys.bind`): a config line each, in
/// the order made, one a key of a mode (as the config holds the key).
#[derive(Default)]
struct BoundKeys(Vec<((String, String), String)>);

impl BoundKeys {
    /// Keeps `line`, binding key `held` (as the config holds it) in
    /// `mode`, over any line binding it before.
    fn keep(&mut self, mode: String, held: String, line: String) {
        let key = (mode, held);
        self.0.retain(|(bound, _)| *bound != key);
        self.0.push((key, line));
    }

    /// The lines, in the order made: read again, they mean what they
    /// meant live.
    fn lines(&self) -> impl Iterator<Item = &String> {
        self.0.iter().map(|(_, line)| line)
    }
}

/// The lines added to the config (the scripts', the keys bound since)
/// read over `config` and `own` as at start, and what imux's own say put
/// in place for what opens from now on: terminals' scrollback, shells
/// hooked or plain. Each line that did not read, with why.
fn added_lines(
    config: &mut i3tui_tiles::Config,
    lines: &[String],
    own: &mut crate::Own,
    shell: &Shell,
) -> Vec<(String, String)> {
    let refused = crate::extend_with(config, lines, own);
    shell.scrollback.store(own.scrollback, Ordering::Relaxed);
    shell
        .plain_shells
        .store(own.off.iter().any(|off| off == HOOKS), Ordering::Relaxed);
    share_mesh_proxy(own.mesh_proxy.as_deref(), shell);
    share_editors(config, shell);
    refused
}

/// The variables programs find a proxy by, and those they reach without:
/// each in both cases, as some read only one.
const PROXY: [&str; 2] = ["ALL_PROXY", "all_proxy"];
const NO_PROXY: [&str; 2] = ["NO_PROXY", "no_proxy"];

/// The proxy at `at` (`set $mesh_proxy`) named to the programs of the
/// panes opened from now on, or none. This machine's own ports are reached
/// without it, unless the person's environment says what is.
fn share_mesh_proxy(at: Option<&str>, shell: &Shell) {
    let mut env = shell
        .env
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    env.retain(|(key, _)| !PROXY.iter().chain(&NO_PROXY).any(|name| key == name));
    let Some(at) = at else {
        return;
    };
    // Names asked of the proxy (`socks5h`): only it knows NODE.mesh.
    env.extend(PROXY.map(|name| (name.to_owned(), format!("socks5h://{at}"))));
    if NO_PROXY.iter().all(|name| std::env::var_os(name).is_none()) {
        env.extend(NO_PROXY.map(|name| (name.to_owned(), "localhost,127.0.0.1,::1".to_owned())));
    }
}

/// The config's `editor` and `iterm_editor`, put where the panes opened
/// from now on read them: as the config is read (at the start, before the
/// first pane, and at a reload), at a `:set`, and each second.
fn share_editors(config: &i3tui_tiles::Config, shell: &Shell) {
    shell.set_editor(config.editor.as_deref());
    shell.iterm_shell_editor.store(
        config.iterm_editor.as_deref() == Some("shell"),
        Ordering::Relaxed,
    );
}

/// A saved layout that did not read, left as it is.
struct Unread {
    /// What is told of it.
    why: &'static str,
    /// The name it is saved under, once the session has another.
    under: Option<String>,
}

/// How a session starts: each way its saved layout can be found says
/// whether the session then saves over it, so none forgets to.
enum Start {
    /// From the layout saved under its name.
    Restore(Box<i3tui_tiles::State>),
    /// Anew, saving where its layout goes (none there).
    Fresh,
    /// Anew, as [`Self::Fresh`]: the layout there did not read, and was
    /// moved here.
    Aside(PathBuf),
    /// Anew, never saving: a layout is there that it did not read (it
    /// could not be read or moved aside), left as it is.
    Unsaved,
}

impl Start {
    /// Whether it starts from a saved layout.
    const fn restores(&self) -> bool {
        matches!(self, Self::Restore(_))
    }

    /// What is told of a saved layout that did not read.
    const fn unread(&self) -> Option<Unread> {
        match self {
            Self::Unsaved => Some(Unread {
                why: "the saved layout could not be read (the session's log says why): nothing \
                      here is saved over it. `imux kill --keep`, then `imux new`, tries again",
                under: None,
            }),
            _ => None,
        }
    }

    /// Where the session saves, given where its layout is: nowhere when
    /// it did not read the one there.
    fn saves_to(&self, saved: Option<PathBuf>) -> Option<PathBuf> {
        saved.filter(|_| !matches!(self, Self::Unsaved))
    }
}

/// The layout a session starts from: the one saved under its name,
/// unless it starts afresh or with a command of its own; the session's
/// id chosen by it ([`begin_session_id`]).
///
/// A pane restored waiting at its gate is opened or closed by what
/// keeps its record (dag, agents), and records are kept by the session's
/// id: brought back under another id (the layout's held by a live
/// session, a copy's), or under its own once `imux forget` took its
/// layout (the records gone with it: forget deletes the layout, then the
/// records under the id's lock, and the id is taken only after), no
/// record names it, and it runs its program instead, as one imported
/// does ([`ungated`]).
fn restoring(options: &Options, named: bool) -> Start {
    let mut start = layout_to_start(options, named);
    let kept = begin_session_id(&start);
    // Its id chosen: where it is, for its programs to find after a rename.
    tell_socket(&options.socket);
    if let Start::Restore(state) = &mut start
        && !gates_kept(kept, options.saved.as_deref(), session_id())
    {
        ungated(state);
    }
    start
}

/// Whether a session restored keeps its panes' gates ([`restoring`]):
/// it `kept` its layout's id, and its layout, read again once the id is
/// held, is at `saved` still and names id `id`.
fn gates_kept(kept: bool, saved: Option<&Path>, id: &str) -> bool {
    kept && saved
        .and_then(crate::layouts::id)
        .is_some_and(|named| named == id)
}

/// [`restoring`]'s layout.
fn layout_to_start(options: &Options, named: bool) -> Start {
    // Afresh: what its extensions wrote in a session before goes too.
    if options.fresh {
        forget_logs(&options.socket, &options.name);
    }
    match &options.saved {
        Some(path) if options.fresh => {
            if let Err(why) = crate::layouts::remove(path) {
                imux_kernel::complain!("imux: the layout before: {why}");
            }
            Start::Fresh
        }
        // A command named starts the session anew; its layout is kept.
        Some(path) if !named => match crate::layouts::load(path) {
            Ok(i3tui_tiles::persist::Loaded::Session(state)) => Start::Restore(state),
            Ok(i3tui_tiles::persist::Loaded::Missing) => Start::Fresh,
            Ok(i3tui_tiles::persist::Loaded::SetAside { to, why }) => {
                imux_kernel::complain!(
                    "imux: the saved layout did not read ({why:?}); moved to {}",
                    to.display()
                );
                Start::Aside(to)
            }
            Err(err) => {
                imux_kernel::complain!(
                    "imux: {}: {err}; it is left as it is, this session not saved over it",
                    path.display()
                );
                Start::Unsaved
            }
        },
        _ => Start::Fresh,
    }
}

/// `dir` with the home folder as `~`.
fn home_short(dir: &str) -> String {
    let Some(home) = crate::paths::home() else {
        return dir.to_owned();
    };
    match std::path::Path::new(dir).strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.to_owned(),
    }
}

/// Restores `session` from its saved `state`: the panes, and every view
/// by name.
fn restore(session: &mut Session, mut state: i3tui_tiles::State) {
    ask_first(&mut state);
    let views = state.views.clone();
    let sized = std::mem::take(&mut state.views_sized);
    let view = state.view.clone();
    let home = state.home.clone();
    match session.manager.restore(state) {
        Ok(said) => {
            if let Some(view) = view {
                session.home.clone_from(&view);
                session.active = view;
            }
            if let Some(home) = home {
                session.home = home;
            }
            for (name, tree) in views {
                let mut view = session.manager.view_of(tree);
                if let Some(sizes) = sized.get(&name) {
                    view.set_sizes(sizes);
                }
                session.views.insert(name, view);
            }
            // The panes made, not those saved: what could not be is said.
            let panes = session.manager.all_panes().len();
            let restored = format!("restored {panes} panes of session {}", session.name);
            if said.is_empty() {
                session.manager.say(restored);
            } else {
                session.manager.fail(
                    std::iter::once(restored)
                        .chain(said)
                        .collect::<Vec<_>>()
                        .join(" · "),
                );
            }
        }
        Err(err) => {
            imux_kernel::complain!("imux: the saved layout: {err:?}");
            session.manager.say("the saved layout did not restore");
            // Left as it is, not saved over by the empty session.
            session.saved = None;
            session.unread = Start::Unsaved.unread();
        }
    }
}

/// What makes the Rune plugin's service `def`: again, should it fail.
fn script_service_maker(def: crate::script_service::ServiceDef) -> imux_kernel::Factory {
    Box::new(move || Box::new(crate::script_service::ScriptService::new(def.clone())))
}

/// Session `name`'s kernel: chat's listener in it, the Rune plugins'
/// services `plugins`, the host's methods named.
fn kernel_of(
    name: &str,
    shell: &Arc<Shell>,
    plugins: &[crate::script_service::ServiceDef],
) -> imux_kernel::Kernel {
    let mut kernel = imux_kernel::Kernel::new(name);
    let heard_by = Arc::clone(shell);
    kernel.add_local(Box::new(move || {
        Box::new(crate::chat::Listener(Arc::clone(&heard_by)))
    }));
    kernel.set_reserved(
        crate::api::RESERVED
            .iter()
            .map(|(prefix, owner)| ((*prefix).to_owned(), (*owner).to_owned())),
    );
    kernel.set_host_methods(
        crate::api::METHODS
            .iter()
            .map(|method| method.name.to_owned()),
    );
    // Last: what they provide is checked against the names kept above.
    for def in plugins {
        kernel.add_local(script_service_maker(def.clone()));
    }
    kernel
}

/// The names a plugin's service may not take: the session's own services
/// (its chat), imux's own extensions (built or not) and every other
/// extension known: each is started, stopped and listed by its name.
const SESSION_SERVICES: [&str; 1] = [crate::chat::NAME];

/// `plugins` whose names are their own: one whose service takes the name
/// of the session's own service, of an extension, or of a plugin before,
/// or one of whose methods is in such a one's namespace (`mesh.join`,
/// `store.query`: what an agent calling it takes for the extension's),
/// in any other plugin's, before it or after, or the session's own
/// (`pane.`), is left out, said in `warnings`.
fn plugins_named_apart(
    plugins: Vec<crate::script_service::ServiceDef>,
    extensions: &[crate::ext::Manifest],
    warnings: &mut Vec<String>,
) -> Vec<crate::script_service::ServiceDef> {
    // Every plugin's name first: a namespace is the plugin's of that
    // name, whichever loaded first (plugin `a` answering `b.who` is
    // refused, plugin `b` kept, in either order).
    let names: Vec<String> = plugins.iter().map(|def| def.name.clone()).collect();
    let mut kept: Vec<crate::script_service::ServiceDef> = Vec::new();
    for def in plugins {
        // Whose `name` is, a service's or a namespace: none when no one
        // else's, nor `mine` (a plugin's methods under its own name). A
        // service's name is refused only after a plugin kept before it;
        // a namespace after any plugin of that name.
        let whose = |name: &str, mine: Option<&str>| {
            if mine == Some(name) {
                None
            } else if SESSION_SERVICES.contains(&name) {
                Some("the session's own service")
            } else if crate::ext::own(name).is_some() {
                Some("imux's own extension")
            } else if extensions.iter().any(|manifest| manifest.name == name) {
                Some("an extension")
            } else if kept.iter().any(|known| known.name == name)
                || (mine.is_some() && names.iter().any(|known| known == name))
            {
                Some("another plugin's service")
            } else {
                None
            }
        };
        let taken = whose(&def.name, None)
            .map(|whose| format!("the name is {whose}"))
            .or_else(|| {
                def.methods.iter().find_map(|(method, _)| {
                    let space = method
                        .split_once('.')
                        .map_or(method.as_str(), |(space, _)| space);
                    let host = crate::api::METHODS.iter().any(|known| {
                        known
                            .name
                            .split_once('.')
                            .is_some_and(|(of, _)| of == space)
                    });
                    // Kept for an extension by another name (`agent.` for
                    // agents, `perf.` for the store).
                    let kept_for = crate::api::reserved(method).filter(|owner| *owner != def.name);
                    if let Some(owner) = kept_for {
                        Some(format!(
                            "{method} is in the namespace of imux's own extension {owner}, {space}."
                        ))
                    } else if host {
                        Some(format!(
                            "{method} is in the session's own namespace, {space}."
                        ))
                    } else {
                        whose(space, Some(&def.name)).map(|whose| {
                            format!("{method} is in the namespace of {whose}, {space}.")
                        })
                    }
                })
            });
        match taken {
            Some(why) => {
                warnings.push(format!("a plugin's service {:?} left out: {why}", def.name));
            }
            None => kept.push(def),
        }
    }
    kept
}

/// The logs session `name`'s extensions wrote beside its `socket`,
/// deleted (rotated ones too).
fn forget_logs(socket: &Path, name: &str) {
    let dir = socket.parent().unwrap_or_else(|| Path::new(""));
    for log in crate::ext::logs_of(dir, name) {
        let _ = std::fs::remove_file(log);
    }
}

/// What imux's own extensions kept by session id `id`, deleted: dag's
/// runs left and agents' record, kept for the session brought back from
/// its layout. A session ended on purpose, its layout forgotten, never
/// comes back to them. Its runs' are left while one of them still runs
/// (its lock, in `dag/runs/ID/`, held). Called
/// with the id's lock held (or none to be had), its own layout deleted:
/// nothing is deleted while another saved layout (a copy) names the id,
/// as it would come back to them ([`imux_kernel::kept::may_forget`]).
fn forget_records(id: &str) {
    if let Some(state) = imux_kernel::dirs::state_home().map(|home| home.join("imux")) {
        forget_records_in(&state, id, true);
    }
}

/// [`forget_records`] in state folder `state`; `held_here`: the id's
/// lock is this process's (else one a live session holds keeps them).
fn forget_records_in(state: &Path, id: &str, held_here: bool) {
    if !imux_kernel::kept::may_forget(state, id, held_here) {
        return;
    }
    let place = crate::kept::place(state);
    if let Err(err) = imux_dag::cli::forget_runs(&place, id) {
        imux_kernel::complain!("imux: the records of a session's runs forgotten: {err}");
    }
    if let Err(err) = imux_agents::cli::forget_record(&place, id) {
        imux_kernel::complain!("imux: the agents' record of a session forgotten: {err}");
    }
}

/// Whether a run in dag's run folder `runs` still runs: one of its locks
/// (`RUN.lock`) held.
fn runs_held(runs: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(runs) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|ext| ext == "lock")
            && std::fs::File::open(&path)
                .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    })
}

/// `imux forget`'s: what imux's own extensions kept by the forgotten
/// layout's id `id` ([`forget_records`]), deleted, unless a live session
/// holds that id or another saved layout (a copy) names it: whether
/// they could be. Called once the layout is deleted: the id's lock taken
/// here, a session starting from that layout either holds the id first
/// (nothing is deleted) or takes it after and finds its layout gone
/// ([`restoring`]), so it never waits on a gate whose record went.
pub(crate) fn forget_kept(id: &str) -> bool {
    if !plainly_an_id(id) {
        return false;
    }
    match hold_id(id) {
        IdLock::Taken => false,
        IdLock::Held(lock) => {
            forget_records(id);
            let_go_id(id);
            drop(lock);
            true
        }
        IdLock::Unlocked => {
            forget_records(id);
            true
        }
    }
}

/// `extensions` whose names no plugin's service running holds: one read
/// again (a manifest written, the config reloaded) that takes a plugin's
/// name, or the namespace of a plugin's method (`foo` when a plugin
/// answers `foo.bar`), is refused, said in `warnings`: every service is
/// started, stopped and listed by its name, one namespace.
fn manifests_named_apart(
    extensions: Vec<crate::ext::Manifest>,
    plugins: &[crate::script_service::ServiceDef],
    warnings: &mut Vec<String>,
) -> Vec<crate::ext::Manifest> {
    // Every name the plugins hold, first: theirs and their methods'
    // namespaces.
    let mut held: Vec<(&str, &str)> = Vec::new();
    for def in plugins {
        held.push((def.name.as_str(), "a plugin's service"));
        for (method, _) in &def.methods {
            if let Some((space, _)) = method.split_once('.') {
                held.push((space, "the namespace of a plugin's method"));
            }
        }
    }
    extensions
        .into_iter()
        .filter(|manifest| {
            let taken = held
                .iter()
                .find(|(name, _)| *name == manifest.name)
                .map(|(_, whose)| *whose);
            if let Some(whose) = taken {
                warnings.push(format!(
                    "extension {:?} left out: the name is {whose}",
                    manifest.name
                ));
            }
            taken.is_none()
        })
        .collect()
}

/// The config file as last seen: when it was changed, its size, and the
/// file a link to it leads to (pointed at another, both may say the same
/// time: Nix gives every file one).
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileSeen {
    changed: Option<SystemTime>,
    size: u64,
    file: Option<PathBuf>,
}

impl FileSeen {
    /// None when it is not there.
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            changed: meta.modified().ok(),
            size: meta.len(),
            file: std::fs::canonicalize(path).ok(),
        })
    }
}

/// The config file to watch, as it is now.
fn watched(path: PathBuf) -> (PathBuf, Option<FileSeen>) {
    let seen = FileSeen::of(&path);
    (path, seen)
}

/// The session's id, once it is chosen ([`begin_session_id`]).
static SESSION_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The session's id ([`Info::id`]): random, made as it starts afresh,
/// the saved one when it is brought back from its layout, kept through
/// renames. What its extensions keep their records by (dag's runs,
/// agents), so a session restored after a crash finds what it left.
fn session_id() -> &'static str {
    SESSION_ID.get_or_init(|| crate::ext::token("session"))
}

/// Chooses the session's id as it starts: the one its saved layout
/// kept, when it is restored from one that kept one that reads as an
/// id and no live session holds, else a new one. The id is held
/// ([`hold_id`]) for the server's life, so two sessions never share one
/// (a layout copied under another name and started): the second starts
/// with an id of its own, never adopting nor forgetting the first's
/// runs. A server is one session: chosen once. Whether it kept the
/// layout's.
fn begin_session_id(start: &Start) -> bool {
    let kept = kept_session_id(start).and_then(|id| match hold_id(&id) {
        IdLock::Taken => None,
        IdLock::Held(lock) => Some((id, Some(lock))),
        IdLock::Unlocked => Some((id, None)),
    });
    let layout_s = kept.is_some();
    let (id, lock) = kept.unwrap_or_else(|| {
        let id = crate::ext::token("session");
        let lock = match hold_id(&id) {
            IdLock::Held(lock) => Some(lock),
            IdLock::Taken | IdLock::Unlocked => None,
        };
        (id, lock)
    });
    let chosen = SESSION_ID.set(id).is_ok();
    if chosen && let Some(lock) = lock {
        let _ = ID_LOCK.set(lock);
    }
    layout_s && chosen
}

/// The lock on the session's id ([`hold_id`]), held while the server
/// lives: let go as it ends, crashed or not.
static ID_LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

/// Whether `id` is plainly an id, as the extensions take one: letters
/// and digits, at most 64.
fn plainly_an_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The id a session restored from its layout keeps: the layout's, when
/// it is plainly an id.
fn kept_session_id(start: &Start) -> Option<String> {
    let Start::Restore(state) = start else {
        return None;
    };
    state.id.clone().filter(|id| plainly_an_id(id))
}

/// A session id's lock, tried ([`hold_id`]).
enum IdLock {
    /// Held now, by this process.
    Held(std::fs::File),
    /// Held by a live session.
    Taken,
    /// None could be made (no state folder, or it is not writable).
    Unlocked,
}

/// Session id `id`'s lock file: `$XDG_STATE_HOME/imux/ids/ID.lock`.
fn id_lock_path(id: &str) -> Option<PathBuf> {
    imux_kernel::dirs::state_home().map(|home| home.join("imux/ids").join(format!("{id}.lock")))
}

/// Takes session id `id`'s lock, unless a live session holds it.
fn hold_id(id: &str) -> IdLock {
    id_lock_path(id).map_or(IdLock::Unlocked, |path| hold_lock(&path))
}

/// Takes lock file `path` ([`hold_id`]).
fn hold_lock(path: &Path) -> IdLock {
    // A lock removed between its opening and its taking ([`let_go_id`])
    // is no lock: taken again on the file there now.
    for _ in 0..3 {
        let Ok(file) = imux_kernel::dirs::private_file(path, imux_kernel::dirs::Private::Append)
        else {
            return IdLock::Unlocked;
        };
        match file.try_lock() {
            Ok(()) if same_file(&file, path) => return IdLock::Held(file),
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return IdLock::Taken,
            Err(std::fs::TryLockError::Error(_)) => return IdLock::Unlocked,
        }
    }
    IdLock::Unlocked
}

/// Whether open `file` is the one at `path` still.
#[cfg(unix)]
fn same_file(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), std::fs::symlink_metadata(path)) {
        (Ok(open), Ok(there)) => open.dev() == there.dev() && open.ino() == there.ino(),
        _ => false,
    }
}

/// Whether open `file` is the one at `path` still: a file open is never
/// removed on Windows.
#[cfg(not(unix))]
fn same_file(_: &std::fs::File, _: &Path) -> bool {
    true
}

/// Session id `id`'s lock file removed, the id forgotten: held still
/// until the lock is dropped, so a session taking it meanwhile takes the
/// file made anew.
/// Writes where the session's socket is, `socket`, for its id
/// ([`crate::paths::id_socket`]): what its programs find it by after a
/// rename. Not written (no state folder): they find it as before.
fn tell_socket(socket: &Path) {
    let Some(at) = crate::paths::id_socket(session_id()) else {
        return;
    };
    if let Some(dir) = at.parent()
        && imux_kernel::dirs::private_dir(dir).is_ok()
    {
        let _ = imux_kernel::dirs::write_whole(&at, socket.display().to_string().as_bytes());
    }
}

fn let_go_id(id: &str) {
    if let Some(path) = id_lock_path(id) {
        let _ = std::fs::remove_file(path);
    }
    if let Some(path) = crate::paths::id_socket(id) {
        let _ = std::fs::remove_file(path);
    }
}

mod fdc3_cross;
mod fdc3_host;
mod fdc3_joined;
mod saver;

/// Whether a write of the layout is waited for.
#[derive(Clone, Copy)]
enum Wait {
    /// Handed over: the loop goes on.
    No,
    /// Written before the call returns: how it went is the caller's.
    Yes,
}

#[cfg(test)]
mod id_tests {
    use super::{
        IdLock, forget_records_in, gates_kept, hold_lock, runs_held, shareable_panes, ungated_panes,
    };

    #[test]
    fn a_layout_exported_or_imported_keeps_no_line_not_sent() {
        let pane = serde_json::json!({
            "component": crate::chat::NAME, "label": null,
            "state": { crate::chat::UNSENT: "between us" },
            "model": { "start": {}, "transitions": {}, "emissions": {}, "tried": 0, "hit": 0, "at": null },
        });
        let mut pane: i3tui_tiles::PaneState =
            serde_json::from_value(pane).unwrap_or_else(|err| panic!("{err}"));
        let mut imported = pane.clone();
        shareable_panes(std::iter::once(&mut pane));
        ungated_panes(std::iter::once(&mut imported));
        for pane in [pane, imported] {
            assert!(!pane.state.to_string().contains("between us"));
        }
    }

    #[test]
    fn a_layout_exported_or_imported_keeps_no_gate() {
        let spawn = crate::term::Spawn {
            command: vec!["sh".to_owned()],
            gate: true,
            restore_gated: true,
            ..crate::term::Spawn::default()
        };
        let pane = serde_json::json!({
            "component": crate::term::NAME, "label": null, "state": spawn.to_saved(),
            "model": { "start": {}, "transitions": {}, "emissions": {}, "tried": 0, "hit": 0, "at": null },
        });
        let pane: i3tui_tiles::PaneState =
            serde_json::from_value(pane).unwrap_or_else(|err| panic!("{err}"));
        let mut exported = pane.clone();
        shareable_panes(std::iter::once(&mut exported));
        let out = exported.state.to_string();
        assert!(!out.contains("gate") && out.contains("\"sh\""), "{out}");
        let mut imported = pane;
        ungated_panes(std::iter::once(&mut imported));
        let out = imported.state.to_string();
        assert!(!out.contains("gate") && out.contains("\"sh\""), "{out}");
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-id-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        dir
    }

    #[test]
    fn a_session_id_held_is_taken_by_no_other_session() {
        let dir = folder("held");
        let path = dir.join("ids/abc.lock");
        let IdLock::Held(first) = hold_lock(&path) else {
            panic!("the first takes it");
        };
        assert!(matches!(hold_lock(&path), IdLock::Taken), "a second never");
        // Forgotten while held: the next takes the file made anew.
        assert!(std::fs::remove_file(&path).is_ok());
        assert!(matches!(hold_lock(&path), IdLock::Held(_)));
        drop(first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_folder_with_a_lock_held_is_one_still_running() {
        let dir = folder("runs");
        assert!(std::fs::write(dir.join("left.lock"), "").is_ok());
        assert!(!runs_held(&dir), "a lock let go");
        let held = std::fs::File::create(dir.join("plan.lock"));
        let held = held.unwrap_or_else(|err| panic!("{err}"));
        assert!(held.try_lock().is_ok());
        assert!(runs_held(&dir));
        drop(held);
        // A program another test starts holds a copy of it until it runs.
        let since = std::time::Instant::now();
        while runs_held(&dir) {
            assert!(since.elapsed().as_secs() < 5, "let go");
            std::thread::yield_now();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_restore_keeps_gates_only_under_the_id_its_layout_still_names() {
        let dir = folder("gates");
        let layout = dir.join("a.json");
        assert!(std::fs::write(&layout, r#"{"id":"abc"}"#).is_ok());
        assert!(gates_kept(true, Some(&layout), "abc"));
        assert!(!gates_kept(false, Some(&layout), "abc"), "another id taken");
        assert!(!gates_kept(true, Some(&layout), "xyz"), "named another");
        assert!(!gates_kept(true, None, "abc"), "no layout to read");
        // Forgotten as the session started: its records gone with it.
        assert!(std::fs::remove_file(&layout).is_ok());
        assert!(!gates_kept(true, Some(&layout), "abc"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn records_are_kept_while_another_saved_layout_names_their_id() {
        let state = folder("records");
        let agents = state.join("agents/abc.json");
        let runs = state.join("dag/runs/abc");
        assert!(std::fs::create_dir_all(&runs).is_ok());
        assert!(std::fs::create_dir_all(state.join("agents")).is_ok());
        assert!(std::fs::write(&agents, "{}").is_ok());
        assert!(std::fs::write(state.join("copy.json"), r#"{"id":"abc"}"#).is_ok());
        assert!(std::fs::write(state.join("other.json"), r#"{"id":"def"}"#).is_ok());
        forget_records_in(&state, "abc", false);
        assert!(
            agents.exists() && runs.is_dir(),
            "the copy comes back to them"
        );
        assert!(std::fs::remove_file(state.join("copy.json")).is_ok());
        forget_records_in(&state, "abc", false);
        assert!(
            !agents.exists() && !runs.exists(),
            "named by none: forgotten"
        );
        let _ = std::fs::remove_dir_all(&state);
    }
}

/// What every program of the session finds in its environment: the
/// session's socket and name; its id (`IMUX_SESSION_ID`, which finds it
/// again after a rename: [`crate::client::here`]) once it is chosen.
fn session_env(options: &Options) -> Vec<(String, String)> {
    vec![
        ("IMUX".to_owned(), options.socket.display().to_string()),
        ("IMUX_SESSION".to_owned(), options.name.clone()),
    ]
}

/// Now, in seconds since 1970.
fn now_secs() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// Makes the session: its scripts run, i3tui made over their config, and
/// its first panes opened.
fn start(options: Options, waker: Waker) -> io::Result<(Session, Arc<Shell>)> {
    let shell = Arc::new(Shell::new(waker, session_env(&options), options.scrollback));
    let named = !options.first.command.is_empty();
    let restoring = restoring(&options, named);
    shell
        .env
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(("IMUX_SESSION_ID".to_owned(), session_id().to_owned()));
    let mut apps = crate::fdc3_apps::Apps::default();
    fdc3_joined::serve(&mut apps, &options.socket, &shell);
    // The scripts run before i3tui is made: their config lines are its.
    let mut config = options.config;
    let script_config = script::start(&options.name, &options.scripts, restoring.restores());
    let mut warnings = options.warnings;
    // Read as the file's lines are, imux's own too (`service`, its
    // variables), over what the file said.
    let mut own = crate::Own {
        services: Vec::new(),
        off: options.off,
        scrollback: options.scrollback,
        unshown_ttl: options.unshown_ttl,
        mesh_proxy: options.mesh_proxy.clone(),
    };
    for (line, why) in added_lines(&mut config, &script_config, &mut own, &shell) {
        warnings.push(format!("a script's config {line:?}: {why}"));
    }
    let mut extensions = options.extensions;
    extensions.extend(own.manifests());
    let extensions = crate::one_a_name(extensions, &mut warnings);
    let watch = options.watch.map(watched);
    let parts = Parts {
        shell: Arc::clone(&shell),
        warm: crate::speculate::Warm::default(),
    };
    let plugins = plugins_named_apart(script::services(), &extensions, &mut warnings);
    let kernel = kernel_of(&options.name, &shell, &plugins);
    let mut session = Session {
        name: options.name,
        fdc3: crate::fdc3::Desk::new(config.starting_channels(), &config.intents).joined_by(apps),
        manager: Manager::new(config, Box::new(parts)),
        clients: BTreeMap::new(),
        focused: None,
        areas: HashMap::new(),
        views: HashMap::new(),
        active: options.view.clone(),
        home: options.view.clone(),
        sizers: Sizers::default(),
        pending: HashMap::new(),
        unshown: HashMap::new(),
        unshown_ttl: own.unshown_ttl,
        metrics: crate::metrics::Metrics::default(),
        desktop: crate::desktop::Desktop::default(),
        notes: crate::notes::Notes::default(),
        notes_at: Instant::now(),
        find: crate::prefetch::Find::default(),
        started: now_secs(),
        ending: None,
        had_panes: false,
        before_ends: None,
        emptied_at: None,
        stopped: false,
        caller: None,
        refused: None,
        saved: restoring.saves_to(options.saved),
        saver: saver::LayoutSaver::new(),
        keep: false,
        socket: options.socket,
        shell: Arc::clone(&shell),
        reload: options.reload,
        bad_lines: crate::BadLines::after(&options.skipped),
        unread: restoring.unread(),
        script_config,
        warnings,
        bound: BoundKeys::default(),
        watched: 0,
        watch,
        typists: HashMap::new(),
        services_open: None,
        runs: Runs {
            plugins,
            ..Runs::default()
        },
        off: own.off,
        kernel,
        seen: crate::host::Seen::default(),
        tutor: None,
        calls: std::collections::HashMap::new(),
        segments: BTreeMap::new(),
        profile: None,
        clock: String::new(),
        next_call: 0,
        supervisor: imux_kernel::Supervisor::default(),
        starting: Vec::new(),
    };
    session.say_skipped(&options.skipped);
    // Panels rise from the command line in steps (the which-key help).
    session.manager.set_smooth(true);
    session.extensions(extensions);
    tell_aside(&mut session, &restoring);
    if let Start::Restore(state) = restoring {
        restore(&mut session, *state);
    }
    first_panes(&mut session, &shell, named, &options.first)?;
    Ok((session, shell))
}

/// A notice of the saved layout moved aside, when it did not read.
fn tell_aside(session: &mut Session, start: &Start) {
    if let Start::Aside(to) = start {
        let said = format!(
            "the saved layout did not read, so this session starts anew: it is kept as {}",
            to.display()
        );
        let _ = session.post_notice("warn", None, &said, None, "session");
    }
}

/// The panes a session starts with: a command named on the command line
/// opens first; else the shell, unless the layout or the scripts opened
/// panes.
fn first_panes(session: &mut Session, shell: &Shell, named: bool, first: &Spawn) -> io::Result<()> {
    if named {
        open_first(session, first)?;
    }
    session.scripts(shell);
    if !named && session.manager.tree().panes().is_empty() {
        open_first(session, first)?;
        session.scripts(shell);
    }
    Ok(())
}

/// Opens the session's first terminal, running `first`.
fn open_first(session: &mut Session, first: &Spawn) -> io::Result<()> {
    // A shell, as the config's `default_pane` has new ones shown.
    let shown = Spawn {
        iterm: first.iterm || (first.command.is_empty() && session.iterm_by_default()),
        ..first.clone()
    };
    let first = &shown;
    term::runnable(first).map_err(|why| io::Error::other(format!("the first pane: {why}")))?;
    session
        .manager
        .open_saved(term::NAME, &first.to_saved())
        .map(drop)
        .ok_or_else(|| io::Error::other(format!("the first pane: {}", session.not_opened())))
}

/// Runs the session until it ends: its last pane closed, `exit`, `imux
/// kill`, or a signal to end.
/// What programs' output wakes the loop with, and whether a wake waits:
/// one [`Msg::Data`] at most however often they write before the loop
/// looks, not one a read. The loop clears the flag as it takes it, and
/// takes it set as output come.
fn data_waker(msgs: mpsc::SyncSender<Msg>) -> (Waker, Arc<AtomicBool>) {
    let waker = Waker::default();
    let data_waiting = Arc::new(AtomicBool::new(false));
    let waiting = Arc::clone(&data_waiting);
    waker.set(move || {
        // Never waits: it may be the loop's own thread that wakes it. A
        // full queue wakes the loop anyway, and the flag it finds set
        // stands for the message that did not fit.
        if !waiting.swap(true, Ordering::AcqRel) {
            let _ = msgs.try_send(Msg::Data);
        }
    });
    (waker, data_waiting)
}

/// Takes `first` and what else waits in `inbox`, for a frame at most:
/// whether any of it changed the screen (and so, it may be, the layout).
/// A question (another session's Sessions list asking what this is)
/// changes neither.
fn take_waiting(
    session: &mut Session,
    first: Option<Msg>,
    inbox: &mpsc::Receiver<Msg>,
    data_waiting: &AtomicBool,
) -> bool {
    let started = Instant::now();
    let mut changed = false;
    for msg in first.into_iter().chain(std::iter::from_fn(|| {
        (started.elapsed() < FRAME)
            .then(|| inbox.try_recv().ok())
            .flatten()
    })) {
        if matches!(msg, Msg::Data) {
            // Output after this wakes the loop again.
            data_waiting.store(false, Ordering::Release);
        }
        changed |= msg.changes_the_screen();
        let phase = session.metrics.phases.start(msg.phase());
        session.handle(msg);
        session.size_new();
        session.metrics.phases.add(phase);
    }
    // Output whose wake did not fit in a full queue.
    changed | data_waiting.swap(false, Ordering::AcqRel)
}

pub(crate) fn run(options: Options, listener: Listener) -> io::Result<()> {
    // The scripts' memory is counted for the session's whole life: what
    // they keep between calls as well as what a call takes.
    script::within_allowance(|| run_within(options, listener))
}

/// [`run`], its scripts within their allowance.
fn run_within(options: Options, listener: Listener) -> io::Result<()> {
    // Before a layout named `chat` is looked for: who this is, out of
    // the layouts' folder.
    crate::chat::move_kept();
    let mut bound = Bound(options.socket.clone());
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    // A hang-up is not the session's: it outlives terminals.
    #[cfg(unix)]
    signal_hook::flag::register(
        signal_hook::consts::SIGHUP,
        Arc::new(AtomicBool::new(false)),
    )?;

    // Bounded: a client that sends faster than the loop takes waits on
    // its own thread, not the server's memory.
    let (msgs, inbox) = mpsc::sync_channel(QUEUE);
    let (waker, data_waiting) = data_waker(msgs.clone());
    let shared: Shared = Arc::default();
    accept(listener, msgs, Arc::clone(&shared));

    // A script's program's lines wake the loop.
    script::set_waker(waker.clone());
    let die_with = options.die_with;
    let (mut session, shell) = start(options, waker)?;
    if let Some(pid) = die_with {
        let shell = Arc::clone(&shell);
        crate::die_with_process(pid, move || shell.socket())?;
    }
    // Its first pane (or the layout's) open: closed before the first
    // turn ends, the session ends too.
    session.had_panes = !session.manager.all_panes().is_empty();
    // No client yet: no one there, until one comes.
    session.note_presence();
    let _ = shared.set(Arc::clone(&shell));

    let mut dirty = true;
    let mut drawn_at: Option<Instant> = None;
    // The clock read when its minute turns, not each turn of the loop.
    let mut next_minute = (Instant::now(), String::new());
    let mut saved_at = Instant::now();
    let mut profiled_at = Instant::now();
    while session.ending.is_none() {
        if stop.load(Ordering::Relaxed) {
            session.ending = Some("the server was stopped".to_owned());
            session.keep = true;
            session.stopped = true;
            break;
        }
        if saved_at.elapsed() >= SAVE {
            saved_at = Instant::now();
            let phase = session.metrics.phases.start("imux.save");
            // A failure is told on the bar by the write itself.
            let _ = session.persist();
            session.watch();
            session.sweep();
            session.take_fed();
            session.size_new();
            session.metrics.phases.add(phase);
        }
        dirty |= session.clock_turn(&mut next_minute);
        // At most a frame a FRAME: output pouring in is drawn as it stands
        // each frame, not once for each read of it.
        let due = drawn_at.map_or(Duration::ZERO, |at| FRAME.saturating_sub(at.elapsed()));
        let wants = !session.clients.is_empty()
            && (dirty || session.manager.animating() || session.stale());
        if wants && due.is_zero() {
            drawn_at = Some(Instant::now());
            let phase = session.metrics.phases.start("imux.draw");
            // A client passed over is drawn for again a frame on.
            dirty = session.draw();
            session.metrics.phases.add(phase);
        }
        let wait = if wants && !due.is_zero() {
            due
        } else if session.manager.animating() {
            FRAME
        } else {
            SLOW
        };
        // A script's timer (or what the scripts left asked) wakes it sooner.
        let wait = script::next_due().map_or(wait, |due| {
            wait.min(due.saturating_duration_since(Instant::now()))
        });
        let first = match inbox.recv_timeout(wait) {
            Ok(msg) => Some(msg),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                session.keep = true;
                break;
            }
        };
        // Everything waiting is taken before the next frame: a turn of
        // the architecture's graph, the wait before it left out.
        let turn = i3tui_tiles::trace::span("imux.turn");
        let heard = take_waiting(&mut session, first, &inbox, &data_waiting);
        let turned = session.turn_end(&shell, &mut profiled_at);
        session.size_new();
        dirty |= heard || turned;
        // Only what came in, or what the turn changed, changes the layout:
        // a session left alone is not serialised again.
        if heard || turned {
            session.saver.touch();
        }
        drop(turn);
    }
    session.finish();
    // Renamed, its socket moved: that is the one to take away.
    bound.0.clone_from(&session.socket);
    let why = session
        .ending
        .take()
        .unwrap_or_else(|| "the session ended".to_owned());
    for client in session.clients.values() {
        let _ = client.send(session.parting(&why));
    }
    forget_records_once_ended(session, shell);
    Ok(())
}

/// How long a server ended on purpose waits for the runs still running
/// to let go of their records ([`forget_records_once_ended`]).
const RUNS_END: Duration = Duration::from_secs(3);

/// The most commands read from the store for an iterm's Up: the most
/// `store.typed` gives at once.
const RECALLED: usize = 1000;

/// `session` and its `shell` let go of (its programs, extensions and
/// panes, told to end) once its clients' writers have sent the last
/// word, and, when it ended on purpose, what a run still
/// running kept by its id, left as it was by [`Session::finish`],
/// forgotten ([`forget_records`]) once no run in its run folder holds its
/// lock, [`RUNS_END`] at most. The id's lock file is gone by then
/// ([`Session::finish`] let the id go), so a session that took the id
/// meanwhile holds it anew: asked, it keeps the records.
fn forget_records_once_ended(session: Session, shell: Arc<Shell>) {
    std::thread::sleep(Duration::from_millis(100));
    let forgets = !session.keep;
    drop(session);
    // What would not end at a hang-up is killed before this program ends.
    shell.hung_up();
    imux_kernel::process::trees_stopped();
    drop(shell);
    if !forgets {
        return;
    }
    let id = session_id();
    let Some(state) = imux_kernel::dirs::state_home().map(|home| home.join("imux")) else {
        return;
    };
    let runs = state.join("dag/runs").join(id);
    let since = Instant::now();
    while runs_held(&runs) && since.elapsed() < RUNS_END {
        std::thread::sleep(Duration::from_millis(50));
    }
    forget_records_in(&state, id, false);
}

#[cfg(test)]
mod layout_file_tests {
    #[cfg(unix)]
    use super::{LAYOUT_MAX, read_layout_file};
    use super::{layout_or_nothing, shareable_panes};

    #[cfg(unix)]
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("imux-layout-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        dir
    }

    #[test]
    fn a_layout_shared_carries_no_pane_s_environment() {
        let spawn = crate::term::Spawn {
            command: vec!["sh".to_owned()],
            env: vec![("API_TOKEN".to_owned(), "s3cret".to_owned())],
            ..crate::term::Spawn::default()
        };
        let pane = serde_json::json!({
            "component": crate::term::NAME, "label": null, "state": spawn.to_saved(),
            "model": { "start": {}, "transitions": {}, "emissions": {}, "tried": 0, "hit": 0, "at": null },
        });
        let mut pane: i3tui_tiles::PaneState =
            serde_json::from_value(pane).unwrap_or_else(|err| panic!("{err}"));
        assert!(
            pane.state.get("env").is_some(),
            "the session's own keeps it"
        );
        shareable_panes(std::iter::once(&mut pane));
        let out = pane.state.to_string();
        assert!(
            !out.contains("s3cret") && !out.contains("API_TOKEN"),
            "{out}"
        );
        assert!(out.contains("\"sh\""), "the rest kept: {out}");
    }

    #[test]
    fn only_a_layout_or_nothing_is_written_over() {
        assert!(layout_or_nothing(""));
        assert!(layout_or_nothing("  \n"));
        assert!(layout_or_nothing(
            r#"{"version": 1, "tree": {}, "panes": {}}"#
        ));
        assert!(!layout_or_nothing("export PATH=$HOME/bin:$PATH\n"));
        assert!(!layout_or_nothing(r#"{"name": "a package"}"#));
    }

    #[test]
    #[cfg(unix)]
    fn a_layout_file_is_read_only_when_it_is_a_regular_file_of_a_sane_size() {
        let dir = folder("read");
        assert!(matches!(read_layout_file(&dir.join("none")), Ok(None)));
        let fifo = dir.join("fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|made| made.success()) {
            // Refused at once, never waited on for a writer.
            let read = read_layout_file(&fifo);
            assert!(read.is_err(), "{read:?}");
        }
        assert!(read_layout_file(&dir).is_err(), "a folder");
        let big = dir.join("big");
        let sized = std::fs::File::create(&big).unwrap_or_else(|err| panic!("{err}"));
        assert!(sized.set_len(LAYOUT_MAX + 1).is_ok());
        assert!(read_layout_file(&big).is_err(), "too big");
        let fine = dir.join("fine");
        assert!(std::fs::write(&fine, "{}").is_ok());
        assert_eq!(
            read_layout_file(&fine).ok().flatten().as_deref(),
            Some("{}")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    /// A follow question takes keys meant for the shell: Enter, its
    /// first row, refuses.
    #[test]
    fn a_follow_question_refuses_on_enter() {
        use i3tui_tiles::ChooserSource as _;
        let mut ask = super::FollowAsk {
            asker: 7,
            from: "ann".to_owned(),
            typing: true,
        };
        let rows = ask.rows("");
        assert_eq!(rows[0].id, "no");
        let i3tui_tiles::Outcome::Host(said) = ask.pick(vec![rows[0].id.clone()]) else {
            panic!("a host's command");
        };
        assert!(said.ends_with(" answer 7 no"), "{said}");
    }

    /// Each asker's question is its own: one closed as its asker goes
    /// (or asks again) is never another's still waiting.
    #[test]
    fn a_follow_question_is_kept_by_its_asker() {
        use i3tui_tiles::ChooserSource as _;
        let ask = |asker| super::FollowAsk {
            asker,
            from: "ann".to_owned(),
            typing: false,
        };
        assert_eq!(ask(7).key(), super::follow_key(7));
        assert_ne!(ask(7).key(), ask(8).key());
    }

    #[cfg(unix)]
    #[test]
    fn a_first_request_trickled_in_is_given_up_at_its_deadline_all_told()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Write as _;
        use std::time::{Duration, Instant};
        let (mut client, server) = std::os::unix::net::UnixStream::pair()?;
        let mut frame = vec![1];
        frame.extend_from_slice(&6u32.to_be_bytes());
        frame.extend_from_slice(br#""Info""#);
        // Sent whole: read.
        client.write_all(&frame)?;
        let read = super::first_request(&server, Duration::from_millis(500))?;
        assert!(
            matches!(read, Some(crate::proto::Request::Info)),
            "{read:?}"
        );
        // A byte each 100 ms, each read well within 500 ms, the whole
        // past it: given up when the time is up, never when it is sent.
        let trickle = std::thread::spawn(move || {
            for byte in frame {
                std::thread::sleep(Duration::from_millis(100));
                if client.write_all(&[byte]).is_err() {
                    break;
                }
            }
        });
        let since = Instant::now();
        let read = super::first_request(&server, Duration::from_millis(500));
        assert!(read.is_err(), "{read:?}");
        assert!(
            since.elapsed() < Duration::from_millis(900),
            "{:?}",
            since.elapsed()
        );
        drop(server);
        trickle.join().map_err(|_| "the trickle panicked")?;
        Ok(())
    }

    /// A session that takes its connection and never answers: the
    /// Sessions list drawn at once all the same, the session asked on a
    /// thread of its own, left out once it has not answered.
    #[cfg(unix)]
    #[test]
    fn the_sessions_list_never_waits_on_a_session_that_hangs()
    -> Result<(), Box<dyn std::error::Error>> {
        use i3tui_tiles::ChooserSource as _;
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("imux-hangs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        // Never accepted: a connection made waits in its queue, unread.
        let _hangs = std::os::unix::net::UnixListener::bind(crate::paths::socket(&dir, "hangs"))?;
        std::fs::write(crate::paths::socket(&dir, "here"), "")?;
        let mut sessions = super::Sessions::new(
            dir.clone(),
            "here".to_owned(),
            i3tui_data::waker::Waker::default(),
        );
        let since = Instant::now();
        let mut rows = sessions.rows("");
        // The first frame may come before the names are found.
        while rows.len() < 2 && since.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
            rows = sessions.rows("");
        }
        assert!(
            since.elapsed() < Duration::from_secs(1),
            "{:?}",
            since.elapsed()
        );
        let notes: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.label.as_str(), row.note.as_str()))
            .collect();
        assert_eq!(notes, [("hangs", "…"), ("here", "this one")]);
        // Given up on (two seconds): no longer listed.
        while sessions.rows("").len() > 1 && since.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let rows = sessions.rows("");
        assert_eq!(
            rows.len(),
            1,
            "{:?}",
            rows.iter().map(|row| &row.label).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn every_host_command_offered_says_what_it_does_and_setting_is_hidden() {
        for name in super::Parts::host_commands() {
            let about = super::host_command_about(name).unwrap_or_else(|| panic!("{name}"));
            assert!(about.len() <= 28, "{name}: short, never cut: {about}");
        }
        assert!(!super::Parts::host_commands().contains(&super::SETTING));
        assert!(super::HIDDEN_COMMANDS.contains(&super::SETTING));
    }

    #[test]
    fn keys_bound_by_calls_read_again_as_they_meant_live() {
        let live = i3tui_tiles::Config::default();
        let mut bound = super::BoundKeys::default();
        // With $mod Alt, `Alt+k` and then `$mod+k`: one key, the later.
        for (keys, command) in [("Alt+k", "focus left"), ("$mod+k", "focus right")] {
            let chord: i3tui_tiles::Chord = keys.parse().unwrap_or_else(|_| panic!("{keys}"));
            let held = live
                .binding_chord(chord)
                .unwrap_or_else(|why| panic!("{why}"))
                .to_string();
            bound.keep(
                "default".to_owned(),
                held,
                format!("bindsym {chord} {command}"),
            );
        }
        let lines: Vec<&String> = bound.lines().collect();
        assert_eq!(lines, ["bindsym $mod+k focus right"], "one key, the later");
    }

    use super::*;

    #[test]
    fn a_session_s_end_removes_the_panes_mcp_claimed() {
        let dir = std::env::temp_dir().join(format!("imux-bound-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let socket = dir.join("work");
        let ours = crate::mcp::claims_prefix(std::process::id());
        let (three, twelve, x) = (format!("{ours}3"), format!("{ours}12"), format!("{ours}x"));
        let files = ["work", three.as_str(), twelve.as_str()];
        let kept = [x.as_str(), ".imux-1.mcp-pane-3", "work.mcp-pane-1"];
        for name in files.iter().chain(&kept) {
            if std::fs::write(dir.join(name), "").is_err() {
                return; // No temporary folder to write in.
            }
        }
        drop(Bound(socket));
        for name in files {
            assert!(!dir.join(name).exists(), "{name} removed");
        }
        for name in kept {
            assert!(dir.join(name).exists(), "{name} kept");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_is_not_one_is_refused_not_the_home_folder() {
        assert_eq!(folder(None), Ok(None));
        assert_eq!(folder(Some("/".into())), Ok(Some(PathBuf::from("/"))));
        assert_eq!(
            folder(Some("/no/such/folder".into())),
            Err("no such folder: /no/such/folder".to_owned())
        );
        // A file is no folder either.
        assert!(folder(Some("/dev/null".into())).is_err());
    }

    #[test]
    fn a_pane_is_owned_only_by_the_service_that_asks_for_it() {
        let call = |from, params: serde_json::Value| imux_kernel::HostCall {
            from,
            id: 1,
            method: "pane.open".to_owned(),
            params,
            role: imux_kernel::Role::Operator,
        };
        let json = |owned: serde_json::Value| serde_json::json!({ "owned": owned });
        assert_eq!(owner_of(&call(7, json(true.into()))), Ok(Some(7)));
        assert_eq!(owner_of(&call(7, json(false.into()))), Ok(None));
        assert_eq!(owner_of(&call(7, serde_json::json!({}))), Ok(None));
        assert!(owner_of(&call(7, json("yes".into()))).is_err());
        // From no service (`imux call`): no connection to end with it.
        assert!(owner_of(&call(imux_kernel::HOST, json(true.into()))).is_err());
    }

    #[test]
    fn a_pane_open_before_is_never_made_a_services_own() {
        let before: std::collections::HashSet<u32> = [1, 4].into_iter().collect();
        let mut opened = serde_json::json!({ "pane": 5 });
        assert_eq!(made_now(&mut opened, &before), Some(5));
        assert_eq!(opened, serde_json::json!({ "pane": 5 }));
        // The one chat pane, there already: answered, said to be no one's.
        let mut opened = serde_json::json!({ "pane": 4 });
        assert_eq!(made_now(&mut opened, &before), None);
        assert_eq!(
            opened,
            serde_json::json!({ "pane": 4, "owned": false, "existing": true })
        );
    }

    #[test]
    fn a_paste_into_a_terminal_in_copy_mode_leaves_copy_mode_as_typing_does() {
        let shell = Arc::new(Shell::new(Waker::default(), Vec::new(), 100));
        let parts = Parts {
            shell,
            warm: crate::speculate::Warm::default(),
        };
        let mut m = i3tui_tiles::Manager::new(i3tui_tiles::Config::default(), Box::new(parts));
        if m.command(&format!("open {}", term::NAME)).is_err() {
            return;
        }
        let Some(id) = m.tree().focused() else {
            return;
        };
        let mode = |m: &i3tui_tiles::Manager| m.pane_mode(id).map(|(mode, _, _)| mode);
        assert_eq!(m.pane_run(id, "scroll"), Ok(()));
        let reading = mode(&m);
        assert!(m.paste_into(id, "x"));
        assert_ne!(mode(&m), reading, "out of copy mode: {:?}", mode(&m));
    }

    #[test]
    fn input_history_entries_are_named_their_pane_from_one_read_of_the_panes() {
        let shell = Arc::new(Shell::new(Waker::default(), Vec::new(), 100));
        let parts = Parts {
            shell,
            warm: crate::speculate::Warm::default(),
        };
        let mut m = i3tui_tiles::Manager::new(i3tui_tiles::Config::default(), Box::new(parts));
        if m.command(&format!("open {}", term::NAME)).is_err() {
            return;
        }
        let Some(pane) = m.tree().focused() else {
            return;
        };
        let panes = panes_of_terminals(&m);
        let Some((&terminal, &found)) = panes.iter().next() else {
            panic!("the terminal's pane is found: {panes:?}");
        };
        assert_eq!((panes.len(), found), (1, pane));
        let mut history = crate::typed::History::default();
        for n in 0..4999 {
            history.paste(terminal, &format!("x{n}"), 1000);
        }
        history.paste(terminal + 1, "elsewhere", 2000);
        let entries = history.search("", None, usize::MAX);
        let named: Vec<serde_json::Value> = entries
            .iter()
            .map(|entry| Session::typed_json(entry, &panes))
            .collect();
        assert_eq!(named.len(), 5000);
        assert_eq!(named[0]["pane"], serde_json::Value::Null, "no such pane");
        assert!(named[1..].iter().all(|entry| entry["pane"] == pane.get()));
    }

    #[test]
    fn a_copy_too_large_for_the_clipboard_is_said_never_sent_cut() {
        let Ok(osc) = clipboard_frame("hi") else {
            panic!("a small copy goes on the clipboard");
        };
        assert_eq!(osc, b"\x1b]52;c;aGk=\x07");
        assert!(clipboard_frame(&"x".repeat(CLIPBOARD_MOST)).is_ok());
        // 48 MiB as base64 is past what a frame carries: none sent.
        let said = clipboard_frame(&"x".repeat(48 * 1024 * 1024));
        assert_eq!(
            said,
            Err(
                "not on the clipboard: 48 MiB, past the 1 MiB it takes; the paste buffer keeps it"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_line_put_back_on_the_prompt_never_ends_in_enter() {
        assert_eq!(on_the_prompt("rm -rf build\n"), "rm -rf build");
        assert_eq!(on_the_prompt("rm -rf build\r\n"), "rm -rf build");
        assert_eq!(on_the_prompt("a\nb\n"), "a\nb", "its own lines kept");
        assert_eq!(on_the_prompt("ls"), "ls");
        assert_eq!(
            on_the_prompt("echo one\r"),
            "echo one",
            "a paste's lone \\r"
        );
        assert_eq!(on_the_prompt("a\rb\r"), "a\rb");
    }

    #[test]
    fn lines_put_back_unbracketed_are_cut_to_the_first_never_run() {
        assert_eq!(
            put_back_safely("echo RAN1\necho RAN2", false),
            ("echo RAN1", 1)
        );
        assert_eq!(put_back_safely("a\r\nb\rc", false), ("a", 2));
        assert_eq!(put_back_safely("ls -la", false), ("ls -la", 0));
        // Line ends first: the first line with text put back.
        assert_eq!(put_back_safely("\necho a\necho b", false), ("echo a", 1));
        assert_eq!(put_back_safely("\r\n\n", false), ("", 0));
        // Bracketed, a line's end is text: all of it put back.
        assert_eq!(put_back_safely("a\nb", true), ("a\nb", 0));
    }

    #[test]
    fn two_escapes_close_together_are_the_way_out_and_nothing_else_is() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut last = None;
        assert!(!second_escape(&mut last, true, at(0)));
        assert!(second_escape(&mut last, true, at(200)));
        // A third begins again.
        assert!(!second_escape(&mut last, true, at(250)));
        // Too far apart: the later one is a first.
        assert!(!second_escape(&mut last, true, at(900)));
        assert!(second_escape(&mut last, true, at(1200)));
        // Another key between them.
        assert!(!second_escape(&mut last, true, at(2000)));
        assert!(!second_escape(&mut last, false, at(2050)));
        assert!(!second_escape(&mut last, true, at(2100)));
    }

    #[cfg(unix)]
    fn client(read_only: bool, following: Option<Follow>) -> Client {
        let (closer, _other) =
            std::os::unix::net::UnixStream::pair().unwrap_or_else(|err| panic!("{err}"));
        let (replies, _outbox) = mpsc::sync_channel(1);
        let sink = Sink::default();
        let area = Rect::new(0, 0, 80, 24);
        Client {
            escaped: None,
            size: (80, 24),
            focused: true,
            replies,
            unsent: Arc::new(AtomicUsize::new(0)),
            waited: None,
            copied: None,
            closer,
            terminal: Client::terminal(&sink, area).unwrap_or_else(|err| panic!("{err}")),
            sink,
            area,
            read_only,
            view: "main".to_owned(),
            following,
            caps: crate::caps::Caps::default(),
        }
    }

    #[test]
    #[cfg(unix)]
    fn one_that_only_watches_types_nothing_by_any_way() {
        let watch = |view: &str, typing| {
            Some(Follow {
                view: view.to_owned(),
                typing,
            })
        };
        assert!(client(false, None).may_input());
        assert!(client(false, watch("pair", true)).may_input());
        assert!(
            !client(false, watch("pair", false)).may_input(),
            "following to watch"
        );
        assert!(!client(true, None).may_input(), "attached to watch");
    }

    #[test]
    #[cfg(unix)]
    fn a_copy_goes_to_the_copier_s_view_and_never_to_a_watcher() {
        let watch = |view: &str, typing| {
            Some(Follow {
                view: view.to_owned(),
                typing,
            })
        };
        assert!(client(false, None).takes_copy("main"));
        assert!(client(false, watch("pair", true)).takes_copy("pair"));
        assert!(!client(false, None).takes_copy("pair"), "another view");
        assert!(
            !client(false, watch("pair", true)).takes_copy("main"),
            "following another"
        );
        assert!(!client(true, None).takes_copy("main"), "attached to watch");
        assert!(
            !client(false, watch("main", false)).takes_copy("main"),
            "following to watch"
        );
    }

    #[test]
    fn a_size_a_terminal_does_not_know_is_a_usual_one() {
        assert_eq!(usable((0, 0)), (80, 24));
        assert_eq!(usable((120, 0)), (120, 24));
        assert_eq!(usable((1, 1)), (1, 1));
    }

    #[test]
    fn a_size_past_any_screen_s_is_drawn_at_the_most() {
        assert_eq!(usable((60_000, 60_000)), (MOST_COLS, MOST_ROWS));
        assert_eq!(usable((u16::MAX, 40)), (MOST_COLS, 40));
        assert_eq!(usable((0, u16::MAX)), (80, MOST_ROWS));
        assert_eq!(usable((MOST_COLS, MOST_ROWS)), (MOST_COLS, MOST_ROWS));
    }

    #[test]
    fn exec_takes_off_the_quotes_of_one_quoted_word_alone() {
        assert_eq!(super::exec_line(r#""make; make test""#), "make; make test");
        assert_eq!(super::exec_line(r#""echo" "hi""#), r#""echo" "hi""#);
        assert_eq!(super::exec_line("uptime"), "uptime");
        assert_eq!(super::exec_line(r#""echo \"hi\"""#), r#"echo \"hi\""#);
    }

    #[test]
    fn a_timer_s_line_is_a_host_line_a_key_bound_below_admin_may_not_run() {
        let parsed = |line: &str| {
            line.parse::<i3tui_tiles::Command>()
                .unwrap_or_else(|_| panic!("{line}: not a command"))
        };
        for line in [
            "timer +1s touch /tmp/x",
            "timer touch /tmp/x",
            "split v; timer +1s touch /tmp/x",
            "bind $mod+x timer +1s touch /tmp/x",
            "define later timer +1s touch /tmp/x",
            "bind $mod+x split v; timer +1s touch /tmp/x",
            "pane later",
        ] {
            assert!(runs_host(&parsed(line)), "{line}");
        }
        for line in [
            "timer",
            "timer +5m",
            "timer cancel",
            "split v; layout cards",
        ] {
            assert!(!runs_host(&parsed(line)), "{line}");
        }
    }

    #[test]
    fn a_line_left_to_run_later_is_held_to_its_makers_role() {
        use imux_kernel::Role;
        assert!(may_run(Role::Operator, "split v; layout cards").is_ok());
        for line in [
            "exit",
            "qa",
            "split v; exit",
            "bind $mod+x exit",
            "define bye exit",
            "bind $mod+x host kill-session",
            "set editor sh -c evil",
            "bind $mod+x set editor evil",
        ] {
            let parsed: i3tui_tiles::Command = line.parse().unwrap_or(i3tui_tiles::Command::Nop);
            assert!(may_run_parsed(Role::Operator, &parsed).is_err(), "{line}");
            assert!(may_run_parsed(Role::Admin, &parsed).is_ok(), "{line}");
        }
        for line in [
            "host kill-session",
            "kill-session",
            "split v; host reload",
            "  detach",
            "host setting exec-service pwn /tmp/evil",
            "set hints off",
        ] {
            assert!(may_run(Role::Operator, line).is_err(), "{line}");
        }
        let read: i3tui_tiles::Command = "set hints".parse().unwrap_or(i3tui_tiles::Command::Nop);
        assert!(
            may_run_parsed(Role::Viewer, &read).is_ok(),
            "a setting read"
        );
        // What a key bound below admin may not run: a host line.
        let host = i3tui_tiles::Command::Chain(vec![
            i3tui_tiles::Command::Nop,
            i3tui_tiles::Command::Host("trigger flip".to_owned()),
        ]);
        assert!(runs_host(&host));
        assert!(!runs_host(&i3tui_tiles::Command::Nop));
        assert!(may_run(Role::Admin, "host kill-session").is_ok());
        // As parsed: what a line turns into is what is checked.
        assert!("kill-session".parse::<i3tui_tiles::Command>().is_err());
        let checked = |line: &str| {
            line.parse::<i3tui_tiles::Command>()
                .map_err(|_| format!("{line}: not a command"))
                .and_then(|parsed| may_run_parsed(Role::Operator, &parsed))
        };
        for line in ["host kill-session", "split v; host reload", "host detach"] {
            assert!(
                checked(line).is_err_and(|why| why.contains("admin")),
                "{line}"
            );
        }
        assert_eq!(checked("split v; layout cards"), Ok(()));
        // An admin word smuggled in the keys is no chord.
        assert!(
            "$mod+k host kill-session"
                .parse::<i3tui_tiles::Chord>()
                .is_err()
        );
    }

    /// Every publish goes through [`Session::publish`], and so through
    /// [`Session::in_cause`]: one calling the kernel's own would be heard
    /// in no chain when a script caused it.
    #[test]
    fn the_session_publishes_through_one_way_only() {
        let source: String = include_str!("server.rs")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        // Not written out whole: `api`'s test reads each `publish(` here.
        let raw = |of: &str| {
            source
                .matches(&[of, ".kernel.publish", "("].concat())
                .count()
        };
        assert_eq!(raw("self"), 0, "self.kernel.publish: use self.publish");
        assert_eq!(
            raw("session"),
            1,
            "session.kernel.publish: use self.publish"
        );
    }

    #[test]
    fn output_wakes_the_loop_once_until_it_looks() {
        let (msgs, inbox) = mpsc::sync_channel(QUEUE);
        let (waker, waiting) = data_waker(msgs);
        for _ in 0..1000 {
            waker.wake();
        }
        assert_eq!(inbox.try_iter().count(), 1, "one wake for many writes");
        waiting.store(false, Ordering::Release);
        waker.wake();
        assert_eq!(inbox.try_iter().count(), 1, "and again once it looked");
    }

    #[test]
    fn a_question_that_only_reads_does_not_redraw() {
        let (replies, _answers) = mpsc::sync_channel(1);
        let read = Msg::Control {
            control: Control::Panes,
            replies: replies.clone(),
        };
        assert!(!read.changes_the_screen());
        let split = Msg::Control {
            control: Control::Command("split v".to_owned()),
            replies,
        };
        assert!(split.changes_the_screen());
        assert!(Msg::Data.changes_the_screen());
    }

    #[test]
    fn a_wake_never_waits_on_a_full_queue() {
        let (msgs, inbox) = mpsc::sync_channel(1);
        assert!(
            msgs.try_send(Msg::Kill {
                layout: KillLayout::Forget,
                replies: None,
            })
            .is_ok()
        );
        let (waker, waiting) = data_waker(msgs);
        waker.wake();
        assert!(waiting.load(Ordering::Acquire), "the flag stands for it");
        assert_eq!(inbox.try_iter().count(), 1, "only what was there");
    }
}

#[cfg(test)]
mod drawn {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    struct Nothing;

    impl i3tui_tiles::Components for Nothing {
        fn names(&self) -> Vec<String> {
            Vec::new()
        }
        fn default_name(&self) -> String {
            String::new()
        }
        fn title(&self, _: &str) -> Option<String> {
            None
        }
        fn create(
            &mut self,
            _: &str,
            _: Option<&serde_json::Value>,
        ) -> Option<Box<dyn i3tui_tiles::Component>> {
            None
        }
    }

    #[test]
    fn a_client_smaller_than_its_view_sees_its_top_left_and_no_more()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut manager: i3tui_tiles::Manager =
            i3tui_tiles::Manager::new(i3tui_tiles::Config::default(), Box::new(Nothing));
        let full = Rect::new(0, 0, 60, 12);
        let mut whole = Buffer::empty(full);
        let _ = manager.render(full, &mut whole);
        let small = Rect::new(0, 0, 25, 5);
        let mut terminal = ratatui::Terminal::with_options(
            ratatui::backend::TestBackend::new(25, 5),
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(small),
            },
        )?;
        let drawn = terminal.draw(|frame| super::cropped(&mut manager, full, frame))?;
        assert_eq!(drawn.buffer.area, small, "no bigger than the client");
        for y in 0..5 {
            for x in 0..25 {
                assert_eq!(drawn.buffer.cell((x, y)), whole.cell((x, y)), "({x}, {y})");
            }
        }
        Ok(())
    }
}

/// Config `text` with setting `name` given `value`: its own line at the
/// top level (outside every block, as the config's reading tells them:
/// `os win {` and a `hints on` in it unindented are the block's;
/// uncommented, the name its first word) changed in place, its indent
/// and a comment after it kept; any later one of it, which would read
/// over it, commented out where it is rather than deleted, so nothing
/// the person wrote is lost; none there, the line added at the end.
/// Read as the config is: a byte-order mark first is no part of the
/// first line, and is written back as it was; a file of CRLF lines
/// stays one.
pub(crate) fn with_setting_line(text: &str, name: &str, value: &str) -> String {
    let (mark, text) = text
        .strip_prefix('\u{feff}')
        .map_or(("", text), |rest| ("\u{feff}", rest));
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{name} {value}");
    let mut out: Vec<String> = Vec::new();
    let mut placed = false;
    // How deep in blocks the line is.
    let mut depth = 0_usize;
    // On from the line before, that ended in `\` (the config's rule):
    // no line of its own; gone with the setting's own line.
    let mut goes_on = false;
    let mut replaced = false;
    for kept in text.lines() {
        let part = goes_on;
        goes_on = kept.ends_with('\\') && (part || !kept.trim_start().starts_with('#'));
        if part {
            if !replaced {
                out.push(kept.to_owned());
            }
            continue;
        }
        let at_top = depth == 0;
        if i3tui_tiles::config::opens_a_block(kept) {
            depth += 1;
        } else if i3tui_tiles::config::closes_block(kept) {
            depth = depth.saturating_sub(1);
        }
        // Its line, not a block it opens (`os win {`, `os win {  # keys`):
        // told by its words, a comment after them taken off.
        let words: Vec<&str> = i3tui_tiles::uncommented(kept).split_whitespace().collect();
        let own = at_top && words.first() == Some(&name) && words.last() != Some(&"{");
        let indent = &kept[..kept.len() - kept.trim_start().len()];
        replaced = own;
        if !own {
            out.push(kept.to_owned());
        } else if !placed {
            // The comment after it, from the space before its `#`: what
            // the value was for still said beside the new one.
            // One that went on goes on no more: what it went on to is gone.
            let comment = kept[i3tui_tiles::uncommented(kept).len()..]
                .trim_end_matches('\\')
                .trim_end();
            out.push(format!("{indent}{line}{comment}"));
            placed = true;
        } else {
            out.push(format!("{indent}# {}", kept.trim_start()));
        }
    }
    if !placed {
        // On a line of its own, never the rest of a last one left open.
        if goes_on {
            out.push(String::new());
        }
        out.push(line);
    }
    let mut written = format!("{mark}{}", out.join(end));
    written.push_str(end);
    written
}

/// Where setting `name` is set last in config `path` with its includes,
/// other than its own line at the top level of `path` itself (the one
/// [`with_setting_line`] writes): `FILE line N`, for `:set` to name
/// what read its line over. None when no other line sets it.
fn setting_read_over(path: &Path, name: &str) -> Option<String> {
    let read = i3tui_tiles::include::expand(path, imux_kernel::dirs::home().as_deref()).ok()?;
    let mut depth = 0_usize;
    let mut last = None;
    for (index, line) in read.text.lines().enumerate() {
        let (file, at) = read.origin(index + 1)?;
        let at_top = depth == 0;
        if i3tui_tiles::config::opens_a_block(line) {
            depth += 1;
        } else if i3tui_tiles::config::closes_block(line) {
            depth = depth.saturating_sub(1);
        }
        let words: Vec<&str> = i3tui_tiles::uncommented(line).split_whitespace().collect();
        let sets = words.first() == Some(&name) && words.last() != Some(&"{");
        if sets && !(at_top && file == path) {
            last = Some(format!("{} line {at}", file.display()));
        }
    }
    last
}

#[cfg(test)]
mod setting_tests {
    use super::with_setting_line;

    #[test]
    fn a_setting_takes_its_own_line_or_goes_at_the_end() {
        let config = "# hints off\nhints off\nbar {\n    hints x\n}\nhints on\n";
        // Its line changed in place, the later one commented out; a
        // comment and a block's line kept.
        assert_eq!(
            with_setting_line(config, "hints", "on"),
            "# hints off\nhints on\nbar {\n    hints x\n}\n# hints on\n"
        );
        assert_eq!(
            with_setting_line("theme tron\n", "lines", "middle"),
            "theme tron\nlines middle\n"
        );
        assert_eq!(with_setting_line("", "lines", "edge"), "lines edge\n");
        // A line going on from the one before is no setting's.
        assert_eq!(
            with_setting_line(
                "bindsym x exec echo \\\n hints on\nhints on\n",
                "hints",
                "off"
            ),
            "bindsym x exec echo \\\n hints on\nhints off\n"
        );
        // A name only begins another's: `hints` is not `hints2`.
        assert_eq!(
            with_setting_line("hintsy on\n", "hints", "on"),
            "hintsy on\nhints on\n"
        );
        // A block it opens is not its line: its own goes at the end.
        assert_eq!(
            with_setting_line("os win {\n    bindsym $mod+t open\n}\n", "os", "mac"),
            "os win {\n    bindsym $mod+t open\n}\nos mac\n"
        );
        // Nor with a comment after its `{`.
        assert_eq!(
            with_setting_line(
                "os win {  # keys\n    bindsym $mod+t open\n}\n",
                "os",
                "mac"
            ),
            "os win {  # keys\n    bindsym $mod+t open\n}\nos mac\n"
        );
        // A setting's line with a comment after it is its line, the
        // comment kept.
        assert_eq!(
            with_setting_line("os win  # at work\n", "os", "mac"),
            "os mac  # at work\n"
        );
    }

    #[test]
    fn a_setting_s_line_keeps_its_indent_and_comment_and_a_later_one_is_commented_out() {
        let config = "  theme tron   # the dark one\nhints on\n\ttheme ocean  # tried it\n";
        assert_eq!(
            with_setting_line(config, "theme", "paper"),
            "  theme paper   # the dark one\nhints on\n\t# theme ocean  # tried it\n"
        );
        // Set again: the line commented out stays so, nothing doubled.
        let once = with_setting_line(config, "theme", "paper");
        assert_eq!(with_setting_line(&once, "theme", "paper"), once);
    }

    #[test]
    fn a_setting_read_over_is_named_where_it_is() {
        let dir = std::env::temp_dir().join(format!("imux-read-over-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let main = dir.join("config");
        let part = dir.join("part");
        assert!(std::fs::write(&main, "hints on\ninclude part\n").is_ok());
        assert!(std::fs::write(&part, "theme tron\nhints off\n").is_ok());
        assert_eq!(
            super::setting_read_over(&main, "hints"),
            Some(format!("{} line 2", part.display()))
        );
        // Its own line alone: nothing read it over.
        assert_eq!(super::setting_read_over(&main, "lines"), None);
        assert!(std::fs::write(&main, "hints on\nos linux {\n  hints off\n}\n").is_ok());
        assert_eq!(
            super::setting_read_over(&main, "hints"),
            Some(format!("{} line 3", main.display()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_marked_or_crlf_config_is_read_as_the_config_is_and_kept_so() {
        // A byte-order mark before `os win {`: the block still opens, its
        // line not the setting's; the mark written back.
        assert_eq!(
            with_setting_line("\u{feff}os win {\n    hints on\n}\n", "hints", "off"),
            "\u{feff}os win {\n    hints on\n}\nhints off\n"
        );
        assert_eq!(
            with_setting_line("\u{feff}theme tron\n", "theme", "ocean"),
            "\u{feff}theme ocean\n"
        );
        // CRLF lines stay CRLF, the added one too.
        assert_eq!(
            with_setting_line("theme tron\r\nhints on\r\n", "hints", "off"),
            "theme tron\r\nhints off\r\n"
        );
        assert_eq!(
            with_setting_line("bindsym $mod+b exec a \\\n", "lines", "edge"),
            "bindsym $mod+b exec a \\\n\nlines edge\n"
        );
        assert_eq!(
            with_setting_line(
                "lines none # why \\\n  and more\nhints on\n",
                "lines",
                "edge"
            ),
            "lines edge # why\nhints on\n"
        );
        assert_eq!(
            with_setting_line("theme tron\r\n", "lines", "edge"),
            "theme tron\r\nlines edge\r\n"
        );
    }

    #[test]
    fn a_block_s_unindented_line_is_the_block_s_not_the_setting_s() {
        // `hints on` in the os block, unindented: the block's; the top
        // level's `hints off` is the one changed.
        assert_eq!(
            with_setting_line("os win {\nhints on\n}\nhints off\n", "hints", "on"),
            "os win {\nhints on\n}\nhints on\n"
        );
        // A block in an os block closes, the os block still open.
        assert_eq!(
            with_setting_line("os mac {\nmode \"x\" {\n}\nhints off\n}\n", "hints", "on"),
            "os mac {\nmode \"x\" {\n}\nhints off\n}\nhints on\n"
        );
        // An indented line at the top level is the setting's all the same
        // (its indent kept), and a line that only ends in `{` opens
        // nothing.
        assert_eq!(
            with_setting_line("bindsym $mod+b exec echo {\n  hints off\n", "hints", "on"),
            "bindsym $mod+b exec echo {\n  hints on\n"
        );
    }

    #[test]
    fn a_plugin_s_methods_stay_out_of_others_namespaces() {
        let dir = std::env::temp_dir().join(format!("imux-plugins-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("init.rn");
        let services = [
            ("mine", "mine.ok"),
            ("bare", "bare"),
            ("crew", "agent.list"),
            ("hot", "perf.hot"),
            ("joiner", "mesh.join"),
            ("lister", "pane.everything"),
            ("ext", "other.thing"),
            ("later", "mine.too"),
        ];
        let declared: Vec<String> = services
            .iter()
            .map(|(name, method)| {
                format!(
                    "imux::service(#{{ name: \"{name}\", provide: #{{ \"{method}\": |p| 1 }} }});"
                )
            })
            .collect();
        let declared = declared.join(" ");
        assert!(std::fs::write(&file, format!("pub fn main() {{ {declared} }}")).is_ok());
        crate::script::start("test", &[file], false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crate::script::take_errors(), Vec::<String>::new());
        let manifests = [crate::ext::Manifest::from_line(
            "other",
            vec!["o".to_owned()],
        )];
        let mut warnings = Vec::new();
        let kept = super::plugins_named_apart(crate::script::services(), &manifests, &mut warnings);
        let names: Vec<&str> = kept.iter().map(|def| def.name.as_str()).collect();
        assert_eq!(names, ["mine", "bare"], "{warnings:?}");
        for said in [
            "mesh.join is in the namespace of imux's own extension",
            "agent.list is in the namespace of imux's own extension agents",
            "perf.hot is in the namespace of imux's own extension store",
            "pane.everything is in the session's own namespace",
            "other.thing is in the namespace of an extension",
            "mine.too is in the namespace of another plugin's service",
        ] {
            assert!(
                warnings.iter().any(|warning| warning.contains(said)),
                "{said}: {warnings:?}"
            );
        }
    }

    /// A plugin of the given name answering `methods`.
    fn plugin_def(name: &str, methods: &[&str]) -> crate::script_service::ServiceDef {
        let source = methods
            .iter()
            .map(|method| format!("\"{method}\": |p| 1"))
            .collect::<Vec<_>>()
            .join(", ");
        let dir =
            std::env::temp_dir().join(format!("imux-plugin-def-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("p.rn");
        assert!(
            std::fs::write(
                &file,
                format!(
                    "pub fn main() {{ imux::service(#{{ name: \"{name}\", provide: #{{ {source} }} }}); }}"
                )
            )
            .is_ok()
        );
        crate::script::start("test", &[file], false);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(crate::script::take_errors(), Vec::<String>::new());
        let Some(def) = crate::script::services().into_iter().next() else {
            panic!("the plugin's service");
        };
        def
    }

    #[test]
    fn a_plugin_s_namespace_is_its_own_whichever_loads_first() {
        for plugins in [
            vec![plugin_def("a", &["b.who"]), plugin_def("b", &["b.mine"])],
            vec![plugin_def("b", &["b.mine"]), plugin_def("a", &["b.who"])],
        ] {
            let mut warnings = Vec::new();
            let kept = super::plugins_named_apart(plugins, &[], &mut warnings);
            let names: Vec<&str> = kept.iter().map(|def| def.name.as_str()).collect();
            assert_eq!(names, ["b"], "{warnings:?}");
            assert!(
                warnings
                    .iter()
                    .any(|said| said.contains("b.who is in the namespace of another plugin")),
                "{warnings:?}"
            );
        }
    }

    #[test]
    fn a_manifest_read_again_never_takes_a_plugin_s_method_namespace() {
        let plugin = plugin_def("watch", &["seen.who"]);
        let manifests = vec![
            crate::ext::Manifest::from_line("seen", vec!["s".to_owned()]),
            crate::ext::Manifest::from_line("other", vec!["o".to_owned()]),
        ];
        let mut warnings = Vec::new();
        let kept = super::manifests_named_apart(manifests, &[plugin], &mut warnings);
        let names: Vec<&str> = kept.iter().map(|manifest| manifest.name.as_str()).collect();
        assert_eq!(names, ["other"]);
        assert!(
            warnings
                .first()
                .is_some_and(|said| said.contains("\"seen\" left out")),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_manifest_read_again_never_takes_a_running_plugin_s_name() {
        let plugin = crate::script_service::ServiceDef {
            name: "watch".to_owned(),
            subscribe: Vec::new(),
            methods: Vec::new(),
            event: None,
        };
        let manifests = vec![
            crate::ext::Manifest::from_line("watch", vec!["w".to_owned()]),
            crate::ext::Manifest::from_line("other", vec!["o".to_owned()]),
        ];
        let mut warnings = Vec::new();
        let kept = super::manifests_named_apart(manifests, &[plugin], &mut warnings);
        let names: Vec<&str> = kept.iter().map(|manifest| manifest.name.as_str()).collect();
        assert_eq!(names, ["other"]);
        assert!(
            warnings
                .first()
                .is_some_and(|said| said.contains("\"watch\" left out")),
            "{warnings:?}"
        );
    }
}
