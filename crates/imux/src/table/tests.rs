use serde_json::Value;

use super::{LONGEST_LINE, read_lines};

fn read(line: Option<&Result<Value, String>>) -> Value {
    match line {
        Some(Ok(value)) => value.clone(),
        other => panic!("a line read: {other:?}"),
    }
}

#[test]
fn lines_are_read_whole_across_writes_and_one_not_json_is_said_not_lost() {
    let mut partial = Vec::new();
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
    assert_eq!(partial, Vec::<u8>::new());
}

#[test]
fn a_line_too_long_is_dropped_and_said_and_the_next_reads() {
    let mut partial = Vec::new();
    let chunk = vec![b'x'; 1 << 20];
    let mut lines = Vec::new();
    for _ in 0..=(LONGEST_LINE >> 20) {
        lines.extend(read_lines(&mut partial, &chunk));
    }
    lines.extend(read_lines(&mut partial, b"\n{\"title\": \"after\"}\n"));
    assert!(
        lines
            .first()
            .is_some_and(|line| line.as_ref().is_err_and(|why| why.contains("MiB"))),
        "{:?}",
        lines.first()
    );
    assert_eq!(read(lines.last())["title"], "after");
    assert!(partial.len() <= LONGEST_LINE, "nothing kept growing");
}
