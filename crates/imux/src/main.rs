//! imux: an i3-style tiling terminal multiplexer.
//!
//! Every pane is a terminal; ctm tiles them in workspaces, splits, tabs
//! and stacks, and its `$mod` keys (Alt) move between them. Each other
//! key goes to the focused terminal's program.

mod keys;
mod term;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use ctm::{Component, Components, Config, Effect, Manager};
use ctm_app::{Application, Flow};
use ctm_data::waker::Waker;

use crate::term::{Spawn, Terminal};

/// The keys imux adds to ctm's defaults; a config file is read over them.
const DEFAULTS: &str = "\
# SCROLL mode in the focused terminal: back through its scrollback. (Not
# Alt+[: a terminal sends it as ESC [, the start of every escape.)
bindsym $mod+y pane scroll
bindsym $mod+Prior pane scroll
";

/// An i3-style tiling terminal multiplexer.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// A config in i3's grammar, read over the defaults
    /// [default: `$XDG_CONFIG_HOME/imux/config`]
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,

    /// The program the first pane runs, and its arguments; the shell when
    /// none
    #[arg(trailing_var_arg = true, value_name = "COMMAND")]
    command: Vec<String>,
}

/// The components imux can open: terminals.
struct Parts {
    waker: Waker,
}

impl Components for Parts {
    fn names(&self) -> Vec<String> {
        vec![term::NAME.to_owned()]
    }

    fn default_name(&self) -> String {
        term::NAME.to_owned()
    }

    fn title(&self, name: &str) -> Option<String> {
        (name == term::NAME).then(|| "Terminal".to_owned())
    }

    fn describe(&self, name: &str) -> Option<String> {
        (name == term::NAME).then(|| "a shell in a new pane".to_owned())
    }

    fn create(
        &mut self,
        name: &str,
        saved: Option<&serde_json::Value>,
    ) -> Option<Box<dyn Component>> {
        if name != term::NAME {
            return None;
        }
        Terminal::spawn(Spawn::from_saved(saved), self.waker.clone())
            .ok()
            .map(|terminal| Box::new(terminal) as Box<dyn Component>)
    }
}

/// The application: the manager, and what its panes asked for.
struct Imux {
    manager: Manager,
    waker: Waker,
    clipboard: Option<String>,
    exiting: bool,
}

impl Application for Imux {
    type App = ctm::NoApp;

    fn manager(&mut self) -> &mut Manager {
        &mut self.manager
    }

    fn event(&mut self, event: ctm::Event, _now: Instant) -> Flow {
        for effect in self.manager.update(event) {
            match effect {
                Effect::Exit => self.exiting = true,
                Effect::Copy(text) => self.clipboard = Some(text),
                _ => {}
            }
        }
        if self.exiting {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }

    /// Closes the panes whose programs ended; with none left, imux ends
    /// as tmux does.
    fn tick(&mut self, _now: Instant) -> bool {
        if !self.manager.reap() {
            return false;
        }
        if self.manager.tree().panes().is_empty() {
            self.exiting = true;
        }
        true
    }

    fn exiting(&self) -> bool {
        self.exiting
    }

    fn exit(&mut self) {
        self.exiting = true;
    }

    fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    fn waker(&self) -> Option<Waker> {
        Some(self.waker.clone())
    }
}

/// The config file read when none is named, if it is there.
fn default_config() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("imux").join("config")).filter(|path| path.is_file())
}

/// ctm's defaults, imux's, then the person's file.
fn config(named: Option<&PathBuf>) -> Result<Config, String> {
    let mut config = Config::default();
    config
        .extend(DEFAULTS)
        .map_err(|err| format!("imux's defaults: {err:?}"))?;
    if let Some(path) = named.cloned().or_else(default_config) {
        let text =
            std::fs::read_to_string(&path).map_err(|err| format!("{}: {err}", path.display()))?;
        config
            .extend(&text)
            .map_err(|err| format!("{}: {err:?}", path.display()))?;
    }
    Ok(config)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let config = match config(cli.config.as_ref()) {
        Ok(config) => config,
        Err(why) => {
            eprintln!("imux: {why}");
            return ExitCode::FAILURE;
        }
    };
    let waker = Waker::default();
    let parts = Parts {
        waker: waker.clone(),
    };
    let mut app = Imux {
        manager: Manager::new(config, Box::new(parts)),
        waker,
        clipboard: None,
        exiting: false,
    };
    let first = Spawn {
        command: cli.command,
        cwd: None,
    };
    if app
        .manager
        .open_saved(term::NAME, &first.to_saved())
        .is_none()
    {
        eprintln!("imux: could not start {:?}", first.command);
        return ExitCode::FAILURE;
    }
    match ctm_app::run(&mut app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("imux: {why:?}");
            ExitCode::FAILURE
        }
    }
}
