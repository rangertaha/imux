use serde_json::json;

use super::engine::{decoded, field, said};
use super::{Shown, context_of, default_actions, shown_of};

#[test]
fn a_nuon_records_fields_read_past_dates_quotes_and_nesting() {
    let record = r#"{cwd:"/tmp/a, b",history_index:3,timestamp:2026-12-13T06:40:20.33+00:00,output:"\"/tmp\""}"#;
    assert_eq!(field(record, "cwd").as_deref(), Some("/tmp/a, b"));
    assert_eq!(field(record, "history_index").as_deref(), Some("3"));
    assert_eq!(
        field(record, "timestamp").as_deref(),
        Some("2026-12-13T06:40:20.33+00:00")
    );
    assert_eq!(field(record, "output").as_deref(), Some(r#""/tmp""#));
    assert_eq!(
        field(r"{cwd:/tmp,history_index:2}", "cwd").as_deref(),
        Some("/tmp")
    );
    assert_eq!(field(record, "missing"), None);
}

#[test]
fn a_value_comes_back_as_base64_in_a_quoted_string() {
    // `[{"name":"a"}]`, as `to json --raw | encode base64` answers it.
    let record = r#"{cwd:/tmp,history_index:1,output:"\"W3sibmFtZSI6ImEifV0=\""}"#;
    assert_eq!(decoded(record).as_deref(), Some(r#"[{"name":"a"}]"#));
}

#[test]
fn an_error_says_its_message_and_its_first_labels_text() {
    let unsupported = r#"{code:"nu::shell::unsupported_input",msg:"Unsupported input",labels:[[text,span,line,column];["closures are not deserializable","to json",1,12]]}"#;
    assert_eq!(
        said(unsupported),
        "Unsupported input: closures are not deserializable"
    );
    let made =
        r#"{code:"nu::shell::error",msg:boom,labels:[[span,line,column];["{msg: boom}",1,12]]}"#;
    assert_eq!(said(made), "boom");
    assert_eq!(said("not a record"), "not a record");
}

#[test]
fn records_are_a_table_a_record_is_names_and_values_text_is_lines() {
    let actions = default_actions();
    let Shown::Table(mut table) = shown_of(
        json!([{"name": "a", "size": 3}, {"name": "b", "size": 10, "extra": {"x": 1}}]),
        &actions,
    ) else {
        panic!("records are a table");
    };
    let text = table.rows.text();
    assert!(text.starts_with("name\tsize\textra\n"), "{text}");
    assert!(text.contains("b\t10\t{\"x\":1}"), "{text}");
    let Shown::Table(mut pairs) = shown_of(json!({"user": "me", "uid": 1000}), &actions) else {
        panic!("a record is a table");
    };
    let text = pairs.rows.text();
    assert!(text.starts_with("name\tvalue\n"), "{text}");
    let Shown::Text(lines) = shown_of(json!("one\ntwo\n"), &actions) else {
        panic!("text is lines");
    };
    assert_eq!(lines, vec!["one".to_owned(), "two".to_owned()]);
    assert!(matches!(shown_of(json!([]), &actions), Shown::Nothing));
    assert!(matches!(
        shown_of(serde_json::Value::Null, &actions),
        Shown::Nothing
    ));
}

#[test]
fn a_rows_context_is_its_own_an_instrument_or_the_row() {
    let own = json!({"type": "fdc3.contact", "id": {"email": "a@b.c"}});
    assert_eq!(context_of(&own), own);
    assert_eq!(
        context_of(&json!({"symbol": "AAPL", "name": "Apple", "price": 1})),
        json!({"type": "fdc3.instrument", "id": {"ticker": "AAPL"}, "name": "Apple"})
    );
    assert_eq!(
        context_of(&json!({"pid": 4})),
        json!({"type": "nushell.row", "row": {"pid": 4}})
    );
}

#[test]
fn a_date_is_shown_to_the_second_and_other_text_as_it_is() {
    for (said, shown) in [
        (
            "2026-12-19T13:32:54.710892711-05:00",
            "2026-12-19 13:32:54 -05:00",
        ),
        ("2026-12-19T13:32:54+00:00", "2026-12-19 13:32:54 +00:00"),
        ("2026-12-19T13:32:54Z", "2026-12-19 13:32:54 Z"),
    ] {
        assert_eq!(super::cell(&json!(said)), json!(shown));
    }
    for text in [
        "",
        "2026-12-19",
        "2026-12-19T13:32:54",
        "2026-12-19T13:32:54Z and more",
        "2026-12-19T13:32:5é.7Z",
        "eleven bytéT13:32:54Z",
    ] {
        assert_eq!(super::cell(&json!(text)), json!(text));
    }
}

/// Lines run in a real `nu`, when there is one that speaks MCP.
#[cfg(unix)]
#[test]
fn a_big_value_comes_whole_and_a_closed_pane_runs_nothing_more() {
    use super::engine::{Done, Engine, Job};
    use std::time::{Duration, Instant};
    let speaks = std::process::Command::new("nu")
        .arg("--help")
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("--mcp"));
    if !speaks {
        return;
    }
    let (told, done) = std::sync::mpsc::channel();
    let engine = Engine::start(None, Vec::new, move |finished| {
        let _ = told.send(finished);
    });
    let send = |block, line: &str| {
        let job = Job {
            block,
            line: line.to_owned(),
            context: None,
            width: 80,
        };
        assert_eq!(engine.send(job), Ok(()));
    };
    let next = || done.recv_timeout(Duration::from_secs(20)).map(|f| f.done);
    send(
        1,
        "let kept = 7; 1..3000 | each {|i| {a: $i, b: 'xxxxxxxx'}}",
    );
    let rows = match next() {
        Ok(Done::Value(value)) => value.as_array().map(Vec::len),
        other => panic!("{other:?}"),
    };
    assert_eq!(rows, Some(3000));
    send(2, "$kept");
    assert_eq!(next(), Ok(Done::Value(json!(7))));
    // One running, one after it: neither goes on once it is closed.
    let mark = std::env::temp_dir().join(format!("imux-nu-{}", std::process::id()));
    let _ = std::fs::remove_file(&mark);
    let pid = mark.with_extension("pid");
    send(
        3,
        &format!("^sh -c 'echo $$ > {}; exec sleep 62'", pid.display()),
    );
    send(4, &format!("'ran' | save {}", mark.display()));
    let since = Instant::now();
    let running = loop {
        let said = std::fs::read_to_string(&pid).unwrap_or_default();
        if let Ok(pid) = said.trim().parse::<u32>() {
            break pid;
        }
        assert!(since.elapsed() < Duration::from_secs(20), "it starts");
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(engine);
    let since = Instant::now();
    while imux_kernel::process::runs(running) == Some(true) {
        assert!(since.elapsed() < Duration::from_secs(10), "it is stopped");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The thread over: its sender dropped.
    while done.recv_timeout(Duration::from_secs(20)).is_ok() {}
    assert!(!mark.exists(), "the line after it is not run");
    let _ = std::fs::remove_file(&pid);
}

/// A program that will not end by itself is stopped before the session
/// is over, and what it says too big to take is not the next line's.
#[cfg(unix)]
#[test]
fn a_line_stopped_and_an_answer_too_big_leave_the_next_line_alone() {
    use super::engine::{Done, Engine, Job};
    use std::time::{Duration, Instant};
    let speaks = std::process::Command::new("nu")
        .arg("--help")
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("--mcp"));
    if !speaks {
        return;
    }
    let (told, done) = std::sync::mpsc::channel();
    let engine = Engine::start(None, Vec::new, move |finished| {
        let _ = told.send(finished);
    });
    let send = |block, line: String| {
        let job = Job {
            block,
            line,
            context: None,
            width: 80,
        };
        assert_eq!(engine.send(job), Ok(()));
    };
    let next = || done.recv_timeout(Duration::from_secs(60)).map(|f| f.done);
    send(1, "'' | fill -c x -w 80000000".to_owned());
    assert!(matches!(next(), Ok(Done::Failed(_))));
    send(2, "7".to_owned());
    assert_eq!(next(), Ok(Done::Value(json!(7))));
    assert!(!engine.running());
    let pid = std::env::temp_dir().join(format!("imux-nu-stop-{}", std::process::id()));
    let _ = std::fs::remove_file(&pid);
    send(
        3,
        format!(
            "^sh -c 'trap \"\" TERM; echo $$ > {}; while :; do sleep 1; done'",
            pid.display()
        ),
    );
    let since = Instant::now();
    let running = loop {
        let said = std::fs::read_to_string(&pid).unwrap_or_default();
        if let Ok(pid) = said.trim().parse::<u32>() {
            break pid;
        }
        assert!(since.elapsed() < Duration::from_secs(20), "it starts");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(engine.running());
    engine.interrupt();
    assert!(matches!(next(), Ok(Done::Failed(_))));
    imux_kernel::process::trees_stopped();
    let since = Instant::now();
    while imux_kernel::process::runs(running) == Some(true) {
        assert!(since.elapsed() < Duration::from_secs(1), "it is killed");
        std::thread::sleep(Duration::from_millis(20));
    }
    send(4, "8".to_owned());
    assert_eq!(next(), Ok(Done::Value(json!(8))));
    let _ = std::fs::remove_file(&pid);
}

/// A `time` column makes a feed's table newest first: a value's rows stay
/// as the line sorted them, drawn and read.
#[test]
fn a_value_with_a_time_keeps_the_order_it_came_in() {
    let list = json!([{"time": "09:31", "price": 1}, {"time": "09:32", "price": 2}, {"time": "09:30", "price": 3}]);
    let Shown::Table(mut table) = shown_of(list, &default_actions()) else {
        panic!("records are a table");
    };
    let text = table.rows.text();
    assert_eq!(text, "time\tprice\n09:31\t1\n09:32\t2\n09:30\t3");
    assert_eq!(table.rows.model.time_field(), None, "nor as it is drawn");
}
