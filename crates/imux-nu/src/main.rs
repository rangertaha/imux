//! `nu_plugin_imux`: imux sessions driven from Nushell.
//!
//! Registered once (`plugin add ~/.cargo/bin/nu_plugin_imux`, then
//! `plugin use imux`), it gives nu `imux sessions`, `imux panes`, `imux
//! run`, `imux send`, `imux read`, `imux sub` and the rest: what the
//! `imux` program does, its answers as nu's tables and records, a topic's
//! messages as a stream. It runs the imux program for each (`IMUX_BIN`,
//! else the one beside it, else `imux` on the PATH), so it holds no
//! connection of its own and goes with the imux it finds.

mod commands;
mod json;
mod program;

/// The plugin: its commands.
struct Imux;

impl nu_plugin::Plugin for Imux {
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }

    fn commands(&self) -> Vec<Box<dyn nu_plugin::PluginCommand<Plugin = Self>>> {
        commands::all()
    }
}

fn main() {
    nu_plugin::serve_plugin(&Imux, nu_plugin::MsgPackSerializer);
}
