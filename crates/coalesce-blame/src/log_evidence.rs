//! Turn import blame + parsed CI logs into log-odds evidence (no I/O).

use coalesce_attribution::LogOddsEvidence;
use coalesce_parser::digest_ci_log;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct LogEvidenceConfig {
    /// Log-odds bump per PR implicated by static import closure.
    pub import_implicated_delta: f64,
    /// Added once per distinct log path:line owned by that PR.
    pub log_path_hit_delta: f64,
    /// Extra bump when the `FAILED` line's test file is owned by the PR.
    pub failed_test_file_delta: f64,
}

impl Default for LogEvidenceConfig {
    fn default() -> Self {
        Self {
            import_implicated_delta: 2.0_f64.ln(),
            log_path_hit_delta: 1.5_f64.ln(),
            failed_test_file_delta: 2.5_f64.ln(),
        }
    }
}

/// Pure: map blame signals and log text → [`LogOddsEvidence`].
pub fn log_odds_from_signals(
    import_implicated: &[u64],
    ci_log_text: &str,
    file_owner: &BTreeMap<PathBuf, u64>,
    config: &LogEvidenceConfig,
) -> LogOddsEvidence {
    let digest = digest_ci_log(ci_log_text);
    let mut delta_by_pr: BTreeMap<u64, f64> = BTreeMap::new();

    for pr in import_implicated {
        *delta_by_pr.entry(*pr).or_insert(0.0) += config.import_implicated_delta;
    }

    for failure in &digest.primary_failures {
        if let Some(file) = &failure.test_file {
            if let Some(pr) = file_owner.get(file) {
                *delta_by_pr.entry(*pr).or_insert(0.0) += config.failed_test_file_delta;
            }
        }
    }

    for loc in &digest.locations {
        if let Some(pr) = file_owner.get(&loc.path) {
            *delta_by_pr.entry(*pr).or_insert(0.0) += config.log_path_hit_delta;
        }
    }

    LogOddsEvidence {
        deltas: delta_by_pr.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_frame_increments_owner_pr() {
        let mut owners = BTreeMap::new();
        owners.insert(PathBuf::from("shop/orders.py"), 101_u64);
        let log = "FAILED tests/t.py::test_x - AssertionError\nshop/orders.py:4: TypeError\n";
        let ev = log_odds_from_signals(&[], log, &owners, &LogEvidenceConfig::default());
        assert_eq!(
            ev.deltas.iter().find(|(p, _)| *p == 101).map(|(_, d)| *d),
            Some(1.5_f64.ln())
        );
    }
}
