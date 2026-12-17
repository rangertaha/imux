//! How much something is used, as frecency: a score that grows with use
//! and halves every [`HALF_LIFE_S`] without it (a pane used a lot last
//! week ranks below one used a lot this hour, as zoxide ranks folders),
//! with the plain counts beside it.
//!
//! ctm keeps one for each pane (a visit, the time focused, the keys
//! typed into it), each key chord pressed and each command run: what
//! ranks the panes for `rank more|less`, orders the pane search, tints
//! the titles, paces the drawing and feeds `focus predicted`, and what
//! a host publishes for its store (`usage.panes`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The time a score takes to halve unused, in seconds: four hours.
pub const HALF_LIFE_S: u64 = 4 * 3600;

/// A score's unit: a thousandth of a point (a visit is a point).
const MILLI: f64 = 1000.0;

/// Now, in milliseconds since the Unix epoch.
#[must_use]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// How much one thing is used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// The score when it was last added to, in thousandths of a point.
    pub score: u64,
    /// When that was, in milliseconds since the Unix epoch.
    pub at: u64,
    /// How many times it was used: visits, presses, runs.
    pub uses: u64,
    /// The time it had the focus, in milliseconds (a pane's).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub focus_ms: u64,
    /// The keys typed into it (a pane's).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub keys: u64,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde's signature")]
const fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Usage {
    /// Its score at `now`, in points: decayed since it was last added to.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "a score, not a count")]
    pub fn score_at(&self, now: u64) -> f64 {
        let age_s = now.saturating_sub(self.at) as f64 / 1000.0;
        self.score as f64 / MILLI * 0.5f64.powf(age_s / HALF_LIFE_S as f64)
    }

    /// Adds `points` at `now`.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a score, rounded, never negative"
    )]
    fn add(&mut self, points: f64, now: u64) {
        let score = (self.score_at(now) + points).max(0.0);
        self.score = (score * MILLI).round() as u64;
        self.at = now;
    }

    /// Used once (a chord pressed, a command run): a point.
    pub fn used(&mut self, now: u64) {
        self.uses = self.uses.saturating_add(1);
        self.add(1.0, now);
    }

    /// A pane visited for `dwell_ms`: a point, and a point a minute.
    #[expect(clippy::cast_precision_loss, reason = "a score, not a count")]
    pub fn visited(&mut self, dwell_ms: u64, now: u64) {
        self.uses = self.uses.saturating_add(1);
        self.focus_ms = self.focus_ms.saturating_add(dwell_ms);
        self.add(1.0 + dwell_ms as f64 / 60_000.0, now);
    }

    /// A key typed into a pane: a fiftieth of a point.
    pub fn typed(&mut self, now: u64) {
        self.keys = self.keys.saturating_add(1);
        self.add(0.02, now);
    }
}

/// The use of each of a kind of thing, by name (a chord, a command).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Book(pub BTreeMap<String, Usage>);

impl Book {
    /// The most names kept: past it, the least used go.
    pub const MOST: usize = 500;

    /// `name` used once at `now`. A newcomer past [`Self::MOST`] makes
    /// room by the least used of the others: it is never the one to go,
    /// or a full book, every name in it used once or more, would keep
    /// nothing new.
    pub fn used(&mut self, name: &str, now: u64) {
        self.0.entry(name.to_owned()).or_default().used(now);
        if self.0.len() > Self::MOST {
            let least = self
                .0
                .iter()
                .filter(|(other, _)| other.as_str() != name)
                .min_by(|a, b| a.1.score_at(now).total_cmp(&b.1.score_at(now)))
                .map(|(name, _)| name.clone());
            if let Some(least) = least {
                self.0.remove(&least);
            }
        }
    }

    /// The names by score at `now`, the most used first, with their
    /// scores and uses.
    #[must_use]
    pub fn ranked(&self, now: u64) -> Vec<(&str, f64, u64)> {
        let mut ranked: Vec<(&str, f64, u64)> = self
            .0
            .iter()
            .map(|(name, usage)| (name.as_str(), usage.score_at(now), usage.uses))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        ranked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_score_grows_with_use_and_halves_each_half_life() {
        let mut usage = Usage::default();
        usage.used(0);
        usage.used(0);
        assert!((usage.score_at(0) - 2.0).abs() < 1e-9);
        let later = HALF_LIFE_S * 1000;
        assert!((usage.score_at(later) - 1.0).abs() < 1e-3);
        assert_eq!(usage.uses, 2);
    }

    #[test]
    fn recent_use_outranks_old_use() {
        let mut book = Book::default();
        for _ in 0..4 {
            book.used("old", 0);
        }
        let week = 7 * 24 * 3600 * 1000;
        book.used("new", week);
        assert_eq!(
            book.ranked(week).first().map(|(name, ..)| *name),
            Some("new")
        );
    }

    #[test]
    fn a_newcomer_to_a_full_book_stays_and_the_least_used_of_the_rest_goes() {
        let mut book = Book::default();
        // Every name in it used twice but one used once, all sorting
        // after the newcomer, which would win a tie by its name.
        for at in 0..Book::MOST {
            let name = format!("b{at:03}");
            book.used(&name, 0);
            if at != 7 {
                book.used(&name, 0);
            }
        }
        book.used("a", 0);
        assert_eq!(book.0.len(), Book::MOST);
        assert!(book.0.contains_key("a"), "the newcomer kept");
        assert!(!book.0.contains_key("b007"), "the least used went");
    }

    #[test]
    fn a_visit_counts_its_time() {
        let mut usage = Usage::default();
        usage.visited(120_000, 0);
        assert!(
            (usage.score_at(0) - 3.0).abs() < 1e-9,
            "a point and two minutes"
        );
        assert_eq!((usage.uses, usage.focus_ms), (1, 120_000));
    }
}
