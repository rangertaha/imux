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
        r#"[{"pane", "workspace", "title", "name", "description", "kind", "focused", "shown", "views", "status"}]"#,
        "every pane of the session's pool, the title its program set and the name it is shown by (the one given, else `zsh 2`), its description (describe, never shown), the views showing it, its status (a terminal's program, whether it runs a command, exit code)",
    ),
    method(
        "pane.read",
        Viewer,
        r#"{"pane"?, "scrollback"?}"#,
        r#"{"pane", "text", "alternate"}"#,
        "what a pane shows, as text, with scrollback lines before it; `alternate`: its program has the alternate screen (vim, less), whose text it is, with no scrollback",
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
        r#"{"kind"?, "command"?, "cwd"?, "env"?, "name"?, "hold"?, "split"?, "gate"?, "restore_gated"?, "keeper"?, "no_echo"?, "owned"?, "beside"?, "size"?, "room"?}"#,
        r#"{"pane"}"#,
        "opens a pane beside the focused one (or after `beside`, when it is tiled on the workspace showing, without going to it first; refused when `beside` is gone): a terminal (the default; a shell with no `cwd` starts in the focused pane's folder), an `iterm` (a terminal typed into from a box below its output), a `feed` pane an extension draws, or any other kind `:open` names (`chat`, a script's pane); `size` [rows, cols] until it is first drawn; `no_echo`: what is fed to its input not echoed (a program feeding it); `gate`: its program waits until its `gate` stream is written to; `restore_gated`: a gated pane brought back from the session's saved layout waits at its gate still (for a caller that keeps a record and opens or closes it), else it comes back running its program (`keeper`: that caller's name, `gate_keeper` in the pane's status once it is back), and a layout exported never keeps a gate; `cwd` must be a folder; `owned`: the calling service's, closed when its connection ends; one there already (the one chat pane) is answered as no one's own, `\"owned\": false, \"existing\": true`; `\"room\": \"tabs\"`: with no room for it, it opens as a tab: `beside`'s container becomes tabs (beside none, the focused tiled pane and the new one share its place as tabs, which go again once only that pane is left in them), the focus and a pane shown fullscreen left as they are; refused even so, nothing is changed",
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
        r#"{"panes": [{"pane", "errors", "notices", "matches", "workspace"}], "total"}"#,
        "the panes whose programs failed since they were last cleared (a hooked shell's commands, a program's exit), those a warning or error told about weighs on (its weight in notices, until seen), and those with lines matching the watch (:/ PATTERN) not yet seen: one pane's, when given; total counts the errors",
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
        r#"{"on", "actions", "last", "next": {"hmm": [{"action", "p"}], "chain": [...]}, "accuracy": {"hmm", "chain"}, "hmm": {"states", "vocabulary", "transitions", "belief"}, "speculation": {"on", "trusted", "told", "right", "shells": {"started", "used", "wasted", "saved_ms", "held_off", "finds_prefetched", "finds", "finds_ms", "finds_ready", "lines_kept", "lines_read"}}, "via", "slow", "misses", "slips", "mouse", "travel", "wait_ms", "mode_ms"}"#,
        "what the person's own actions show (keys, the mouse, the menu, the command line; never what is typed into a program): the next action predicted by a hidden Markov model and by a Markov chain, how right each has been, what speculation did early and how it paid off, actions done the slow way, keys bound to nothing, slips, the mouse by target, waits and time in each mode",
    ),
    method(
        "notice.send",
        Operator,
        r#"{"text", "level"?, "title"?, "pane"?}"#,
        r#"{"id"}"#,
        "posts a notice (level info, warn or error): counted on the bar for every client, a warning or error weighing its pane until seen, told to the desktop when no one is looking",
    ),
    method(
        "notice.list",
        Viewer,
        "{}",
        r#"{"notices": [{"id", "level", "title", "text", "pane", "from", "at_ms", "seen"}], "unseen"}"#,
        "the notices kept (the last 200), the oldest first, and how many are not seen",
    ),
    method(
        "input.history",
        Operator,
        r#"{"text"?, "kind"?, "limit"?}"#,
        r#"{"entries": [{"id", "at_ms", "terminal", "pane", "kind", "text", "status"?, "took_ms"?}]}"#,
        "the input history: what the person typed and pasted into the terminals (passwords typed at a prompt too), the commands their shells ran with how each ended, and their snippets; the newest first holding every word of text, of kind (line, paste, command, snippet) when given, each text once (default 50)",
    ),
    method(
        "input.read",
        Viewer,
        "{}",
        r#"{"on", "kept", "wpm", "backspace_rate", "stats": {"keys", "chars", "backspaces", "typing_ms", "pauses", "pause_ms", "lines", "pastes", "pasted_chars", "commands", "failed", "snippets"}}"#,
        "how the person types: words a minute (pauses of two seconds or more left out), the share of keys that are backspaces, pauses, lines, pastes, commands",
    ),
    method(
        "input.replay",
        Operator,
        r#"{"id", "pane"?}"#,
        r#"{"pane", "text", "said"}"#,
        "puts an input history entry back into a pane that takes a paste (the focused pane by default: a terminal, the chat's line) as `:input paste N` does: a paste, its last line end dropped so it is not run until Enter (copy mode left; the focused pane in INPUT)",
    ),
    method(
        "input.snippet",
        Operator,
        r#"{"text"}"#,
        r#"{"id"}"#,
        "keeps text in the input history as a snippet",
    ),
    method(
        "note.list",
        Viewer,
        r#"{"text"?, "limit"?, "whole"?}"#,
        r#"{"notes": [{"id", "title", "at_ms", "lines"}]}"#,
        "the person's notes holding every word of text (case ignored), the newest saved first (default 100); whole: each as note.read gives it, those past 8 MiB in all without their text (read each with note.read)",
    ),
    method(
        "note.read",
        Viewer,
        r#"{"id"}"#,
        r#"{"id", "title", "text", "at_ms"}"#,
        "a note, whole: its first line is its title",
    ),
    method(
        "note.save",
        Operator,
        r#"{"text", "id"?}"#,
        r#"{"id", "title"}"#,
        "writes a note whole, a new one when no id is given: its first line is its title",
    ),
    method(
        "note.delete",
        Operator,
        r#"{"id"}"#,
        r#"{"id"}"#,
        "takes a note away",
    ),
    method(
        "chat.send",
        Operator,
        r#"{"text", "name"?, "to"?, "me"?}"#,
        r#"{"id"}"#,
        "says text in the chat, to every session sharing chat.* over the mesh: as agent name when given (shown as an agent), else as the session's person; to one person by name (to), or as an action (me)",
    ),
    method(
        "chat.read",
        Viewer,
        r#"{"limit"?}"#,
        r#"{"me", "messages": [{"id", "from", "name", "text", "me", "to"?, "at_ms", "agent"}]}"#,
        "the chat's newest messages this session has, the oldest of them first (default 50); those for one person (`to`) an operator's to read, left out for a viewer",
    ),
    method(
        "chat.who",
        Viewer,
        "{}",
        r#"{"me", "members": [{"key", "name", "status", "at_ms", "agent"}]}"#,
        "who has been in the chat in the last five minutes, by name",
    ),
    method(
        "pane.clear_errors",
        Operator,
        r#"{"pane"?}"#,
        r#"{"cleared"}"#,
        "clears a pane's errors (every pane's, when none is given): its weight off the tree, as Space e c",
    ),
    method(
        "pane.focus",
        Operator,
        r#"{"pane"}"#,
        r#"{"pane"}"#,
        "focuses a pane, showing its workspace",
    ),
    method(
        "pane.resize",
        Operator,
        r#"{"pane", "size"}"#,
        r#"{"pane", "sized"}"#,
        "sizes a terminal pane to `size` [rows, cols] while no client draws it (a remote run's, its watcher's terminal resized); `sized` false when one does: the layout's size holds",
    ),
    method(
        "pane.close",
        Operator,
        r#"{"pane"}"#,
        r#"{"pane"}"#,
        "closes a pane, ending its program",
    ),
    method(
        "pane.layout",
        Operator,
        r#"{"pane", "layout"}"#,
        r#"{"pane"}"#,
        "lays a tiled pane out in a container of its own (the one it is alone in, else a new one in its place), as `split v` and `layout LAYOUT` do the focused pane: `cards`, `carousel`, `tabbed`, `stacking`, `splitv` or `splith`; the focus, and a pane shown fullscreen, left as they are; refused, nothing changed, inside a locked group or with no room for it",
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
        "adds a command to the command line; running it calls `method` (default `command.NAME`, which the extension provides) with `{\"args\", \"cwd\"}` (the words after the name, and the folder of the pane it was typed in, when known), its answer said",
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
        "keeps `text` as a segment of the bar, which draws none now: tell the person something with `notice.send`; empty text removes it",
    ),
    method(
        "session.rename",
        Admin,
        r#"{"name"}"#,
        r#"{"session", "said"}"#,
        "renames the session; `said` is what it says of it",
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
        r#"{"uptime_s", "frames", "fps", "draw_us", "input_to_frame_us", "bytes_in", "bytes_out", "messages", "clients", "rss_kb", "cpu_ms", "panes": [{"pane", "bytes_in", "parse_us", "epoch"}], "session_id", "session"}"#,
        "what the session costs: frames and their draw times, input-to-frame latency (p50, p95, max in µs), bytes, memory, CPU, each pane's counters; `session_id`, the session's random id, kept through renames and restores; `session`, its name now",
    ),
    method(
        "action.list",
        Viewer,
        "{}",
        r#"{"actions": [{"name", "description", "params": {"NAME": "string|number|bool|any, ? after one that may be left out"}, "script"}]}"#,
        "the actions the Rune scripts registered (imux::action), each with its parameters' types and the script that registered it",
    ),
    method(
        "action.trigger",
        Operator,
        r#"{"name", "params"?}"#,
        r#"{"action", "listeners"}"#,
        "triggers a script's action: its parameters checked (each required one given, of its type), action.NAME published with them, the scripts' listeners run; how many listened",
    ),
    method(
        "progress.list",
        Viewer,
        "{}",
        r#"{"tasks": [{"script", "name", "value", "text", "age_ms"}]}"#,
        "what the Rune scripts and their programs say is in progress (imux::progress), as the monitor shows it: value 0 to 100, null while busy with no measure",
    ),
    method(
        "kernel.services",
        Viewer,
        "{}",
        r#"{"services": [{"id", "name", "remote", "role", "topics", "methods", "protocol", "capabilities"}], "programs", "extensions": [{"name", "role", "description", "command", "autostart", "running", "log"}], "built_ins": [{"name", "on"}]}"#,
        "the kernel's services, the programs kept running, the extensions and the built-ins",
    ),
    method(
        "fdc3.channels",
        Viewer,
        "{}",
        r#"{"channels": [{"id", "name", "colour", "description", "instances", "last"}]}"#,
        "FDC3's user channels, as the config defines them (else FDC3's eight) or the session changed them, each with the instances on it (a pane's is its number) and the type of the last context broadcast on it",
    ),
    method(
        "fdc3.channel.add",
        Operator,
        r#"{"channel", "name"?, "colour"?, "description"?}"#,
        r#"{"channels"}"#,
        "adds a channel, `channel` its id (unique, at most 64 characters), named by its id unless `name`, grey unless `colour` (`#rrggbb`, or red, orange, ... purple), its `description` one line of at most 256 characters; the session's from then, as the channels pane's are",
    ),
    method(
        "fdc3.channel.edit",
        Operator,
        r#"{"channel", "name"?, "colour"?, "description"?}"#,
        r#"{"channels"}"#,
        "changes a channel's name, colour or description, those given; `channel` by its id or name; a description is one line of at most 256 characters",
    ),
    method(
        "fdc3.channel.remove",
        Operator,
        r#"{"channel"}"#,
        r#"{"channels"}"#,
        "deletes a channel with its contexts: its panes leave it",
    ),
    method(
        "fdc3.channel.load",
        Operator,
        r#"{"channels": [{"id", "name", "colour", "description"}]}"#,
        r#"{"taken"}"#,
        "the channels kept (the store gives them as it starts), in place of the config's unless the session changed its own already; `taken`, whether they were",
    ),
    method(
        "fdc3.channel.reset",
        Operator,
        "{}",
        r#"{"channels"}"#,
        "the config's channels again (else FDC3's eight), those kept forgotten",
    ),
    method(
        "fdc3.join",
        Operator,
        r#"{"channel", "pane"?, "terminal"?, "instance"?}"#,
        r#"{"instance", "channel"}"#,
        "puts a pane on a channel, by its id or name: the pane named, else the one running `terminal` (`IMUX_TERMINAL`), else the focused one; it is told the channel's newest context",
    ),
    method(
        "fdc3.leave",
        Operator,
        r#"{"pane"?, "terminal"?, "instance"?}"#,
        r#"{"instance", "channel"}"#,
        "takes a pane off its channel",
    ),
    method(
        "fdc3.current",
        Viewer,
        r#"{"pane"?, "terminal"?, "instance"?}"#,
        r#"{"instance", "channel"}"#,
        "the channel a pane is on, null on none; `instance` names the agent's instance, a pane's its number",
    ),
    method(
        "fdc3.broadcast",
        Operator,
        r#"{"context", "channel"?, "pane"?, "terminal"?}"#,
        r#"{"channel", "type", "told"}"#,
        "broadcasts a context (a JSON object with a `type`, `fdc3.instrument`) on `channel`, else on the pane's: kept as the channel's newest of its type, told to every other pane on it (its `events` stream: `{\"event\": \"fdc3\", \"kind\": \"context\", ...}`), on `fdc3.context.CHANNEL` and to the desktop-wide agent when one runs; `told`, the instances told",
    ),
    method(
        "fdc3.context",
        Viewer,
        r#"{"channel"?, "type"?, "pane"?, "terminal"?}"#,
        r#"{"channel", "context"}"#,
        "a channel's newest context (of `type`, when named): `channel`, else the pane's; null when there is none",
    ),
    method(
        "fdc3.intent.add",
        Operator,
        r#"{"intent", "contexts"?, "app"?, "pane"?, "terminal"?}"#,
        r#"{"instance", "intent", "listener"}"#,
        "declares that a pane (or `app`, a service or script by name, an instance of its own numbered above every pane) handles `intent` for the context types `contexts` (none: any); a pane's go when it closes",
    ),
    method(
        "fdc3.intent.remove",
        Operator,
        r#"{"intent"?, "app"?, "pane"?, "terminal"?}"#,
        r#"{"instance", "removed"}"#,
        "a handler no longer takes `intent` (any, unnamed): how many went",
    ),
    method(
        "fdc3.intents",
        Viewer,
        r#"{"intent"?, "type"?}"#,
        r#"{"handlers": [{"instance", "app", "intent", "contexts"}], "intents"}"#,
        "the handlers of `intent` that take context type `type` (either left out: any); with `type`, `intents` lists the intents it can be raised with",
    ),
    method(
        "fdc3.raise",
        Operator,
        r#"{"intent", "context", "target_pane"?, "target_app"?, "pane"?, "terminal"?}"#,
        r#"{"id", "intent", "handler", "choosing"?, "launching"?, "pane"?, "desktop"?}"#,
        "raises an intent with a context: told to its one handler, or the target named, a pane on its `events` stream (`\"kind\": \"intent\"`) and `fdc3.pane.N`, an app on `fdc3.app.NAME`; `id` is a UUID, `handler` `{appId, instanceId}`. Several take it: the person picks one (`choosing`, the apps offered). None does: the config's `intent` block for it runs in a pane beside the raiser (`launching`, and `pane`), the raise held 30 s for it to declare the intent. None in the session, with the desktop-wide agent running: sent there (`desktop`, no handler yet). The result comes by fdc3.result",
    ),
    method(
        "fdc3.result",
        Operator,
        r#"{"id", "result"?}"#,
        r#"{"id", "intent"}"#,
        "a handler's result for raise `id`, once: a context, `{\"context\": ...}`, `{\"channel\": ...}` or null; kept for fdc3.raised and published on `fdc3.result.ID`",
    ),
    method(
        "fdc3.raised",
        Viewer,
        r#"{"id"}"#,
        r#"{"id", "intent", "context", "handler", "choosing", "launching", "result", "done", "error", "desktop"?}"#,
        "a raise as it stands: its handler, and its result once it came (kept ten minutes); `desktop` for one sent to the desktop-wide agent",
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
        topic: "session.renamed",
        data: r#"{"name"}"#,
        about: "the session is renamed: its new name, what `imux -t` reaches it by now; an extension that subscribes to it goes on running, one that does not is started again under the new name",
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
        data: r#"{"pane", "terminal", "program", "code", "signal", "title"}"#,
        about: "a terminal's program ended, with its exit code; ended by a signal, `signal` names it (`Killed`) and `code` is 128 and its number (137), as a shell says it",
    },
    Event {
        topic: "usage.panes",
        data: r#"{"panes", "keys", "commands"}"#,
        about: "every ten seconds, while heard and the use changed: what usage.read answers",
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
    Event {
        topic: "input.history",
        data: r#"{"session", "entries": [{"id", "at_ms", "terminal", "pane", "kind", "text", "status"?, "took_ms"?}]}"#,
        about: "each turn, while heard: the input history's entries added or changed (a command's end fills in its status); passwords typed at a prompt too, so only an operator hears it; none with input-history off",
    },
    Event {
        topic: "note.saved",
        data: r#"{"id", "title", "text", "at_ms"}"#,
        about: "a note was saved (in the editor, or by note.save), looked for each second (a store reads every note when it comes: note.list whole)",
    },
    Event {
        topic: "note.deleted",
        data: r#"{"id"}"#,
        about: "a note was taken away",
    },
    Event {
        topic: "chat.say",
        data: r#"{"id", "from", "name", "text", "me", "to"?, "at_ms", "agent"}"#,
        about: "a message said in the chat here (the pane, :me, :msg, chat.send); share chat.* over the mesh to reach other nodes, whose messages come as mesh.event.chat.say",
    },
    Event {
        topic: "chat.presence",
        data: r#"{"key", "name", "status", "at_ms", "agent"}"#,
        about: "this session is in the chat: each minute once it is used there, and at each uname or status",
    },
    Event {
        topic: "notice.posted",
        data: r#"{"id", "level", "title", "text", "pane", "pane_title", "from", "at_ms"}"#,
        about: "a notice was posted: by notify (from command), imux notify (cli), a service (service), a script's imux::notice (script), a program's OSC 9 or 777 (osc), or a command of ten seconds or more ending (shell)",
    },
    Event {
        topic: "action.NAME",
        data: r#"{"PARAM": value, ...}"#,
        about: "a script's action was triggered (trigger, action.trigger, imux::trigger, a script's program), its parameters checked",
    },
    Event {
        topic: "perf.spans",
        data: r#"{"session", "spans": [{"sid", "parent", "node", "parent_node", "path", "detail", "at_us", "took_us", "thread"}], "dropped"}"#,
        about: "the spans timed since the last batch, each few seconds while :instrument is on",
    },
    Event {
        topic: "fdc3.context.CHANNEL",
        data: r#"{"kind": "context", "channel", "context", "from"}"#,
        about: "a context was broadcast on a channel (fdc3.broadcast, a table's row picked), `from` the pane that did",
    },
    Event {
        topic: "fdc3.pane.N",
        data: r#"{"event": "fdc3", "kind", "pane", ...}"#,
        about: "what pane N is told: a context on its channel (`kind` context: `channel`, `context`, `from`), an intent raised to it (`kind` intent: `id`, `intent`, `context`, `from`)",
    },
    Event {
        topic: "fdc3.app.NAME",
        data: r#"{"kind": "intent", "id", "intent", "context", "from"}"#,
        about: "an intent raised to app NAME (a service or script that declared it), answered by fdc3.result",
    },
    Event {
        topic: "fdc3.result.ID",
        data: r#"{"id", "intent", "result"}"#,
        about: "the result of raise ID came",
    },
];

/// The method namespaces kept for extensions to come, and what each is
/// for: a call into one with no extension providing it says so.
pub(crate) const RESERVED: &[(&str, &str)] = &[
    ("store.", "store"),
    ("fleet.", "fleet"),
    ("agent.", "agents"),
    ("perf.", "store"),
    ("dag.", "dag"),
    ("search.", "search"),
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

/// The methods that only read yet need an operator: what they read is
/// what the person typed into the terminals, passwords at a prompt too
/// (as its topic is an operator's to hear, [`imux_kernel::OPERATOR_TOPICS`]).
pub(crate) const PRIVATE_READS: [&str; 1] = ["input.history"];

/// Whether method `name` only reads: a viewer's, or one of the
/// [`PRIVATE_READS`]. Nothing on the screen changes, so no client is
/// drawn again.
pub(crate) fn reads_only(name: &str) -> bool {
    find(name).is_some_and(|method| method.role == Viewer || PRIVATE_READS.contains(&name))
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
    fn every_event_the_host_publishes_is_one_only_it_may() {
        for event in EVENTS {
            assert!(
                imux_kernel::HOST_TOPICS
                    .iter()
                    .any(|prefix| event.topic.starts_with(prefix)),
                "{} is not among the kernel's HOST_TOPICS",
                event.topic
            );
        }
    }

    /// Every topic a literal names in the host's `publish(` calls is a
    /// listed event, so none goes unlisted and unguarded.
    #[test]
    fn every_topic_the_host_publishes_is_listed() {
        let sources = [
            include_str!("server.rs"),
            include_str!("host.rs"),
            include_str!("chat.rs"),
        ];
        let mut seen = 0;
        for (source, needle) in sources
            .iter()
            .flat_map(|source| [(source, "publish("), (source, "Publish(")])
        {
            for (at, _) in source.match_indices(needle) {
                let rest = source[at + needle.len()..].trim_start();
                let Some(rest) = rest.strip_prefix('"') else {
                    continue;
                };
                let topic = &rest[..rest.find('"').unwrap_or(0)];
                seen += 1;
                assert!(
                    EVENTS.iter().any(|event| event.topic == topic),
                    "{topic} is published but not in EVENTS"
                );
            }
        }
        assert!(seen > 10, "the publish calls were found ({seen})");
    }

    #[test]
    fn every_method_the_host_answers_is_listed_and_back() {
        // Answered by the session itself (`server.rs`, `extension_method`).
        let own = ["command.register", "keys.bind", "bar.set"];
        for method in METHODS
            .iter()
            .filter(|method| !own.contains(&method.name) && !method.name.starts_with("fdc3."))
        {
            assert!(
                crate::host::control_of(
                    method.name,
                    &serde_json::json!({
                        "pane": 1, "text": "x", "line": "x", "name": "x", "id": 1,
                        "layout": "cards", "size": [24, 80],
                    })
                )
                .is_ok(),
                "{} is answered",
                method.name
            );
        }
        assert!(allowed("pane.type", Role::Viewer).is_err());
        assert!(allowed("pane.type", Role::Operator).is_ok());
        assert!(allowed("session.rename", Role::Operator).is_err());
        // What is typed, passwords too: an operator's to read, as its
        // topic is to hear.
        assert!(allowed("input.history", Role::Viewer).is_err());
        assert!(allowed("input.history", Role::Operator).is_ok());
        assert_eq!(imux_kernel::hears("input.history"), Role::Operator);
        for name in PRIVATE_READS {
            assert_eq!(
                find(name).map(|method| method.role),
                Some(Operator),
                "{name}"
            );
            assert!(reads_only(name), "{name}");
        }
        assert!(
            allowed("a.service.method", Role::Viewer).is_ok(),
            "not the host's"
        );
    }

    #[test]
    fn the_docs_name_every_topic_only_an_admin_publishes() {
        let docs = include_str!("../../../docs/extending.md");
        let row = docs
            .lines()
            .find(|line| line.starts_with("| `admin` |"))
            .unwrap_or_default();
        for topic in imux_kernel::HOST_TOPICS {
            assert!(
                row.contains(&format!("`{topic}*`")),
                "{topic} not in the admin row: {row}"
            );
        }
    }

    #[test]
    fn the_docs_name_every_event_a_terminal_says() {
        let docs = include_str!("../../../docs/streams.md");
        let row = docs
            .lines()
            .find(|line| line.starts_with("| `events`"))
            .unwrap_or_default();
        let code = include_str!("term.rs");
        for event in code
            .split("\"event\": \"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
        {
            assert!(
                row.contains(&format!("`{event}`")) || row.contains(&format!("\"{event}\"")),
                "{event} not in the events row: {row}"
            );
        }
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
