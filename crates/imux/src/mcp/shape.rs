//! How the tools present themselves and their answers to an agent: each
//! tool's title and hints (whether it only reads, may destroy, may be
//! called again to the same effect, reaches beyond this machine), and
//! each answer's shape: JSON also given as structured content, text cut
//! to what an agent's context should hold.

use serde_json::{Value, json};

/// What a tool is, for its annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Reads only.
    Read,
    /// Changes something, harmlessly again with the same arguments.
    Idempotent,
    /// Changes something; again, changes it again (types twice).
    Act,
    /// Ends or deletes something.
    Destroy,
}

/// A tool's title and kind, and whether it reaches other machines (the
/// mesh, a fleet).
fn about(name: &str) -> (&'static str, Kind, bool) {
    use Kind::{Act, Destroy, Idempotent, Read};
    match name {
        "session_overview" => ("Session overview", Read, false),
        "list_sessions" => ("List sessions", Read, false),
        "start_session" => ("Start a session", Act, false),
        "kill_session" => ("Kill a session", Destroy, false),
        "list_panes" => ("List panes", Read, false),
        "read_pane" => ("Read a pane", Read, false),
        "run_shell_command" => ("Run a shell command", Act, false),
        "type_text" => ("Type text", Act, false),
        "press_keys" => ("Press keys", Act, false),
        "wait_for" => ("Wait for output", Read, false),
        "open_pane" => ("Open a pane", Act, false),
        "focus_pane" => ("Focus a pane", Idempotent, false),
        "close_pane" => ("Close a pane", Destroy, false),
        "run_command" => ("Run an imux command", Act, false),
        "list_methods" => ("List methods", Read, false),
        "call_method" => ("Call a method", Act, false),
        "list_services" => ("List services", Read, false),
        "start_service" => ("Start a service", Idempotent, false),
        "stop_service" => ("Stop a service", Idempotent, false),
        "mesh_status" => ("Mesh status", Read, true),
        "mesh_join" => ("Join a mesh network", Idempotent, true),
        "mesh_leave" => ("Leave the mesh network", Destroy, true),
        "mesh_call" => ("Call a method on a mesh node", Act, true),
        "mesh_run" => ("Run a command on a mesh node", Act, true),
        "spawn_agent" => ("Spawn an agent", Act, false),
        "list_agents" => ("List agents", Read, false),
        "read_agent" => ("Read an agent", Read, false),
        "answer_agent" => ("Answer an agent", Act, false),
        "stop_agent" => ("Stop an agent", Act, false),
        "agent_result" => ("An agent's result", Read, false),
        "remove_agent" => ("Remove an agent", Destroy, false),
        "perf_graph" => ("Performance graph", Read, false),
        "perf_hot" => ("Slowest spans", Read, false),
        "perf_compare" => ("Compare performance", Read, false),
        "search_notes" => ("Search notes", Read, false),
        "read_note" => ("Read a note", Read, false),
        "save_note" => ("Save a note", Idempotent, false),
        "chat_send" => ("Send to the chat", Act, true),
        "chat_read" => ("Read the chat", Read, false),
        "chat_who" => ("Who is in the chat", Read, false),
        "input_history" => ("Input history", Read, false),
        _ => ("", Act, false),
    }
}

/// `tool` with its title and annotations, as MCP describes them.
pub(super) fn annotated(mut tool: Value) -> Value {
    let name = tool["name"].as_str().unwrap_or("").to_owned();
    let (title, kind, open) = about(&name);
    if title.is_empty() {
        return tool;
    }
    tool["title"] = json!(title);
    tool["annotations"] = json!({
        "title": title,
        "readOnlyHint": kind == Kind::Read,
        "destructiveHint": kind == Kind::Destroy,
        "idempotentHint": matches!(kind, Kind::Read | Kind::Idempotent),
        "openWorldHint": open,
    });
    tool
}

/// The most characters an answer's text holds: more is cut, said so.
const MOST_TEXT: usize = 60_000;

/// A tool's answer as MCP carries it: its text (cut to [`MOST_TEXT`]),
/// and when it is JSON, the same as structured content (an object: an
/// array is given as `items`).
pub(super) fn result(text: String, error: bool) -> Value {
    // Too long to give whole: given only as text, cut and said so.
    let structured = if error || text.chars().count() > MOST_TEXT {
        None
    } else {
        serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| match value {
                Value::Object(_) => Some(value),
                Value::Array(_) => Some(json!({ "items": value })),
                _ => None,
            })
    };
    let text = cut(text);
    let mut result = json!({ "content": [{ "type": "text", "text": text }], "isError": error });
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

/// `text` cut to [`MOST_TEXT`] characters, its end kept (where the
/// newest output is), said so.
fn cut(text: String) -> String {
    let count = text.chars().count();
    if count <= MOST_TEXT {
        return text;
    }
    let kept: String = text.chars().skip(count - MOST_TEXT).collect();
    format!(
        "[{} earlier characters cut: ask for less]\n{kept}",
        count - MOST_TEXT
    )
}

/// A terminal's output as text: its escape sequences (colours, cursor
/// moves, titles) left out, its carriage returns too.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: to its final byte.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, DCS, APC and the like: to BEL or ST.
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// A pane's text as an agent reads it: the blank lines under its last
/// line dropped, and at most `most` lines (its last), said so.
pub(super) fn lines(text: &str, most: usize) -> String {
    let all: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
    if all.len() <= most {
        return all.join("\n");
    }
    let cut = all.len() - most;
    format!(
        "[{cut} earlier lines cut: max_lines]\n{}",
        all[cut..].join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_say_what_they_are() {
        let tool = annotated(json!({ "name": "close_pane" }));
        assert_eq!(tool["annotations"]["destructiveHint"], true);
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
        let tool = annotated(json!({ "name": "read_pane" }));
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(
            annotated(json!({ "name": "mesh_run" }))["annotations"]["openWorldHint"],
            true
        );
    }

    #[test]
    fn json_answers_are_structured_and_long_ones_cut() {
        let answer = result(r#"[{"pane": 1}]"#.to_owned(), false);
        assert_eq!(answer["structuredContent"]["items"][0]["pane"], 1);
        assert!(
            result("plain".to_owned(), false)
                .get("structuredContent")
                .is_none()
        );
        let long = "x".repeat(MOST_TEXT + 10);
        let text = result(long, false)["content"][0]["text"]
            .as_str()
            .map(str::to_owned);
        assert!(text.is_some_and(|text| text.starts_with("[10 earlier characters cut")));
        assert_eq!(
            lines("a\nb\nc\n\n\n", 2),
            "[1 earlier lines cut: max_lines]\nb\nc"
        );
        assert_eq!(
            plain("\x1b[1;31mred\x1b[0m\r\n\x1b]0;title\x07ok"),
            "red\nok"
        );
        // Too long: text only, not structured.
        let long = format!("[{}]", "1,".repeat(MOST_TEXT) + "1");
        assert!(result(long, false).get("structuredContent").is_none());
    }
}
