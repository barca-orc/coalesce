//! Turn blame [`BatchOutcomeDecision`] into [`EngineEvent`]s (shadow-run operator path).

use coalesce_blame::BatchOutcomeDecision;
use coalesce_engine::{BatchId, EngineEvent, PullRequestId};
use crate::state_store::JournalLine;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDecision {
    pub journal_index: usize,
    pub batch: BatchId,
    pub decision: BatchOutcomeDecision,
}

/// Events the host should replay after blame decides reject (and optional retry hint).
pub fn engine_events_from_decision(
    batch: BatchId,
    decision: &BatchOutcomeDecision,
) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    for pr in &decision.reject {
        events.push(EngineEvent::Dequeue {
            pr: PullRequestId(*pr),
            reason: format!("batch {} blame rejected pull request", batch.0),
        });
    }
    events
}

/// Decisions journaled as `batch_outcome_decision` not yet followed by `decision_applied`.
pub fn pending_decisions_from_journal(lines: &[JournalLine]) -> Vec<PendingDecision> {
    let mut applied_batches: HashSet<u32> = HashSet::new();
    for line in lines {
        if line.kind == "decision_applied" {
            if let Some(batch) = line.detail.get("batch").and_then(|v| v.as_u64()) {
                applied_batches.insert(batch as u32);
            }
        }
    }

    let mut pending = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.kind != "batch_outcome_decision" {
            continue;
        }
        let Some(batch) = line.detail.get("batch").and_then(|v| v.as_u64()) else {
            continue;
        };
        let batch = BatchId(batch as u32);
        if applied_batches.contains(&batch.0) {
            continue;
        }
        let decision = BatchOutcomeDecision {
            reject: json_u64_vec(line.detail.get("reject")),
            land: json_u64_vec(line.detail.get("land")),
            retry: line
                .detail
                .get("retry")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        };
        pending.push(PendingDecision {
            journal_index: i,
            batch,
            decision,
        });
    }
    pending
}

fn json_u64_vec(value: Option<&serde_json::Value>) -> Vec<u64> {
    value
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_u64())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_become_dequeue_events() {
        let d = BatchOutcomeDecision {
            reject: vec![102],
            land: vec![101],
            retry: false,
        };
        let ev = engine_events_from_decision(BatchId(0), &d);
        assert_eq!(ev.len(), 1);
        assert!(matches!(
            ev[0],
            EngineEvent::Dequeue { pr, .. } if pr.0 == 102
        ));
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