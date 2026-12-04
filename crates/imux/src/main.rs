//! imux: an i3-style tiling terminal multiplexer.
//!
//! Every pane is a terminal; ctm tiles them in workspaces, splits, tabs
//! and stacks, and its `$mod` keys (Alt) move between them. Each other
//! key goes to the focused terminal's program. A session is a server of
//! its own that outlives the terminals attached to it.

mod client;
mod copy;
mod keys;
mod mcp;
mod paths;
mod proto;
mod script;
mod server;
mod shell;
mod term;

use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use ctm::Config;

use crate::term::Spawn;

/// The keys imux adds to ctm's defaults; a config file is read over them.
const DEFAULTS: &str = "\
# SCROLL mode in the focused terminal: back through its scrollback. (Not
# Alt+[: a terminal sends it as ESC [, the start of every escape.)
bindsym $mod+y pane scroll
bindsym $mod+Prior pane scroll
bindsym $mod+slash pane search
# The last copy, typed into the focused terminal; or choose one.
bindsym $mod+p pane paste
bindsym $mod+Shift+p pane buffers
# ctm's plain keys (`?` help, Space leader) are the terminal's: on $mod too.
bindsym $mod+question help
bindsym $mod+period leader
# Detach: the session runs on; `imux attach` comes back to it.
bindsym $mod+Shift+d host detach
bindsym $mod+Shift+e host detach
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
        /// The program its first pane runs; the shell when none
        #[arg(trailing_var_arg = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Attaches to a running session
    #[command(visible_alias = "a")]
    Attach {
        /// Its name
        #[arg(short = 't', long = "target", default_value = paths::DEFAULT_SESSION)]
        name: String,
    },
    /// Lists the running sessions
    #[command(visible_alias = "ls")]
    List,
    /// Ends a session and every program in it
    Kill {
        /// Its name
        #[arg(short = 't', long = "target", default_value = paths::DEFAULT_SESSION)]
        name: String,
    },
    /// Serves the Model Context Protocol on stdin and stdout, for an AI
    /// agent to drive sessions
    Mcp,
    /// Runs a session's server (what `new` starts)
    #[command(hide = true)]
    Server {
        #[arg(short = 's', long = "session")]
        name: String,
        #[arg(long)]
        fresh: bool,
        #[arg(trailing_var_arg = true)]
        command: Vec<String>,
    },
}

/// imux's config folder: `$XDG_CONFIG_HOME/imux`, else `~/.config/imux`.
fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("imux"))
}

/// The config file read when none is named, if it is there.
fn default_config() -> Option<PathBuf> {
    Some(config_dir()?.join("config")).filter(|path| path.is_file())
}

/// What a session is configured with: ctm's config, and imux's own
/// settings, read from its variables.
struct Settings {
    config: Config,
    /// `set $scrollback N`: the lines each terminal keeps.
    scrollback: usize,
}

/// ctm's defaults, imux's, then the person's file.
fn config(named: Option<&PathBuf>) -> Result<Settings, String> {
    let mut settings = Settings {
        config: Config::default(),
        scrollback: term::SCROLLBACK,
    };
    settings
        .config
        .extend(DEFAULTS)
        .map_err(|err| format!("imux's defaults: {err:?}"))?;
    if let Some(path) = named.cloned().or_else(default_config) {
        let text =
            std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        settings
            .config
            .extend(&text)
            .map_err(|err| format!("{}: {err:?}", path.display()))?;
        if let Some(lines) = variable(&text, "$scrollback") {
            settings.scrollback = lines
                .parse()
                .map_err(|_| format!("{}: $scrollback is a number of lines", path.display()))?;
        }
    }
    Ok(settings)
}

/// The value the last `set NAME value` of `text` gives variable `name`.
fn variable<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines().rev().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("set") && words.next() == Some(name))
            .then(|| words.next())
            .flatten()
    })
}

/// Refuses to attach from inside a session, as tmux does.
fn not_nested() -> Result<(), String> {
    if std::env::var_os("IMUX").is_some() {
        return Err("sessions should be nested with care: unset IMUX to force".to_owned());
    }
    Ok(())
}

/// Whether a session answers on `socket`.
fn running(socket: &Path) -> bool {
    client::connect(socket).is_ok()
}

/// The first number no running session is named.
fn free_name(dir: &Path) -> String {
    (0..10_000)
        .map(|n: u32| n.to_string())
        .find(|name| !running(&paths::socket(dir, name)))
        .unwrap_or_else(|| paths::DEFAULT_SESSION.to_owned())
}

/// Starts session `name`'s server apart from this terminal, and waits
/// until it answers.
fn start(
    dir: &Path,
    name: &str,
    command: &[String],
    config: Option<&PathBuf>,
    fresh: bool,
    cwd: Option<&Path>,
) -> Result<(), String> {
    let socket = paths::socket(dir, name);
    if running(&socket) {
        return Err(format!("session {name} is running already"));
    }
    let log = paths::log(dir, name);
    let stderr = std::fs::File::create(&log).map_err(|err| format!("{}: {err}", log.display()))?;
    let exe = std::env::current_exe().map_err(|err| format!("imux's own path: {err}"))?;
    let mut server = std::process::Command::new(exe);
    if let Some(config) = config {
        server.arg("--config").arg(config);
    }
    server.args(["server", "-s", name]);
    if fresh {
        server.arg("--fresh");
    }
    server.arg("--").args(command);
    if let Some(cwd) = cwd {
        server.current_dir(cwd);
    }
    // A process group of its own: the terminal's signals are not its.
    std::os::unix::process::CommandExt::process_group(&mut server, 0);
    let mut child = server
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .map_err(|err| format!("the server did not start: {err}"))?;
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(5) {
        if running(&socket) {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            let said = std::fs::read_to_string(&log).unwrap_or_default();
            return Err(format!("the server ended ({status}): {}", said.trim()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(format!("the server did not answer; see {}", log.display()))
}

/// Attaches to the session at `socket`, saying why it let go after.
fn attach(socket: &Path, name: &str) -> Result<(), String> {
    not_nested()?;
    let why = client::attach(socket).map_err(|err| format!("session {name}: {err}"))?;
    println!("[{why} (session {name})]");
    Ok(())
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

fn list(dir: &Path) {
    let mut any = false;
    for name in paths::sessions(dir) {
        let socket = paths::socket(dir, &name);
        let Ok(info) = client::info(&socket) else {
            // A socket no server answers on is left from one that died.
            let _ = std::fs::remove_file(&socket);
            continue;
        };
        any = true;
        let attached = match (info.clients, info.size) {
            (0, _) | (_, None) => String::new(),
            (n, Some((cols, rows))) => format!(" ({n} attached, {cols}x{rows})"),
        };
        let panes = if info.panes == 1 { "pane" } else { "panes" };
        println!(
            "{}: {} {panes}, up {}{attached}",
            info.name,
            info.panes,
            age(info.started)
        );
    }
    let running = paths::sessions(dir);
    for name in paths::state_dir()
        .map(|state| paths::saved_sessions(&state))
        .unwrap_or_default()
    {
        if !running.contains(&name) {
            any = true;
            println!("{name}: saved (imux new -s {name} restores it)");
        }
    }
    if !any {
        println!("no sessions");
    }
}

fn session_name(name: &str) -> Result<&str, String> {
    if paths::valid_name(name) {
        Ok(name)
    } else {
        Err(format!(
            "{name:?} names no session: letters, digits, '-', '_' and '.'"
        ))
    }
}

fn run(cli: Cli) -> Result<(), String> {
    let dir = paths::socket_dir().map_err(|err| format!("the sockets' folder: {err}"))?;
    match cli.command {
        None => {
            let name = paths::DEFAULT_SESSION;
            let socket = paths::socket(&dir, name);
            if !running(&socket) {
                not_nested()?;
                start(&dir, name, &[], cli.config.as_ref(), false, None)?;
            }
            attach(&socket, name)
        }
        Some(Command::New {
            name,
            detached,
            fresh,
            command,
        }) => {
            let name = match name {
                Some(name) => session_name(&name)?.to_owned(),
                None => free_name(&dir),
            };
            if !detached {
                not_nested()?;
            }
            start(&dir, &name, &command, cli.config.as_ref(), fresh, None)?;
            if detached {
                return Ok(());
            }
            attach(&paths::socket(&dir, &name), &name)
        }
        Some(Command::Attach { name }) => {
            let name = session_name(&name)?;
            let socket = paths::socket(&dir, name);
            if !running(&socket) {
                return Err(format!("no session {name}: `imux ls` lists them"));
            }
            attach(&socket, name)
        }
        Some(Command::Mcp) => {
            let config = cli.config.clone();
            let starter = |name: &str, command: &[String], cwd: Option<&Path>| {
                start(&dir, name, command, config.as_ref(), false, cwd)
            };
            mcp::serve(&dir, &starter).map_err(|err| err.to_string())
        }
        Some(Command::List) => {
            list(&dir);
            Ok(())
        }
        Some(Command::Kill { name }) => {
            let name = session_name(&name)?;
            client::kill(&paths::socket(&dir, name)).map_err(|err| format!("session {name}: {err}"))
        }
        Some(Command::Server {
            name,
            fresh,
            command,
        }) => {
            let name = session_name(&name)?.to_owned();
            let settings = config(cli.config.as_ref())?;
            let socket = paths::socket(&dir, &name);
            let saved = paths::state_dir()
                .map_err(|err| eprintln!("imux: the saved layouts' folder: {err}"))
                .ok()
                .map(|state| paths::saved(&state, &name));
            let listener =
                server::bind(&socket).map_err(|err| format!("{}: {err}", socket.display()))?;
            server::run(
                server::Options {
                    name,
                    socket,
                    first: Spawn { command, cwd: None },
                    config: settings.config,
                    scrollback: settings.scrollback,
                    scripts: config_dir()
                        .map(|dir| script::scripts(&dir))
                        .unwrap_or_default(),
                    saved,
                    fresh,
                },
                listener,
            )
            .map_err(|err| err.to_string())
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("imux: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_read() {
        let Ok(settings) = config(Some(&PathBuf::from("/dev/null"))) else {
            panic!("the defaults read");
        };
        assert_eq!(settings.scrollback, term::SCROLLBACK);
    }

    #[test]
    fn variables_are_read_last_one_winning() {
        let text = "set $mod Alt\nset $scrollback 500\n# set $scrollback 9\nset $scrollback 800\n";
        assert_eq!(variable(text, "$scrollback"), Some("800"));
        assert_eq!(variable(text, "$nothing"), None);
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
}
