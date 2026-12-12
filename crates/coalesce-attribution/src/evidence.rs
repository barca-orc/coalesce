use serde::{Deserialize, Serialize};

/// Log-likelihood ratio per suspect: log P(evidence | guilty) / P(evidence | innocent).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogOddsEvidence {
    pub deltas: Vec<(u64, f64)>,
}

impl LogOddsEvidence {
    pub fn empty() -> Self {
        Self { deltas: Vec::new() }
    }
}
