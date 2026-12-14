//! JSON, which imux answers in, as nu's values, and nu's values as JSON.

use nu_protocol::{LabeledError, Record, Span, Value};

/// `json` as a nu value: objects records (their keys in order), arrays
/// lists, numbers ints where they are whole and fit, else floats.
pub(crate) fn to_nu(json: serde_json::Value, span: Span) -> Value {
    match json {
        serde_json::Value::Null => Value::nothing(span),
        serde_json::Value::Bool(b) => Value::bool(b, span),
        serde_json::Value::Number(n) => match n.as_i64() {
            Some(i) => Value::int(i, span),
            None => Value::float(n.as_f64().unwrap_or(f64::NAN), span),
        },
        serde_json::Value::String(s) => Value::string(s, span),
        serde_json::Value::Array(items) => Value::list(
            items.into_iter().map(|item| to_nu(item, span)).collect(),
            span,
        ),
        serde_json::Value::Object(fields) => {
            let mut record = Record::with_capacity(fields.len());
            for (key, value) in fields {
                record.push(key, to_nu(value, span));
            }
            Value::record(record, span)
        }
    }
}

/// `value` as JSON, for a method's parameters or a message: records,
/// lists, text, numbers, booleans and nothing; a filesize, a duration or
/// a date as nu writes it (text). Anything else (a closure, binary) is
/// refused, said at its place.
pub(crate) fn from_nu(value: &Value) -> Result<serde_json::Value, LabeledError> {
    Ok(match value {
        Value::Nothing { .. } => serde_json::Value::Null,
        Value::Bool { val, .. } => serde_json::Value::Bool(*val),
        Value::Int { val, .. } => serde_json::Value::from(*val),
        Value::Float { val, .. } => serde_json::Number::from_f64(*val)
            .map_or(serde_json::Value::Null, serde_json::Value::Number),
        Value::String { val, .. } | Value::Glob { val, .. } => {
            serde_json::Value::String(val.clone())
        }
        Value::Filesize { .. } | Value::Duration { .. } | Value::Date { .. } => {
            serde_json::Value::String(value.to_abbreviated_string(&nu_protocol::Config::default()))
        }
        Value::List { vals, .. } => {
            serde_json::Value::Array(vals.iter().map(from_nu).collect::<Result<_, _>>()?)
        }
        Value::Record { val, .. } => {
            let mut object = serde_json::Map::new();
            for (key, value) in val.iter() {
                object.insert(key.clone(), from_nu(value)?);
            }
            serde_json::Value::Object(object)
        }
        other => {
            return Err(
                LabeledError::new(format!("a {} has no JSON form", other.get_type()))
                    .with_label("this value", other.span()),
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn json_goes_to_nu_and_back_the_same() {
        let span = Span::test_data();
        let given = json!({"pane": 3, "title": "build", "share": 0.5,
                           "views": ["a", "b"], "status": {"exit": null, "ok": true}});
        let value = to_nu(given.clone(), span);
        let Value::Record { val, .. } = &value else {
            panic!("a record: {value:?}");
        };
        let keys: Vec<&String> = val.columns().collect();
        assert_eq!(
            keys,
            ["pane", "title", "share", "views", "status"],
            "in order"
        );
        assert!(matches!(val.get("pane"), Some(Value::Int { val: 3, .. })));
        assert_eq!(from_nu(&value).ok(), Some(given));
    }

    #[test]
    fn a_value_with_no_json_form_is_refused() {
        let binary = Value::binary(vec![1, 2], Span::test_data());
        assert!(from_nu(&binary).is_err());
    }
}
