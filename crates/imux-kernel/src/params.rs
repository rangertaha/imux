//! A method's parameters read one way by the session and every
//! extension: a value given as the wrong type is an error, never taken
//! for one not given.

use serde_json::Value;

/// A pane's number given as `value`: none when it is not given (the
/// focused pane, mostly); an error, not the focused pane or every pane,
/// when it is not a pane's number (`"2"`, `-1`, `2.5`, past `u32`).
pub fn pane(value: Option<&Value>) -> Result<Option<u32>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(given) => given
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| format!("a pane is a number, not {given}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_pane_not_given_as_a_number_is_an_error() {
        assert_eq!(pane(None), Ok(None));
        assert_eq!(pane(Some(&Value::Null)), Ok(None));
        assert_eq!(pane(Some(&json!(3))), Ok(Some(3)));
        for wrong in [
            json!("3"),
            json!(-1),
            json!(2.5),
            json!(u64::MAX),
            json!([3]),
        ] {
            assert!(pane(Some(&wrong)).is_err(), "{wrong}");
        }
    }
}
