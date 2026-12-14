//! Turn blame [`BatchOutcomeDecision`] into [`EngineEvent`]s (shadow-run operator path).

use crate::state_store::JournalLine;
use coalesce_blame::BatchOutcomeDecision;
use coalesce_engine::{BatchId, CiFailureKind, EngineEvent, EngineSnapshot, PullRequestId};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDecision {
    pub journal_index: usize,
    pub batch: BatchId,
    pub decision: BatchOutcomeDecision,
}

/// Events the host should replay after blame decides reject / flake retry.
pub fn engine_events_from_decision(
    batch: BatchId,
    decision: &BatchOutcomeDecision,
    snapshot: &EngineSnapshot,
) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    for pr in &decision.reject {
        events.push(EngineEvent::Dequeue {
            pr: PullRequestId(*pr),
            reason: format!("batch {} blame rejected pull request", batch.0),
        });
    }
    if decision.retry && decision.reject.is_empty() {
        let batch_row = snapshot.batches.iter().find(|b| b.id == batch);
        let failed = batch_row
            .is_some_and(|b| matches!(b.status, coalesce_engine::BatchStatus::Failed { .. }));
        let still_testing = batch_row
            .is_some_and(|b| matches!(b.status, coalesce_engine::BatchStatus::Testing { .. }));
        if failed {
            events.push(EngineEvent::BatchFlakeRetry { batch });
        } else if still_testing {
            events.push(EngineEvent::BatchCiFailed {
                batch,
                reason: "blame classified flake; operator retry".into(),
                kind: CiFailureKind::Transient,
                culprit_belief: None,
                failure_evidence: None,
            });
        }
    }
    events
}

/// Decisions journaled as `batch_outcome_decision` not yet followed by `decision_applied`.
/// The latest `batch_outcome_decision` per batch, unless a `decision_applied` already covers
/// it. A later decision for the same batch (after an isolating or target run) stays pending,
/// except a retry: a batch is retried at most once, so a flake cannot start runs forever.
pub fn pending_decisions_from_journal(lines: &[JournalLine]) -> Vec<PendingDecision> {
    let mut applied_through: std::collections::HashMap<u32, usize> =
        std::collections::HashMap::new();
    let mut retried: HashSet<u32> = HashSet::new();
    for (at, line) in lines.iter().enumerate() {
        if line.kind != "decision_applied" {
            continue;
        }
        let Some(batch) = line.detail.get("batch").and_then(|v| v.as_u64()) else {
            continue;
        };
        // Older journals omit `journal_index`: the marker covers everything before it.
        let index = line
            .detail
            .get("journal_index")
            .and_then(|v| v.as_u64())
            .map_or(at, |i| i as usize);
        let slot = applied_through.entry(batch as u32).or_insert(0);
        *slot = (*slot).max(index);
        if line.detail.get("retry").and_then(|v| v.as_bool()) == Some(true) {
            retried.insert(batch as u32);
        }
    }

    let mut latest: std::collections::HashMap<u32, PendingDecision> =
        std::collections::HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        if line.kind != "batch_outcome_decision" {
            continue;
        }
        let Some(batch) = line.detail.get("batch").and_then(|v| v.as_u64()) else {
            continue;
        };
        let batch = BatchId(batch as u32);
        let decision = BatchOutcomeDecision {
            reject: json_u64_vec(line.detail.get("reject")),
            land: json_u64_vec(line.detail.get("land")),
            retry: line
                .detail
                .get("retry")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        };
        latest.insert(
            batch.0,
            PendingDecision {
                journal_index: i,
                batch,
                decision,
            },
        );
    }
    latest
        .into_values()
        .filter(|p| {
            applied_through
                .get(&p.batch.0)
                .is_none_or(|&done| p.journal_index > done)
        })
        .filter(|p| !(p.decision.retry && retried.contains(&p.batch.0)))
        .collect()
}

/// A decision still has something to act on: its batch exists and has not passed.
pub fn decision_still_applies(snapshot: &EngineSnapshot, batch: BatchId) -> bool {
    snapshot
        .batches
        .iter()
        .find(|b| b.id == batch)
        .is_some_and(|b| {
            let interaction = snapshot
                .bisect
                .session
                .as_ref()
                .filter(|session| session.interaction.is_some());
            !matches!(b.status, coalesce_engine::BatchStatus::Passed { .. })
                && !b.pull_requests.iter().any(|pr| {
                    snapshot.flake_held.contains(pr)
                        || snapshot.interaction_held.contains(pr)
                        || snapshot.order_held.contains(pr)
                        || interaction.is_some_and(|session| session.original_prs.contains(pr))
                })
        })
}

fn json_u64_vec(value: Option<&serde_json::Value>) -> Vec<u64> {
    value
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64()).collect::<Vec<_>>())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: &str, detail: serde_json::Value) -> JournalLine {
        JournalLine {
            kind: kind.into(),
            detail,
        }
    }

    #[test]
    fn a_batch_is_retried_at_most_once() {
        let lines = vec![
            line(
                "batch_outcome_decision",
                serde_json::json!({"batch": 4, "reject": [], "land": [], "retry": true}),
            ),
            line(
                "decision_applied",
                serde_json::json!({"batch": 4, "journal_index": 0, "retry": true}),
            ),
            line(
                "batch_outcome_decision",
                serde_json::json!({"batch": 4, "reject": [], "land": [], "retry": true}),
            ),
        ];
        assert!(pending_decisions_from_journal(&lines).is_empty());
        let mut later = lines.clone();
        later.push(line(
            "batch_outcome_decision",
            serde_json::json!({"batch": 4, "reject": [9], "land": [], "retry": false}),
        ));
        assert_eq!(
            pending_decisions_from_journal(&later)[0].decision.reject,
            vec![9]
        );
    }

    #[test]
    fn later_decision_after_applied_defer_is_pending() {
        let lines = vec![
            line(
                "batch_outcome_decision",
                serde_json::json!({"batch": 4, "reject": [], "land": []}),
            ),
            line(
                "decision_applied",
                serde_json::json!({"batch": 4, "journal_index": 0}),
            ),
            line(
                "batch_outcome_decision",
                serde_json::json!({"batch": 4, "reject": [9], "land": []}),
            ),
        ];
        let pending = pending_decisions_from_journal(&lines);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].decision.reject, vec![9]);
        let mut done = lines.clone();
        done.push(line(
            "decision_applied",
            serde_json::json!({"batch": 4, "journal_index": 2}),
        ));
        assert!(pending_decisions_from_journal(&done).is_empty());
    }

    #[test]
    fn rejects_become_dequeue_events() {
        let d = BatchOutcomeDecision {
            reject: vec![102],
            land: vec![101],
            retry: false,
        };
        let snap = coalesce_engine::Engine::new(coalesce_engine::EngineConfig::default())
            .snapshot()
            .clone();
        let ev = engine_events_from_decision(BatchId(0), &d, &snap);
        assert_eq!(ev.len(), 1);
        assert!(matches!(
            ev[0],
            EngineEvent::Dequeue { pr, .. } if pr.0 == 102
        ));
    }

    #[test]
    fn flake_retry_emits_transient_failure_while_testing() {
        let mut engine = coalesce_engine::Engine::new(coalesce_engine::EngineConfig::default());
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(1),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: coalesce_engine::Revision("r".into()),
            })
            .unwrap();
        let d = BatchOutcomeDecision {
            reject: vec![],
            land: vec![1],
            retry: true,
        };
        let ev = engine_events_from_decision(BatchId(0), &d, engine.snapshot());
        assert_eq!(ev.len(), 1);
        assert!(matches!(
            ev[0],
            EngineEvent::BatchCiFailed {
                kind: CiFailureKind::Transient,
                ..
            }
        ));
    }

    #[test]
    fn pending_uses_latest_decision_per_batch() {
        let lines = vec![
            JournalLine {
                kind: "batch_outcome_decision".into(),
                detail: serde_json::json!({ "batch": 1, "reject": [9], "land": [], "retry": false }),
            },
            JournalLine {
                kind: "batch_outcome_decision".into(),
                detail: serde_json::json!({ "batch": 1, "reject": [4], "land": [], "retry": false }),
            },
        ];
        let pending = pending_decisions_from_journal(&lines);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].decision.reject, vec![4]);
    }

    #[test]
    fn pending_skips_applied_batch() {
        let lines = vec![
            JournalLine {
                kind: "batch_outcome_decision".into(),
                detail: serde_json::json!({ "batch": 1, "reject": [9], "land": [], "retry": false }),
            },
            JournalLine {
                kind: "decision_applied".into(),
                detail: serde_json::json!({ "batch": 1 }),
            },
            JournalLine {
                kind: "batch_outcome_decision".into(),
                detail: serde_json::json!({ "batch": 2, "reject": [3], "land": [], "retry": false }),
            },
        ];
        let pending = pending_decisions_from_journal(&lines);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].batch.0, 2);
    }
}
