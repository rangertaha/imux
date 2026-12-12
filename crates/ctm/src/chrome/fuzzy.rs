//! One matcher for every finder: the picker, the choosers, help, the
//! menu's search, the command line, the map, and the host's own (imux's
//! find, panes, input history, notes), as fzf's extended search reads a
//! query.
//!
//! Each term of the query (split at spaces, in any order) must match:
//!
//! | term    | matches                                   |
//! |---------|-------------------------------------------|
//! | `sbtrkt`| its characters in order, anything between |
//! | `'wild` | `wild` as typed, a run                    |
//! | `^music`| text starting with `music`                |
//! | `.mp3$` | text ending with `.mp3`                   |
//! | `^x$`   | the text `x`, whole                       |
//! | `!fire` | text without `fire` (`!^x`, `!x$` too)    |
//! | `a \| b` | either term                              |
//!
//! Smart case, a term at a time: one with a capital matches case, one
//! without ignores it. A fuzzy term is placed where it scores best, not
//! where its characters first appear: more for runs and word starts,
//! less for gaps (dynamic programming over its characters and the
//! text's); the characters matched are given, to colour.
//!
//! The work a keystroke costs is bounded: a fuzzy term is placed in the
//! text's first [`TEXT_MOST`] characters only, and the fuzzy terms read
//! are [`QUERY_MOST`] characters at most, those past it matched as typed
//! (as `'word`), never left out. The other terms (`'x`, `^x`, `x$`,
//! `!x`), a plain search, are matched against the whole text.

/// How well a text matches a query, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct Match {
    /// Higher is better.
    pub score: f64,
    /// The characters matched, by their place in the text, in order,
    /// each once.
    pub hits: Vec<usize>,
}

/// A matched character's worth, and what a run or a word start adds.
const HIT: i64 = 10;
const RUN: i64 = 15;
const WORD_START: i64 = 8;
/// A gap's cost, at most.
const GAP_MOST: usize = 20;
/// The most characters of a text a fuzzy term is placed in: a line
/// longer (one of a program's megabyte lines, a pasted file in the
/// history) has it placed in its start, shown whole. A fuzzy term costs
/// its length times this at most.
pub const TEXT_MOST: usize = 1024;
/// The most characters of a query's fuzzy terms, together; a word past
/// them is matched as typed (a run, as `'word`), never left out.
pub const QUERY_MOST: usize = 64;
/// What a term matched as typed (`'x`, `^x`, `x$`) is worth over a
/// fuzzy one of the same length.
const EXACT: i64 = 10;

/// How a term matches.
#[derive(Debug, Clone, PartialEq, Eq)]
enum How {
    Fuzzy,
    Exact,
    Prefix,
    Suffix,
    Whole,
}

/// One term of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Term {
    how: How,
    /// Matched when the text does not match it.
    not: bool,
    /// Its characters, lower case unless it matches case.
    chars: Vec<char>,
    /// It has a capital: case matters.
    case: bool,
}

impl Term {
    fn read(word: &str) -> Option<Self> {
        let (not, word) = match word.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, word),
        };
        let (quoted, word) = match word.strip_prefix('\'') {
            Some(rest) => (true, rest),
            None => (false, word),
        };
        let (prefix, word) = match word.strip_prefix('^') {
            Some(rest) => (true, rest),
            None => (false, word),
        };
        let (suffix, word) = match word.strip_suffix('$') {
            Some(rest) if !rest.is_empty() || prefix => (true, rest),
            _ => (false, word),
        };
        if word.is_empty() {
            return None;
        }
        let how = match (prefix, suffix) {
            (true, true) => How::Whole,
            (true, false) => How::Prefix,
            (false, true) => How::Suffix,
            // A negated term is never fuzzy: "not these letters somewhere
            // in order" rules out nearly everything.
            (false, false) if quoted || not => How::Exact,
            (false, false) => How::Fuzzy,
        };
        let case = word.chars().any(char::is_uppercase);
        Some(Self {
            how,
            not,
            chars: word.chars().collect(),
            case,
        })
    }

    /// This term against `text` (as is) and `lower` (lower case): a
    /// fuzzy one against their first [`TEXT_MOST`] characters only.
    fn against(&self, text: &[char], lower: &[char]) -> Option<(i64, Vec<usize>)> {
        let text = if self.case { text } else { lower };
        let found = match self.how {
            How::Fuzzy => align(&self.chars, &text[..text.len().min(TEXT_MOST)]),
            How::Exact => run_at(&self.chars, text),
            How::Prefix => text
                .starts_with(&self.chars)
                .then(|| exact_score(&self.chars, text, 0)),
            How::Suffix => {
                let at = text.len().checked_sub(self.chars.len())?;
                text.ends_with(&self.chars)
                    .then(|| exact_score(&self.chars, text, at))
            }
            How::Whole => {
                (text == self.chars.as_slice()).then(|| exact_score(&self.chars, text, 0))
            }
        };
        match (found, self.not) {
            (Some(_), true) => None,
            (None, true) => Some((0, Vec::new())),
            (found, false) => found,
        }
    }
}

/// A query read: groups of terms, every group must match, any term of a
/// group may (`a | b`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    groups: Vec<Vec<Term>>,
    /// The query as typed, lower case: the whole text or its start typed
    /// ranks first.
    typed: Vec<char>,
}

impl Query {
    /// `text` read as fzf's extended search reads it: a fuzzy term past
    /// [`QUERY_MOST`] characters of them matched as typed.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let mut groups: Vec<Vec<Term>> = Vec::new();
        let mut joined = false;
        let mut fuzzy_left = QUERY_MOST;
        for word in text.split_whitespace() {
            if word == "|" {
                joined = !groups.is_empty();
                continue;
            }
            let Some(mut term) = Term::read(word) else {
                continue;
            };
            if term.how == How::Fuzzy {
                match fuzzy_left.checked_sub(term.chars.len()) {
                    Some(left) => fuzzy_left = left,
                    None => term.how = How::Exact,
                }
            }
            match groups.last_mut() {
                Some(group) if joined => group.push(term),
                _ => groups.push(vec![term]),
            }
            joined = false;
        }
        Self {
            groups,
            typed: lower(text.trim()),
        }
    }

    /// Whether it asks for nothing: everything matches it, equally.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// `text` against it: none when a group of it does not match. A
    /// fuzzy term is placed in its first [`TEXT_MOST`] characters only
    /// (a keystroke's work bounded whatever the lines' length); the
    /// others, a plain search, read it whole.
    #[must_use]
    pub fn matches(&self, text: &str) -> Option<Match> {
        // The whole text read only when a term other than a fuzzy one
        // asks for it.
        let whole = self
            .groups
            .iter()
            .flatten()
            .any(|term| term.how != How::Fuzzy);
        let text = if whole {
            text
        } else {
            text.char_indices()
                .nth(TEXT_MOST)
                .map_or(text, |(end, _)| &text[..end])
        };
        let chars: Vec<char> = text.chars().collect();
        let low = lower(text);
        let mut score = 0;
        let mut hits = Vec::new();
        for group in &self.groups {
            let (best, found) = group
                .iter()
                .filter_map(|term| term.against(&chars, &low))
                .max_by_key(|(score, _)| *score)?;
            score += best;
            hits.extend(found);
        }
        // The whole text, or its start, as typed: above any match inside.
        if !self.typed.is_empty() {
            if low == self.typed {
                score += 200;
            } else if low.starts_with(&self.typed) {
                score += 75;
            }
        }
        hits.sort_unstable();
        hits.dedup();
        Some(Match {
            score: as_f64(score),
            hits,
        })
    }
}

fn lower(text: &str) -> Vec<char> {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a score: far under f64's exact range"
)]
const fn as_f64(score: i64) -> f64 {
    score as f64
}

/// Whether a word starts at `at` in `text`.
fn starts_word(text: &[char], at: usize) -> bool {
    at == 0
        || text
            .get(at - 1)
            .is_none_or(|before| !before.is_alphanumeric())
}

/// The worth of `word` matched as typed at `at` of `text`.
fn exact_score(word: &[char], text: &[char], at: usize) -> (i64, Vec<usize>) {
    let len = i64::try_from(word.len()).unwrap_or(i64::MAX / 64);
    let start = if starts_word(text, at) { WORD_START } else { 0 };
    let early = i64::try_from(at.min(30)).unwrap_or(30);
    (
        len * (HIT + EXACT) + (len - 1) * RUN + start - early,
        (at..at + word.len()).collect(),
    )
}

/// `word` as a run in `text`, best at a word's start, else the first.
fn run_at(word: &[char], text: &[char]) -> Option<(i64, Vec<usize>)> {
    let last = text.len().checked_sub(word.len())?;
    let runs = (0..=last).filter(|at| text[*at..*at + word.len()] == *word);
    let mut first = None;
    for at in runs {
        if starts_word(text, at) {
            return Some(exact_score(word, text, at));
        }
        first.get_or_insert(at);
    }
    first.map(|at| exact_score(word, text, at))
}

/// The best placement of `word`'s characters, in order, in `text`: its
/// score and the places matched; none when they are not all there.
/// Dynamic programming over (word character, text place), each place
/// keeping where its best came from, walked back for the places.
fn align(word: &[char], text: &[char]) -> Option<(i64, Vec<usize>)> {
    // A quick look that they are there at all.
    let mut at = 0;
    for c in text {
        if at < word.len() && *c == word[at] {
            at += 1;
        }
    }
    if at < word.len() {
        return None;
    }
    let none = i64::MIN / 4;
    let gap_most = i64::try_from(GAP_MOST).unwrap_or(20);
    let start = |n: usize| starts_word(text, n);
    // best[q][j]: the best score with word character q at text place j;
    // from[q][j]: where character q - 1 was then.
    let mut best: Vec<Vec<i64>> = Vec::with_capacity(word.len());
    let mut from: Vec<Vec<usize>> = Vec::with_capacity(word.len());
    best.push(
        text.iter()
            .enumerate()
            .map(|(j, c)| {
                if *c == word[0] {
                    HIT + if start(j) { WORD_START } else { 0 }
                } else {
                    none
                }
            })
            .collect(),
    );
    from.push(vec![0; text.len()]);
    for (q, wanted) in word.iter().enumerate().skip(1) {
        let before = &best[q - 1];
        let mut row = vec![none; text.len()];
        let mut back = vec![0; text.len()];
        // The best placement at least GAP_MOST before j: its gap costs
        // GAP_MOST, whatever its length.
        let mut far: (i64, usize) = (none, 0);
        for j in 1..text.len() {
            if let Some(k) = j.checked_sub(GAP_MOST)
                && before[k] > far.0
            {
                far = (before[k], k);
            }
            if text[j] != *wanted {
                continue;
            }
            let mut here = (none, 0);
            if far.0 > none {
                here = (far.0 + HIT - gap_most, far.1);
            }
            // The nearer ones: a run just before, a gap costing its length.
            let near = j.saturating_sub(GAP_MOST);
            for (k, &prev) in before.iter().enumerate().take(j).skip(near) {
                if prev <= none {
                    continue;
                }
                let gap = j - k;
                let worth = if gap == 1 {
                    prev + HIT + RUN
                } else {
                    prev + HIT - i64::try_from(gap).unwrap_or(gap_most)
                };
                if worth > here.0 {
                    here = (worth, k);
                }
            }
            if here.0 > none && start(j) {
                here.0 += WORD_START;
            }
            row[j] = here.0;
            back[j] = here.1;
        }
        best.push(row);
        from.push(back);
    }
    let last = best.last()?;
    let (end, score) = last
        .iter()
        .enumerate()
        .filter(|(_, score)| **score > none)
        // The best; of equals, the earliest.
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(&a.0)))?;
    let mut hits = vec![0; word.len()];
    let mut j = end;
    for q in (0..word.len()).rev() {
        hits[q] = j;
        j = from[q][j];
    }
    let early = i64::try_from(hits[0].min(30)).unwrap_or(30);
    Some((
        *score - early - i64::try_from(text.len() / 40).unwrap_or(0),
        hits,
    ))
}

/// `text` against `query`: none when a term of the query does not match.
/// An empty query matches everything, equally.
#[must_use]
pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    Query::new(query).matches(text)
}

/// The `items` that match `query` by the text `text` gives of each, the
/// best first, of equal ones the shorter, then in the order they came.
pub fn filter<T>(query: &str, items: Vec<T>, text: impl Fn(&T) -> &str) -> Vec<(T, Match)> {
    filter_by(query, items, text, |_| 0.0)
}

/// [`filter`], each match's score raised by `boost` (how often it was
/// picked, as frecency: [`boost_of`]): with nothing typed, the most
/// picked first, the rest in their own order.
pub fn filter_by<T>(
    query: &str,
    items: Vec<T>,
    text: impl Fn(&T) -> &str,
    boost: impl Fn(&T) -> f64,
) -> Vec<(T, Match)> {
    let query = Query::new(query);
    let mut found: Vec<(T, Match, usize)> = items
        .into_iter()
        .filter_map(|item| {
            let shown = text(&item);
            let mut matched = query.matches(shown)?;
            matched.score += boost(&item);
            let length = shown.chars().count();
            Some((item, matched, length))
        })
        .collect();
    if query.is_empty() {
        // Stable: what was never picked keeps its order.
        found.sort_by(|a, b| b.1.score.total_cmp(&a.1.score));
    } else {
        found.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then(a.2.cmp(&b.2)));
    }
    found
        .into_iter()
        .map(|(item, matched, _)| (item, matched))
        .collect()
}

/// What a frecency `score` adds to a match's: a pick or two weigh less
/// than a letter matched (a letter is 10), many picks about two.
#[must_use]
pub fn boost_of(score: f64) -> f64 {
    8.0 * score.max(0.0).ln_1p()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(query: &str, text: &str) -> Option<Vec<usize>> {
        fuzzy(query, text).map(|found| found.hits)
    }

    fn order<'a>(query: &str, items: &[&'a str]) -> Vec<&'a str> {
        filter(query, items.to_vec(), |t| t)
            .into_iter()
            .map(|(item, _)| item)
            .collect()
    }

    #[test]
    fn a_fuzzy_term_reads_a_long_text_s_start_and_a_long_query_s_rest_as_typed() {
        // Past the most read, a text's characters are never matched.
        let long = format!("{}needle", "x".repeat(TEXT_MOST));
        assert_eq!(fuzzy("needle", &long), None);
        let near = format!("{}needle{}", "x".repeat(TEXT_MOST - 6), "y".repeat(300_000));
        assert!(fuzzy("needle", &near).is_some());
        // Fuzzy terms past their most: the rest matched as typed, never
        // left out.
        let query = format!("{} zzz", "a".repeat(QUERY_MOST));
        assert!(fuzzy(&query, &"a".repeat(QUERY_MOST)).is_none());
        assert!(fuzzy(&query, &format!("{} zzz", "a".repeat(QUERY_MOST))).is_some());
        assert!(fuzzy(&query, &format!("{} z_z_z", "a".repeat(QUERY_MOST))).is_none());
        // One huge line against a long query: bounded work, not the
        // seconds a whole line's table took.
        let huge = "ab".repeat(150_000);
        let started = std::time::Instant::now();
        for _ in 0..10 {
            assert!(fuzzy("abababababababababab", &huge).is_some());
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn anchored_and_excluded_terms_read_a_long_text_whole() {
        // Its first TEXT_MOST characters end in "foo": the text does not.
        let long = format!("{}foo{}", "x".repeat(TEXT_MOST - 3), "y".repeat(5000));
        assert_eq!(fuzzy("foo$", &long), None);
        assert!(fuzzy("y$", &long).is_some());
        // A word past the first TEXT_MOST characters is still excluded.
        let secret = format!("{}secret", "x".repeat(TEXT_MOST * 4));
        assert_eq!(fuzzy("!secret", &secret), None);
        assert!(fuzzy("!other", &secret).is_some());
        assert!(fuzzy("'secret", &secret).is_some());
        // A fuzzy term is still placed in the start only.
        assert_eq!(fuzzy("secret", &secret), None);
    }

    #[test]
    fn the_whole_text_typed_comes_first_then_its_start_then_the_shorter() {
        assert_eq!(
            order("split", &["split vertical", "resplit", "split"]),
            ["split", "split vertical", "resplit"]
        );
        assert_eq!(order("log", &["logs/old.log", "log.txt"])[0], "log.txt");
    }

    #[test]
    fn a_term_is_placed_where_it_scores_best_runs_and_word_starts_first() {
        assert_eq!(hits("tab", "Table 3"), Some(vec![0, 1, 2]));
        assert_eq!(
            hits("tab", "container Table"),
            Some(vec![10, 11, 12]),
            "the word start, not c-on-TA-iner"
        );
        assert_eq!(hits("ain", "container"), Some(vec![4, 5, 6]));
        // fl, then T: a word's start over the t inside "floating".
        assert_eq!(hits("flt", "floating Table 8"), Some(vec![0, 1, 9]));
        assert_eq!(hits("spv", "split v"), Some(vec![0, 1, 6]));
        assert!(
            fuzzy("make", "make test").map(|m| m.score)
                > fuzzy("make", "my awful kettle exploded").map(|m| m.score),
            "a run over letters spread"
        );
    }

    #[test]
    fn its_characters_in_order_or_no_match() {
        assert_eq!(hits("zzz", "split v"), None);
        assert_eq!(hits("vs", "split v"), None, "in order only");
    }

    #[test]
    fn every_term_must_match_in_any_order() {
        assert_eq!(hits("tab 3", "Table 3"), Some(vec![0, 1, 2, 6]));
        assert_eq!(hits("tab 4", "Table 3"), None);
        assert!(fuzzy("push git", "git push origin").is_some());
        assert!(fuzzy("push git", "git pull origin").is_none());
        assert_eq!(hits("", "anything"), Some(Vec::new()));
        assert_eq!(hits("  ", "anything"), Some(Vec::new()));
    }

    #[test]
    fn fzf_s_terms_exact_prefix_suffix_whole_not_and_or() {
        // 'exact: a run as typed, not the letters spread.
        assert!(fuzzy("'sbt", "s b t").is_none());
        assert_eq!(hits("'test", "make test"), Some(vec![5, 6, 7, 8]));
        assert_eq!(hits("^make", "make test"), Some(vec![0, 1, 2, 3]));
        assert!(fuzzy("^test", "make test").is_none());
        assert_eq!(hits(".rs$", "main.rs"), Some(vec![4, 5, 6]));
        assert!(fuzzy(".rs$", "main.rs.bak").is_none());
        assert!(fuzzy("^ls$", "ls").is_some());
        assert!(fuzzy("^ls$", "ls -la").is_none());
        assert!(fuzzy("cargo !test", "cargo build").is_some());
        assert!(fuzzy("cargo !test", "cargo test").is_none());
        assert!(fuzzy("!^git", "git push").is_none());
        assert!(fuzzy("!^git", "cargo").is_some());
        assert!(fuzzy("vim | emacs", "emacs -nw").is_some());
        assert!(fuzzy("vim | emacs", "nano").is_none());
        assert!(fuzzy("^cargo build | test", "cargo test").is_some());
        // A lone marker is no term (`^`, `!`, `'`); a lone `$` is the
        // character.
        assert!(fuzzy("^ ! '", "anything").is_some());
        assert!(fuzzy("$", "echo $HOME").is_some());
    }

    #[test]
    fn smart_case_a_term_at_a_time() {
        assert!(fuzzy("readme", "README.md").is_some());
        assert!(fuzzy("README", "readme.md").is_none(), "a capital: case");
        assert!(fuzzy("Make test", "Makefile: test").is_some());
        assert!(fuzzy("Make test", "makefile: test").is_none());
    }

    #[test]
    fn the_best_first_then_the_shorter_and_with_nothing_typed_the_order_given() {
        assert_eq!(
            order("ta", &["stacking", "Table 2", "tabbed", "data"]),
            ["tabbed", "Table 2", "stacking", "data"]
        );
        assert_eq!(order("", &["b", "a"]), ["b", "a"]);
    }
}
