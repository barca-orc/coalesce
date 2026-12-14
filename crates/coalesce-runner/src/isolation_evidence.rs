//! Isolating runs (one PR alone on the target tip) and target runs, journaled by the CI host
//! and fed back into the blame case so a deferred decision can follow the run it asked for.

use crate::state_store::JournalLine;
use coalesce_blame::{ObservedFailures, TargetResult};
use coalesce_connectors::ObservedCiFailure;
use coalesce_engine::BatchId;
use std::collections::{BTreeMap, HashMap};

pub const ISOLATING_RUN: &str = "isolating_run";
pub const TARGET_RUN: &str = "target_run";

/// What a finished run showed. A failure with no test ids proves nothing and is not recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunResult {
    Passed,
    Failed(Vec<String>),
}

impl RunResult {
    /// `None` when the run failed but named no failing tests.
    pub fn from_failed_tests(passed: bool, failed: &[String]) -> Option<Self> {
        match (passed, failed.is_empty()) {
            (true, _) => Some(Self::Passed),
            (false, true) => None,
            (false, false) => Some(Self::Failed(failed.to_vec())),
        }
    }

    fn failed_tests(&self) -> &[String] {
        match self {
            Self::Passed => &[],
            Self::Failed(f) => f,
        }
    }
}

pub fn isolating_run_line(pr: u64, target_revision: &str, result: &RunResult) -> JournalLine {
    JournalLine {
        kind: ISOLATING_RUN.into(),
        detail: serde_json::json!({
            "pr": pr,
            "target_revision": target_revision,
            "passed": matches!(result, RunResult::Passed),
            "failed": result.failed_tests(),
        }),
    }
}

pub fn target_run_line(target_revision: &str, result: &RunResult) -> JournalLine {
    JournalLine {
        kind: TARGET_RUN.into(),
        detail: serde_json::json!({
            "target_revision": target_revision,
            "passed": matches!(result, RunResult::Passed),
            "failed": result.failed_tests(),
        }),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IsolationEvidence {
    /// PR → tests that failed when it ran alone on the tip (empty: it ran and passed).
    pub solo_on_tip_failed: HashMap<u64, Vec<String>>,
    pub target: TargetResult,
    pub target_failed: Vec<String>,
}

/// Latest isolating run per PR in `prs` and the latest target run, on `target_revision` only.
/// Runs on another target revision are stale: the target may have changed under them.
pub fn evidence_from_journal(
    lines: &[JournalLine],
    prs: &[u64],
    target_revision: &str,
) -> IsolationEvidence {
    let mut out = IsolationEvidence::default();
    for line in lines {
        let detail = &line.detail;
        if detail.get("target_revision").and_then(|v| v.as_str()) != Some(target_revision) {
            continue;
        }
        let passed = detail.get("passed").and_then(|v| v.as_bool()) == Some(true);
        let failed: Vec<String> = detail
            .get("failed")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let Some(result) = RunResult::from_failed_tests(passed, &failed) else {
            continue;
        };
        match line.kind.as_str() {
            ISOLATING_RUN => {
                let Some(pr) = detail.get("pr").and_then(|v| v.as_u64()) else {
                    continue;
                };
                if prs.contains(&pr) {
                    out.solo_on_tip_failed
                        .insert(pr, result.failed_tests().to_vec());
                }
            }
            TARGET_RUN => {
                out.target = match result {
                    RunResult::Passed => TargetResult::Passed,
                    RunResult::Failed(_) => TargetResult::Failed,
                };
                out.target_failed = result.failed_tests().to_vec();
            }
            _ => {}
        }
    }
    out
}

/// Merge journaled runs into a live case. Recorded runs never weaken existing evidence.
pub fn apply_evidence(evidence: &IsolationEvidence, observed: &mut ObservedFailures) {
    for (pr, failed) in &evidence.solo_on_tip_failed {
        observed
            .solo_on_tip_failed
            .entry(*pr)
            .or_insert_with(|| failed.clone());
    }
    if observed.target == TargetResult::Unknown {
        observed.target = evidence.target;
    }
    for t in &evidence.target_failed {
        if !observed.develop_failed.contains(t) {
            observed.develop_failed.push(t.clone());
        }
    }
    // A target run of the full suite that names its failures passed every other test.
    if evidence.target == TargetResult::Failed {
        for f in observed.batch_failed.clone() {
            let failed_there = evidence
                .target_failed
                .iter()
                .any(|t| coalesce_parser::pytest_node_ids_match(t, &f));
            if !failed_there && !observed.target_passed.contains(&f) {
                observed.target_passed.push(f);
            }
        }
    }
}

fn strings(v: Option<&serde_json::Value>) -> Vec<String> {
    v.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Failed batches whose latest `batch_outcome_decision` is a defer (no reject, land or retry),
/// with the failure rebuilt from their latest `failure_observed` line.
pub fn deferred_failed_batches(lines: &[JournalLine]) -> Vec<(BatchId, ObservedCiFailure)> {
    let mut observed: BTreeMap<u64, ObservedCiFailure> = BTreeMap::new();
    let mut deferred: BTreeMap<u64, bool> = BTreeMap::new();
    for line in lines {
        let Some(batch) = line.detail.get("batch").and_then(|v| v.as_u64()) else {
            continue;
        };
        match line.kind.as_str() {
            "failure_observed" => {
                observed.insert(
                    batch,
                    ObservedCiFailure {
                        batch_failed: strings(line.detail.get("batch_failed")),
                        failed_jobs: strings(line.detail.get("failed_jobs")),
                        develop_failed: strings(line.detail.get("develop_failed")),
                        deterministic: line.detail.get("deterministic").and_then(|v| v.as_bool()),
                        log_excerpt: String::new(),
                    },
                );
            }
            "batch_outcome_decision" => {
                let empty = |k: &str| {
                    line.detail
                        .get(k)
                        .and_then(|v| v.as_array())
                        .is_none_or(|a| a.is_empty())
                };
                let retry = line.detail.get("retry").and_then(|v| v.as_bool()) == Some(true);
                deferred.insert(batch, empty("reject") && empty("land") && !retry);
            }
            _ => {}
        }
    }
    deferred
        .into_iter()
        .filter(|(_, is_defer)| *is_defer)
        .filter_map(|(b, _)| {
            let o = observed.get(&b)?;
            (!o.batch_failed.is_empty()).then(|| (BatchId(b as u32), o.clone()))
        })
        .collect()
}

/// A target run that started and has no result in the journal yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTipRun {
    pub batch: Option<u32>,
    pub run: String,
    pub revision: String,
    pub started_at: u64,
    pub status_errors: u32,
    pub retry_at: u64,
    pub ordered_files: Option<Vec<String>>,
}

/// The latest started target run per batch with no `tip_validation_complete` or
/// `tip_validation_unknown` after it.
pub fn pending_tip_runs(lines: &[JournalLine]) -> Vec<PendingTipRun> {
    let mut open = BTreeMap::new();
    let mut retries = HashMap::new();
    for line in lines {
        if line.kind == "tip_status_retry" {
            if let Some(run) = line.detail["run"].as_str() {
                let errors = line.detail["errors"]
                    .as_u64()
                    .unwrap_or(0)
                    .min(u64::from(u32::MAX));
                let retry_at = line.detail["retry_at"].as_u64().unwrap_or(0);
                retries.insert(run, (errors as u32, retry_at));
            }
            continue;
        }
        let batch = line.detail["batch"]
            .as_u64()
            .and_then(|id| u32::try_from(id).ok());
        let revision = line.detail["revision"].as_str().unwrap_or_default();
        let key = match (line.kind.as_str(), batch) {
            ("target_health_started" | "target_health_complete", None) => (None, revision),
            (_, Some(id)) => (Some(id), ""),
            _ => continue,
        };
        match line.kind.as_str() {
            "tip_run_started"
            | "tip_run_joined"
            | "target_health_started"
            | "ordered_tip_run_started" => {
                let text = |k: &str| {
                    line.detail
                        .get(k)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                open.insert(
                    key,
                    PendingTipRun {
                        batch,
                        run: text("run"),
                        revision: text("revision"),
                        started_at: line
                            .detail
                            .get("started_at")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0),
                        status_errors: 0,
                        retry_at: 0,
                        ordered_files: serde_json::from_value(line.detail["ordered_files"].clone())
                            .ok(),
                    },
                );
            }
            "tip_validation_complete"
            | "tip_validation_unknown"
            | "target_health_complete"
            | "ordered_tip_validation_complete" => {
                open.remove(&key);
            }
            _ => {}
        }
    }
    open.into_values()
        .map(|mut pending| {
            if let Some(&(errors, retry_at)) = retries.get(pending.run.as_str()) {
                pending.status_errors = errors;
                pending.retry_at = retry_at;
            }
            pending
        })
        .collect()
}

pub(crate) const TARGET_HEALTH_STARTED: &str = "target_health_started";
pub(crate) const TARGET_HEALTH_COMPLETE: &str = "target_health_complete";
pub(crate) const TARGET_HEALTH_DISPATCH_FAILED: &str = "target_health_dispatch_failed";
pub(crate) const FAST_TARGET_RECHECKS: usize = 5;
const MIN_SLOW_TARGET_RECHECK_SECS: u64 = 60 * 60;

pub(crate) fn target_recheck_interval(interval: u64, attempts: usize) -> u64 {
    if attempts < FAST_TARGET_RECHECKS {
        interval
    } else {
        interval.saturating_mul(4).max(MIN_SLOW_TARGET_RECHECK_SECS)
    }
}

pub(crate) fn last_target_health(lines: &[JournalLine], revision: &str) -> Option<bool> {
    lines
        .iter()
        .rev()
        .find(|line| {
            line.kind == TARGET_HEALTH_COMPLETE
                && line.detail["revision"].as_str() == Some(revision)
        })
        .and_then(|line| line.detail["passed"].as_bool())
}

pub(crate) fn target_recheck_attempts(lines: &[JournalLine], revision: &str) -> usize {
    lines
        .iter()
        .rev()
        .filter(|line| line.detail["revision"].as_str() == Some(revision))
        .take_while(|line| {
            line.kind != TARGET_HEALTH_COMPLETE || line.detail["passed"].as_bool() != Some(true)
        })
        .filter(|line| {
            matches!(
                line.kind.as_str(),
                TARGET_HEALTH_STARTED | TARGET_HEALTH_DISPATCH_FAILED
            ) && line.detail["scheduled"].as_bool() == Some(true)
        })
        .count()
}

pub const TARGET_RECHECK: &str = "target_recheck";

/// Held PRs are due for another try once `interval` seconds passed since the latest target
/// run started or the latest recheck.
pub fn recheck_due(lines: &[JournalLine], now: u64, interval: u64) -> bool {
    let last = lines
        .iter()
        .filter_map(|l| match l.kind.as_str() {
            "tip_run_started" | TARGET_HEALTH_STARTED => {
                l.detail.get("started_at").and_then(|v| v.as_u64())
            }
            TARGET_HEALTH_COMPLETE => l.detail.get("at").and_then(|v| v.as_u64()),
            TARGET_RECHECK => l.detail.get("at").and_then(|v| v.as_u64()),
            _ => None,
        })
        .max();
    last.is_none_or(|t| now.saturating_sub(t) >= interval)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(tests: &[&str]) -> RunResult {
        RunResult::Failed(tests.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn latest_runs_on_the_same_target_revision_win() {
        let lines = vec![
            isolating_run_line(1, "old", &failed(&["t::a"])),
            isolating_run_line(1, "tip", &failed(&["t::a"])),
            isolating_run_line(2, "tip", &RunResult::Passed),
            isolating_run_line(3, "tip", &failed(&["t::a"])),
            target_run_line("old", &failed(&["t::a"])),
            target_run_line("tip", &RunResult::Passed),
        ];
        let ev = evidence_from_journal(&lines, &[1, 2], "tip");
        assert_eq!(
            ev.solo_on_tip_failed.get(&1),
            Some(&vec!["t::a".to_string()])
        );
        assert_eq!(ev.solo_on_tip_failed.get(&2), Some(&vec![]));
        assert!(!ev.solo_on_tip_failed.contains_key(&3));
        assert_eq!(ev.target, TargetResult::Passed);
    }

    #[test]
    fn stale_or_empty_runs_prove_nothing() {
        assert_eq!(RunResult::from_failed_tests(false, &[]), None);
        let lines = vec![target_run_line("old", &RunResult::Passed)];
        assert_eq!(
            evidence_from_journal(&lines, &[1], "tip").target,
            TargetResult::Unknown
        );
    }

    #[test]
    fn only_batches_still_deferred_are_listed() {
        let j = |kind: &str, d: serde_json::Value| JournalLine {
            kind: kind.into(),
            detail: d,
        };
        let lines = vec![
            j(
                "failure_observed",
                serde_json::json!({"batch": 1, "batch_failed": ["t::a"]}),
            ),
            j(
                "batch_outcome_decision",
                serde_json::json!({"batch": 1, "reject": [], "land": [], "retry": false}),
            ),
            j(
                "failure_observed",
                serde_json::json!({"batch": 2, "batch_failed": ["t::b"]}),
            ),
            j(
                "batch_outcome_decision",
                serde_json::json!({"batch": 2, "reject": [], "land": [], "retry": false}),
            ),
            j(
                "batch_outcome_decision",
                serde_json::json!({"batch": 2, "reject": [7], "land": [], "retry": false}),
            ),
            j(
                "failure_observed",
                serde_json::json!({"batch": 3, "batch_failed": ["t::c"]}),
            ),
            j(
                "batch_outcome_decision",
                serde_json::json!({"batch": 3, "reject": [], "land": [], "retry": true}),
            ),
        ];
        let got = deferred_failed_batches(&lines);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, BatchId(1));
        assert_eq!(got[0].1.batch_failed, vec!["t::a".to_string()]);
    }

    #[test]
    fn defer_then_isolating_and_target_runs_lead_to_a_decision() {
        use coalesce_blame::{
            analyses_from_blame, decide_with_replay_rules, BatchBlameCase, BlameResult,
        };
        let failed_test = "tests/a.py::t".to_string();
        let mut journal = vec![
            JournalLine {
                kind: "failure_observed".into(),
                detail: serde_json::json!({"batch": 1, "batch_failed": [failed_test]}),
            },
            JournalLine {
                kind: "batch_outcome_decision".into(),
                detail: serde_json::json!({"batch": 1, "reject": [], "land": [], "retry": false}),
            },
        ];
        let decide = |journal: &[JournalLine]| {
            let (_, observed) = deferred_failed_batches(journal).pop().expect("deferred");
            let mut case = BatchBlameCase {
                id: "live".into(),
                language: "python".into(),
                summary: String::new(),
                arming_order: vec![1, 2],
                prs: vec![],
                observed: ObservedFailures {
                    batch_failed: observed.batch_failed,
                    ..Default::default()
                },
                materialize: Default::default(),
                base_fixture_files: Default::default(),
                file_changes: Default::default(),
            };
            apply_evidence(
                &evidence_from_journal(journal, &[1, 2], "tip"),
                &mut case.observed,
            );
            let blamed = vec![BlameResult {
                failure: failed_test.clone(),
                implicated_prs: vec![1, 2],
                eliminated_prs: vec![],
                rank_details: vec![],
            }];
            decide_with_replay_rules(&case, &analyses_from_blame(&case, &blamed), &blamed)
        };
        let before = decide(&journal);
        assert!(before.reject.is_empty() && before.land.is_empty());

        journal.push(isolating_run_line(1, "tip", &RunResult::Passed));
        journal.push(isolating_run_line(2, "tip", &failed(&["tests/a.py::t"])));
        let solo_only = decide(&journal);
        assert!(
            solo_only.reject.is_empty(),
            "target still unknown: {solo_only:?}"
        );

        journal.push(target_run_line("tip", &RunResult::Passed));
        let after = decide(&journal);
        assert_eq!(after.reject, vec![2]);
        assert_eq!(after.land, vec![1]);
    }

    #[test]
    fn a_target_run_stays_pending_until_its_result_is_journaled() {
        let j = |kind: &str, d: serde_json::Value| JournalLine {
            kind: kind.into(),
            detail: d,
        };
        let lines = vec![
            j(
                "tip_run_started",
                serde_json::json!({"batch": 3, "run": "r1", "revision": "t", "started_at": 100}),
            ),
            j(
                "tip_validation_deferred",
                serde_json::json!({"batch": 3, "run": "r1"}),
            ),
            j(
                "tip_run_started",
                serde_json::json!({"batch": 4, "run": "r2", "revision": "t", "started_at": 120}),
            ),
            j(
                "tip_validation_complete",
                serde_json::json!({"batch": 4, "run": "r2"}),
            ),
        ];
        let pending = pending_tip_runs(&lines);
        assert_eq!(pending.len(), 1);
        assert_eq!(
            (
                pending[0].batch,
                pending[0].run.as_str(),
                pending[0].started_at
            ),
            (Some(3), "r1", 100)
        );
    }

    #[test]
    fn scheduled_target_checks_are_counted_per_revision_until_a_pass() {
        let mut lines: Vec<_> = (0..FAST_TARGET_RECHECKS)
            .map(|attempt| JournalLine {
                kind: if attempt == 0 {
                    TARGET_HEALTH_DISPATCH_FAILED
                } else {
                    TARGET_HEALTH_STARTED
                }
                .into(),
                detail: serde_json::json!({"revision": "tip", "scheduled": true}),
            })
            .collect();
        assert_eq!(target_recheck_attempts(&lines, "tip"), FAST_TARGET_RECHECKS);
        assert_eq!(target_recheck_attempts(&lines, "new-tip"), 0);
        lines.push(JournalLine {
            kind: TARGET_HEALTH_COMPLETE.into(),
            detail: serde_json::json!({"revision": "tip", "passed": true, "at": 100}),
        });
        assert_eq!(target_recheck_attempts(&lines, "tip"), 0);
        let interval = crate::run_loop::DEFAULT_TARGET_RECHECK_SECS;
        assert_eq!(interval, 15 * 60);
        assert!(!recheck_due(&lines, 100 + interval - 1, interval));
        assert!(recheck_due(&lines, 100 + interval, interval));
    }

    #[test]
    fn an_unresolved_target_slows_down_after_five_rechecks_and_stays_scheduled() {
        let interval = crate::run_loop::DEFAULT_TARGET_RECHECK_SECS;
        assert_eq!(target_recheck_interval(interval, 4), 15 * 60);
        let slow = target_recheck_interval(interval, 5);
        assert_eq!(slow, 60 * 60);
        assert_eq!(target_recheck_interval(interval, 6), slow);
        assert_eq!(target_recheck_interval(30 * 60, 5), 2 * 60 * 60);
        let lines = [JournalLine {
            kind: TARGET_HEALTH_COMPLETE.into(),
            detail: serde_json::json!({"revision": "tip", "passed": null, "at": 100}),
        }];
        assert!(!recheck_due(&lines, 100 + slow - 1, slow));
        assert!(recheck_due(&lines, 100 + slow, slow));
    }

    #[test]
    fn recheck_waits_for_the_interval_after_the_last_target_run() {
        let j = |kind: &str, d: serde_json::Value| JournalLine {
            kind: kind.into(),
            detail: d,
        };
        let lines = vec![j(
            "tip_run_started",
            serde_json::json!({"batch": 1, "started_at": 1000}),
        )];
        assert!(!recheck_due(&lines, 1500, 900));
        assert!(recheck_due(&lines, 1900, 900));
        let mut later = lines.clone();
        later.push(j(TARGET_RECHECK, serde_json::json!({"at": 1900})));
        assert!(!recheck_due(&later, 2000, 900));
    }

    #[test]
    fn apply_fills_unknown_target_and_solo_runs() {
        let ev = IsolationEvidence {
            solo_on_tip_failed: HashMap::from([(5, vec!["t::a".into()])]),
            target: TargetResult::Failed,
            target_failed: vec!["t::b".into()],
        };
        let mut observed = ObservedFailures::default();
        apply_evidence(&ev, &mut observed);
        assert_eq!(observed.target, TargetResult::Failed);
        assert_eq!(observed.develop_failed, vec!["t::b".to_string()]);
        assert!(observed.solo_on_tip_failed.contains_key(&5));
    }
}
