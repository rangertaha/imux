//! The input history's kinds, named one way by every reader: the
//! session's `input.history` and the store's `store.typed`.

/// Each kind, as it is stored and said.
pub const KINDS: [&str; 4] = ["line", "paste", "command", "snippet"];

/// The kind `word` names, one or many (`command`, `commands`).
///
/// # Errors
///
/// It names none: said with the kinds there are.
pub fn kind(word: &str) -> Result<&'static str, String> {
    let one = word.strip_suffix('s').unwrap_or(word);
    KINDS
        .iter()
        .find(|kind| **kind == one || **kind == word)
        .copied()
        .ok_or_else(|| format!("no kind {word}: line, paste, command or snippet"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_is_named_one_or_many() {
        assert_eq!(kind("commands"), Ok("command"));
        assert_eq!(kind("line"), Ok("line"));
        assert!(kind("bogus").is_err());
    }
}
