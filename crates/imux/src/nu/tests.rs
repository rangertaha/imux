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
