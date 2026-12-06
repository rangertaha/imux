//! A hidden Markov model of the person's actions: hidden states the
//! person moves through (what they are about, never named), each with a
//! probability of every action, learned from the actions alone.
//!
//! [`Hmm::fit`] is Baum-Welch over a sequence of actions; [`Hmm::predict`]
//! is the forward filter over the latest actions (where the person likely
//! is now), carried a step through the transition probability matrix and
//! emitted: `P(next = v) = Σ_j (Σ_i α(i)·A(i,j))·B(j,v)`.
//!
//! Pure and deterministic: actions are text, the start is fixed (no
//! randomness), so the same sequence always fits the same model.

use serde::{Deserialize, Serialize};

/// The actions outside the vocabulary, as one.
pub const OTHER: &str = "other";

/// A hidden Markov model over a vocabulary of actions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hmm {
    /// The actions it knows, [`OTHER`] last.
    pub vocabulary: Vec<String>,
    /// Where a sequence starts: a probability per hidden state.
    pub start: Vec<f64>,
    /// The transition probability matrix: from hidden state `i` (row) to
    /// `j` (column).
    pub transitions: Vec<Vec<f64>>,
    /// The emission matrix: at hidden state `j` (row), action `v`.
    pub emissions: Vec<Vec<f64>>,
    /// The actions it was last fitted on.
    pub fitted_on: usize,
}

/// Rows each summing to one, a little of every entry kept so nothing
/// becomes impossible.
fn normalise(row: &mut [f64]) {
    const FLOOR: f64 = 1e-6;
    let total: f64 = row.iter().map(|p| p + FLOOR).sum();
    for p in row.iter_mut() {
        *p = (*p + FLOOR) / total;
    }
}

impl Hmm {
    /// How many hidden states.
    pub const STATES: usize = 6;
    /// The most actions it tells apart; the rest are [`OTHER`].
    pub const VOCABULARY: usize = 48;
    /// Baum-Welch's passes over the sequence.
    const PASSES: usize = 30;

    /// Whether it has been fitted.
    #[must_use]
    pub fn fitted(&self) -> bool {
        !self.vocabulary.is_empty()
    }

    /// The index of `action` in the vocabulary, [`OTHER`]'s if it is not.
    fn symbol(&self, action: &str) -> usize {
        self.vocabulary
            .iter()
            .position(|known| known == action)
            .unwrap_or(self.vocabulary.len().saturating_sub(1))
    }

    /// Fits the model to `actions`, oldest first: the vocabulary is their
    /// most frequent, the parameters Baum-Welch's from a fixed start.
    /// Fewer than two actions fit nothing.
    pub fn fit(&mut self, actions: &[String]) {
        if actions.len() < 2 {
            return;
        }
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for action in actions {
            *counts.entry(action.as_str()).or_default() += 1;
        }
        let mut ranked: Vec<(&str, usize)> = counts.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        self.vocabulary = ranked
            .into_iter()
            .take(Self::VOCABULARY - 1)
            .map(|(action, _)| action.to_owned())
            .collect();
        self.vocabulary.push(OTHER.to_owned());
        let symbols: Vec<usize> = actions.iter().map(|action| self.symbol(action)).collect();
        self.begin();
        for _ in 0..Self::PASSES {
            self.pass(&symbols);
        }
        self.fitted_on = actions.len();
    }

    /// The fixed start: transitions even, each hidden state leaning hard
    /// to a different stripe of the vocabulary, so they part (an even
    /// start is a fixed point Baum-Welch never leaves).
    fn begin(&mut self) {
        let (n, m) = (Self::STATES, self.vocabulary.len());
        self.start = vec![1.0; n];
        normalise(&mut self.start);
        self.transitions = (0..n)
            .map(|i| {
                let mut row: Vec<f64> = (0..n).map(|j| if i == j { 2.0 } else { 1.0 }).collect();
                normalise(&mut row);
                row
            })
            .collect();
        self.emissions = (0..n)
            .map(|j| {
                let mut row: Vec<f64> = (0..m)
                    .map(|v| if v % n == j { 10.0 } else { 1.0 })
                    .collect();
                normalise(&mut row);
                row
            })
            .collect();
    }

    /// One Baum-Welch pass, scaled (Rabiner): the forward and backward
    /// probabilities each step summing to one.
    fn pass(&mut self, symbols: &[usize]) {
        let (n, m, t) = (Self::STATES, self.vocabulary.len(), symbols.len());
        let (alpha, scale) = self.forward(symbols);
        let mut beta = vec![vec![1.0; n]; t];
        for step in (0..t - 1).rev() {
            for i in 0..n {
                beta[step][i] = (0..n)
                    .map(|j| {
                        self.transitions[i][j]
                            * self.emissions[j][symbols[step + 1]]
                            * beta[step + 1][j]
                    })
                    .sum::<f64>()
                    / scale[step + 1];
            }
        }
        let mut start = vec![0.0; n];
        let mut moves = vec![vec![0.0; n]; n];
        let mut emits = vec![vec![0.0; m]; n];
        for step in 0..t {
            let gamma: Vec<f64> = (0..n).map(|i| alpha[step][i] * beta[step][i]).collect();
            let total: f64 = gamma.iter().sum::<f64>().max(f64::MIN_POSITIVE);
            for i in 0..n {
                let g = gamma[i] / total;
                if step == 0 {
                    start[i] = g;
                }
                emits[i][symbols[step]] += g;
            }
            if step + 1 < t {
                for i in 0..n {
                    for j in 0..n {
                        moves[i][j] += alpha[step][i]
                            * self.transitions[i][j]
                            * self.emissions[j][symbols[step + 1]]
                            * beta[step + 1][j]
                            / scale[step + 1];
                    }
                }
            }
        }
        normalise(&mut start);
        for row in &mut moves {
            normalise(row);
        }
        for row in &mut emits {
            normalise(row);
        }
        self.start = start;
        self.transitions = moves;
        self.emissions = emits;
    }

    /// The forward probabilities, each step's scaled to sum to one, and
    /// the scales.
    fn forward(&self, symbols: &[usize]) -> (Vec<Vec<f64>>, Vec<f64>) {
        let n = Self::STATES;
        let mut alpha: Vec<Vec<f64>> = Vec::with_capacity(symbols.len());
        let mut scale = Vec::with_capacity(symbols.len());
        for (step, &symbol) in symbols.iter().enumerate() {
            let mut row: Vec<f64> = (0..n)
                .map(|j| {
                    let before = if step == 0 {
                        self.start[j]
                    } else {
                        (0..n)
                            .map(|i| alpha[step - 1][i] * self.transitions[i][j])
                            .sum()
                    };
                    before * self.emissions[j][symbol]
                })
                .collect();
            let total: f64 = row.iter().sum::<f64>().max(f64::MIN_POSITIVE);
            for p in &mut row {
                *p /= total;
            }
            alpha.push(row);
            scale.push(total);
        }
        (alpha, scale)
    }

    /// Where the person likely is after `recent` (oldest first): a
    /// probability per hidden state.
    #[must_use]
    pub fn belief(&self, recent: &[String]) -> Vec<f64> {
        if !self.fitted() || recent.is_empty() {
            return self.start.clone();
        }
        let symbols: Vec<usize> = recent.iter().map(|action| self.symbol(action)).collect();
        self.forward(&symbols)
            .0
            .pop()
            .unwrap_or_else(|| self.start.clone())
    }

    /// The belief after one more action: `belief` carried through the
    /// transitions and weighed by the action's emission, summing to one.
    /// A step of the forward filter, so the belief follows the person
    /// without the whole history filtered again.
    #[must_use]
    pub fn step(&self, belief: &[f64], action: &str) -> Vec<f64> {
        if !self.fitted() || belief.len() != Self::STATES {
            return self.start.clone();
        }
        let v = self.symbol(action);
        let n = Self::STATES;
        let mut next: Vec<f64> = (0..n)
            .map(|j| {
                (0..n)
                    .map(|i| belief[i] * self.transitions[i][j])
                    .sum::<f64>()
                    * self.emissions[j][v]
            })
            .collect();
        let total: f64 = next.iter().sum::<f64>().max(f64::MIN_POSITIVE);
        for p in &mut next {
            *p /= total;
        }
        next
    }

    /// The next action's probabilities after `recent`, the likeliest
    /// first, [`OTHER`] left out.
    #[must_use]
    pub fn predict(&self, recent: &[String]) -> Vec<(String, f64)> {
        self.predict_from(&self.belief(recent))
    }

    /// The next action's probabilities from a belief over the hidden
    /// states, the likeliest first, [`OTHER`] left out.
    #[must_use]
    pub fn predict_from(&self, alpha: &[f64]) -> Vec<(String, f64)> {
        if !self.fitted() || alpha.len() != Self::STATES {
            return Vec::new();
        }
        let n = Self::STATES;
        let next: Vec<f64> = (0..n)
            .map(|j| (0..n).map(|i| alpha[i] * self.transitions[i][j]).sum())
            .collect();
        let mut out: Vec<(String, f64)> = self
            .vocabulary
            .iter()
            .enumerate()
            .filter(|(_, action)| *action != OTHER)
            .map(|(v, action)| {
                (
                    action.clone(),
                    (0..n).map(|j| next[j] * self.emissions[j][v]).sum(),
                )
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(pattern: &[&str], times: usize) -> Vec<String> {
        pattern
            .iter()
            .cycle()
            .take(pattern.len() * times)
            .map(|s| (*s).to_owned())
            .collect()
    }

    #[test]
    fn a_routine_is_predicted_through_the_transitions() {
        let mut hmm = Hmm::default();
        let actions = seq(&["split v", "open", "focus up", "workspace 2"], 40);
        hmm.fit(&actions);
        assert!(hmm.fitted());
        for row in &hmm.transitions {
            assert!((row.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        }
        let after = |recent: &[&str]| {
            let recent: Vec<String> = recent.iter().map(|s| (*s).to_owned()).collect();
            hmm.predict(&recent)[0].0.clone()
        };
        assert_eq!(after(&["workspace 2", "split v"]), "open");
        assert_eq!(after(&["split v", "open"]), "focus up");
        assert_eq!(after(&["open", "focus up"]), "workspace 2");
    }

    #[test]
    fn the_same_actions_fit_the_same_model() {
        let actions = seq(&["a", "b", "a", "c"], 10);
        let (mut one, mut two) = (Hmm::default(), Hmm::default());
        one.fit(&actions);
        two.fit(&actions);
        assert_eq!(one, two);
    }

    #[test]
    fn too_little_fits_nothing_and_predicts_nothing() {
        let mut hmm = Hmm::default();
        hmm.fit(&["a".to_owned()]);
        assert!(!hmm.fitted());
        assert_eq!(hmm.predict(&[]), Vec::new());
    }
}
