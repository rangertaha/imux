use serde_json::{Value, json};

use super::{Fed, LONGEST_LINE, Partial, TablePane, Unended, read_lines};

fn read(line: Option<&Result<Value, String>>) -> Value {
    match line {
        Some(Ok(value)) => value.clone(),
        other => panic!("a line read: {other:?}"),
    }
}

#[test]
fn lines_are_read_whole_across_writes_and_one_not_json_is_said_not_lost() {
    let mut partial = Unended::default();
    assert_eq!(
        read_lines(&mut partial, br#"{"rows": [{"key": "a","#),
        Vec::new(),
        "half a line waits"
    );
    let lines = read_lines(
        &mut partial,
        b" \"x\": 1}]}\n\nnot json\n{\"title\": \"T\"}\n",
    );
    assert_eq!(lines.len(), 3, "the empty line skipped: {lines:?}");
    assert_eq!(read(lines.first())["rows"][0]["x"], 1);
    assert!(lines[1].as_ref().is_err_and(|why| why.contains("not JSON")));
    assert_eq!(read(lines.get(2))["title"], "T");
    assert_eq!(partial, Unended::default());
}

#[test]
fn a_line_too_long_is_dropped_and_said_and_the_next_reads() {
    let mut partial = Unended::default();
    let chunk = vec![b'x'; 1 << 20];
    let mut lines = Vec::new();
    for _ in 0..=(LONGEST_LINE >> 20) + 5 {
        lines.extend(read_lines(&mut partial, &chunk));
    }
    lines.extend(read_lines(&mut partial, b"\n{\"title\": \"after\"}\n"));
    assert_eq!(lines.len(), 2, "said once: {lines:?}");
    assert!(
        lines
            .first()
            .is_some_and(|line| line.as_ref().is_err_and(|why| why.contains("MiB"))),
        "{:?}",
        lines.first()
    );
    assert_eq!(read(lines.last())["title"], "after");
    assert!(partial.bytes.len() <= LONGEST_LINE, "nothing kept growing");
}

#[test]
fn two_sources_writing_at_once_each_have_their_lines_read_whole() {
    let mut partial = Partial::default();
    // Source 1's line cut where its chunk ended, source 2's whole line
    // between its halves.
    assert_eq!(partial.read(1, br#"{"title": "#), Vec::new(), "half waits");
    let between = partial.read(2, b"{\"status\": \"busy\"}\n");
    assert_eq!(between.len(), 1, "{between:?}");
    assert_eq!(read(between.first())["status"], "busy");
    let rest = partial.read(1, b"\"T\"}\n");
    assert_eq!(rest.len(), 1, "{rest:?}");
    assert_eq!(read(rest.first())["title"], "T");
    assert_eq!(partial.waiting(), 0, "nothing kept once each line ended");
}

#[test]
fn a_source_gone_mid_line_leaves_nothing_for_the_next() {
    let mut partial = Partial::default();
    assert_eq!(partial.read(1, br#"{"title": "half"#), Vec::new());
    partial.ended(1);
    assert_eq!(partial.waiting(), 0, "its half line dropped");
    let next = partial.read(2, b"{\"title\": \"whole\"}\n");
    assert_eq!(read(next.first())["title"], "whole");
}

#[test]
fn a_chunk_s_lines_are_counted_and_the_last_refused_is_said() {
    let (mut fed, _changes) = Fed::new();
    fed.apply(vec![
        Ok(json!({"schema": {"columns": ["a"]}})),
        Err("a line is not JSON: x".to_owned()),
        Ok(json!({"rows": [{"key": "r", "a": 1}]})),
        Ok(json!({"nothing": 1})),
        Ok(json!({"upsert": [{"key": "s", "a": 2}]})),
    ]);
    assert_eq!(fed.lines, 5);
    assert!(
        fed.rows.text().ends_with("1\n2"),
        "the lines after one refused taken: {}",
        fed.rows.text()
    );
    assert!(
        fed.last_error
            .as_deref()
            .is_some_and(|why| why.starts_with("nothing a table takes")),
        "{:?}",
        fed.last_error
    );
    fed.apply(vec![Ok(json!({"status": "ok"}))]);
    assert!(fed.last_error.is_some(), "kept till another is refused");
}

/// A source chosen with the mouse in the table already focused: gone to,
/// as with a key.
#[test]
fn what_the_mouse_chose_in_a_focused_table_is_asked_of_the_session() {
    use i3tui_tiles::{Component as _, Outcome};
    let shell = std::sync::Arc::new(crate::shell::Shell::default());
    let mut pane = TablePane::new(None, &shell);
    pane.senders.1 = vec![std::sync::Arc::new(crate::streams::senders::Sender {
        pid: 1,
        name: "prices".to_owned(),
        by: None,
        script: None,
        terminal: Some(7),
    })];
    let chosen = json!({"event": "source", "value": 0, "state": "go"});
    pane.table.told.borrow_mut().push(chosen);
    let went = pane.asked();
    assert!(
        matches!(&went, Outcome::Host(line) if line == "reveal terminal:7"),
        "{went:?}"
    );
    let again = pane.asked();
    assert!(matches!(again, Outcome::Handled), "asked once: {again:?}");
}

#[test]
fn a_table_with_a_time_is_read_newest_first_as_it_is_drawn() {
    let (mut rows, _changes) = super::view::Rows::new();
    let lines = [
        json!({"schema": {"title": "T", "columns": [{"key": "time"}, {"key": "Last price"}]}}),
        json!({"rows": [{"time": "09:30", "Last price": 1}, {"time": "09:31", "Last price": 2}]}),
    ];
    for line in lines {
        assert_eq!(rows.apply(line, "09:32"), Ok(()));
    }
    let text = rows.text();
    assert!(text.ends_with("09:31\t2\n09:30\t1"), "{text}");
    assert_eq!(rows.model.sort(), None, "none chosen, none kept");
}
