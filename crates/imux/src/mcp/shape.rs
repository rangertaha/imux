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
    /// Adds something (a pane, a message), destroying nothing; again,
    /// adds another.
    Add,
    /// Adds or sets something to what is asked, destroying nothing:
    /// again, to the same effect.
    Set,
    /// Sets something to what is asked, what was there replaced or
    /// ended: again, to the same effect.
    Replace,
    /// Acts as a person at the keyboard would, or ends something: any
    /// effect, again any again. MCP's default for a tool that writes.
    Act,
}

/// A tool's title and kind, and whether it reaches other machines (the
/// mesh, a fleet).
fn about(name: &str) -> (&'static str, Kind, bool) {
    use Kind::{Act, Add, Read, Replace, Set};
    match name {
        "session_overview" => ("Session overview", Read, false),
        "list_sessions" => ("List sessions", Read, false),
        "start_session" => ("Start a session", Add, false),
        "kill_session" => ("Kill a session", Act, false),
        "list_panes" => ("List panes", Read, false),
        "read_pane" => ("Read a pane", Read, false),
        "run_shell_command" => ("Run a shell command", Act, false),
        "type_text" => ("Type text", Act, false),
        "press_keys" => ("Press keys", Act, false),
        "wait_for" => ("Wait for output", Read, false),
        "open_pane" => ("Open a pane", Add, false),
        "focus_pane" => ("Focus a pane", Set, false),
        "close_pane" => ("Close a pane", Act, false),
        "run_command" => ("Run an imux command", Act, false),
        "list_methods" => ("List methods", Read, false),
        "call_method" => ("Call a method", Act, false),
        "list_services" => ("List services", Read, false),
        "start_service" => ("Start a service", Set, false),
        "stop_service" => ("Stop a service", Replace, false),
        "mesh_status" => ("Mesh status", Read, true),
        "mesh_join" => ("Join a mesh network", Replace, true),
        "mesh_leave" => ("Leave the mesh network", Replace, true),
        "mesh_call" => ("Call a method on a mesh node", Act, true),
        // Refused where something is there already, unless told to force.
        "mesh_copy" => ("Copy files over the mesh", Act, true),
        "mesh_transfers" => ("Files on their way", Read, true),
        "mesh_forward" => ("Forward a port over the mesh", Add, true),
        "mesh_proxy" => ("Proxy into the mesh", Add, true),
        "list_channels" => ("List context channels", Read, false),
        "broadcast_context" => ("Broadcast a context", Replace, false),
        "raise_intent" => ("Raise an intent", Act, false),
        "intent_result" => ("An intent's result", Read, false),
        "mesh_run" => ("Run a command on a mesh node", Act, true),
        "spawn_agent" => ("Spawn an agent", Add, false),
        "list_agents" => ("List agents", Read, false),
        "read_agent" => ("Read an agent", Read, false),
        "answer_agent" => ("Answer an agent", Act, false),
        "stop_agent" => ("Stop an agent", Replace, false),
        "agent_result" => ("An agent's result", Read, false),
        "remove_agent" => ("Remove an agent", Act, false),
        "perf_graph" => ("Performance graph", Read, false),
        "perf_hot" => ("Slowest spans", Read, false),
        "perf_compare" => ("Compare performance", Read, false),
        "search_notes" => ("Search notes", Read, false),
        "read_note" => ("Read a note", Read, false),
        // Without an id, a new note each time.
        "save_note" => ("Save a note", Act, false),
        "chat_send" => ("Send to the chat", Add, true),
        "chat_read" => ("Read the chat", Read, false),
        "chat_who" => ("Who is in the chat", Read, false),
        "input_history" => ("Input history", Read, false),
        "list_actions" => ("List the scripts' actions", Read, false),
        // An action runs whatever its scripts do.
        "trigger_action" => ("Trigger a script's action", Act, false),
        _ => ("", Act, false),
    }
}

/// `tool` with its title and annotations, as MCP describes them: a tool
/// that may change anything is said to be destructive (MCP's default),
/// only one that adds or sets without ending anything is not.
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
        "destructiveHint": matches!(kind, Kind::Act | Kind::Replace),
        "idempotentHint": matches!(kind, Kind::Read | Kind::Set | Kind::Replace),
        "openWorldHint": open,
    });
    tool
}

/// The most characters an answer's text holds: more is cut, said so.
const MOST_TEXT: usize = 60_000;

/// A tool's answer as MCP carries it: its text (cut to [`MOST_TEXT`]),
/// and when it is JSON, the same as structured content (an object: an
/// array is given as `items`). A JSON answer too long is fitted
/// ([`fit`]), never cut as text: it stays JSON, and its text and its
/// structured content each within [`MOST_TEXT`]. Its lists are taken to
/// hold their newest last (logs, output): [`result_newest_first`] for
/// an answer whose lists hold their newest first.
pub(super) fn result(text: String, error: bool) -> Value {
    answer(text, error, false)
}

/// [`result`] for an answer whose lists hold their newest first (the
/// input history, the notes): when too long, their last (oldest) items
/// are dropped, not their first.
pub(super) fn result_newest_first(text: String, error: bool) -> Value {
    answer(text, error, true)
}

/// [`result`], its lists' newest first when `newest_first`.
fn answer(text: String, error: bool, newest_first: bool) -> Value {
    let parsed = (!error)
        .then(|| serde_json::from_str::<Value>(&text).ok())
        .flatten()
        .filter(|value| value.is_object() || value.is_array());
    let (text, structured) = match parsed {
        Some(mut value) => {
            // An array is given as `{"items":…}`: room left for that.
            let most = if value.is_array() {
                MOST_TEXT - r#"{"items":}"#.len()
            } else {
                MOST_TEXT
            };
            fit(&mut value, most, newest_first);
            let text = value.to_string();
            let structured = match value {
                Value::Array(_) => json!({ "items": value }),
                value => value,
            };
            (text, Some(structured))
        }
        None => (text, None),
    };
    let text = cut(text);
    let mut result = json!({ "content": [{ "type": "text", "text": text }], "isError": error });
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

/// How many characters `c` is written in, in a JSON string.
pub(super) const fn written(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        _ => 1,
    }
}

/// How many characters `value` is written in, as JSON.
fn length(value: &Value) -> usize {
    value.to_string().chars().count()
}

/// `value` made to be written in `most` characters, still JSON: its
/// longest texts cut first, their ends kept, said so in each; then, if
/// it is still too long, the oldest items of its lists of the most items
/// dropped, said so in a text where they were: the first items (logs and
/// output keep their newest last), or the last when `newest_first`; at
/// worst, said too long to give.
fn fit(value: &mut Value, most: usize, newest_first: bool) {
    /// The texts and lists of `value`: a pointer to each, and how many
    /// characters a text is written in, how many items a list holds.
    fn parts(
        value: &Value,
        at: &str,
        texts: &mut Vec<(String, usize)>,
        lists: &mut Vec<(String, usize)>,
    ) {
        match value {
            Value::String(text) => {
                texts.push((at.to_owned(), text.chars().map(written).sum::<usize>() + 2));
            }
            Value::Array(items) => {
                lists.push((at.to_owned(), items.len()));
                for (index, item) in items.iter().enumerate() {
                    parts(item, &format!("{at}/{index}"), texts, lists);
                }
            }
            Value::Object(fields) => {
                for (key, item) in fields {
                    let key = key.replace('~', "~0").replace('/', "~1");
                    parts(item, &format!("{at}/{key}"), texts, lists);
                }
            }
            _ => {}
        }
    }
    if length(value) <= most {
        return;
    }
    let (mut texts, mut lists) = (Vec::new(), Vec::new());
    parts(value, "", &mut texts, &mut lists);
    texts.sort_by_key(|(_, length)| std::cmp::Reverse(*length));
    // Its length kept as each text is cut, by what the cut saved: the
    // whole never written again for each (thousands of texts cut).
    let mut total = length(value);
    for (at, size) in texts {
        let over = total.saturating_sub(most);
        if over == 0 || size < 200 {
            break;
        }
        let Some(Value::String(text)) = value.pointer_mut(&at) else {
            continue;
        };
        // Characters dropped from its start until what they were written
        // in makes up for the excess and the note said instead.
        let (mut dropped, mut gone) = (0, 0);
        for c in text.chars() {
            if gone >= over + 80 {
                break;
            }
            gone += written(c);
            dropped += 1;
        }
        let kept: String = text.chars().skip(dropped).collect();
        *text = format!("[{dropped} earlier characters cut: ask for less]\n{kept}");
        let now = text.chars().map(written).sum::<usize>() + 2;
        total = total.saturating_sub(size).saturating_add(now);
    }
    // Lists, those of the most items first (where an answer's bulk is,
    // not the list of one that holds it): their oldest items dropped.
    lists.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    for (at, _) in lists {
        let over = length(value).saturating_sub(most);
        if over == 0 {
            return;
        }
        let Some(Value::Array(items)) = value.pointer_mut(&at) else {
            continue;
        };
        let (mut dropped, mut gone) = (0, 0);
        let oldest: Box<dyn Iterator<Item = &Value>> = if newest_first {
            Box::new(items.iter().rev())
        } else {
            Box::new(items.iter())
        };
        for item in oldest {
            if gone >= over + 80 {
                break;
            }
            gone += length(item) + 1;
            dropped += 1;
        }
        if newest_first {
            items.truncate(items.len() - dropped);
            items.push(json!(format!("[{dropped} older items cut: ask for less]")));
        } else {
            items.drain(..dropped);
            items.insert(
                0,
                json!(format!("[{dropped} earlier items cut: ask for less]")),
            );
        }
    }
    if length(value) > most {
        *value = json!({
            "cut": format!("an answer too long to give ({} characters): ask for less", length(value)),
        });
    }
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
                // Intermediates (`(`, `)`, `#`…), then the final byte: a
                // character set chosen (`ESC ( B`, as `tput sgr0` writes),
                // all of it dropped, never its last byte left as text.
                Some(' '..='/') => {
                    while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                    chars.next();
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
    fn every_tool_says_what_it_is() {
        for tool in crate::mcp::tools() {
            let tool = annotated(tool);
            assert!(tool["title"].is_string(), "{}", tool["name"]);
        }
    }

    #[test]
    fn tools_say_what_they_are() {
        let tool = annotated(json!({ "name": "close_pane" }));
        assert_eq!(tool["annotations"]["destructiveHint"], true);
        assert_eq!(tool["annotations"]["readOnlyHint"], false);
        let tool = annotated(json!({ "name": "read_pane" }));
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert_eq!(
            annotated(json!({ "name": "list_actions" }))["annotations"]["readOnlyHint"],
            true
        );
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
        // A character set chosen, as `tput sgr0` writes it: all of it.
        assert_eq!(plain("\x1b(B\x1b[mhello\x1b)0x\x1b#8!"), "hellox!");
        // Too long in its texts: they are cut, the JSON stays whole.
        let long = json!({ "pane": 2, "done": true, "output": "y".repeat(3 * MOST_TEXT) });
        let answer = result(long.to_string(), false);
        let text = answer["content"][0]["text"].as_str().unwrap_or("");
        let again: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        assert_eq!(again["pane"], 2, "still JSON");
        assert!(text.chars().count() <= MOST_TEXT);
        assert_eq!(answer["structuredContent"]["done"], true);
        assert!(
            again["output"]
                .as_str()
                .is_some_and(|output| output.starts_with('[') && output.ends_with('y'))
        );
    }

    #[test]
    fn a_tool_that_may_change_anything_is_destructive() {
        for name in [
            "run_shell_command",
            "type_text",
            "call_method",
            "mesh_join",
            "save_note",
            "trigger_action",
        ] {
            assert_eq!(
                annotated(json!({ "name": name }))["annotations"]["destructiveHint"],
                true,
                "{name}"
            );
        }
        for name in ["open_pane", "start_service", "chat_send"] {
            assert_eq!(
                annotated(json!({ "name": name }))["annotations"]["destructiveHint"],
                false,
                "{name}"
            );
        }
    }

    #[test]
    fn many_long_texts_are_cut_at_once_and_fit() {
        // Thousands of long texts: each cut counted, never the whole
        // answer written again for each (minutes, once).
        let items: Vec<Value> = (0..3000)
            .map(|i| json!({"text": format!("{i:05}{}", "x\"".repeat(2000))}))
            .collect();
        let began = std::time::Instant::now();
        let r = result(Value::Array(items).to_string(), false);
        assert!(
            began.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        assert!(r["structuredContent"].to_string().chars().count() <= MOST_TEXT);
    }

    #[test]
    fn many_short_texts_still_fit_as_json() {
        let items: Vec<Value> = (0..8000)
            .map(|i| json!({"line": format!("message number {i:05}")}))
            .collect();
        let r = result(Value::Array(items).to_string(), false);
        let text = r["content"][0]["text"].as_str().unwrap_or("");
        let again: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        assert!(again.is_array(), "still JSON");
        assert!(r["structuredContent"].to_string().chars().count() <= MOST_TEXT);
        // The newest kept, the cut said first.
        assert_eq!(
            again[again.as_array().map_or(0, Vec::len) - 1]["line"],
            "message number 07999"
        );
        assert!(
            again[0]
                .as_str()
                .is_some_and(|note| note.contains("earlier items cut"))
        );
        // A list in a list of one: the inner one's items dropped.
        let lines: Vec<Value> = (0..8000).map(|i| json!(format!("line {i:05}"))).collect();
        let r = result(json!([{ "pane": 1, "lines": lines }]).to_string(), false);
        assert_eq!(r["structuredContent"]["items"][0]["pane"], 1);
        assert!(r["structuredContent"].to_string().chars().count() <= MOST_TEXT);
    }

    #[test]
    fn a_list_newest_first_loses_its_oldest() {
        let v = json!({"entries": (0..2000).rev().map(|i| json!({"id": i, "text": "x".repeat(20)})).collect::<Vec<_>>()});
        let r = result_newest_first(v.to_string(), false);
        assert!(r["structuredContent"].to_string().chars().count() <= MOST_TEXT);
        let entries = r["structuredContent"]["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(entries[0]["id"], 1999, "the newest kept");
        assert_eq!(entries[1]["id"], 1998);
        let kept = entries.len() - 1;
        assert_eq!(entries[kept - 1]["id"], 2000 - kept);
        assert_eq!(
            entries[kept],
            json!(format!("[{} older items cut: ask for less]", 2000 - kept))
        );
        // The same list oldest first: its first (oldest) items cut.
        let v = json!({"entries": (0..2000).map(|i| json!({"id": i, "text": "x".repeat(20)})).collect::<Vec<_>>()});
        let r = result(v.to_string(), false);
        let entries = r["structuredContent"]["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(entries[entries.len() - 1]["id"], 1999);
    }

    #[test]
    fn texts_written_escaped_are_cut_by_what_they_are_written_in() {
        for c in (0..0x80u8).map(char::from) {
            let json = Value::String(c.to_string()).to_string();
            assert_eq!(written(c), json.chars().count() - 2, "{c:?}");
        }
        let answer = result(
            json!({ "output": "\u{1}".repeat(30_000) }).to_string(),
            false,
        );
        let output = answer["structuredContent"]["output"].as_str().unwrap_or("");
        assert!(output.ends_with('\u{1}'), "its end kept");
        let kept = output.chars().filter(|c| *c == '\u{1}').count();
        assert!(kept > 9_000, "only {kept} kept");
        assert!(
            answer["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .chars()
                .count()
                <= MOST_TEXT
        );
    }

    #[test]
    fn saving_a_note_again_saves_another() {
        let tool = annotated(json!({ "name": "save_note" }));
        assert_eq!(tool["annotations"]["idempotentHint"], false);
    }
}
