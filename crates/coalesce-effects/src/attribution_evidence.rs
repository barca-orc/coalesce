//! Build [`LogOddsEvidence`] from parser graphs and CI failure metadata.

use coalesce_engine::LogOddsEvidence;
use coalesce_parser::{ChangedFiles, DependencyGraph, TargetId};

/// Conservative stub: bump log-odds for PRs whose changed files overlap failed test
/// targets in the dependency graph. Real adapters should refine likelihoods per test.
pub fn evidence_from_failed_targets(
    graph: &DependencyGraph,
    changed_per_pr: &[(u64, ChangedFiles)],
    failed_targets: &[TargetId],
) -> LogOddsEvidence {
    let failed: std::collections::BTreeSet<_> = failed_targets.iter().collect();
    let mut deltas = Vec::new();
    for (pr, files) in changed_per_pr {
        let touched = graph.affected_by_files(files.paths.iter());
        let overlap = touched.iter().filter(|t| failed.contains(*t)).count();
        if overlap > 0 {
            let delta = (1.0 + overlap as f64).ln();
            deltas.push((*pr, delta));
        }
    }
    LogOddsEvidence { deltas }
}
