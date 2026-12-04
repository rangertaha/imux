//! One matcher for the picker, the command line and the map.
//!
//! Each word of the query must match: as a run of letters, best at the
//! start of a word, or else as its letters in order with anything
//! between. `flt` finds a floating pane, `tab 3` finds Table 3.

/// How well a text matches a query, and where.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Match {
    /// Higher is better.
    pub(crate) score: f64,
    /// The characters matched, by their place in the text.
    pub(crate) hits: Vec<usize>,
}

/// Whether a word starts at `at` in `text`.
fn starts_word(text: &[char], at: usize) -> bool {
    at == 0
        || text
            .get(at - 1)
            .is_none_or(|before| !before.is_alphanumeric())
}

/// Where `word` is in `text` as a run, from `from` on.
fn find_run(text: &[char], word: &[char], from: usize) -> Option<usize> {
    (from..=text.len().checked_sub(word.len())?)
        .find(|at| text.get(*at..*at + word.len()) == Some(word))
}

/// One word of a query against a text, both lower case.
fn word_match(word: &[char], text: &[char]) -> Option<Match> {
    let mut run = find_run(text, word, 0);
    let mut at = run;
    while let Some(found) = at {
        if starts_word(text, found) {
            run = Some(found);
            break;
        }
        at = find_run(text, word, found + 1);
    }
    if let Some(found) = run {
        let bonus = if starts_word(text, found) { 50.0 } else { 0.0 };
        return Some(Match {
            score: 100.0 + bonus - place(found) / 100.0,
            hits: (found..found + word.len()).collect(),
        });
    }
    let mut hits: Vec<usize> = Vec::with_capacity(word.len());
    let mut score = 0.0;
    let mut from = 0;
    for letter in word {
        let found = from + text.get(from..)?.iter().position(|c| c == letter)?;
        if hits.last().is_some_and(|last| last + 1 == found) {
            score += 5.0;
        }
        if starts_word(text, found) {
            score += 3.0;
        }
        hits.push(found);
        from = found + 1;
    }
    let spread = hits.last()?.saturating_sub(*hits.first()?);
    Some(Match {
        score: score - place(spread) / 100.0,
        hits,
    })
}

/// A place in a text as a number to score with.
fn place(at: usize) -> f64 {
    f64::from(u32::try_from(at).unwrap_or(u32::MAX))
}

/// `text` against `query`: none when a word of the query does not match.
/// An empty query matches everything, equally.
pub(crate) fn fuzzy(query: &str, text: &str) -> Option<Match> {
    let lower = |text: &str| -> Vec<char> {
        text.chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect()
    };
    let text = lower(text);
    let mut all = Match {
        score: 0.0,
        hits: Vec::new(),
    };
    for word in query.split_whitespace() {
        let found = word_match(&lower(word), &text)?;
        all.score += found.score;
        all.hits.extend(found.hits);
    }
    // The whole text, or its start, as typed: above any match inside.
    let typed = lower(query.trim());
    if !typed.is_empty() {
        if text == typed {
            all.score += 200.0;
        } else if text.starts_with(&typed) {
            all.score += 75.0;
        }
    }
    Some(all)
}

/// The `items` that match `query` by the text `text` gives of each, the
/// best first, of equal ones the shorter, then in the order they came.
pub(crate) fn filter<T>(query: &str, items: Vec<T>, text: impl Fn(&T) -> &str) -> Vec<(T, Match)> {
    let mut found: Vec<(T, Match, usize)> = items
        .into_iter()
        .filter_map(|item| {
            let shown = text(&item);
            let matched = fuzzy(query, shown)?;
            let length = shown.chars().count();
            Some((item, matched, length))
        })
        .collect();
    found.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then(a.2.cmp(&b.2)));
    found
        .into_iter()
        .map(|(item, matched, _)| (item, matched))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(query: &str, text: &str) -> Option<Vec<usize>> {
        fuzzy(query, text).map(|found| found.hits)
    }

    #[test]
    fn the_whole_text_typed_comes_first_then_its_start_then_the_shorter() {
        let found = filter("split", vec!["split vertical", "resplit", "split"], |t| t);
        let order: Vec<&str> = found.into_iter().map(|(item, _)| item).collect();
        assert_eq!(order, ["split", "split vertical", "resplit"]);
        let found = filter("log", vec!["logs/old.log", "log.txt"], |t| t);
        assert_eq!(found[0].0, "log.txt", "equal starts: the shorter");
    }

    #[test]
    fn a_word_matches_as_a_run_best_at_the_start_of_a_word() {
        assert_eq!(hits("tab", "Table 3"), Some(vec![0, 1, 2]));
        assert_eq!(
            hits("tab", "container Table"),
            Some(vec![10, 11, 12]),
            "the word start, not c-on-TA-iner"
        );
        assert_eq!(hits("ain", "container"), Some(vec![4, 5, 6]));
    }

    #[test]
    fn or_as_its_letters_in_order() {
        assert_eq!(hits("flt", "floating Table 8"), Some(vec![0, 1, 4]));
        assert_eq!(hits("spv", "split v"), Some(vec![0, 1, 6]));
        assert_eq!(hits("zzz", "split v"), None);
        assert_eq!(hits("vs", "split v"), None, "in order only");
    }

    #[test]
    fn every_word_of_the_query_must_match() {
        assert_eq!(hits("tab 3", "Table 3"), Some(vec![0, 1, 2, 6]));
        assert_eq!(hits("tab 4", "Table 3"), None);
        assert_eq!(hits("", "anything"), Some(Vec::new()));
        assert_eq!(hits("  ", "anything"), Some(Vec::new()));
    }

    #[test]
    fn the_best_match_comes_first_then_the_shorter_and_equal_ones_keep_their_order() {
        let found = filter(
            "ta",
            vec!["stacking", "Table 2", "tabbed", "data"],
            |item| item,
        );
        let order: Vec<&str> = found.iter().map(|(item, _)| *item).collect();
        // Both start with it: the shorter first.
        assert_eq!(order, ["tabbed", "Table 2", "stacking", "data"]);
        let all = filter("", vec!["b", "a"], |item| item);
        assert_eq!(
            all.iter().map(|(item, _)| *item).collect::<Vec<_>>(),
            ["b", "a"]
        );
    }
}
