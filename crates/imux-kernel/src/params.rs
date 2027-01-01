//! A method's parameters read one way by the session and every
//! extension: a value given as the wrong type is an error, never taken
//! for one not given (a `cwd` sent as an object is not "no folder", a
//! word that is not text not dropped from a command).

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

/// What `params[key]` holds, read by `read`: none when it is not given
/// (or null); an error naming the key when it is the wrong type, said
/// to be `what`. The one way a parameter of a type of its own (a size,
/// say) is read: never a value of the wrong type taken as none.
pub fn given<T>(
    params: &Value,
    key: &str,
    what: &str,
    read: impl FnOnce(&Value) -> Option<T>,
) -> Result<Option<T>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => read(value).map(Some).ok_or_else(|| match value {
            // A list of text with a number in it is a list all the same.
            Value::Array(_) | Value::Object(_) if what.starts_with(kind(value)) => {
                format!("\"{key}\" is {what}, all of it")
            }
            // A number all the same, not one it takes.
            Value::Number(_) if what.contains("number") => format!("\"{key}\" is {what}"),
            _ => format!("\"{key}\" is {what}, not {}", kind(value)),
        }),
    }
}

/// What kind of JSON `value` is: said in place of the value itself,
/// which may be a secret, or long.
fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// Text at `key`.
pub fn text(params: &Value, key: &str) -> Result<Option<String>, String> {
    given(params, key, "text", |value| {
        value.as_str().map(str::to_owned)
    })
}

/// A yes or no at `key`, no when not given.
pub fn flag(params: &Value, key: &str) -> Result<bool, String> {
    flag_or(params, key, false)
}

/// A yes or no at `key`, `default` when not given.
pub fn flag_or(params: &Value, key: &str, default: bool) -> Result<bool, String> {
    Ok(given(params, key, "true or false", Value::as_bool)?.unwrap_or(default))
}

/// A yes or no at `key`, none when not given (the settings decide).
pub fn maybe(params: &Value, key: &str) -> Result<Option<bool>, String> {
    given(params, key, "true or false", Value::as_bool)
}

/// A whole number at `key`.
pub fn count(params: &Value, key: &str) -> Result<Option<u64>, String> {
    given(params, key, "a whole number of 0 or more", Value::as_u64)
}

/// How many results at `key` a reply holds: `default` when not given,
/// an error past `most` (each result is read into memory: a caller's
/// number never decides how much). The one way a method reads a limit.
pub fn limit(params: &Value, key: &str, default: usize, most: usize) -> Result<usize, String> {
    match count(params, key)? {
        None => Ok(default),
        Some(n) => usize::try_from(n)
            .ok()
            .filter(|n| *n <= most)
            .ok_or_else(|| format!("\"{key}\" is at most {most}, not {n}")),
    }
}

/// A list of words at `key`, none when not given: every one text.
pub fn words(params: &Value, key: &str) -> Result<Vec<String>, String> {
    Ok(given(params, key, "a list of text", |value| {
        value
            .as_array()?
            .iter()
            .map(|word| word.as_str().map(str::to_owned))
            .collect()
    })?
    .unwrap_or_default())
}

/// Names to text at `key` (an environment), none when not given: every
/// value text.
pub fn names(params: &Value, key: &str) -> Result<Vec<(String, String)>, String> {
    Ok(given(params, key, "an object of text", |value| {
        value
            .as_object()?
            .iter()
            .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
            .collect()
    })?
    .unwrap_or_default())
}

/// [`names`] of an environment: a name a program could not look up (empty,
/// with `=` or NUL in it), or a value with NUL, is an error.
pub fn environment(params: &Value, key: &str) -> Result<Vec<(String, String)>, String> {
    let vars = names(params, key)?;
    for (name, value) in &vars {
        if name.is_empty() || name.contains(['=', '\0']) {
            return Err(format!(
                "\"{key}\" {name:?}: a variable's name, never empty, without '='"
            ));
        }
        if value.contains('\0') {
            return Err(format!("\"{key}\" {name}: a value without NUL"));
        }
    }
    Ok(vars)
}

/// `line` cut at spaces, a part in double quotes one word with its
/// spaces, its quotes taken off (`msg="a b"` is `msg=a b`).
#[must_use]
pub fn split_line(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    words.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_is_cut_at_spaces_outside_quotes() {
        assert_eq!(
            split_line(r#""my file.txt"  web1:/tmp/ "" msg="a b""#),
            ["my file.txt", "web1:/tmp/", "", "msg=a b"]
        );
    }

    #[test]
    fn a_variable_no_program_could_look_up_is_refused() {
        for env in [
            json!({"": "1"}),
            json!({"A=B": "1"}),
            json!({"A\0": "1"}),
            json!({"A": "1\0"}),
        ] {
            assert!(environment(&json!({ "env": env }), "env").is_err(), "{env}");
        }
        assert_eq!(
            environment(&json!({"env": {"A": "x=y"}}), "env"),
            Ok(vec![("A".to_owned(), "x=y".to_owned())])
        );
        assert_eq!(environment(&json!({}), "env"), Ok(Vec::new()));
    }

    #[test]
    fn a_value_of_the_wrong_type_is_an_error_not_one_not_given() {
        let params = json!({
            "cwd": {"Ok": "/tmp"}, "name": "web", "hold": "yes", "split": true,
            "command": ["ls", 3], "words": ["ls", "-l"], "env": {"A": 1}, "vars": {"A": "1"},
        });
        assert!(
            text(&params, "cwd")
                .err()
                .is_some_and(|err| err.contains("\"cwd\" is text"))
        );
        assert_eq!(text(&params, "name"), Ok(Some("web".to_owned())));
        assert_eq!(text(&params, "missing"), Ok(None));
        assert!(flag(&params, "hold").is_err());
        assert_eq!(flag(&params, "split"), Ok(true));
        assert_eq!(flag(&params, "missing"), Ok(false));
        assert_eq!(
            words(&params, "command"),
            Err("\"command\" is a list of text, all of it".to_owned())
        );
        assert_eq!(
            words(&params, "words"),
            Ok(vec!["ls".to_owned(), "-l".to_owned()])
        );
        assert!(names(&params, "env").is_err());
        assert_eq!(
            names(&params, "vars"),
            Ok(vec![("A".to_owned(), "1".to_owned())])
        );
        assert!(count(&params, "name").is_err());
    }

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
