//! The host's API, listed once: every method a service may call that the
//! session answers, and every event the session publishes, with what each
//! takes, gives, and the role it needs. The kernel is told the methods
//! (providing one, so replacing it, takes an admin); the host refuses a
//! call from a role below a method's; `imux call --list` and
//! `docs/extending.md` are made from these tables.

use std::fmt::Write as _;

use imux_kernel::Role;

/// A method the host answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Method {
    /// Its name.
    pub(crate) name: &'static str,
    /// The role it needs.
    pub(crate) role: Role,
    /// Its parameters, as JSON (`?` marks one that may be left out).
    pub(crate) params: &'static str,
    /// What it answers.
    pub(crate) result: &'static str,
    /// What it does.
    pub(crate) about: &'static str,
}

/// An event the host publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Event {
    /// Its topic.
    pub(crate) topic: &'static str,
    /// What it says.
    pub(crate) data: &'static str,
    /// When it is published.
    pub(crate) about: &'static str,
}

const fn method(
    name: &'static str,
    role: Role,
    params: &'static str,
    result: &'static str,
    about: &'static str,
) -> Method {
    Method {
        name,
        role,
        params,
        result,
        about,
    }
}

use Role::{Admin, Operator, Viewer};

/// The host's methods.
pub(crate) const METHODS: &[Method] = &[
    method(
        "pane.list",
        Viewer,
        "{}",
        r#"[{"pane", "workspace", "title", "kind", "focused", "shown", "views", "status"}]"#,
        "every pane of the session's pool, the views showing it, its status (a terminal's program, whether it runs a command, exit code)",
    ),
    method(
        "pane.read",
        Viewer,
        r#"{"pane"?, "scrollback"?}"#,
        r#"{"pane", "text"}"#,
        "what a pane shows, as text, with scrollback lines before it",
    ),
    method(
        "pane.streams",
        Viewer,
        r#"{"pane"?}"#,
        r#"{"pane", "terminal", "open": [{"stream", "readers"}]}"#,
        "a terminal's number and the streams being read",
    ),
    method(
        "pane.type",
        Operator,
        r#"{"pane"?, "text"}"#,
        r#"{"pane"}"#,
        "types text into a pane's program",
    ),
    method(
        "pane.keys",
        Operator,
        r#"{"pane"?, "keys": ["Ctrl+c", "Return"]}"#,
        r#"{"pane"}"#,
        "presses keys in a pane's program, by name",
    ),
    method(
        "pane.open",
        Operator,
        r#"{"kind"?, "command"?, "cwd"?, "env"?, "name"?, "hold"?, "split"?, "gate"?, "beside"?, "size"?}"#,
        r#"{"pane"}"#,
        "opens a pane beside the focused one (or `beside`): a terminal, or a `feed` pane an extension draws; `size` [rows, cols] until it is first drawn",
    ),
    method(
        "pane.popup",
        Operator,
        r#"{"command"?, "cwd"?}"#,
        r#"{"pane"}"#,
        "opens a terminal floating over the tiling",
    ),
    method(
        "pane.errors",
        Viewer,
        r#"{"pane"?}"#,
        r#"{"panes": [{"pane", "errors", "matches", "workspace"}], "total"}"#,
        "the panes whose programs failed since they were last cleared (a hooked shell's commands, a program's exit), and those with lines matching the watch (:/ PATTERN) not yet seen: one pane's, when given; total counts the errors",
    ),
    method(
        "usage.read",
        Viewer,
        "{}",
        r#"{"panes": [{"pane", "name", "workspace", "score", "visits", "focus_ms", "keys"}], "keys": [{"name", "score", "uses"}], "commands": [...]}"#,
        "how each pane, key chord and command is used, as frecency (a score that halves every four hours unused), the most used first",
    ),
    method(
        "operator.read",
        Viewer,
        "{}",
        r#"{"on", "actions", "last", "next": {"hmm": [{"action", "p"}], "chain": [...]}, "accuracy": {"hmm", "chain"}, "hmm": {"states", "vocabulary", "transitions", "belief"}, "via", "slow", "misses", "slips", "mouse", "travel", "wait_ms", "mode_ms"}"#,
        "what the person's own actions show (keys, the mouse, the menu, the command line; never what is typed into a program): the next action predicted by a hidden Markov model and by a Markov chain, how right each has been, actions done the slow way, keys bound to nothing, slips, the mouse by target, waits and time in each mode",
    ),
    method(
        "pane.clear_errors",
        Operator,
        r#"{"pane"?}"#,
        r#"{"cleared"}"#,
        "clears a pane's errors (every pane's, when none is given): its weight off the tree, as Shift+c",
    ),
    method(
        "pane.focus",
        Operator,
        r#"{"pane"}"#,
        r#"{"pane"}"#,
        "focuses a pane, showing its workspace",
    ),
    method(
        "pane.close",
        Operator,
        r#"{"pane"}"#,
        r#"{"pane"}"#,
        "closes a pane, ending its program",
    ),
    method(
        "pane.run",
        Operator,
        r#"{"pane"?, "line"}"#,
        r#"{"pane", "said"}"#,
        "runs one of a terminal pane's commands (`clear`, `scroll`, `paste`)",
    ),
    method(
        "command.run",
        Operator,
        r#"{"line"}"#,
        r#"{"said"}"#,
        "runs a line of the command line (`split v`, `layout cards`, `workspace 2`)",
    ),
    method(
        "command.register",
        Operator,
        r#"{"name", "help"?, "method"?}"#,
        r#"{"command", "method"}"#,
        "adds a command to the command line; running it calls `method` (default `command.NAME`, which the extension provides) with `{\"args\"}`, its answer said",
    ),
    method(
        "keys.bind",
        Operator,
        r#"{"keys", "command", "mode"?}"#,
        r#"{"keys", "command"}"#,
        "binds keys (`$mod+g`) to a line of the command line (`a; b` chained) or a registered command, in `mode` (made when there is none) or the default one",
    ),
    method(
        "bar.set",
        Operator,
        r#"{"segment", "text"}"#,
        r#"{"segment"}"#,
        "shows `text` at the bar's right end, before the clock; empty text removes it",
    ),
    method(
        "session.rename",
        Admin,
        r#"{"name"}"#,
        r#"{"session"}"#,
        "renames the session",
    ),
    method(
        "session.reload",
        Admin,
        "{}",
        r#"{"said"}"#,
        "reads the config again",
    ),
    method(
        "session.metrics",
        Viewer,
        "{}",
        r#"{"uptime_s", "frames", "fps", "draw_us", "input_to_frame_us", "bytes_in", "bytes_out", "messages", "clients", "rss_kb", "cpu_ms", "panes": [{"pane", "bytes_in", "parse_us"}]}"#,
        "what the session costs: frames and their draw times, input-to-frame latency (p50, p95, max in µs), bytes, memory, CPU, each pane's counters",
    ),
    method(
        "kernel.services",
        Viewer,
        "{}",
        r#"{"services": [{"id", "name", "remote", "role", "topics", "methods"}], "programs"}"#,
        "the kernel's services and the programs kept running",
    ),
];

/// The host's events.
pub(crate) const EVENTS: &[Event] = &[
    Event {
        topic: "session.ending",
        data: r#"{"why"}"#,
        about: "the session is ending",
    },
    Event {
        topic: "client.attached",
        data: r#"{"clients"}"#,
        about: "a terminal attached; how many are now",
    },
    Event {
        topic: "client.detached",
        data: r#"{"clients"}"#,
        about: "a terminal let go",
    },
    Event {
        topic: "pane.opened",
        data: r#"{"pane", "title", "kind"}"#,
        about: "a pane opened",
    },
    Event {
        topic: "pane.closed",
        data: r#"{"pane"}"#,
        about: "a pane closed",
    },
    Event {
        topic: "pane.focused",
        data: r#"{"pane", "title", "view"}"#,
        about: "the focus moved in a view",
    },
    Event {
        topic: "pane.title",
        data: r#"{"pane", "title"}"#,
        about: "a pane's title changed",
    },
    Event {
        topic: "pane.key",
        data: r#"{"pane", "key"}"#,
        about: "a key was pressed in a feed pane",
    },
    Event {
        topic: "metrics.sample",
        data: r#"{"uptime_s", "frames", "fps", "draw_us", "input_to_frame_us", "bytes_in", "bytes_out", "rss_kb", "cpu_ms", "panes", ...}"#,
        about: "every ten seconds: what session.metrics answers",
    },
    Event {
        topic: "pane.exited",
        data: r#"{"pane", "terminal", "program", "code", "title"}"#,
        about: "a terminal's program ended, with its exit code",
    },
    Event {
        topic: "usage.panes",
        data: r#"{"panes", "keys", "commands"}"#,
        about: "every ten seconds, while heard: what usage.read answers",
    },
    Event {
        topic: "operator.events",
        data: r#"{"events": [{"at_ms", "kind", "what", "how", "mode", "ms"}], "next", "accuracy"}"#,
        about: "every ten seconds, while heard and something happened: the person's actions since (kind action, miss, slip, mouse or wait; never what is typed into a program), with the next action predicted; off with operator off",
    },
    Event {
        topic: "pane.failed",
        data: r#"{"pane", "terminal", "program", "code", "from", "errors", "workspace"}"#,
        about: "something a pane runs failed: a command its hooked shell said ended non-zero (from shell), or the program it was opened on (from exit); errors is the pane's weight now",
    },
];

/// The method namespaces kept for extensions to come, and what each is
/// for: a call into one with no extension providing it says so.
pub(crate) const RESERVED: &[(&str, &str)] = &[
    ("store.", "store"),
    ("fleet.", "fleet"),
    ("agent.", "agents"),
];

/// What extension a reserved method `name` waits for, if it is one.
pub(crate) fn reserved(name: &str) -> Option<&'static str> {
    RESERVED
        .iter()
        .find(|(prefix, _)| name.starts_with(prefix))
        .map(|(_, what)| *what)
}

/// Method `name`, if the host has it.
pub(crate) fn find(name: &str) -> Option<&'static Method> {
    METHODS.iter().find(|method| method.name == name)
}

/// Whether `role` may call `name`: refused with why.
pub(crate) fn allowed(name: &str, role: Role) -> Result<(), String> {
    match find(name) {
        Some(method) if role < method.role => Err(format!(
            "{name} needs the {} role; the caller is {}",
            method.role.name(),
            role.name()
        )),
        _ => Ok(()),
    }
}

/// The tables as Markdown, for `docs/extending.md`.
pub(crate) fn markdown() -> String {
    let mut out =
        String::from("| method | role | parameters | answer | does |\n|---|---|---|---|---|\n");
    for method in METHODS {
        let _ = writeln!(
            out,
            "| `{}` | {} | `{}` | `{}` | {} |",
            method.name,
            method.role.name(),
            method.params,
            method.result,
            method.about
        );
    }
    out.push_str("\n| event | data | when |\n|---|---|---|\n");
    for event in EVENTS {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | {} |",
            event.topic, event.data, event.about
        );
    }
    out
}

/// The tables as text, for `imux call --list`.
pub(crate) fn text() -> String {
    let mut out = String::from("methods:\n");
    for method in METHODS {
        let _ = writeln!(
            out,
            "  {:<16} {:<9} {}\n  {:<16} {:<9} {} -> {}",
            method.name,
            method.role.name(),
            method.about,
            "",
            "",
            method.params,
            method.result
        );
    }
    out.push_str("events:\n");
    for event in EVENTS {
        let _ = writeln!(out, "  {:<16} {} {}", event.topic, event.data, event.about);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_method_the_host_answers_is_listed_and_back() {
        let own = ["command.register", "keys.bind", "bar.set"];
        for method in METHODS.iter().filter(|method| !own.contains(&method.name)) {
            assert!(
                crate::host::control_of(
                    method.name,
                    &serde_json::json!({"pane": 1, "text": "x", "line": "x", "name": "x"})
                )
                .is_ok(),
                "{} is answered",
                method.name
            );
        }
        assert!(allowed("pane.type", Role::Viewer).is_err());
        assert!(allowed("pane.type", Role::Operator).is_ok());
        assert!(allowed("session.rename", Role::Operator).is_err());
        assert!(
            allowed("a.service.method", Role::Viewer).is_ok(),
            "not the host's"
        );
    }

    #[test]
    fn the_docs_hold_the_tables() {
        let docs = include_str!("../../../docs/extending.md");
        assert!(
            docs.contains(&markdown()),
            "docs/extending.md is out of date: imux api --markdown prints the tables"
        );
    }
}
