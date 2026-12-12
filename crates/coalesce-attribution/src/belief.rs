use serde::{Deserialize, Serialize};

/// How failures in a batch relate to suspects.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum CulpritSupport {
    /// Exactly one PR is broken; solo CI is decisive.
    #[default]
    Solo,
    /// Failure requires a specific pair or subset (mass may stay on passing probes).
    Interaction,
    /// All suspects must land together or the batch fails (`catalog #37`).
    NWay,
    Unknown,
}

/// Probability mass over suspects in stable queue order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CulpritBelief {
    pub order: Vec<u64>,
    pub scores: Vec<f64>,
    pub support: CulpritSupport,
}

impl CulpritBelief {
    pub fn uniform(suspects: &[u64], support: CulpritSupport) -> Self {
        let n = suspects.len();
        let score = if n == 0 { 0.0 } else { 1.0 / n as f64 };
        Self {
            order: suspects.to_vec(),
            scores: vec![score; n],
            support,
        }
    }

    pub fn with_scores(suspects: &[u64], scores: &[f64], support: CulpritSupport) -> Self {
        assert_eq!(suspects.len(), scores.len());
        let mut belief = Self {
            order: suspects.to_vec(),
            scores: scores.to_vec(),
            support,
        };
        belief.renormalize();
        belief
    }

    pub fn index(&self, pr: u64) -> Option<usize> {
        self.order.iter().position(|&id| id == pr)
    }

    pub fn score(&self, pr: u64) -> f64 {
        self.index(pr).map(|i| self.scores[i]).unwrap_or(0.0)
    }

    pub fn renormalize(&mut self) {
        let sum: f64 = self.scores.iter().sum();
        if sum <= f64::EPSILON {
            let n = self.scores.len();
            let uniform = if n == 0 { 0.0 } else { 1.0 / n as f64 };
            self.scores.fill(uniform);
            return;
        }
        for s in &mut self.scores {
            *s /= sum;
        }
    }

    pub fn argmax(&self) -> Option<u64> {
        self.scores
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(i, _)| self.order[i])
    }

    pub fn is_uniform(&self) -> bool {
        if self.scores.is_empty() {
            return true;
        }
        let first = self.scores[0];
        self.scores
            .iter()
            .all(|s| (*s - first).abs() < 1e-9)
    }

    pub fn retain_ids(&self, keep: &[u64]) -> Self {
        let mut order = Vec::with_capacity(keep.len());
        let mut scores = Vec::with_capacity(keep.len());
        for id in keep {
            if let Some(i) = self.index(*id) {
                order.push(*id);
                scores.push(self.scores[i]);
            }
        }
        let mut belief = Self {
            order,
            scores,
            support: self.support,
        };
        belief.renormalize();
        belief
    }
}