//! imux: an i3-style tiling terminal multiplexer.
//!
//! Every pane is a terminal; i3tui tiles them in workspaces, splits, tabs
//! and stacks, and its `$mod` keys (Alt) move between them. Each other
//! key goes to the focused terminal's program. A session is a server of
//! its own that outlives the terminals attached to it.
#![cfg_attr(
    test,
    allow(clippy::disallowed_methods, reason = "tests write as they like")
)]

mod api;
mod backup;
mod blocks;
mod caps;
mod chat;
mod clean;
mod client;
mod copy;
mod desktop;
mod example_config;
mod ext;
mod fdc3;
mod fdc3_apps;
mod fdc3_cli;
mod fdc3_daemon;
mod fdc3_pane;
mod fed_widget;
mod feed;
mod find;
mod guarded;
mod hooks;
mod host;
mod iterm;
mod kept;
mod keys;
mod layouts;
mod mcp;
mod metrics;
mod notes;
mod nu;
mod os_keys;
mod osc;
mod paths;
mod prefetch;
mod proto;
mod script;
mod script_program;
mod script_service;
mod server;
mod services;
mod shell;
mod speculate;
mod status;
mod streams;
mod table;
mod term;
mod themes;
mod transport;
mod tutor;
mod typed;
mod typed_finder;
mod warmup;
mod wrap;

use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use i3tui_tiles::Config;
use imux_kernel::plain::printable;

use crate::term::Spawn;

/// The keys imux adds to i3tui's defaults; a config file is read over them.
pub(crate) const DEFAULTS: &str = "\
# Every pane is a box with square corners, as i3tui's components are.
lines middle
focus_border box
# One row at the foot: the command line at the left, the status at the
# right, the mode last.
statusbars line
statusline | program position mode
# i3's $mod+Shift+c reads the config again; its $mod+Shift+e detaches:
# the session runs on, `imux attach` comes back to it.
bindsym $mod+Shift+c host reload
bindsym $mod+Shift+e host detach
# The terminal's scrollback, below VISUAL: q or Escape back up.
bindsym $mod+Prior pane scroll
# imux's in the leader's tree (Space, or $mod+o from every mode).
# The scrollback, and a search in it.
leader y pane scroll
leader slash pane search
# Find: in the panes, their output and the shell's history; the panes
# and how each is (Enter goes to one; Tab ticks, Enter brings); the
# paste buffers, to type one into the focused terminal.
leader f a host panes
leader f b pane buffers
# Out of this view only: the pane runs on, findable (Space f a); bring
# panes here.
leader t minus host hide
leader t b host panes bring
# An iterm: a shell typed into from a box below, its output above in
# blocks (docs/usage.md). $mod+Shift+i shows the pane one way or the
# other; Space t i opens an iterm, Space t t a terminal, whichever
# default_pane says; Space b walks an iterm's blocks.
bindsym $mod+Shift+i pane iterm
# A terminal split off the focused pane, from every mode: below it
# (i3's split v), or beside it (split h).
bindsym $mod+m split v; open terminal
bindsym $mod+n split h; open terminal
leader t i open iterm
leader t t open terminal
leader b pane blocks
# imux's finders and tools under i3tui's leader groups: the input history,
# the notes, a pane found as Telescope finds files; a note, the chat.
leader f i host input
leader f n host notes
leader f p host find
leader t n host note
leader t c host chat
# The sessions: choose one to switch to, or name a new one; detach; end
# this one.
leader s S host sessions
leader s d host detach
leader s q host kill-session
# imux's COMMAND keys (docs/keys.md): ] pastes the last copy, / finds
# a pane as Telescope finds files, and i3's Shift+e leaves: the session
# runs on.
mode \"command\" {
    bindsym bracketright pane paste
    bindsym slash host find panes
    bindsym Shift+e host detach
}
# imux's VISUAL keys: Enter into the scrollback, / searching it.
mode \"visual\" {
    bindsym Return pane scroll
    bindsym slash pane search
}
# A terminal's own commands: :noh takes the search's marks off, as
# Neovim's (a search, / in VISUAL, marks every line it matches).
pane \"terminal\" {
    command noh pane nohl
    command nohlsearch pane nohl
    # A terminal and a table are given at least 40 cells across: a
    # split that would leave less is refused (min_width in a config's
    # own block says another).
    min_width 40
}
pane \"table\" {
    min_width 40
}
";

/// An i3-style tiling terminal multiplexer.
///
/// With no command, attaches to session 0, starting it when it is not
/// running.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// A config in i3's grammar, read over the defaults when a session
    /// starts [default: `$XDG_CONFIG_HOME/imux/config`]
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Starts a session, and attaches to it
    New {
        /// Its name [default: the first free number]
        #[arg(short = 's', long = "session")]
        name: Option<String>,
        /// Start it without attaching
        #[arg(short, long)]
        detached: bool,
        /// Start afresh, forgetting a layout saved under its name
        #[arg(long)]
        fresh: bool,
        /// End the session, its layout forgotten, when process PID ends
        /// (a test's, a script's: its sessions go with it)
        #[arg(long, value_name = "PID", env = DIE_WITH_ENV)]
        die_with: Option<u32>,
        /// The program its first pane runs; the shell when none
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Teaches imux, a lesson at a time: in a session of its own, or in
    /// this one on a free workspace
    Tutor,
    /// Attaches to a running session
    #[command(visible_alias = "a")]
    Attach {
        /// Its name
        #[arg(short = 't', long = "target", default_value = paths::DEFAULT_SESSION)]
        name: String,
        /// Watch only: keys do nothing but `q` or Escape, which detach
        #[arg(short, long)]
        read_only: bool,
        /// The view to arrange and see the panes in, by name: made if new
        /// [default: the session's first, its starter's]
        #[arg(long)]
        view: Option<String>,
    },
    /// Lists the running sessions, and the saved layouts `new` restores
    #[command(visible_alias = "ls")]
    List {
        /// As JSON: a list of `{"name", "state"}` (`running`, `busy`,
        /// `saved`), a running one's `panes`, `clients`, `size` and
        /// `started` (Unix seconds) too
        #[arg(long)]
        json: bool,
    },
    /// Ends a session and every program in it, its saved layout forgotten
    Kill {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Keep its layout, for `new` to bring back
        #[arg(long)]
        keep: bool,
    },
    /// Forgets saved sessions: their layouts, which `new` would restore,
    /// deleted (a running session is refused: kill it first)
    Forget {
        /// The saved sessions, by name, as `ls` lists them
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Writes what imux keeps to one file, sealed with a passphrase: the
    /// layouts, notes, history, settings and keys, for `restore`
    Backup {
        /// The file to write; one there is never written over
        file: PathBuf,
        /// Read the passphrase from stdin's first line, not the terminal
        #[arg(long)]
        passphrase_stdin: bool,
    },
    /// Puts back what `backup` wrote (every session ended first)
    Restore {
        /// The backup
        file: PathBuf,
        /// Say what is in it, and change nothing
        #[arg(long, conflicts_with_all = ["replace", "keep_config"])]
        list: bool,
        /// Put it in place of what is here, which is set aside
        #[arg(long)]
        replace: bool,
        /// Leave the config folder here as it is
        #[arg(long)]
        keep_config: bool,
        /// Read the passphrase from stdin's first line, not the terminal
        #[arg(long)]
        passphrase_stdin: bool,
    },
    /// What imux keeps on this machine
    State {
        #[command(subcommand)]
        command: StateCommand,
    },
    /// Writes every note to a folder, each a Markdown file (`:notes` finds
    /// and edits them in a session)
    #[command(name = "notes-export")]
    NotesExport {
        /// The folder; a file there is never written over
        folder: PathBuf,
    },
    /// Serves the Model Context Protocol on stdin and stdout, for an AI
    /// agent to drive sessions
    Mcp,
    /// Types into a pane: each word a key by name (Enter, C-c, Ctrl+c, Up,
    /// F5, M-x) or text, as tmux's send-keys
    #[command(visible_alias = "send")]
    SendKeys {
        #[command(flatten)]
        at: At,
        /// Every word is text, none a key
        #[arg(short, long)]
        literal: bool,
        /// The keys and text, in turn
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        keys: Vec<String>,
    },
    /// Prints what a pane shows, as tmux's capture-pane -p does (here
    /// it always prints: `-p N` names the pane, `-S N` is N lines back)
    #[command(visible_alias = "capture-pane")]
    Capture {
        #[command(flatten)]
        at: At,
        /// Lines of scrollback before the screen
        #[arg(short = 'S', long, default_value_t = 0)]
        scrollback: usize,
    },
    /// Runs a line of the command line in a session: `split v`,
    /// `workspace 2`, `layout tabbed`, `kill`
    #[command(visible_alias = "cmd")]
    Run {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The line
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        line: Vec<String>,
    },
    /// Triggers a script's action (`imux::action`) with its parameters,
    /// each `key=value`, read as its type: `imux trigger deploy env=prod`
    Trigger {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The action
        action: String,
        /// Its parameters: key=value
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        params: Vec<String>,
    },
    /// Lists a session's panes
    #[command(visible_alias = "list-panes")]
    Panes {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// As JSON
        #[arg(long)]
        json: bool,
    },
    /// Opens a terminal in a session, beside its focused pane; prints its
    /// number
    #[command(visible_alias = "split-window")]
    Open {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Where it starts
        #[arg(short = 'c', long)]
        cwd: Option<PathBuf>,
        /// The pane stays when its program ends, showing how it ended
        #[arg(long)]
        hold: bool,
        /// The program it runs; the shell when none
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Opens a terminal floating over a session's panes, gone when its
    /// program ends, as tmux's display-popup
    #[command(visible_alias = "display-popup")]
    Popup {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Where it starts
        #[arg(short = 'c', long)]
        cwd: Option<PathBuf>,
        /// The program it runs; the shell when none
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Runs one of a terminal pane's commands in it: `scroll`, `search`,
    /// `nohl`, `paste`, `buffers`, `send TEXT`, `key KEYS`, `clear`, `edit`
    Pane {
        #[command(flatten)]
        at: At,
        /// The command
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        line: Vec<String>,
    },
    /// Connects stdin and stdout to a pane's stream: `output` (what its
    /// program writes), `input` (typed into it), `events` (JSON lines:
    /// title, bell, failed, exit), or a channel of any other name, shared by
    /// every program connected to it
    Stream {
        #[command(flatten)]
        at: At,
        /// Only write stdin to it, ending with stdin
        #[arg(long)]
        send: bool,
        /// Says so on stderr once it is open
        #[arg(long, hide = true)]
        say_open: bool,
        /// The session by its id, which a rename never changes
        #[arg(long, hide = true)]
        session_id: Option<String>,
        /// The stream
        stream: String,
    },
    /// Lists the session kernel's services: their topics and methods
    Services {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
    },
    /// Calls a kernel method (`pane.list`, `pane.read`, a service's own)
    /// with JSON parameters; prints the answer
    Call {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// List the host's methods and events instead, as `imux api` does
        /// (a service's own are not among them)
        #[arg(long)]
        list: bool,
        /// The method
        #[arg(required_unless_present = "list")]
        method: Option<String>,
        /// Its parameters, as JSON; `-` reads them from stdin (what
        /// should not be on a command line, where `ps` shows it)
        #[arg(default_value = "{}")]
        params: String,
    },
    /// Extensions: list them, switch them on or off, read their logs
    Ext {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target", global = true)]
        name: Option<String>,
        #[command(subcommand)]
        action: ExtAction,
    },
    /// Prints the host API: every method a service may call, with the
    /// role it needs, and every event
    Api {
        /// As Markdown tables (what docs/extending.md holds)
        #[arg(long)]
        markdown: bool,
    },
    /// Joins the session's kernel as a service: stdin and stdout carry
    /// its messages, a JSON object a line (`{"subscribe":{"topics":["pane.*"]}}`)
    Service {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The service's name
        service: String,
    },
    /// Publishes a message under a topic, for the programs subscribed to
    /// it (`imux subscribe`, services, extensions): the words given, or
    /// each line stdin reads
    #[command(visible_alias = "pub")]
    Publish {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The message is JSON (an object, a number), not text
        #[arg(long)]
        json: bool,
        /// The topic: a word, dots between its parts (`chat`, `build.done`)
        topic: String,
        /// The message [default: each line of stdin, a message each]
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        message: Vec<String>,
    },
    /// Prints the messages published under topics, as they come: `chat`,
    /// `build.*`, `*` (the session's own events too: `pane.*`)
    #[command(visible_alias = "sub")]
    Subscribe {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Each message as a JSON line: `{"topic": …, "data": …}`
        #[arg(long, conflicts_with = "topic")]
        json: bool,
        /// Each message after its topic and a space
        #[arg(long)]
        topic: bool,
        /// Stop after this many messages
        #[arg(short = 'n', long)]
        count: Option<usize>,
        /// Say `ready` on stderr once subscribed: what is published after
        /// it is heard
        #[arg(long)]
        ready: bool,
        /// The topics
        #[arg(required = true)]
        topics: Vec<String>,
    },
    /// A channel both ways, as JSON lines: what is published under the
    /// topics comes out (`{"topic": …, "data": …}`), and each such line
    /// read in is published (its topic one of the channel's); what it
    /// publishes itself does not come back
    Channel {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The topics (`crew.*`)
        #[arg(required = true)]
        topics: Vec<String>,
    },
    /// Lists a session's views: who is in each, who follows it, its panes
    Views {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
    },
    /// Lists a pane's streams that programs are reading
    Streams {
        #[command(flatten)]
        at: At,
    },
    /// Renames a session
    #[command(visible_alias = "rename-session")]
    Rename {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Its new name
        to: String,
    },
    /// Posts a notice: counted on the session's bar (⚑), and told to the
    /// desktop when no one is looking. From inside a pane, about that pane
    Notify {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// The pane it is about, by number [default: the one this runs in,
        /// else none]
        #[arg(short, long)]
        pane: Option<u32>,
        /// How much it asks for attention: info, warn or error
        #[arg(short, long, default_value = "info")]
        level: String,
        /// Its title
        #[arg(long)]
        title: Option<String>,
        /// What it says
        #[arg(required = true, trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// FDC3: context channels and intents between panes and programs
    /// (`imux fdc3 join red`, `broadcast`, `listen`, `raise`). From inside
    /// a pane, about that pane
    Fdc3 {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target", global = true)]
        name: Option<String>,
        /// The pane, by number [default: the one this runs in, else the
        /// focused one]
        #[arg(short, long, global = true)]
        pane: Option<u32>,
        #[command(subcommand)]
        action: fdc3_cli::Fdc3Action,
    },
    /// Searches the input history: what you typed and pasted, the
    /// commands your shell ran, your snippets; the newest last
    History {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
        /// Only these: line, paste, command or snippet
        #[arg(short, long)]
        kind: Option<String>,
        /// How many at most
        #[arg(short = 'n', long, default_value_t = 50)]
        limit: usize,
        /// Print each entry as JSON, with its time, pane and status
        #[arg(long)]
        json: bool,
        /// Words each entry holds, the options before them
        #[arg(trailing_var_arg = true)]
        words: Vec<String>,
    },
    /// Shows how far a script has got on its pane's top line (OSC 9;4,
    /// written to the terminal it runs in): `imux progress 42`, `busy`,
    /// `error 80`, `paused 50`, `done`
    Progress {
        /// A percent (0 to 100), or busy, error, paused or done
        state: String,
        /// The percent an error or a pause stopped at
        percent: Option<u8>,
    },
    /// Lists the keys the config binds, by mode
    Keys {
        /// Only what may get in the way: keys bound twice in the config,
        /// and `$mod` keys a shell or an editor binds with Alt
        #[arg(long)]
        conflicts: bool,
    },
    /// Reads a session's config again
    #[command(visible_alias = "source-file")]
    Reload {
        /// The session [default: this one, else 0]
        #[arg(short = 't', long = "target")]
        name: Option<String>,
    },
    /// Relays for the mesh on Google Cloud, made with `OpenTofu`
    ///
    /// `imux cloud init`, `add relay`, `list`, `remove`, `destroy`: each
    /// change is shown and asked about first (`imux cloud --help`)
    #[command(disable_help_flag = true)]
    Cloud {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Forwards a port here to a service on another node, as `ssh -L`
    /// does: `imux forward db1:5432` (`imux mesh forward`)
    #[command(disable_help_flag = true)]
    Forward {
        /// `NODE:PORT` or `NODE:HOST:PORT`, then `LOCAL_PORT` and `--bind ADDR` if wanted
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Copies files to or from another node over the mesh, as scp does:
    /// `imux cp NODE:PATH .`, `imux cp ./build NODE:/tmp/` (`imux mesh cp`)
    #[command(disable_help_flag = true)]
    Cp {
        /// FROM TO [--force]: one side `NODE:PATH`
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Runs a program for a pane: at a gate, its streams apart (what a
    /// pane opened with split or gate runs)
    #[command(hide = true)]
    TaskWrap {
        #[arg(long)]
        split: bool,
        #[arg(long)]
        gate: bool,
        #[arg(long)]
        no_echo: bool,
        /// Ask first: Enter runs it (a pane brought back)
        #[arg(long)]
        ask: bool,
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<String>,
    },
    /// Runs a session's server in the foreground (what `new` starts in
    /// the background): for a service manager, as systemd's imux@.service
    Server {
        /// The session's name
        #[arg(short = 's', long = "session")]
        name: String,
        /// Start afresh, forgetting a layout saved under its name
        #[arg(long)]
        fresh: bool,
        /// End the session, its layout forgotten, when process PID ends
        #[arg(long, value_name = "PID", env = DIE_WITH_ENV)]
        die_with: Option<u32>,
        /// The program its first pane runs; the shell when none
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    #[command(flatten)]
    Own(OwnExtension),
}

/// imux's own extensions, listed for `imux --help`: run before the
/// command line is read (`main`).
#[derive(Debug, Subcommand)]
enum OwnExtension {
    /// The mesh: this session on many machines, over WireGuard
    ///
    /// imux's own: `imux mesh enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux mesh --help`)
    #[command(disable_help_flag = true)]
    Mesh {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The session's history in a database
    ///
    /// imux's own: `imux store enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux store --help`)
    #[command(disable_help_flag = true)]
    Store {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Machines in panes: ssh, Kubernetes, Docker and mesh nodes
    ///
    /// imux's own: `imux fleet enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux fleet --help`)
    #[command(disable_help_flag = true)]
    Fleet {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Plans of tasks run in panes, as a DAG
    ///
    /// imux's own: `imux dag enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux dag --help`)
    #[command(disable_help_flag = true)]
    Dag {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// AI agent CLIs in panes, each in a worktree of its own
    ///
    /// imux's own: `imux agents enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux agents --help`)
    #[command(disable_help_flag = true)]
    Agents {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// What panes show, found by meaning
    ///
    /// imux's own: `imux search enable|disable` (every session), `start|stop`
    /// (this one), `status`, `logs`; anything else is its own (`imux search --help`)
    #[command(disable_help_flag = true)]
    Search {
        /// Its words
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

/// What `imux ext` does.
#[derive(Debug, Subcommand)]
enum ExtAction {
    /// The extensions' manifests, and which run in the session
    List,
    /// Starts an extension with every session (autostart = true)
    Enable {
        /// The extension
        extension: String,
    },
    /// Stops starting an extension (autostart = false), and stops it
    Disable {
        /// The extension
        extension: String,
    },
    /// Prints an extension's output in the session
    Logs {
        /// The extension
        extension: String,
    },
}

/// A session and one of its panes.
#[derive(Debug, clap::Args)]
struct At {
    /// The session [default: this one, else 0]
    #[arg(short = 't', long = "target")]
    name: Option<String>,
    /// The pane, by number [default: the one this runs in, else the focused one]
    #[arg(short, long)]
    pane: Option<u32>,
}

impl At {
    /// The session's socket and the pane meant: the one named, else, from
    /// inside a pane of that session, that pane (as tmux's, so a script
    /// never acts on whatever the person looks at), else none: the
    /// focused one.
    fn found(self, dir: &Path) -> Result<(PathBuf, Option<u32>), String> {
        let ours = client::here().is_some() && (self.name.is_none() || self.name == here_name());
        let socket = paths::socket(dir, &target(self.name)?);
        let terminal = std::env::var("IMUX_TERMINAL")
            .ok()
            .and_then(|terminal| terminal.parse::<u64>().ok())
            .filter(|_| ours && self.pane.is_none());
        let Some(terminal) = terminal else {
            return Ok((socket, self.pane));
        };
        let panes = client::control(&socket, proto::Control::Panes)?;
        let pane = panes
            .as_array()
            .into_iter()
            .flatten()
            .find(|pane| nu::runs_as(&pane["status"]) == Some(terminal))
            .and_then(|pane| u32::try_from(pane["pane"].as_u64()?).ok())
            .ok_or("the pane this runs in is closed: name one with -p")?;
        Ok((socket, Some(pane)))
    }
}

/// How long `imux kill` waits for the session to end.
const KILL_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Ends session `name`, returning once it has ended (its layout saved),
/// so `imux kill; imux new` starts it afresh, not on the one ending.
pub(crate) fn kill(dir: &Path, name: &str, layout: server::KillLayout) -> Result<(), String> {
    let socket = live(dir, name)?;
    client::kill(&socket, layout).map_err(|err| format!("session {name}: {err}"))?;
    let since = std::time::Instant::now();
    while running(&socket) {
        if since.elapsed() > KILL_WAIT {
            return Err(format!(
                "session {name}: still running after it was told to end"
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

/// `imux forget`: the saved layouts of `names` deleted from the state
/// folder, each said.
fn forget_saved(dir: &Path, names: &[String]) -> Result<(), String> {
    let state = paths::state_dir().map_err(|err| format!("saved sessions: {err}"))?;
    for said in forget(dir, &state, names)? {
        println!("{said}");
    }
    Ok(())
}

/// Deletes the saved layouts of sessions `names` (in `state`), each
/// said as it goes. Every name is checked before any is deleted: one
/// running (its socket in `dir` answering; its layout would be saved
/// again), not a session's name, or with nothing saved refuses them all.
fn forget(dir: &Path, state: &Path, names: &[String]) -> Result<Vec<String>, String> {
    // A name said twice is forgotten once, never deleted and then failed.
    let mut once = std::collections::HashSet::new();
    let names: Vec<&String> = names.iter().filter(|name| once.insert(*name)).collect();
    for name in &names {
        if !paths::valid_name(name) {
            return Err(format!("{name:?} names no session"));
        }
        if running(&paths::socket(dir, name)) {
            return Err(format!(
                "session {name} is running: imux kill -t {name} ends it and forgets its layout"
            ));
        }
        if !layouts::exists(&paths::saved(state, name)) {
            return Err(format!("no saved session {name} (imux ls lists them)"));
        }
    }
    names
        .iter()
        .map(|name| {
            let path = paths::saved(state, name);
            // What its extensions kept by its id (dag's runs, agents)
            // goes with it, unless a live session holds that id or another
            // saved layout names it: deleted after the layout, never
            // before ([`server::forget_kept`]).
            let id = layouts::id(&path);
            layouts::remove(&path)
                .map(|()| {
                    if let Some(id) = id {
                        server::forget_kept(&id);
                    }
                    format!("forgot {name}")
                })
                .map_err(|err| format!("session {name}: {err}"))
        })
        .collect()
}

/// The socket of session `name`, running: why not when it is not.
fn live(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let socket = paths::socket(dir, name);
    if running(&socket) {
        Ok(socket)
    } else {
        Err(client::no_session(name))
    }
}

/// The session named, else the one this runs in (by its name now, if
/// renamed since this started), else 0.
fn target(name: Option<String>) -> Result<String, String> {
    let name = name
        .or_else(here_name)
        .unwrap_or_else(|| paths::DEFAULT_SESSION.to_owned());
    session_name(&name).map(str::to_owned)
}

/// A key as tmux names it (`C-c`, `M-x`, `Enter`, `BSpace`, `NPage`) or
/// as imux does (`Ctrl+c`, `Return`): imux's name, if `word` is a key and
/// not text. A single character is text. Every way keys come in (`imux
/// send`, the API's `pane.keys`, MCP's `press_keys`) reads them so.
pub(crate) fn key_name(word: &str) -> Option<String> {
    if word.chars().count() < 2 {
        return None;
    }
    let mut name = String::new();
    let mut rest = word;
    loop {
        if let Some(after) = rest.strip_prefix("C-") {
            name.push_str("Ctrl+");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("M-") {
            name.push_str("Alt+");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("S-") {
            name.push_str("Shift+");
            rest = after;
        } else {
            break;
        }
    }
    let key = match rest {
        "Enter" => "Return",
        "BSpace" => "BackSpace",
        "NPage" | "PgDn" => "PageDown",
        "PPage" | "PgUp" => "PageUp",
        "Escape" | "Esc" => "Escape",
        "DC" => "Delete",
        "IC" => "Insert",
        "BTab" => {
            name.push_str("Shift+");
            "Tab"
        }
        other => other,
    };
    name.push_str(key);
    let chord: i3tui_tiles::Chord = name.parse().ok()?;
    // A named key, or a key with a modifier: `ls` or `a+b` is text.
    (!matches!(chord.key, i3tui_tiles::Key::Char(_)) || name.contains('+')).then_some(name)
}

/// Sends `words` to a pane: keys by name, the rest as text, in turn.
fn send_keys(
    socket: &Path,
    pane: Option<u32>,
    words: &[String],
    literal: bool,
) -> Result<(), String> {
    // Every key read before anything is sent: a word that is no key
    // fails the whole, nothing typed (as `pane.keys`), never half a line.
    if !literal {
        for word in words {
            if key_name(word).is_some() {
                keys::key_word(word)?;
            }
        }
    }
    let mut text = String::new();
    let flush = |text: &mut String| -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let typed = std::mem::take(text);
        client::control(socket, proto::Control::Type { pane, text: typed }).map(drop)
    };
    for (n, word) in words.iter().enumerate() {
        if let Some(key) = key_name(word).filter(|_| !literal) {
            flush(&mut text)?;
            client::control(
                socket,
                proto::Control::Keys {
                    pane,
                    keys: vec![key],
                },
            )?;
        } else {
            // Words of text are typed as tmux types them: a space between
            // them only with -l.
            if n > 0 && literal {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    flush(&mut text)
}

/// imux's config folder: `$XDG_CONFIG_HOME/imux`, else `~/.config/imux`.
fn config_dir() -> Option<PathBuf> {
    Some(imux_kernel::dirs::config_home()?.join("imux"))
}

/// The config file read when none is named, if it is there.
fn default_config() -> Option<PathBuf> {
    Some(config_dir()?.join("config")).filter(|path| path.is_file())
}

/// What a session is configured with: i3tui's config, and imux's own
/// settings, read from its variables.
struct Settings {
    config: Config,
    /// `set $scrollback N`: the lines each terminal keeps.
    scrollback: usize,
    /// The extensions: `exec-service` lines and manifests.
    extensions: Vec<ext::Manifest>,
    /// The built-ins switched off.
    off: Vec<String>,
    /// `set $unshown_ttl 24h`: how long a pane no view shows is kept.
    unshown_ttl: Option<std::time::Duration>,
    /// `set $mesh_proxy ADDRESS`: the proxy new panes' programs use.
    mesh_proxy: Option<String>,
    /// What did not read and was left out (a manifest, one shadowed): the
    /// session says them as it says every such thing.
    warnings: Vec<String>,
    /// The config's lines that did not read and were left out, each with
    /// its file, its number and why ([`BadLines::Skip`]).
    skipped: Vec<String>,
}

/// What a config's line that does not read does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadLines {
    /// The config is refused: one that reads is in use, and stays so.
    Refuse,
    /// It is left out, and said: a session starts with the rest.
    Skip,
}

impl BadLines {
    /// What they do to the config read after one that left `skipped` out.
    pub(crate) const fn after(skipped: &[String]) -> Self {
        if skipped.is_empty() {
            Self::Refuse
        } else {
            Self::Skip
        }
    }
}

/// imux's own keywords and variables: lines i3tui keeps for it, read as
/// every line is.
const OWN_WORDS: [&str; 5] = [
    "exec-service",
    "service",
    "$scrollback",
    "$unshown_ttl",
    "$mesh_proxy",
];

/// What imux's own lines (`exec-service`, `service`, its variables), as
/// i3tui read them ([`Config::host_lines`]), say, from imux's defaults;
/// refused as i3tui refuses a line, by its number.
#[cfg(test)]
fn own_lines(lines: &[(usize, Vec<String>)]) -> Result<Own, i3tui_tiles::ConfigError> {
    let mut own = Own::default();
    own_lines_over(lines, &mut own)?;
    Ok(own)
}

/// [`own_lines`] over `own`, what came before (the file, under a
/// script's lines): each line taking over what it says.
fn own_lines_over(
    lines: &[(usize, Vec<String>)],
    own: &mut Own,
) -> Result<(), i3tui_tiles::ConfigError> {
    for (at, line) in lines {
        let refused = |why: String| i3tui_tiles::ConfigError { line: *at, why };
        let mut words = line.iter().map(String::as_str);
        match words.next() {
            Some("exec-service") => {
                let name = words.next().ok_or_else(|| {
                    refused("exec-service NAME COMMAND…: a name and a command".to_owned())
                })?;
                if !paths::valid_name(name) {
                    return Err(refused(format!(
                        "exec-service {name}: a name is letters, digits, -, _ and ."
                    )));
                }
                let command: Vec<String> = words.map(str::to_owned).collect();
                if command.is_empty() {
                    return Err(refused(format!("exec-service {name}: which command?")));
                }
                own.services.push((name.to_owned(), command));
            }
            // `service finder off`: a built-in switched off (or on), or
            // imux's own extension (`service dag on`).
            Some("service") => {
                let (name, state) = (words.next().unwrap_or_default(), words.next());
                if !ext::BUILT_INS.contains(&name) && ext::own(name).is_none() {
                    return Err(refused(format!(
                        "service {name}: the built-ins are {}; imux's own extensions {}",
                        ext::BUILT_INS.join(", "),
                        ext::OWN.map(|own| own.name).join(", ")
                    )));
                }
                let off = match (state, words.next()) {
                    (Some("off"), None) => true,
                    (Some("on"), None) => false,
                    _ => return Err(refused(format!("service {name} on, or off"))),
                };
                own.off.retain(|kept| kept != name);
                if off {
                    own.off.push(name.to_owned());
                }
            }
            // imux's variables, the last line winning.
            Some("set") => {
                let name = words.next().unwrap_or_default();
                let value = words.collect::<Vec<_>>().join(" ");
                match name {
                    "$scrollback" => {
                        own.scrollback = value
                            .parse()
                            .map_err(|_| refused("$scrollback is a number of lines".to_owned()))?;
                    }
                    "$unshown_ttl" => {
                        own.unshown_ttl = duration(&value)
                            .map_err(|err| refused(format!("$unshown_ttl: {err}")))?;
                    }
                    "$mesh_proxy" => {
                        own.mesh_proxy = mesh_proxy(&value)
                            .map_err(|err| refused(format!("$mesh_proxy is {err}")))?;
                    }
                    _ => {}
                }
            }
            // Every other line handed here does not read, as i3tui says of
            // its own (a variable without `set`: `$scrollback 5000`).
            _ => {
                let text = line.join(" ");
                return Err(refused(match line.first() {
                    Some(name) if name.starts_with('$') => {
                        format!("{text:?} does not read here: set {name} VALUE")
                    }
                    _ => format!("{text:?} does not read here"),
                }));
            }
        }
    }
    Ok(())
}

/// `lines` (a script's config lines, keys bound at run time) read over
/// `config` as the file's lines are, imux's own among them taken over
/// `own`: the one way a line added to the config is read, at start and
/// on reload. Each line that did not read, with why.
pub(crate) fn extend_with(
    config: &mut Config,
    lines: &[String],
    own: &mut Own,
) -> Vec<(String, String)> {
    let mut refused = Vec::new();
    config.host_words = OWN_WORDS.map(str::to_owned).to_vec();
    for line in lines {
        config.host_lines.clear();
        let read = config
            .extend_lines(line)
            .map_err(|err| err.to_string())
            .and_then(|()| own_lines_over(&config.host_lines, own).map_err(|err| err.to_string()));
        if let Err(why) = read {
            refused.push((line.clone(), why));
        }
    }
    config.host_words.clear();
    config.host_lines.clear();
    refused
}

/// `extensions` with one a name, the first of a name kept (the file's
/// exec-service line before a manifest, both before a script's line):
/// two would share one supervisor slot, and stopping one would stop the
/// other. Each left out is said. Every source goes through here, at start
/// and on reload.
pub(crate) fn one_a_name(
    extensions: Vec<ext::Manifest>,
    warnings: &mut Vec<String>,
) -> Vec<ext::Manifest> {
    let mut kept: Vec<ext::Manifest> = Vec::new();
    for manifest in extensions {
        if kept.iter().any(|given| given.name == manifest.name) {
            warnings.push(format!(
                "extension {}: one runs a name, the first given (the config's exec-service line, then a manifest, then a script's)",
                manifest.name
            ));
        } else {
            kept.push(manifest);
        }
    }
    kept
}

/// A config's lines that are imux's own, not i3tui's: what each says, or
/// imux's default where none does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Own {
    /// `exec-service NAME CMD…`.
    pub(crate) services: Vec<(String, Vec<String>)>,
    /// `service NAME off`: built-ins and imux's own extensions switched
    /// off ([`OFF_BY_DEFAULT`] unless `service NAME on`).
    pub(crate) off: Vec<String>,
    /// `set $scrollback N`.
    pub(crate) scrollback: usize,
    /// `set $unshown_ttl TIME`: none for ever.
    pub(crate) unshown_ttl: Option<std::time::Duration>,
    /// `set $mesh_proxy ADDRESS`, as `HOST:PORT`: none, no proxy is named.
    pub(crate) mesh_proxy: Option<String>,
}

/// Where `value` (a port here, or `HOST:PORT`) says an `imux mesh proxy`
/// listens, as `HOST:PORT`; none for `off`.
fn mesh_proxy(value: &str) -> Result<Option<String>, String> {
    if value == "off" {
        return Ok(None);
    }
    let (host, port) = value.rsplit_once(':').unwrap_or(("127.0.0.1", value));
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_:[]".contains(c);
    if host.is_empty() || !host.chars().all(plain) || !port.parse().is_ok_and(|port: u16| port > 0)
    {
        return Err("a port, HOST:PORT, or off".to_owned());
    }
    Ok(Some(format!("{host}:{port}")))
}

impl Own {
    /// The extensions its `exec-service` lines name.
    pub(crate) fn manifests(&self) -> Vec<ext::Manifest> {
        self.services
            .iter()
            .map(|(name, command)| ext::Manifest::from_line(name, command.clone()))
            .collect()
    }
}

/// Switched off until the config says `service NAME on`: dag runs a
/// plan's commands, so a session runs none unless its owner asks.
pub(crate) const OFF_BY_DEFAULT: [&str; 1] = ["dag"];

impl Default for Own {
    fn default() -> Self {
        Self {
            services: Vec::new(),
            off: OFF_BY_DEFAULT.map(str::to_owned).to_vec(),
            scrollback: term::SCROLLBACK,
            unshown_ttl: Some(std::time::Duration::from_hours(24)),
            mesh_proxy: None,
        }
    }
}

/// i3tui's defaults, imux's, then the person's file; the extensions from
/// the config and the manifests.
fn config(named: Option<&PathBuf>, bad: BadLines) -> Result<Settings, String> {
    let own = Own::default();
    let mut settings = Settings {
        config: Config::default(),
        scrollback: own.scrollback,
        extensions: Vec::new(),
        off: own.off.clone(),
        unshown_ttl: own.unshown_ttl,
        mesh_proxy: None,
        warnings: Vec::new(),
        skipped: Vec::new(),
    };
    settings
        .config
        .extend(DEFAULTS)
        .map_err(|err| format!("imux's defaults: {err}"))?;
    // The system the server runs on (WSL's Windows), its `os` blocks
    // read, unless the file says another.
    settings
        .config
        .extend(&format!("os {}\n", caps::Os::server().name()))
        .map_err(|err| format!("imux's defaults: {err}"))?;
    if let Some(path) = named.cloned().or_else(default_config) {
        // Its includes put in where they are (`include themes/ocean`, as
        // i3's), each line's file and number kept for what it says.
        let home = imux_kernel::dirs::home();
        let read = i3tui_tiles::include::expand(&path, home.as_deref())?;
        settings.warnings.extend(read.warnings.iter().cloned());
        let at = |line: usize| {
            read.origin(line).map_or_else(
                || path.display().to_string(),
                |(file, line)| format!("{} line {line}", file.display()),
            )
        };
        let unread = not_utf8(&read);
        match (unread.is_empty(), bad) {
            (false, BadLines::Refuse) => return Err(unread.join("; ")),
            _ => settings.skipped.extend(unread),
        }
        // imux's own lines read by i3tui as every line is (`$vars` put in,
        // a quoted word one word), at the top level only, then taken here.
        settings.config.host_words = OWN_WORDS.map(str::to_owned).to_vec();
        let said = |line: usize, why: &str| format!("{}: {why}", at(line));
        // Read as one text first, whose lines `said` finds the files of;
        // then as a file, for `config issues` to say them by.
        let mut text = settings.config.clone();
        match bad {
            BadLines::Refuse => text
                .extend(&read.text)
                .map_err(|err| said(err.line, &err.why))?,
            BadLines::Skip => {
                text.extend_skipping(&read.text);
                let skipped = text.skipped.iter();
                settings
                    .skipped
                    .extend(skipped.map(|(line, why)| said(*line, why)));
            }
        }
        settings
            .config
            .extend_file(&path, &read, matches!(bad, BadLines::Skip))
            .map_err(|err| said(err.line, &err.why))?;
        // A key bound twice: the later line wins, said once at start.
        settings.warnings.extend(
            text.doubled
                .iter()
                .map(|said| doubled_at(said, &path, &read)),
        );
        // A line at a time: one that does not read leaves the others.
        let mut own = Own::default();
        for line in &settings.config.host_lines {
            match (own_lines_over(std::slice::from_ref(line), &mut own), bad) {
                (Ok(()), _) => {}
                (Err(err), BadLines::Refuse) => return Err(said(err.line, &err.why)),
                (Err(err), BadLines::Skip) => settings.skipped.push(said(err.line, &err.why)),
            }
        }
        settings.config.host_words.clear();
        settings.config.host_lines.clear();
        settings.extensions = own
            .services
            .into_iter()
            .map(|(name, command)| ext::Manifest::from_line(&name, command))
            .collect();
        settings.off = own.off;
        settings.scrollback = own.scrollback;
        settings.unshown_ttl = own.unshown_ttl;
        settings.mesh_proxy = own.mesh_proxy;
    }
    if let Some(dir) = config_dir() {
        let (manifests, errors) = ext::load(&ext::folder(&dir));
        settings.warnings.extend(errors);
        // The config's exec-service line before a manifest of its name.
        let mut all = std::mem::take(&mut settings.extensions);
        all.extend(manifests);
        settings.extensions = one_a_name(all, &mut settings.warnings);
    }
    // imux's own, known though no manifest names them (off till asked).
    settings.extensions = ext::with_own(std::mem::take(&mut settings.extensions));
    Ok(settings)
}

/// The example config and the theme files, written the first time: the
/// config with every setting at its default, commented out (never over a
/// file there, even an empty one); the themes beside it, listed in it
/// commented out. What of them could not be.
fn first_files() -> Vec<String> {
    let Some(dir) = config_dir() else {
        return Vec::new();
    };
    let config = dir.join("config");
    let example = example_config::write_if_missing(&config)
        .map_err(|err| format!("{}: the example config: {err}", config.display()));
    let themes = themes::install(&dir)
        .map_err(|err| format!("{}: the themes: {err}", dir.join("themes").display()));
    [example.err(), themes.err()]
        .into_iter()
        .flatten()
        .collect()
}

/// The config's lines left out as not in UTF-8, each by its file and
/// line: an include that found nothing is said as a warning.
fn not_utf8(read: &i3tui_tiles::include::Expanded) -> Vec<String> {
    read.left_out()
        .into_iter()
        .filter(|(_, _, why)| !why.starts_with("include "))
        .map(|(file, line, why)| format!("{} line {line}: {why}", file.display()))
        .collect()
}

/// `said` of a key bound twice (`line 12: … bound on line 4 too`) in
/// config `path`, its lines those of the files they are in.
fn doubled_at(said: &str, path: &Path, read: &i3tui_tiles::include::Expanded) -> String {
    let placed = || {
        let (line, rest) = said.strip_prefix("line ")?.split_once(": ")?;
        let (before, after) = rest.split_once("bound on line ")?;
        let (first, tail) = after.split_once(' ')?;
        let (file, line) = read.origin(line.parse().ok()?)?;
        let (from, first) = read.origin(first.parse().ok()?)?;
        let from = if from == file {
            String::new()
        } else {
            format!("{} ", from.display())
        };
        Some(format!(
            "{} line {line}: {before}bound on {from}line {first} {tail}",
            file.display()
        ))
    };
    placed().unwrap_or_else(|| format!("{}: {said}", path.display()))
}

/// `imux keys`, as config `named` or the person's has them.
fn keys(named: Option<&PathBuf>, conflicts: bool) -> Result<(), String> {
    if named.is_none() {
        let _ = first_files();
    }
    let settings = config(named, BadLines::Refuse)?;
    print!("{}", keys_listed(&settings.config, conflicts));
    Ok(())
}

/// `imux keys`: every mode's keys, `$mod` by its name; with
/// `conflicts`, only what may get in the way.
fn keys_listed(config: &Config, conflicts: bool) -> String {
    use std::fmt::Write as _;
    let shown = |keys: &str| match config.modkey {
        i3tui_tiles::ModKey::Alt => keys.replace("$mod", "Alt"),
        i3tui_tiles::ModKey::Prefix(prefix) => keys.replace("$mod+", &format!("{prefix} ")),
    };
    let mut out = String::new();
    if conflicts {
        if config.doubled.is_empty() && config.shadowed().is_empty() {
            out.push_str("no conflicts\n");
            return out;
        }
        for said in &config.doubled {
            let _ = writeln!(out, "bound twice: {said}");
        }
        for (chord, command, theirs) in config.shadowed() {
            let _ = writeln!(
                out,
                "{}: {command} here, in INPUT too; {theirs}",
                shown(&chord.to_string())
            );
        }
        return out;
    }
    for (mode, keys) in &config.modes {
        if keys.is_empty() && config.sequences.get(mode).is_none_or(Vec::is_empty) {
            continue;
        }
        let _ = writeln!(out, "{}", i3tui_tiles::config::mode_word(mode));
        for (chord, command) in keys {
            let _ = writeln!(out, "  {:<22} {command}", shown(&chord.to_string()));
        }
        for (chords, command) in config.sequences.get(mode).into_iter().flatten() {
            let keys: Vec<String> = chords
                .iter()
                .map(|chord| shown(&chord.to_string()))
                .collect();
            let _ = writeln!(out, "  {:<22} {command}", keys.join(" "));
        }
    }
    // The third layer: the leader's tree, from each key bound to it
    // (`$mod+Space` first with `keys simple`, Space with `keys i3`).
    if !config.leader.is_empty() {
        let first = config
            .home_chord(&i3tui_tiles::Command::Leader)
            .map_or_else(|| "Space".to_owned(), |chord| shown(&chord.to_string()));
        let mut keys = vec![first.clone()];
        for chord in config.chords_of(&i3tui_tiles::Command::Leader) {
            let key = shown(&chord.to_string());
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        let _ = writeln!(out, "LEADER ({})", keys.join(", "));
        leader_listed(&config.leader, &first, &mut out);
    }
    out
}

/// Each key of the leader's tree under `path`, with what it runs; a
/// group's name, then its keys.
fn leader_listed(
    keys: &std::collections::BTreeMap<i3tui_tiles::Key, i3tui_tiles::Leader>,
    path: &str,
    out: &mut String,
) {
    use std::fmt::Write as _;
    for (key, does) in keys {
        let at = format!("{path} {key}");
        match does {
            i3tui_tiles::Leader::Run(command) => {
                let _ = writeln!(out, "  {at:<22} {command}");
            }
            i3tui_tiles::Leader::Group(name, inner) => {
                let _ = writeln!(out, "  {at:<22} +{}", name.as_deref().unwrap_or("…"));
                leader_listed(inner, &at, out);
            }
        }
    }
}

/// A time as a config writes it (`90s`, `10m`, `24h`, `7d`, seconds):
/// none for `0`, for ever.
fn duration(text: &str) -> Result<Option<std::time::Duration>, String> {
    let time = imux_kernel::duration::parse(text)?;
    Ok((!time.is_zero()).then_some(time))
}

/// The name of the session this runs in, now: the one it started under
/// unless the session was renamed since ([`client::here`]).
pub(crate) fn here_name() -> Option<String> {
    match client::here() {
        Some((_, name)) if !name.is_empty() => Some(name),
        _ => std::env::var("IMUX_SESSION").ok(),
    }
}

/// Refuses to attach from inside a session, as tmux does.
fn not_nested() -> Result<(), String> {
    if std::env::var_os("IMUX").is_some() {
        return Err("sessions should be nested with care: unset IMUX to force".to_owned());
    }
    Ok(())
}

/// How long a server started, and running yet, has to answer: it waits
/// for the disk as it opens its database, seconds on a busy one.
const STARTING: Duration = Duration::from_secs(60);

/// When a start this slow is said, so the wait is not taken for a hang.
const STARTING_SAID: Duration = Duration::from_secs(5);

/// Whether a session answers on `socket`.
fn running(socket: &Path) -> bool {
    client::connect(socket).is_ok()
}
/// Starts session `name`'s server apart from this terminal, and waits
/// until it answers: what is to be said of how it started, for each
/// caller to say its own way (`imux new` on stderr, MCP in its answer).
fn start(
    dir: &Path,
    name: &str,
    command: &[String],
    config: Option<&PathBuf>,
    fresh: bool,
    cwd: Option<&Path>,
    die_with: Option<u32>,
) -> Result<Option<String>, String> {
    let socket = paths::socket(dir, name);
    if let Some(pid) = die_with {
        // Said here: a server told to watch what it cannot, or what has
        // ended, would end at once or never.
        match imux_kernel::process::runs(pid) {
            Some(true) => {}
            Some(false) => return Err(format!("--die-with {pid}: there is no such process")),
            None => {
                return Err(format!(
                    "--die-with {pid}: not a process this system can watch"
                ));
            }
        }
    }
    // Said here, before a server is started to fail at it.
    paths::socket_fits(&socket, name)?;
    if running(&socket) {
        // Said as a rename onto a taken name says it.
        return Err(format!("there is a session {name} already"));
    }
    // This attempt's own until its server is the session's: then moved
    // to the session's log (another start racing this one never writes
    // in it, nor empties it).
    // A folder to start in that is none, said as itself, not as the
    // server failing to start.
    if let Some(cwd) = cwd
        && !cwd.is_dir()
    {
        return Err(format!("{}: no such folder to start in", cwd.display()));
    }
    let log = paths::starting_log(dir, name, std::process::id());
    // What a session says may be anything: its owner's alone.
    let stderr = imux_kernel::dirs::private_file(&log, imux_kernel::dirs::Private::Log)
        .map_err(|err| format!("{}: {err}", log.display()))?;
    // Not started, its log is let go: never one left for each try.
    let failed = |why: String| {
        let _ = std::fs::remove_file(&log);
        why
    };
    let exe = imux_kernel::process::this_program().map_err(failed)?;
    let mut server = imux_kernel::process::command(exe);
    if let Some(config) = config {
        // From here, never from the folder it is started in.
        let config = std::path::absolute(config).unwrap_or_else(|_| config.to_owned());
        server.arg("--config").arg(config);
    }
    // Joined: a name may start with a dash.
    server.arg("server").arg(format!("--session={name}"));
    // Started from a pane of another session: that pane's number is none
    // of this one's.
    server.env_remove("IMUX_TERMINAL");
    if fresh {
        server.arg("--fresh");
    }
    if let Some(pid) = die_with {
        server.arg("--die-with").arg(pid.to_string());
    }
    server.arg("--").args(command);
    if let Some(cwd) = cwd {
        server.current_dir(cwd);
    }
    // What is the starter's own (an extension's name and token,
    // `IMUX_DIE_WITH`: `--die-with` says it) the command above left out.
    // A process group of its own: the terminal's signals are not its.
    imux_kernel::process::own_group(&mut server);
    // No console of its own, and not in the terminal's group (Ctrl+C).
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut server, 0x0800_0000 | 0x0000_0200);
    let mut child = server
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(|err| failed(format!("the server did not start: {err}")))?;
    // Started with a command over a saved layout: said, as the server
    // leaves that layout as it is and keeps none of this one (`serve`).
    let left = !fresh
        && !command.is_empty()
        && paths::state_dir().is_ok_and(|state| layouts::exists(&paths::saved(&state, name)));
    let started = || {
        // Its log is the session's now.
        let _ = std::fs::rename(&log, paths::log(dir, name));
        Ok(left.then(|| {
            format!(
                "session {name}'s saved layout is left as it is, and this session not kept (--fresh starts over it)"
            )
        }))
    };
    let since = Instant::now();
    let mut told = false;
    while since.elapsed() < STARTING {
        if !told && since.elapsed() >= STARTING_SAID {
            told = true;
            imux_kernel::complain!("imux: session {name} is still starting");
        }
        // Ended first, before the socket is looked at: a server that
        // failed (another start took the name first) is never taken for
        // the session answering there.
        if let Ok(Some(status)) = child.try_wait() {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            let _ = std::fs::remove_file(&log);
            return Err(format!("the server ended ({status}): {}", said.trim()));
        }
        // Answering, and the server this started (0: a build that does
        // not say which it is).
        if running(&socket)
            && client::info(&socket).is_ok_and(|info| info.pid == 0 || info.pid == child.id())
        {
            return started();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Running yet, its socket answering: a session busy starting (a big
    // layout restored), as one that answered was taken before.
    if matches!(child.try_wait(), Ok(None)) && running(&socket) {
        return started();
    }
    let _ = std::fs::rename(&log, paths::log(dir, name));
    Err(format!(
        "the server did not answer; see {}",
        paths::log(dir, name).display()
    ))
}

/// Attaches to the session at `socket`, and to the next one it switches
/// to, saying why the last let go after.
fn attach(socket: &Path, name: &str, read_only: bool, view: Option<&str>) -> Result<(), String> {
    not_nested()?;
    let mut socket = socket.to_path_buf();
    let mut name = name.to_owned();
    // The view asked for is that session's: another is shown as it is,
    // and this one as asked when it is come back to.
    let asked = (name.clone(), view);
    let mut view = view;
    loop {
        let left = client::attach(&socket, read_only, view)
            .map_err(|err| format!("session {name}: {err}"))?;
        match left {
            client::Left::Told(why) => {
                println!("[{why}]");
                return Ok(());
            }
            client::Left::Because(why) => {
                println!("[{why} (session {name})]");
                return Ok(());
            }
            client::Left::Switch(to) => {
                let to = session_name(&to)?.to_owned();
                view = asked.1.filter(|_| to == asked.0);
                if let Some(dir) = socket.parent() {
                    socket = paths::socket(dir, &to);
                }
                name = to;
            }
        }
    }
}

/// How long ago `started` (Unix seconds) was, in a few characters.
fn age(started: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let secs = now.saturating_sub(started);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn list(dir: &Path, json: bool) {
    let sessions = sessions_listed(dir);
    if json {
        println!("{}", serde_json::Value::Array(sessions));
        return;
    }
    if sessions.is_empty() {
        println!("no sessions");
    }
    for session in &sessions {
        let name = session["name"].as_str().unwrap_or_default();
        match session["state"].as_str() {
            // Starting, restoring a big layout, or an older build's:
            // running all the same, its socket kept.
            Some("busy") => println!("{name}: running, not answering"),
            Some("saved") => println!("{name}: saved (imux new --session={name} restores it)"),
            _ => {
                let count = session["panes"].as_u64().unwrap_or(0);
                let panes = if count == 1 { "pane" } else { "panes" };
                let attached = match (session["clients"].as_u64(), session["size"].as_array()) {
                    (Some(n), Some(size)) if n > 0 => {
                        format!(" ({n} attached, {}x{})", size[0], size[1])
                    }
                    _ => String::new(),
                };
                let started = session["started"].as_u64().unwrap_or(0);
                println!("{name}: {count} {panes}, up {}{attached}", age(started));
            }
        }
    }
}

/// The sessions in `dir`, running (each asked what it is), then those
/// saved that `new` restores: what `imux list` shows. A socket no server
/// answers on, left from one that died, is removed.
fn sessions_listed(dir: &Path) -> Vec<serde_json::Value> {
    let mut sessions = Vec::new();
    let mut dead = Vec::new();
    let running = paths::sessions(dir);
    for name in &running {
        let socket = paths::socket(dir, name);
        match client::info(&socket) {
            Ok(info) => sessions.push(serde_json::json!({
                "name": info.name,
                "state": "running",
                "panes": info.panes,
                "clients": info.clients,
                "size": info.size.map(|(cols, rows)| [cols, rows]),
                "started": info.started,
            })),
            Err(_) if transport::answers(&socket) => {
                sessions.push(serde_json::json!({ "name": name, "state": "busy" }));
            }
            // Dead: its layout, saved, is listed below.
            Err(_) => {
                let _ = transport::remove_dead(&socket);
                dead.push(name);
            }
        }
    }
    for name in paths::state_dir()
        .map(|state| paths::saved_sessions(&state))
        .unwrap_or_default()
    {
        if !running.contains(&name) || dead.contains(&&name) {
            sessions.push(serde_json::json!({ "name": name, "state": "saved" }));
        }
    }
    sessions
}

pub(crate) fn session_name(name: &str) -> Result<&str, String> {
    if paths::valid_name(name) {
        Ok(name)
    } else {
        Err(format!(
            "{name:?} names no session: letters, digits, '-', '_' and '.', not first, at most {}",
            paths::LONGEST_NAME
        ))
    }
}

/// Prints a session's panes and their status.
fn list_panes(dir: &Path, name: Option<String>, json: bool) -> Result<(), String> {
    let socket = paths::socket(dir, &target(name)?);
    let panes = client::control(&socket, proto::Control::Panes)?;
    if json {
        println!("{panes}");
        return Ok(());
    }
    // What `:panes` shows, each pane's line made as it makes it.
    for row in panes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(status::Row::of_json)
    {
        println!("{}", printable(&row.line()).replace('\n', "\\n"));
    }
    Ok(())
}

/// The folder a pane opened from the command line starts in, as the
/// session reads it: `-c` against the caller's folder (as `cd` reads
/// it), else the caller's folder itself, never one relative to where the
/// session started.
fn callers_folder(cwd: Option<PathBuf>) -> Option<PathBuf> {
    let here = std::env::current_dir().ok();
    match (cwd, here) {
        (Some(cwd), Some(here)) if cwd.is_relative() => Some(here.join(cwd)),
        (Some(cwd), _) => Some(cwd),
        (None, here) => here,
    }
}

/// Opens a terminal in a session; prints its number.
fn open(
    dir: &Path,
    name: Option<String>,
    cwd: Option<PathBuf>,
    hold: bool,
    command: Vec<String>,
) -> Result<(), String> {
    let socket = paths::socket(dir, &target(name)?);
    let cwd = callers_folder(cwd);
    let opened = client::control(
        &socket,
        proto::Control::Open {
            command,
            cwd,
            env: Vec::new(),
            hold,
            beside: None,
            name: None,
            split: false,
            gate: false,
            restore_gated: false,
            keeper: None,
            no_echo: false,
            size: None,
            kind: None,
            room_as_tabs: false,
        },
    )?;
    println!("{}", opened["pane"]);
    Ok(())
}

/// `imux ext`: lists, switches or reads extensions.
fn ext_command(dir: &Path, name: Option<String>, action: ExtAction) -> Result<(), String> {
    let folder = config_dir()
        .map(|config| ext::folder(&config))
        .ok_or("no config folder (neither XDG_CONFIG_HOME nor HOME is set)")?;
    // The session picked as `imux NAME start|stop|status|logs` pick it.
    // A list asked with several running and none named lists the
    // manifests alone, no session's state.
    // One named that is not running is said, never listed as if it were.
    if let (Some(name), ExtAction::List) = (&name, &action) {
        live(dir, session_name(name)?)?;
    }
    let name = match own_target(dir, name) {
        Ok(name) => name,
        Err(_) if matches!(action, ExtAction::List) => String::new(),
        Err(why) => return Err(why),
    };
    let socket = paths::socket(dir, &name);
    let running = (!name.is_empty())
        .then(|| client::control(&socket, proto::Control::Services).ok())
        .flatten();
    match action {
        ExtAction::List => {
            let (manifests, errors) = ext::load(&folder);
            let manifests = ext::with_own(manifests);
            // The manifests, then what the session runs that none is (a
            // config's exec-service line): every extension, one list.
            let from_config: Vec<ext::Manifest> = session_extensions(running.as_ref())
                .filter(|found| {
                    !manifests
                        .iter()
                        .any(|manifest| found["name"] == manifest.name.as_str())
                })
                .filter_map(|found| serde_json::from_value(found.clone()).ok())
                .collect();
            if manifests.is_empty() && from_config.is_empty() {
                println!("no extensions in {}", folder.display());
            }
            for manifest in manifests.iter().chain(&from_config) {
                print_extension(manifest, running.as_ref());
            }
            for error in errors {
                imux_kernel::complain!("imux: {error}");
            }
            Ok(())
        }
        ExtAction::Enable { extension } | ExtAction::Disable { extension }
            if session_extension(running.as_ref(), &extension)
                .is_some_and(|found| found["line"] == true) =>
        {
            Err(format!(
                "{extension}: an exec-service line of the config, no manifest: switched in the config"
            ))
        }
        ExtAction::Enable { extension } if ext::own(&extension).is_some() => {
            switch_own(dir, &extension, "enable", Some(name))
        }
        ExtAction::Disable { extension } if ext::own(&extension).is_some() => {
            switch_own(dir, &extension, "disable", Some(name))
        }
        ExtAction::Enable { extension } => {
            switch_extension_here(&folder, (dir, &name), running.as_ref(), &extension, true)
        }
        ExtAction::Disable { extension } => {
            switch_extension_here(&folder, (dir, &name), running.as_ref(), &extension, false)
        }
        ExtAction::Logs { extension } => {
            // A manifest's or a config's exec-service line's: its log by
            // its name, never a path.
            if !paths::valid_name(&extension) {
                return Err(format!("no extension {extension}: not a name"));
            }
            let log = paths::extension_log(dir, &name, &extension);
            // The rotated one first, then the one written now: its bytes
            // as they are (an extension may write any), nothing read
            // into memory whole.
            let older = imux_kernel::supervisor::older_log(&log);
            let _ = print_file(&older);
            match print_file(&log) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let known = ext::manifest_of(&folder, &extension).is_ok()
                        || session_extension(running.as_ref(), &extension).is_some();
                    Err(if running.is_none() {
                        client::no_session(&name)
                    } else if !known {
                        format!("no extension {extension}")
                    } else {
                        format!(
                            "{extension} has written nothing in {name} ({}: {err})",
                            log.display()
                        )
                    })
                }
                Err(err) => Err(format!("{}: {err}", log.display())),
            }
        }
    }
}

/// The file at `path` copied to stdout as it is, a chunk at a time.
fn print_file(path: &Path) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::File::open(path)?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut wrote = Ok(());
    imux_kernel::read::each_chunk(&mut file, 64 * 1024, |chunk| {
        wrote = out.write_all(chunk);
        wrote.is_ok()
    })?;
    wrote?;
    out.flush()
}

/// Extension `found`'s state in a session (its `services` answer): a
/// word as `:services` chips it, and for one failing or waiting to
/// start again how many times it ended, when it starts next, how it
/// last ended.
fn extension_state(found: &serde_json::Value) -> String {
    use std::fmt::Write as _;
    let word = found["state"]
        .as_str()
        .unwrap_or(if found["running"] == true {
            "running"
        } else {
            "stopped"
        });
    let mut said = word.to_owned();
    if matches!(word, "failing" | "starting")
        && let Some(ends) = found["ends"].as_u64().filter(|ends| *ends > 0)
    {
        let _ = write!(said, ": ended {ends}× in a row");
        if let Some(ms) = found["next_start_ms"].as_u64() {
            let _ = write!(said, ", next start in {}s", ms.div_ceil(1000));
        }
        if let Some(last) = found["last_exit"].as_str() {
            let _ = write!(said, ", last {last}");
        }
    }
    said
}

/// The session `imux NAME start|stop|status|logs` acts in: the one
/// named, else the one this runs in, else the only one running (none
/// running: the default's name); several running and none named, which
/// they are, said, never one picked for the person.
fn own_target(dir: &Path, name: Option<String>) -> Result<String, String> {
    if name.is_some() || std::env::var_os("IMUX_SESSION").is_some() {
        return target(name);
    }
    let live: Vec<String> = paths::sessions(dir)
        .into_iter()
        .filter(|session| running(&paths::socket(dir, session)))
        .collect();
    match live.as_slice() {
        [one] => Ok(one.clone()),
        [] => target(None),
        many => Err(format!(
            "sessions {} are running: name one with -t SESSION",
            many.join(", ")
        )),
    }
}

/// `manifest` as `imux ext list` lists it, its state as session answer
/// `services` has it.
fn print_extension(manifest: &ext::Manifest, services: Option<&serde_json::Value>) {
    let state = session_extension(services, &manifest.name)
        .map(|found| format!(" ({})", extension_state(found)));
    let description = match manifest.description.as_str() {
        "" => "-".to_owned(),
        said => printable(said),
    };
    let autostart = if manifest.autostart {
        ", autostart"
    } else {
        ""
    };
    println!(
        "{}: {description} [{}{autostart}]{}\n    {}",
        printable(&manifest.name),
        manifest.role.name(),
        state.as_deref().unwrap_or_default(),
        printable(&manifest.command.join(" "))
    );
}

/// The extensions session answer `services` says it has.
fn session_extensions(
    services: Option<&serde_json::Value>,
) -> impl Iterator<Item = &serde_json::Value> {
    services
        .and_then(|found| found["extensions"].as_array())
        .into_iter()
        .flatten()
}

/// Extension `name` as session answer `services` has it.
fn session_extension<'a>(
    services: Option<&'a serde_json::Value>,
    name: &str,
) -> Option<&'a serde_json::Value> {
    session_extensions(services).find(|found| found["name"] == name)
}

/// Switches extension `extension` on or off in its manifest, and in the
/// session at `socket` if it runs.
fn switch_extension(folder: &Path, socket: &Path, extension: &str, on: bool) -> Result<(), String> {
    let (_, text) = ext::manifest_of(folder, extension)?;
    let was = ext::Manifest::read(extension, &text)?.autostart;
    ext::set_autostart(folder, extension, on)?;
    // The session reads the manifest at its reload: one that fails puts
    // it back as it was, so what is written is what runs.
    let reload = || match client::control(socket, proto::Control::ReloadConfig) {
        // An older imux's, running yet: as it knows it, its scripts run again.
        Err(why) if why == client::NO_ANSWER => client::control(socket, proto::Control::Reload),
        answer => answer,
    };
    if running(socket)
        && let Err(err) = reload()
    {
        let _ = ext::set_autostart(folder, extension, was);
        return Err(format!(
            "{extension}: left as it was, the session's reload failed: {err}"
        ));
    }
    println!("{extension}: {}", if on { "enabled" } else { "disabled" });
    Ok(())
}

/// Prints a session's views.
fn list_views(dir: &Path, name: Option<String>) -> Result<(), String> {
    let socket = paths::socket(dir, &target(name)?);
    let views = client::control(&socket, proto::Control::Views)?;
    for view in views.as_array().into_iter().flatten() {
        let followed: Vec<&str> = view["followed_by"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .collect();
        println!(
            "{}: {} attached, panes {}{}",
            view["view"].as_str().unwrap_or_default(),
            view["clients"],
            view["panes"],
            if followed.is_empty() {
                String::new()
            } else {
                format!(", followed by {}", followed.join(", "))
            }
        );
    }
    Ok(())
}

/// Prints the session kernel's services.
fn list_services(dir: &Path, name: Option<String>) -> Result<(), String> {
    let socket = paths::socket(dir, &target(name)?);
    let found = client::control(&socket, proto::Control::Services)?;
    for service in found["services"].as_array().into_iter().flatten() {
        let list = |key: &str| {
            service[key]
                .as_array()
                .map(|words| {
                    words
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
        };
        println!(
            "{} {}{}: topics [{}] methods [{}]",
            service["id"],
            printable(service["name"].as_str().unwrap_or_default()),
            if service["remote"] == true {
                " (process)"
            } else {
                ""
            },
            printable(&list("topics")),
            printable(&list("methods")),
        );
    }
    for built_in in found["built_ins"].as_array().into_iter().flatten() {
        println!(
            "built-in {}: {}",
            built_in["name"].as_str().unwrap_or_default(),
            if built_in["on"] == true { "on" } else { "off" }
        );
    }
    Ok(())
}

/// `imux stream`: stdin and stdout connected to a pane's stream.
fn one_stream(dir: &Path, command: Command) -> Result<(), String> {
    let Command::Stream {
        at,
        send,
        say_open,
        session_id,
        stream,
    } = command
    else {
        return Ok(());
    };
    let (socket, pane) = at.found(dir)?;
    let id = session_id.as_deref();
    client::stream(&socket, id, pane, &stream, send, say_open)
}

/// Prints a pane's streams.
fn list_streams(dir: &Path, at: At) -> Result<(), String> {
    let (socket, pane) = at.found(dir)?;
    let found = client::control(&socket, proto::Control::Streams { pane })?;
    println!(
        "pane {} (terminal {}): output, input, events always",
        found["pane"], found["terminal"]
    );
    for open in found["open"].as_array().into_iter().flatten() {
        println!(
            "{}: {} reading",
            printable(open["stream"].as_str().unwrap_or_default()),
            open["readers"]
        );
    }
    Ok(())
}

/// Drives a running session from outside: the commands a script uses.
/// `imux publish` and `imux subscribe`: messages under topics, through
/// the session's kernel.
fn messages(dir: &Path, command: Command) -> Result<(), String> {
    match command {
        Command::Publish {
            name,
            json,
            topic,
            message,
        } => {
            client::not_the_sessions(&topic)?;
            let socket = paths::socket(dir, &target(name)?);
            let read = |text: String| -> Result<serde_json::Value, String> {
                if json {
                    serde_json::from_str(&text).map_err(|err| format!("the message: {err}"))
                } else {
                    Ok(serde_json::Value::String(text))
                }
            };
            if !message.is_empty() {
                return client::publish(&socket, &topic, std::iter::once(read(message.join(" "))));
            }
            // Each line of stdin as it comes, bytes that are not UTF-8
            // read as U+FFFD rather than ending it.
            let mut input = std::io::BufReader::new(std::io::stdin().lock());
            let mut skipping = false;
            let lines = std::iter::from_fn(move || {
                let mut line = Vec::new();
                match imux_kernel::read::line(&mut input, &mut line, imux_kernel::read::MOST_LINE) {
                    Ok(None) | Err(_) => None,
                    // Cut: none of its parts a message, said the once.
                    Ok(Some(ended)) if skipping || !ended => {
                        let first = !std::mem::replace(&mut skipping, !ended);
                        Some(first.then(|| Err(client::TOO_LONG.to_owned())))
                    }
                    Ok(Some(_)) => {
                        while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                            line.pop();
                        }
                        Some(Some(Ok(String::from_utf8_lossy(&line).into_owned())))
                    }
                }
            });
            let lines = lines.flatten().map(|line| line.and_then(read));
            client::publish(&socket, &topic, lines)
        }
        Command::Subscribe {
            name,
            json,
            topic,
            count,
            ready,
            topics,
        } => {
            let socket = paths::socket(dir, &target(name)?);
            let how = if json {
                client::Printed::Json
            } else if topic {
                client::Printed::Topic
            } else {
                client::Printed::Data
            };
            client::subscribe(&socket, &topics, how, count, ready)
        }
        _ => Ok(()),
    }
}

/// `imux history`: the input history searched, the oldest of those found
/// first so the newest is nearest the prompt, as a shell's `history`.
fn history(dir: &Path, command: Command) -> Result<(), String> {
    let Command::History {
        name,
        kind,
        limit,
        json,
        words,
    } = command
    else {
        return Ok(());
    };
    let socket = paths::socket(dir, &target(name)?);
    let answer = client::control(
        &socket,
        proto::Control::History {
            text: words.join(" "),
            kind,
            limit,
        },
    )?;
    let entries = answer["entries"].as_array().cloned().unwrap_or_default();
    for entry in entries.iter().rev() {
        if json {
            println!("{entry}");
            continue;
        }
        println!("{}", history_entry(entry));
    }
    Ok(())
}

/// An input history entry as `imux history` prints it: its number, its
/// text (each line's controls escaped, so typing kept is never run by
/// the terminal it is printed in), a failed command's exit.
fn history_entry(entry: &serde_json::Value) -> String {
    let text = entry["text"].as_str().unwrap_or_default();
    let mark = match entry["status"].as_u64() {
        Some(0) | None => String::new(),
        Some(code) => format!("  # exit {code}"),
    };
    let lines: Vec<String> = text.split('\n').map(printable).collect();
    format!(
        "{:>6}  {}{mark}",
        entry["id"].as_u64().unwrap_or_default(),
        lines.join("\n        ")
    )
}

/// `imux progress`'s escape, OSC 9;4 as Windows Terminal and `ConEmu`
/// read it: `42` going at 42%, `busy`, `error [N]`, `paused [N]`, `done`.
fn progress_escape(state: &str, percent: Option<u8>) -> Result<String, String> {
    if let Some(at) = percent.filter(|at| *at > 100) {
        return Err(format!("a percent is 0 to 100, not {at}"));
    }
    let (code, at) = match state {
        "done" | "clear" => (0, 0),
        "busy" => (3, 0),
        "error" => (2, percent.unwrap_or(0)),
        "paused" => (4, percent.unwrap_or(0)),
        number => match number.trim_end_matches('%').parse::<u8>() {
            Ok(at) if at <= 100 => (1, at),
            _ => {
                return Err(format!(
                    "progress is a percent (0 to 100), busy, error, paused or done, not {number}"
                ));
            }
        },
    };
    Ok(format!("\x1b]9;4;{code};{at}\x07"))
}

/// Writes `text` to the terminal this runs in (its controlling one, so
/// a script's piped output is left alone), else to standard output.
fn write_to_terminal(text: &str) -> Result<(), String> {
    use std::io::Write as _;
    #[allow(
        clippy::disallowed_methods,
        reason = "the terminal, opened to write to it, never a file made"
    )]
    let written = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .and_then(|mut tty| tty.write_all(text.as_bytes()));
    if written.is_ok() {
        return Ok(());
    }
    let mut out = std::io::stdout();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|err| format!("progress not written: {err}"))
}

/// `imux notify`: a notice posted to the session, about the pane named,
/// else the one this runs in.
fn notify(dir: &Path, command: Command) -> Result<(), String> {
    let Command::Notify {
        name,
        pane,
        level,
        title,
        text,
    } = command
    else {
        return Ok(());
    };
    // From inside a pane of that session, and none named: about that
    // pane (a terminal's number is its session's own).
    let here = here_name();
    let ours = name.is_none() || name == here;
    let socket = paths::socket(dir, &target(name)?);
    let terminal = (pane.is_none() && ours)
        .then(|| std::env::var("IMUX_TERMINAL").ok()?.parse().ok())
        .flatten();
    client::control(
        &socket,
        proto::Control::Notify {
            level,
            title,
            text: text.join(" "),
            pane,
            terminal,
        },
    )
    .map(drop)
}

/// `imux rename`: session `name` named `to`. A saved layout's name is
/// refused here too: an older imux's session sees none kept in the
/// database, and would take it.
fn rename(dir: &Path, name: &str, to: String) -> Result<(), String> {
    if to != name
        && paths::valid_name(&to)
        // One running too: the session says so itself.
        && !running(&paths::socket(dir, &to))
        && let Ok(state) = paths::state_dir()
        && layouts::exists(&paths::saved(&state, &to))
    {
        return Err(format!(
            "there is a saved session {to} (imux new --session={to} restores it)"
        ));
    }
    told(&paths::socket(dir, name), proto::Control::Rename(to))
}

fn remote(dir: &Path, command: Command) -> Result<(), String> {
    match command {
        Command::SendKeys { at, literal, keys } => {
            let (socket, pane) = at.found(dir)?;
            send_keys(&socket, pane, &keys, literal)
        }
        Command::Capture { at, scrollback } => {
            let (socket, pane) = at.found(dir)?;
            let read = client::control(&socket, proto::Control::Read { pane, scrollback })?;
            // Read no further (`| head`): done, not an error.
            let text = read["text"].as_str().unwrap_or_default();
            match std::io::Write::write_all(&mut std::io::stdout().lock(), text.as_bytes()) {
                Err(err) if err.kind() != std::io::ErrorKind::BrokenPipe => Err(err.to_string()),
                _ => Ok(()),
            }
        }
        Command::Run { name, line } => {
            let socket = paths::socket(dir, &target(name)?);
            told(&socket, proto::Control::Command(line.join(" ")))
        }
        command @ Command::Trigger { .. } => trigger(dir, command),
        Command::Panes { name, json } => list_panes(dir, name, json),
        Command::Open {
            name,
            cwd,
            hold,
            command,
        } => open(dir, name, cwd, hold, command),
        Command::Popup { name, cwd, command } => {
            let socket = paths::socket(dir, &target(name)?);
            let cwd = callers_folder(cwd);
            let opened = client::control(&socket, proto::Control::Popup { command, cwd })?;
            println!("{}", opened["pane"]);
            Ok(())
        }
        command @ Command::Stream { .. } => one_stream(dir, command),
        Command::Streams { at } => list_streams(dir, at),
        Command::Services { name } => list_services(dir, name),
        Command::Views { name } => list_views(dir, name),
        Command::Call {
            name,
            list,
            method,
            params,
        } => {
            let Some(method) = method.filter(|_| !list) else {
                print!("{}", api::text());
                return Ok(());
            };
            let socket = paths::socket(dir, &target(name)?);
            let params = if params == "-" {
                let mut read = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut read)
                    .map_err(|err| format!("the parameters on stdin: {err}"))?;
                read
            } else {
                params
            };
            let params: serde_json::Value =
                serde_json::from_str(&params).map_err(|err| format!("the parameters: {err}"))?;
            let answer = client::control(&socket, proto::Control::Call { method, params })?;
            println!("{answer}");
            Ok(())
        }
        command @ (Command::Publish { .. } | Command::Subscribe { .. }) => messages(dir, command),
        Command::Channel { name, topics } => {
            let socket = paths::socket(dir, &target(name)?);
            client::channel(&socket, &topics)
        }
        Command::Service { name, service } => {
            let socket = paths::socket(dir, &target(name)?);
            client::service(&socket, &service)
        }
        Command::Pane { at, line } => {
            let (socket, pane) = at.found(dir)?;
            told(
                &socket,
                proto::Control::Pane {
                    pane,
                    line: line.join(" "),
                },
            )
        }
        Command::Rename { name, to } => rename(dir, &target(name)?, to),
        Command::Reload { name } => {
            let socket = paths::socket(dir, &target(name)?);
            told(&socket, proto::Control::Reload)
        }
        command @ Command::Notify { .. } => notify(dir, command),
        Command::Fdc3 { name, pane, action } => fdc3_cli::command(dir, name, pane, action),
        command @ Command::History { .. } => history(dir, command),
        _ => Ok(()),
    }
}

/// Asks the session at `socket` for `control`, printing what its answer
/// says: every command that acts says it one way.
/// The command line `trigger ACTION key=value …` for `imux trigger`'s
/// words: a value with spaces quoted, as the command line reads it; one
/// that would end the line or its word (a quote, `;`, a line end) refused.
fn trigger_line(action: &str, params: &[String]) -> Result<String, String> {
    use std::fmt::Write as _;
    // The name goes into the line as it is: one no action may have
    // (`none; open`) would be read as more than a name.
    if let Some(why) = script::action_name_refused(action) {
        return Err(why);
    }
    let mut line = format!("trigger {action}");
    for param in params {
        if param.contains(['"', ';', '\n', '\r']) {
            return Err(format!(
                "{param:?}: a value holding a quote, ; or a line end: give it with imux call action.trigger"
            ));
        }
        let (key, value) = param
            .split_once('=')
            .ok_or_else(|| format!("{param:?}: a parameter is key=value"))?;
        if key.contains(',') || key.contains(char::is_whitespace) {
            return Err(format!("{param:?}: a parameter's name is one word"));
        }
        // A comma bare would end the command: what follows it is another.
        let quoted = value.contains(',') || value.contains(char::is_whitespace);
        // One at its end would keep the closing quote from closing.
        if quoted && value.ends_with('\\') {
            return Err(format!(
                "{param:?}: a value ending in \\: give it with imux call action.trigger"
            ));
        }
        if quoted {
            let _ = write!(line, " {key}=\"{value}\"");
        } else {
            let _ = write!(line, " {key}={value}");
        }
    }
    Ok(line)
}

/// `imux trigger ACTION key=value …`.
fn trigger(dir: &Path, command: Command) -> Result<(), String> {
    let Command::Trigger {
        name,
        action,
        params,
    } = command
    else {
        return Err("not imux trigger".to_owned());
    };
    let socket = paths::socket(dir, &target(name)?);
    told(
        &socket,
        proto::Control::Command(trigger_line(&action, &params)?),
    )
}

fn told(socket: &Path, control: proto::Control) -> Result<(), String> {
    let done = client::control(socket, control)?;
    if let Some(said) = done["said"].as_str().filter(|said| !said.is_empty()) {
        // An extension's words, perhaps a peer's or a file's in them.
        println!("{}", imux_kernel::plain::printable(said));
    }
    Ok(())
}

/// `--config` is read only where a session starts: given elsewhere, it
/// would be ignored, so it is refused.
fn config_read_here(cli: &Cli) -> Result<(), String> {
    let starts = matches!(
        cli.command,
        None | Some(
            Command::New { .. }
                | Command::Tutor
                | Command::Mcp
                | Command::Server { .. }
                | Command::Keys { .. }
        )
    );
    if cli.config.is_some() && !starts {
        return Err(
            "--config is read where a session starts (imux, new, tutor, mcp, server) and by keys; a reload reads the file the session started with"
                .to_owned(),
        );
    }
    Ok(())
}

/// A session started by `start` under `name`, or with none under the
/// first number free: the next one when another start took it meanwhile.
fn started<T>(
    dir: &Path,
    name: Option<String>,
    mut start: impl FnMut(&str) -> Result<T, String>,
) -> Result<(String, T), String> {
    if let Some(name) = name {
        return start(&name).map(|done| (name, done));
    }
    let mut tries = 0;
    loop {
        let name = paths::free_name(dir);
        match start(&name) {
            Ok(done) => return Ok((name, done)),
            Err(_) if tries < 50 && running(&paths::socket(dir, &name)) => tries += 1,
            Err(why) => return Err(why),
        }
    }
}

/// `imux new`: the session started, and attached to unless detached.
fn new_session(dir: &Path, config: Option<&PathBuf>, new: Command) -> Result<(), String> {
    let Command::New {
        name,
        detached,
        fresh,
        die_with,
        command,
    } = new
    else {
        unreachable!("only imux new comes here");
    };
    let name = name
        .map(|name| session_name(&name).map(str::to_owned))
        .transpose()?;
    if !detached {
        not_nested()?;
        client::on_a_terminal()?;
    }
    let (name, note) = started(dir, name, |name| {
        start(dir, name, &command, config, fresh, None, die_with)
    })?;
    if let Some(note) = note {
        imux_kernel::complain!("imux: {note}");
    }
    if detached {
        return Ok(());
    }
    attach(&paths::socket(dir, &name), &name, false, None)
}

/// `imux tutor`: the lessons, in the session this runs in, else in one
/// named for them, started or gone back to.
fn tutor(dir: &Path, config: Option<&PathBuf>) -> Result<(), String> {
    let open = || proto::Control::Command(tutor::NAME.to_owned());
    if let Some((socket, _)) = client::here() {
        return told(&socket, open());
    }
    let socket = paths::socket(dir, tutor::NAME);
    client::on_a_terminal()?;
    if !running(&socket)
        && let Some(note) = start(dir, tutor::NAME, &[], config, false, None, die_with_env())?
    {
        imux_kernel::complain!("imux: {note}");
    }
    told(&socket, open())?;
    attach(&socket, tutor::NAME, false, None)
}

fn run(cli: Cli) -> Result<(), String> {
    config_read_here(&cli)?;
    let dir = paths::socket_dir().map_err(|err| format!("the sockets' folder: {err}"))?;
    match cli.command {
        None => attach_first(&dir, cli.config.as_ref()),
        Some(Command::Tutor) => tutor(&dir, cli.config.as_ref()),
        Some(new @ Command::New { .. }) => new_session(&dir, cli.config.as_ref(), new),
        Some(Command::Attach {
            name,
            read_only,
            view,
        }) => {
            let name = session_name(&name)?;
            let socket = live(&dir, name)?;
            attach(&socket, name, read_only, view.as_deref())
        }
        Some(
            command @ (Command::SendKeys { .. }
            | Command::Capture { .. }
            | Command::Run { .. }
            | Command::Trigger { .. }
            | Command::Panes { .. }
            | Command::Open { .. }
            | Command::Rename { .. }
            | Command::Popup { .. }
            | Command::Stream { .. }
            | Command::Services { .. }
            | Command::Views { .. }
            | Command::Call { .. }
            | Command::Service { .. }
            | Command::Publish { .. }
            | Command::Subscribe { .. }
            | Command::Channel { .. }
            | Command::Streams { .. }
            | Command::Pane { .. }
            | Command::Reload { .. }
            | Command::Notify { .. }
            | Command::Fdc3 { .. }
            | Command::History { .. }),
        ) => remote(&dir, command),
        // Each taken in `main`, before this.
        Some(
            Command::TaskWrap { .. }
            | Command::Own(_)
            | Command::Cp { .. }
            | Command::Cloud { .. }
            | Command::Forward { .. },
        ) => Ok(()),
        Some(Command::Progress { state, percent }) => {
            let escape = progress_escape(&state, percent)?;
            write_to_terminal(&escape)
        }
        Some(Command::Keys { conflicts }) => keys(cli.config.as_ref(), conflicts),
        Some(Command::Ext { name, action }) => ext_command(&dir, name, action),
        Some(Command::Api { markdown }) => {
            print!("{}", api_tables(markdown));
            Ok(())
        }
        Some(Command::Mcp) => {
            let config = cli.config.clone();
            let starter = |name: &str, command: &[String], cwd: Option<&Path>, fresh: bool| {
                start(
                    &dir,
                    name,
                    command,
                    config.as_ref(),
                    fresh,
                    cwd,
                    die_with_env(),
                )
            };
            mcp::serve(&dir, &starter).map_err(|err| err.to_string())
        }
        Some(Command::List { json }) => {
            chat::move_kept();
            list(&dir, json);
            Ok(())
        }
        Some(Command::Kill { name, keep }) => {
            kill(&dir, &target(name)?, server::KillLayout::kept(keep))
        }
        Some(Command::Forget { names }) => forget_saved(&dir, &names),
        Some(Command::State {
            command: StateCommand::Clean { yes },
        }) => clean::run(yes),
        Some(Command::NotesExport { folder }) => export_notes(&folder),
        Some(command @ (Command::Backup { .. } | Command::Restore { .. })) => {
            back_up_or_restore(&dir, command)
        }
        Some(Command::Server {
            name,
            fresh,
            die_with,
            command,
        }) => serve(&dir, cli.config.as_ref(), &name, fresh, die_with, command),
    }
}

/// `imux notes-export`.
fn export_notes(folder: &Path) -> Result<(), String> {
    let count = notes::Notes::default().export(folder)?;
    let notes = if count == 1 { "note" } else { "notes" };
    println!("{count} {notes} in {}", folder.display());
    Ok(())
}

/// `imux state`'s.
#[derive(Debug, Subcommand)]
enum StateCommand {
    /// Lists the files an older imux kept things in, moved since into the
    /// database or the keychain (`NAME.moved`), and deletes them once you
    /// say so. A key the keychain does not have stays
    Clean {
        /// Delete them without asking
        #[arg(long)]
        yes: bool,
    },
}

/// `imux backup` and `imux restore`.
fn back_up_or_restore(dir: &Path, command: Command) -> Result<(), String> {
    match command {
        Command::Backup {
            file,
            passphrase_stdin,
        } => backup::write(&file, passphrase_stdin),
        Command::Restore {
            file,
            list,
            replace,
            keep_config,
            passphrase_stdin,
        } => {
            let how = backup::Restore {
                list,
                replace,
                keep_config,
            };
            backup::restore(dir, &file, &how, passphrase_stdin)
        }
        _ => unreachable!("only the two come here"),
    }
}

/// The host's API tables (`imux api`): as Markdown, or as text.
fn api_tables(markdown: bool) -> String {
    if markdown {
        api::markdown()
    } else {
        api::text()
    }
}

/// Bare `imux`: attached to session 0, started first when it is not
/// running (`--config` read only then).
fn attach_first(dir: &Path, config: Option<&PathBuf>) -> Result<(), String> {
    let name = paths::DEFAULT_SESSION;
    let socket = paths::socket(dir, name);
    if running(&socket) {
        if config.is_some() {
            return Err(format!(
                "--config is read where a session starts: session {name} runs already"
            ));
        }
    } else {
        not_nested()?;
        client::on_a_terminal()?;
        match start(dir, name, &[], config, false, None, die_with_env()) {
            Ok(note) => {
                if let Some(note) = note {
                    imux_kernel::complain!("imux: {note}");
                }
            }
            // Another `imux` started it a moment before.
            Err(_) if config.is_none() && running(&socket) => {}
            Err(why) => return Err(why),
        }
    }
    attach(&socket, name, false, None)
}

/// Runs session `name`'s server here, until the session ends.
fn serve(
    dir: &Path,
    named: Option<&PathBuf>,
    name: &str,
    fresh: bool,
    die_with: Option<u32>,
    command: Vec<String>,
) -> Result<(), String> {
    let name = session_name(name)?.to_owned();
    // Written as a session starts, never as the config is read again: one
    // taken away meanwhile (to be a link, say) is not put back.
    let unwritten = if named.is_none() {
        first_files()
    } else {
        Vec::new()
    };
    let mut settings = config(named, BadLines::Skip)?;
    settings.warnings.splice(0..0, unwritten);
    let socket = paths::socket(dir, &name);
    let saved = paths::state_dir()
        .map_err(|err| imux_kernel::complain!("imux: the saved layouts' folder: {err}"))
        .ok()
        .map(|state| paths::saved(&state, &name))
        // Started with a command over a saved layout: that layout is left
        // as it is, for `imux new -s NAME` to bring back later, this
        // session neither saving over it nor forgetting it when it ends.
        .filter(|path| fresh || command.is_empty() || !layouts::exists(path));
    let listener = server::bind(&socket).map_err(|err| format!("{}: {err}", socket.display()))?;
    let options = server::Options {
        die_with,
        name,
        socket,
        first: Spawn {
            command,
            ..Spawn::default()
        },
        config: settings.config,
        scrollback: settings.scrollback,
        scripts: config_dir()
            .map(|dir| script::scripts(&dir))
            .unwrap_or_default(),
        saved,
        fresh,
        reload: {
            let named = named.cloned();
            Box::new(move |bad| {
                config(named.as_ref(), bad).map(|settings| server::Reloaded {
                    config: settings.config,
                    extensions: settings.extensions,
                    off: settings.off,
                    scrollback: settings.scrollback,
                    unshown_ttl: settings.unshown_ttl,
                    mesh_proxy: settings.mesh_proxy,
                    warnings: settings.warnings,
                    skipped: settings.skipped,
                })
            })
        },
        extensions: settings.extensions,
        off: settings.off,
        unshown_ttl: settings.unshown_ttl,
        mesh_proxy: settings.mesh_proxy,
        warnings: settings.warnings,
        skipped: settings.skipped,
        // A view's name as attach --view takes one: else main.
        view: std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .ok()
            .filter(|user| paths::valid_name(user))
            .unwrap_or_else(|| "main".to_owned()),
        watch: named
            .cloned()
            .or_else(|| config_dir().map(|dir| dir.join("config"))),
    };
    // On a thread with a stack of its own, deep: a script's value is
    // dropped, and its file compiled, by recursion as deep as it nests
    // (within its budget, a list a million deep), and a stack gone takes
    // the whole session with it. Only what is used is ever touched.
    std::thread::Builder::new()
        .name("imux-session".to_owned())
        .stack_size(SESSION_STACK)
        .spawn(move || server::run(options, listener))
        .map_err(|err| format!("the session's thread: {err}"))?
        .join()
        .map_err(|_| "the session's thread panicked".to_owned())?
        .map_err(|err| err.to_string())
}

/// The environment variable `imux new --die-with` is read from, and
/// whatever else starts a session (`imux mcp`, bare `imux`): a test sets
/// it once, every session it starts ending with it.
pub(crate) const DIE_WITH_ENV: &str = "IMUX_DIE_WITH";

/// The process `IMUX_DIE_WITH` names, for a session started other than
/// by `imux new`: one not a number is not a process, and ignored.
fn die_with_env() -> Option<u32> {
    std::env::var(DIE_WITH_ENV).ok()?.trim().parse().ok()
}

/// How often a session started `--die-with` looks for its process.
const DIE_WITH_EVERY: Duration = Duration::from_millis(250);

/// Watches process `pid` on a thread of its own: once it has ended, the
/// session is ended as `imux kill` ends one, its layout forgotten (a
/// test's sessions leave nothing behind). Asked again while it runs on (a
/// session busy, or not yet answering), at the `socket` it has then: one
/// renamed has another, and its old one may be another session's.
fn die_with_process(
    pid: u32,
    socket: impl Fn() -> Option<PathBuf> + Send + 'static,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("imux-die-with".to_owned())
        .spawn(move || {
            while imux_kernel::process::runs(pid) != Some(false) {
                std::thread::sleep(DIE_WITH_EVERY);
            }
            imux_kernel::complain!("imux: process {pid} ended: the session ends with it");
            loop {
                if let Some(socket) = socket() {
                    let _ = client::kill(&socket, server::KillLayout::Forget);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        })
        .map(drop)
}

/// The session's thread's stack (1 GiB of address space; only what a
/// recursion as deep as a script nests touches is ever used).
const SESSION_STACK: usize = 1 << 30;

/// `imux ls | head`: every command prints by `println!`, which panics
/// when the reader has gone; a command whose output no one reads ends
/// quietly, as a shell's tools do, any other panic told as ever (one a
/// drawing repeats, once: [`guarded`]).
fn quiet_on_a_closed_pipe() {
    let told = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or("");
        if said.starts_with("failed printing to stdout") && said.contains("Broken pipe") {
            std::process::exit(141);
        }
        // A full disk, say: an error of the command's, no fault of its own.
        if said.starts_with("failed printing to stdout") {
            // Nowhere to say it either, perhaps: a panic here would abort.
            let said = format!("imux: {said}\n");
            let _ = std::io::Write::write_all(&mut std::io::stderr(), said.as_bytes());
            std::process::exit(1);
        }
        if !guarded::told_already(info) {
            told(info);
        }
    }));
}

/// `imux NAME VERB`: imux's own extension `NAME` switched, said, or its
/// output read.
#[derive(Debug, Parser)]
struct Switch {
    /// The session [default: this one, else 0]
    #[arg(short = 't', long = "target")]
    name: Option<String>,
}

/// What `imux NAME VERB` does to imux's own extension `NAME`.
const VERBS: [&str; 6] = ["enable", "disable", "start", "stop", "status", "logs"];

/// `imux NAME ARGS…` for imux's own extension `NAME`: a verb of [`VERBS`]
/// (switched, said), else its own program's (its commands, or with none
/// what a session runs).
fn own_extension(name: &'static str, args: Vec<std::ffi::OsString>) -> ExitCode {
    // The verb first, or after the session named (`-t S status`).
    let at = match args.first().and_then(|arg| arg.to_str()) {
        Some("-t" | "--target") => 2,
        Some(arg) if arg.starts_with("--target=") || (arg.starts_with("-t") && arg.len() > 2) => 1,
        _ => 0,
    };
    let verb = args
        .get(at)
        .and_then(|arg| arg.to_str())
        .and_then(|arg| VERBS.into_iter().find(|verb| *verb == arg));
    if let Some(verb) = verb {
        let rest = args
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != at)
            .map(|(_, arg)| arg.clone());
        let switch =
            Switch::parse_from(std::iter::once(format!("imux {name} {verb}").into()).chain(rest));
        let done = paths::socket_dir()
            .map_err(|err| format!("the sockets' folder: {err}"))
            .and_then(|dir| switch_own(&dir, name, verb, switch.name));
        return match done {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                imux_kernel::complain!("imux {name}: {why}");
                ExitCode::FAILURE
            }
        };
    }
    let args = std::iter::once(format!("imux {name}").into()).chain(args);
    match name {
        #[cfg(feature = "mesh")]
        "mesh" => imux_mesh::cli::main(args),
        #[cfg(feature = "store")]
        "store" => imux_store::cli::main(args),
        #[cfg(not(feature = "mesh"))]
        "mesh" => not_built(name),
        #[cfg(not(feature = "store"))]
        "store" => not_built(name),
        "fleet" => imux_fleet::cli::main(args),
        "dag" => imux_dag::cli::main(args),
        "agents" => imux_agents::cli::main(args),
        _ => imux_search::cli::main(args),
    }
}

/// `imux NAME` for an extension this imux was built without.
#[cfg(any(not(feature = "mesh"), not(feature = "store"), not(feature = "cloud")))]
fn not_built(name: &str) -> ExitCode {
    imux_kernel::complain!("imux {name}: this imux was built without it (the `{name}` feature)");
    ExitCode::FAILURE
}

/// `imux NAME enable|disable|start|stop|status|logs` for imux's own
/// extension `name`, in session `session`.
/// `imux ext enable|disable NAME`: its manifest's autostart set, and in
/// the session running, as its manifest says from now, whatever was
/// started or stopped there before (as `imux NAME enable` does).
fn switch_extension_here(
    folder: &Path,
    (dir, session): (&Path, &str),
    running: Option<&serde_json::Value>,
    extension: &str,
    on: bool,
) -> Result<(), String> {
    let socket = &paths::socket(dir, session);
    switch_extension(folder, socket, extension, on)?;
    // The others first: they take it whether or not this one answers.
    switched_elsewhere(dir, session, extension);
    if running.is_some() {
        client::control(
            socket,
            proto::Control::Run {
                name: extension.to_owned(),
                on: None,
            },
        )?;
    }
    Ok(())
}

/// Extension `name` as its manifest says now in every session running but
/// `here`, which took it: one that could not is named.
fn switched_elsewhere(dir: &Path, here: &str, name: &str) {
    for session in paths::sessions(dir) {
        let socket = paths::socket(dir, &session);
        if session == here || !running(&socket) {
            continue;
        }
        // Its scripts are not run again: what they started goes on.
        let taken = client::control(&socket, proto::Control::ReloadConfig).and_then(|_| {
            client::control(
                &socket,
                proto::Control::Run {
                    name: name.to_owned(),
                    on: None,
                },
            )
        });
        if let Err(why) = taken {
            let hint = if why == client::NO_ANSWER {
                format!(
                    " (an older imux's? imux reload -t {session} takes it, and runs its scripts again)"
                )
            } else {
                String::new()
            };
            imux_kernel::complain!("imux {name}: session {session} goes on as it was: {why}{hint}");
        }
    }
}

fn switch_own(dir: &Path, name: &str, verb: &str, session: Option<String>) -> Result<(), String> {
    if ext::own(name).is_some_and(|own| !own.built) && verb != "status" && verb != "logs" {
        return Err(format!(
            "{name} is not built into this imux (built without its feature)"
        ));
    }
    let folder = config_dir()
        .map(|config| ext::folder(&config))
        .ok_or("no config folder (neither XDG_CONFIG_HOME nor HOME is set)")?;
    // Picked as every `imux NAME` verb picks it: switched on here starts
    // it in the session one is in, else the only one running.
    let session = own_target(dir, session)?;
    let socket = paths::socket(dir, &session);
    let run = |on: Option<bool>| {
        client::control(
            &socket,
            proto::Control::Run {
                name: name.to_owned(),
                on,
            },
        )
    };
    match verb {
        "enable" | "disable"
            if session_extension(
                client::control(&socket, proto::Control::Services)
                    .ok()
                    .as_ref(),
                name,
            )
            .is_some_and(|found| found["line"] == true) =>
        {
            Err(format!(
                "{name}: an exec-service line of the config runs it: switched in the config"
            ))
        }
        "enable" | "disable" => {
            let on = verb == "enable";
            ext::write_own(&folder, name)?;
            switch_extension(&folder, &socket, name, on)?;
            // The others first: they take it whether or not this one answers.
            switched_elsewhere(dir, &session, name);
            // As its manifest says from now, whatever was started or
            // stopped here before.
            if running(&socket) {
                let answer = run(None)?;
                // Enabled, yet the config switches it off: said, not hidden.
                if let Some(why) = answer["off"].as_str().filter(|_| on) {
                    imux_kernel::complain!("imux {name}: but {why}");
                }
            }
            Ok(())
        }
        "start" | "stop" => {
            let answer = run(Some(verb == "start"))?;
            println!(
                "{name}: {} in {session}",
                if answer["started"] == true {
                    "started"
                } else {
                    "stopped"
                }
            );
            Ok(())
        }
        "status" => {
            let (manifests, errors) = ext::load(&folder);
            // What keeps its manifest from being read, said.
            let file = format!("{name}.toml");
            for error in errors.iter().filter(|error| error.contains(&file)) {
                imux_kernel::complain!("imux {name}: {error}");
            }
            let enabled = ext::with_own(manifests)
                .into_iter()
                .find(|manifest| manifest.name == name)
                .is_some_and(|manifest| manifest.autostart);
            let services = client::control(&socket, proto::Control::Services).ok();
            let state = session_extension(services.as_ref(), name).map_or_else(
                || format!("no session {session}"),
                |found| format!("{} in {session}", extension_state(found)),
            );
            println!(
                "{name}: {}, {state}",
                if enabled {
                    "enabled (every session)"
                } else {
                    "disabled"
                }
            );
            Ok(())
        }
        _ => ext_command(
            dir,
            Some(session),
            ExtAction::Logs {
                extension: name.to_owned(),
            },
        ),
    }
}

/// `imux WORD ARGS…`: `imux mesh WORD ARGS…` (`cp`, `forward`).
fn mesh_command(word: &str, args: Vec<std::ffi::OsString>) -> ExitCode {
    #[cfg(feature = "mesh")]
    {
        let words = ["imux mesh", word].map(std::ffi::OsString::from);
        imux_mesh::cli::main(words.into_iter().chain(args))
    }
    #[cfg(not(feature = "mesh"))]
    {
        drop((word, args));
        not_built("mesh")
    }
}

/// The words after a command that hands them on, as they were typed: the
/// first `--` is taken away in reading them (`cp -- -odd-name bee:`).
fn as_typed(args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let typed: Vec<_> = std::env::args_os().collect();
    let taken = typed.len().checked_sub(args.len() + 1);
    if taken
        .and_then(|at| typed.get(at))
        .is_some_and(|word| word == "--")
    {
        std::iter::once("--".into()).chain(args).collect()
    } else {
        args
    }
}

/// `imux cloud ARGS…`.
fn cloud_command(args: Vec<std::ffi::OsString>) -> ExitCode {
    #[cfg(feature = "cloud")]
    {
        imux_cloud::cli::main(std::iter::once("imux cloud".into()).chain(args))
    }
    #[cfg(not(feature = "cloud"))]
    {
        drop(args);
        not_built("cloud")
    }
}

fn main() -> ExitCode {
    // Found now, before a rebuild can replace the binary under a server.
    let _ = imux_kernel::process::program_path();
    quiet_on_a_closed_pipe();
    if let Err(why) = backup::recover() {
        imux_kernel::complain!("imux: {why}");
        // Nothing that reads the folders runs over them half restored: what
        // reads none does, and what ends the session in the way.
        let harmless = ["kill", "ls", "help", "--help", "-h", "--version", "-V"];
        if !std::env::args()
            .nth(1)
            .is_some_and(|arg| harmless.contains(&&*arg))
        {
            return ExitCode::FAILURE;
        }
    }
    // imux's own extensions: their words are theirs (`imux mesh run …`).
    let mut args = std::env::args_os().skip(1);
    if let Some(own) = args
        .next()
        .and_then(|first| first.to_str().and_then(ext::own))
    {
        return own_extension(own.name, args.collect());
    }
    let cli = Cli::parse();
    if let Some(Command::Cp { args }) = cli.command {
        return mesh_command("cp", as_typed(args));
    }
    if let Some(Command::Cloud { args }) = cli.command {
        return cloud_command(as_typed(args));
    }
    if let Some(Command::Forward { args }) = cli.command {
        return mesh_command("forward", as_typed(args));
    }
    if let Some(Command::TaskWrap {
        split,
        gate,
        no_echo,
        ask,
        command,
    }) = &cli.command
    {
        if *ask {
            return wrap::ask(*split, *gate, *no_echo, command);
        }
        return wrap::run(*split, *gate, *no_echo, command);
    }
    let done = run(cli);
    kept::close();
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            imux_kernel::complain!("imux: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pane_s_line_is_printed_without_its_control_characters() {
        assert_eq!(
            imux_kernel::plain::printable("13: ok\u{1b}]52;c;x\u{7}\ttab é"),
            "13: ok\\u{1b}]52;c;x\\u{7}\ttab é"
        );
    }

    #[test]
    fn history_prints_typing_kept_without_its_control_characters() {
        let entry = serde_json::json!({
            "id": 7,
            "text": "echo \u{1b}]52;c;eA==\u{7}\nsecond\r",
            "status": 2,
        });
        assert_eq!(
            super::history_entry(&entry),
            "     7  echo \\u{1b}]52;c;eA==\\u{7}\n        second\\r  # exit 2"
        );
    }

    #[test]
    fn progress_is_written_as_osc_9_4() {
        let said = |state: &str, at| super::progress_escape(state, at);
        assert_eq!(said("42", None), Ok("\x1b]9;4;1;42\x07".to_owned()));
        assert_eq!(said("42%", None), Ok("\x1b]9;4;1;42\x07".to_owned()));
        assert_eq!(said("busy", None), Ok("\x1b]9;4;3;0\x07".to_owned()));
        assert_eq!(said("error", Some(80)), Ok("\x1b]9;4;2;80\x07".to_owned()));
        assert_eq!(said("paused", Some(5)), Ok("\x1b]9;4;4;5\x07".to_owned()));
        assert_eq!(said("done", None), Ok("\x1b]9;4;0;0\x07".to_owned()));
        assert!(said("101", None).is_err());
        assert!(said("error", Some(150)).is_err());
        assert!(said("soon", None).is_err());
    }

    use super::*;

    #[test]
    fn a_start_in_no_folder_says_so_and_leaves_no_log() {
        let dir = std::env::temp_dir().join(format!("imux-nofolder-{}", std::process::id()));
        assert!(std::fs::create_dir_all(&dir).is_ok());
        let said = start(&dir, "s", &[], None, true, Some(&dir.join("gone")), None);
        assert!(
            said.as_ref()
                .is_err_and(|why| why.contains("no such folder to start in")),
            "{said:?}"
        );
        let left: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .collect();
        assert_eq!(left.len(), 0, "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_deletes_saved_layouts_and_refuses_what_is_not_saved() {
        let root = std::env::temp_dir().join(format!("imux-forget-{}", std::process::id()));
        let (dir, state) = (root.join("run"), root.join("state"));
        for folder in [&dir, &state] {
            assert!(std::fs::create_dir_all(folder).is_ok());
        }
        for name in ["work", "play"] {
            assert!(std::fs::write(paths::saved(&state, name), "{}").is_ok());
        }
        let names = |names: &[&str]| {
            names
                .iter()
                .map(|&name| name.to_owned())
                .collect::<Vec<_>>()
        };
        // One name not saved: none is forgotten.
        assert_eq!(
            forget(&dir, &state, &names(&["work", "gone"])),
            Err("no saved session gone (imux ls lists them)".to_owned())
        );
        assert_eq!(paths::saved_sessions(&state), ["play", "work"]);
        assert!(forget(&dir, &state, &names(&["../play"])).is_err());
        // Said twice, forgotten once.
        assert_eq!(
            forget(&dir, &state, &names(&["work", "work"])),
            Ok(vec!["forgot work".to_owned()])
        );
        assert_eq!(paths::saved_sessions(&state), ["play"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn terminals_and_tables_are_given_40_cells_across_unless_the_config_says_another() {
        let mut config = i3tui_tiles::Config::default();
        assert_eq!(config.extend(DEFAULTS), Ok(()));
        assert_eq!(config.pane_min_size("terminal"), (40, 1));
        assert_eq!(config.pane_min_size("table"), (40, 1));
        assert_eq!(
            config.pane_min_size("chat"),
            (1, 1),
            "the others: the config's"
        );
        assert_eq!(
            config.extend("pane \"table\" {\n    min_width 20\n}\n"),
            Ok(())
        );
        assert_eq!(
            config.pane_min_size("table"),
            (20, 1),
            "a config's own block wins"
        );
    }

    #[test]
    fn keys_lists_the_modes_and_conflicts_what_may_get_in_the_way() {
        let mut config = i3tui_tiles::Config::default();
        assert_eq!(config.extend(DEFAULTS), Ok(()));
        assert!(config.doubled.is_empty(), "{:?}", config.doubled);
        // imux's own keys: i3's $mod+Shift+e detaches, the leader holds
        // the rest.
        let listed = keys_listed(&config, false);
        assert!(
            listed.contains("Alt+Shift+e            host detach"),
            "{listed}"
        );
        assert!(
            listed.contains("LEADER (Alt+Space, Space, Alt+o)\n"),
            "{listed}"
        );
        assert!(
            listed.contains("  Alt+Space f p          host find"),
            "{listed}"
        );
        assert!(
            listed.contains("  Alt+Space f a          host panes"),
            "{listed}"
        );
        assert_eq!(
            config.extend("bindsym $mod+t kill\nbindsym $mod+t open\n"),
            Ok(())
        );
        let conflicts = keys_listed(&config, true);
        assert!(
            conflicts.contains("bound twice: line 2: $mod+t in COMMAND, bound on line 1 too"),
            "{conflicts}"
        );
        // `keys simple`, the default, leaves the shell its word keys.
        for key in ["Alt+f", "Alt+b", "Alt+d", "Alt+u"] {
            assert!(!conflicts.contains(key), "{key} the program's: {conflicts}");
        }
        // With i3's keys too: a shell pane keeps readline's word keys
        // whatever the preset, so none is taken from it.
        assert_eq!(config.extend("keys i3"), Ok(()));
        let conflicts = keys_listed(&config, true);
        for key in ["Alt+f:", "Alt+b:"] {
            assert!(!conflicts.contains(key), "{key} the shell's: {conflicts}");
        }
        assert!(!conflicts.contains("Alt+u"), "the program's: {conflicts}");
    }

    #[test]
    fn imux_s_defaults_read_and_give_a_terminal_noh() {
        let mut config = i3tui_tiles::Config::default();
        assert!(config.extend(DEFAULTS).is_ok(), "the defaults read");
        let commands = config
            .pane_commands
            .get(term::NAME)
            .cloned()
            .unwrap_or_default();
        assert!(
            commands
                .iter()
                .any(|(name, command)| name == "noh" && command.to_string() == "pane nohl"),
            "{commands:?}"
        );
        // A terminal below or beside the focused pane, from INPUT too.
        for (keys, said) in [
            ("$mod+m", "split v; open terminal"),
            ("$mod+n", "split h; open terminal"),
        ] {
            let Ok(chord) = keys.parse::<i3tui_tiles::Chord>() else {
                panic!("{keys} reads");
            };
            assert_eq!(
                config
                    .mode_binding("input", &chord)
                    .map(ToString::to_string)
                    .as_deref(),
                Some(said),
                "{keys}"
            );
        }
    }

    #[test]
    fn the_defaults_read() {
        // An empty file: the defaults alone (no /dev/null on Windows).
        let empty = std::env::temp_dir().join(format!("imux-empty-{}", std::process::id()));
        assert!(std::fs::write(&empty, "").is_ok());
        let read = config(Some(&empty), BadLines::Refuse);
        let _ = std::fs::remove_file(&empty);
        let Ok(settings) = read else {
            panic!("the defaults read");
        };
        assert_eq!(settings.scrollback, term::SCROLLBACK);
    }

    #[test]
    fn a_config_reads_its_includes_and_an_error_names_the_included_file() {
        let dir = std::env::temp_dir().join(format!("imux-include-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(dir.join("parts")).is_ok());
        let main = dir.join("config");
        assert!(std::fs::write(&main, "set $lines 3000\ninclude parts/*\n").is_ok());
        // imux's own variable, set in the file that includes, known in it.
        assert!(std::fs::write(dir.join("parts/a"), "set $scrollback $lines\n").is_ok());
        let Ok(settings) = config(Some(&main), BadLines::Refuse) else {
            panic!("it reads");
        };
        assert_eq!(settings.scrollback, 3000);
        assert!(std::fs::write(dir.join("parts/b"), "\nnot a line\n").is_ok());
        let Err(said) = config(Some(&main), BadLines::Refuse) else {
            panic!("a line that does not read");
        };
        let named = Path::new("parts").join("b").display().to_string();
        assert!(said.contains(&format!("{named} line 2")), "{said}");
        // Skipped, it and imux's own line that does not read are said, by
        // the file each is in, and the lines after them read.
        let text =
            "set $scrollback many\ninclude parts/*\nservice no-such off\nset $unshown_ttl 5m\n";
        assert!(std::fs::write(&main, text).is_ok());
        assert!(std::fs::write(dir.join("parts/a"), "set $scrollback 3000\n").is_ok());
        let Ok(settings) = config(Some(&main), BadLines::Skip) else {
            panic!("it reads but for its bad lines");
        };
        assert_eq!(settings.scrollback, 3000);
        assert_eq!(settings.unshown_ttl, Some(Duration::from_mins(5)));
        let skipped = &settings.skipped;
        assert_eq!(skipped.len(), 3, "{skipped:?}");
        for said in [
            format!("{named} line 2: "),
            "config line 1: $scrollback is a number".to_owned(),
            "config line 3: service no-such".to_owned(),
        ] {
            assert!(
                skipped.iter().any(|line| line.contains(&said)),
                "{skipped:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_keys_reads_tmux_and_imux_key_names() {
        let key = |word: &str| key_name(word);
        assert_eq!(key("Enter").as_deref(), Some("Return"));
        assert_eq!(key("C-c").as_deref(), Some("Ctrl+c"));
        assert_eq!(key("M-x").as_deref(), Some("Alt+x"));
        assert_eq!(key("Ctrl+c").as_deref(), Some("Ctrl+c"));
        assert_eq!(key("Up").as_deref(), Some("Up"));
        assert_eq!(key("BSpace").as_deref(), Some("BackSpace"));
        assert_eq!(key("F5").as_deref(), Some("F5"));
        assert_eq!(key("ls"), None);
        assert_eq!(key("a"), None);
        assert_eq!(key("echo hi"), None);
    }

    #[test]
    fn imux_own_lines_are_read_as_every_line_is() {
        let own_of = |text: &str| {
            let mut config = Config {
                host_words: OWN_WORDS.map(str::to_owned).to_vec(),
                ..Config::default()
            };
            config.extend(text)?;
            own_lines(&config.host_lines)
        };
        let own = own_of(
            "set $mod Alt\nset $bin imux-metrics\nexec-service metrics $bin --fast\nexec-service sh sh -c \"a b\"\nservice finder off\nbindsym $mod+z kill\nservice panes off\nservice panes on\n",
        )
        .unwrap_or_default();
        assert_eq!(
            own.services,
            [
                (
                    "metrics".to_owned(),
                    vec!["imux-metrics".to_owned(), "--fast".to_owned()]
                ),
                (
                    "sh".to_owned(),
                    vec!["sh".to_owned(), "-c".to_owned(), "a b".to_owned()]
                )
            ],
            "variables put in, a quoted word one word"
        );
        assert_eq!(own.off, ["dag", "finder"], "dag off by default");
        // imux's own extensions switched as the built-ins are.
        let own = own_of("service dag on\nservice store off\n").unwrap_or_default();
        assert_eq!(own.off, ["store"]);
        let refused = |text: &str| own_of(text).err().map(|err| err.to_string());
        for (text, said) in [
            (
                "\nservice finder bogus\n",
                "config line 2: service finder on, or off",
            ),
            (
                "service nosuch off\n",
                "config line 1: service nosuch: the built-ins are finder, panes, sessions, shell-integration; imux's own extensions mesh, store, fleet, dag, agents, search",
            ),
            (
                "exec-service\n",
                "config line 1: exec-service NAME COMMAND…: a name and a command",
            ),
            (
                "$scrollback 50000\n",
                "config line 1: \"$scrollback 50000\" does not read here: set $scrollback VALUE",
            ),
            (
                "exec-service ../x run\n",
                "config line 1: exec-service ../x: a name is letters, digits, -, _ and .",
            ),
            (
                "exec-service x\n",
                "config line 1: exec-service x: which command?",
            ),
            (
                "mode \"x\" {\nexec-service x run\n}\n",
                "config line 2: exec-service is a line of its own, outside any block",
            ),
        ] {
            assert_eq!(refused(text).as_deref(), Some(said), "{text}");
        }
        assert!(own_of("service shell-integration off\n").is_ok());
    }

    #[test]
    fn one_extension_runs_a_name_the_first_given() {
        let made =
            |name: &str, command: &str| ext::Manifest::from_line(name, vec![command.to_owned()]);
        let mut warnings = Vec::new();
        let kept = one_a_name(
            vec![made("foo", "a"), made("bar", "c"), made("foo", "b")],
            &mut warnings,
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].command, ["a"], "the file's line, not the script's");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn a_script_s_lines_say_what_the_file_can() {
        let mut config = Config::default();
        let mut own = Own {
            scrollback: 2000,
            ..Own::default()
        };
        let lines = [
            "service finder off".to_owned(),
            "set $scrollback 99".to_owned(),
            "service nope off".to_owned(),
            "bindsym $mod+F7 kill".to_owned(),
        ];
        let refused = extend_with(&mut config, &lines, &mut own);
        assert_eq!(own.off, ["dag", "finder"], "dag off by default");
        assert_eq!(own.scrollback, 99, "over the file's");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].1.contains("built-ins"), "{refused:?}");
        assert!(config.host_lines.is_empty() && config.host_words.is_empty());
    }

    #[test]
    fn imux_s_lines_in_an_os_block_are_taken_once() {
        let mut config = Config {
            host_words: OWN_WORDS.map(str::to_owned).to_vec(),
            ..Config::default()
        };
        let text = "os nix {\n    exec-service clock run\n    set $scrollback 700\n}\nos nix\n";
        config.extend(text).unwrap_or_else(|err| panic!("{err}"));
        let mut own = own_lines(&config.host_lines).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(own.services.len(), 1);
        assert_eq!(own.scrollback, 700);
        // As the session keeps it: the host's words gone.
        config.host_words.clear();
        config.host_lines.clear();
        // A setting set, a key bound by a call: no error, nothing again.
        let Ok(set) = config.with_setting("hints", "on") else {
            panic!("a setting sets over the block's imux lines")
        };
        assert_eq!(set.host_lines, []);
        let refused = extend_with(&mut config, &["bindsym $mod+F7 kill".to_owned()], &mut own);
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(own.services.len(), 1, "the block's service not added again");
    }

    #[test]
    fn imux_s_variables_are_read_as_every_variable_is() {
        let mut config = Config {
            host_words: OWN_WORDS.map(str::to_owned).to_vec(),
            ..Config::default()
        };
        let text = "set $lines 5000\nset $scrollback 500\n# set $scrollback 9\nset $scrollback $lines\nset $unshown_ttl \"2h\"\n";
        config.extend(text).unwrap_or_else(|err| panic!("{err}"));
        let own = own_lines(&config.host_lines).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(own.scrollback, 5000, "the last line, its variable put in");
        assert_eq!(
            own.unshown_ttl,
            Some(std::time::Duration::from_hours(2)),
            "unquoted"
        );
        for (value, proxy) in [
            ("1080", Ok(Some("127.0.0.1:1080"))),
            ("box:81", Ok(Some("box:81"))),
            ("[::1]:81", Ok(Some("[::1]:81"))),
            ("off", Ok(None)),
            ("0", Err(())),
            ("", Err(())),
            ("box", Err(())),
            ("a b:1", Err(())),
            ("http://box:81", Err(())),
        ] {
            let read = mesh_proxy(value).map_err(|_| ());
            assert_eq!(
                read.as_ref().map(Option::as_deref),
                proxy.as_ref().copied(),
                "{value}"
            );
        }
        let mut bad = Config {
            host_words: OWN_WORDS.map(str::to_owned).to_vec(),
            ..Config::default()
        };
        bad.extend("\nset $scrollback lots\n")
            .unwrap_or_else(|err| panic!("{err}"));
        let refused = own_lines(&bad.host_lines).err().map(|err| err.to_string());
        assert!(
            refused.is_some_and(|said| said.contains("line 2")),
            "refused by its line"
        );
    }

    #[test]
    fn the_command_line_reads() {
        use clap::CommandFactory as _;
        Cli::command().debug_assert();
        let cli = Cli::parse_from(["imux", "new", "-s", "work", "-d", "--", "htop", "-d", "5"]);
        let Some(Command::New {
            name,
            detached,
            command,
            ..
        }) = cli.command
        else {
            panic!("new reads");
        };
        assert_eq!(name.as_deref(), Some("work"));
        assert!(detached);
        assert_eq!(command, ["htop", "-d", "5"]);
    }

    #[test]
    fn imux_trigger_puts_no_name_in_the_line_that_is_no_action_s() {
        assert!(super::trigger_line("none; open", &[]).is_err());
        assert!(super::trigger_line("a b", &[]).is_err());
        assert_eq!(
            super::trigger_line("greet", &["name=hi,kill".to_owned()]),
            Ok("trigger greet name=\"hi,kill\"".to_owned())
        );
        assert!(super::trigger_line("greet", &["a,kill=1".to_owned()]).is_err());
        // It would keep its quote open, and the next value's words bare.
        let open = ["name=a b\\".to_owned(), "x=c,open,note zz".to_owned()];
        assert!(super::trigger_line("greet", &open).is_err());
        assert_eq!(
            super::trigger_line("deploy", &["env=two words".to_owned()]),
            Ok("trigger deploy env=\"two words\"".to_owned())
        );
    }
}
