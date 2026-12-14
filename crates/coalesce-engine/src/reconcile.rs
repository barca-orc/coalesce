//! Host ↔ engine alignment: derive [`EngineEvent`]s from observable host state (shadow-run #4).
//!
//! Pure planning only — adapters replay `ReconcilePlan::events` through [`Engine::step`].

use crate::ids::{BatchId, PullRequestId, Revision};
use crate::machine::CiFailureKind;
use crate::queue::{BatchStatus, QueueItemStatus};
use crate::state::EngineSnapshot;
use crate::EngineEvent;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What the host observes outside the engine (CI branches, merge queue UI, VCS tip).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostReconcileView {
    pub branch_tip: Revision,
    #[serde(default)]
    pub armed_pull_requests: Vec<HostArmedPullRequest>,
    #[serde(default)]
    pub batch_runs: Vec<HostBatchRun>,
    /// PRs already on the target branch (merge applied by host).
    #[serde(default)]
    pub merged_pull_requests: Vec<PullRequestId>,
    /// Tests failing on the target branch tip's latest Depot suite (exact ref + SHA).
    #[serde(default)]
    pub tip_failed_tests: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostArmedPullRequest {
    pub pr: PullRequestId,
    #[serde(default)]
    pub priority: u32,
    #[serde(default)]
    pub lane: String,
    #[serde(default)]
    pub integration_deferred: bool,
    #[serde(default = "default_true")]
    pub prerequisites_met: bool,
    #[serde(default)]
    pub depends_on: Vec<PullRequestId>,
    #[serde(default)]
    pub arm_generation: u32,
}

fn default_true() -> bool {
    true
}

/// Suite outcome for a speculative batch branch (Depot / GitHub checks).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostSuiteState {
    #[default]
    #[serde(rename = "pending")]
    Pending,
    #[serde(rename = "passed")]
    Passed,
    #[serde(rename = "failed")]
    Failed {
        reason: String,
        #[serde(default)]
        kind: CiFailureKind,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostBatchRun {
    pub batch: BatchId,
    #[serde(default)]
    pub pull_requests: Vec<PullRequestId>,
    #[serde(default)]
    pub revision: Option<Revision>,
    #[serde(default)]
    pub suite: HostSuiteState,
    /// Depot `runId` when the host polled CI for this batch (shadow sync).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depot_run_id: Option<String>,
    /// PR list came from the observed queue branch (not coalesce batch membership).
    #[serde(default)]
    pub observe_external_prs: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReconcilePlan {
    pub events: Vec<EngineEvent>,
}

/// Build events to apply so engine state catches up to `host`.
///
/// With `snapshot: None`, starts from an empty engine (enqueue armed PRs, then batch/tip facts).
/// With a stale snapshot, emits missing merge acks, CI outcomes, and revision ready events.
pub fn reconcile_to_events(
    snapshot: Option<&EngineSnapshot>,
    host: &HostReconcileView,
) -> ReconcilePlan {
    let mut events = Vec::new();
    let cycles = host_dependency_cycles(snapshot, host);
    let cycle_members: BTreeSet<_> = cycles.iter().flatten().copied().collect();
    let updated_dependencies: Vec<_> = host
        .armed_pull_requests
        .iter()
        .filter(|armed| {
            snapshot.is_some_and(|snap| {
                snap.queue.iter().any(|item| {
                    item.pr == armed.pr
                        && item.depends_on != armed.depends_on
                        && !matches!(
                            item.status,
                            QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                        )
                })
            })
        })
        .map(|armed| (armed.pr, armed.depends_on.clone()))
        .collect();
    if !cycles.is_empty()
        || !updated_dependencies.is_empty()
        || snapshot.is_some_and(|snap| !snap.dependency_cycles.is_empty())
    {
        events.push(EngineEvent::HostDependencyCycles {
            cycles,
            updated_dependencies,
        });
    }

    let tip_changed = snapshot.is_none_or(|s| s.target_head_revision != host.branch_tip);
    if tip_changed {
        events.push(EngineEvent::TargetBranchAdvanced {
            revision: host.branch_tip.clone(),
            force: false,
        });
    }

    let host_tip_red = !host.tip_failed_tests.is_empty();
    let snap_tip_red = snapshot.map(|s| s.target_branch_red).unwrap_or(false);
    if host_tip_red != snap_tip_red {
        events.push(EngineEvent::TargetBranchHealth { red: host_tip_red });
    }

    let queue_prs = snapshot.map(queue_pr_set).unwrap_or_default();

    for armed in &host.armed_pull_requests {
        if !queue_prs.contains(&armed.pr) && !cycle_members.contains(&armed.pr) {
            events.push(EngineEvent::Enqueue {
                pr: armed.pr,
                priority: armed.priority,
                integration_deferred: armed.integration_deferred,
                prerequisites_met: armed.prerequisites_met,
                depends_on: armed.depends_on.clone(),
                lane: armed.lane.clone(),
                arm_generation: armed.arm_generation,
                max_batch_size_override: None,
            });
        }
    }

    let merged: std::collections::BTreeSet<PullRequestId> =
        host.merged_pull_requests.iter().copied().collect();

    if let Some(snap) = snapshot {
        for pr in &snap.land_merge_pending {
            if merged.contains(pr) {
                events.push(EngineEvent::MergeSucceeded { pr: *pr });
            }
        }
        for item in &snap.queue {
            if merged.contains(&item.pr)
                && !matches!(item.status, QueueItemStatus::Merged)
                && !snap.land_merge_pending.contains(&item.pr)
            {
                events.push(EngineEvent::MergeSucceeded { pr: item.pr });
            }
        }
    }

    for run in &host.batch_runs {
        let Some(snap) = snapshot else {
            push_batch_facts(&mut events, run);
            continue;
        };
        let Some(batch) = snap.batches.iter().find(|b| b.id == run.batch) else {
            continue;
        };
        if !run.pull_requests.is_empty() {
            use std::collections::BTreeSet;
            let run_set: BTreeSet<_> = run.pull_requests.iter().collect();
            let batch_set: BTreeSet<_> = batch.pull_requests.iter().collect();
            let ok = if run.observe_external_prs {
                !run_set.is_disjoint(&batch_set)
            } else {
                run_set == batch_set
            };
            if !ok {
                continue;
            }
        }
        if let Some(rev) = &run.revision {
            let needs_revision = match &batch.status {
                BatchStatus::Forming => true,
                BatchStatus::Testing { revision } => revision != rev,
                _ => false,
            };
            if needs_revision {
                events.push(EngineEvent::BatchRevisionReady {
                    batch: run.batch,
                    revision: rev.clone(),
                });
            }
        }
        match (&batch.status, &run.suite) {
            (BatchStatus::Testing { .. }, HostSuiteState::Passed) => {
                events.push(EngineEvent::BatchCiPassed { batch: run.batch });
            }
            (BatchStatus::Testing { .. }, HostSuiteState::Failed { reason, kind }) => {
                events.push(EngineEvent::BatchCiFailed {
                    batch: run.batch,
                    reason: reason.clone(),
                    kind: *kind,
                    culprit_belief: None,
                    failure_evidence: None,
                });
            }
            _ => {}
        }
    }

    ReconcilePlan { events }
}

fn host_dependency_cycles(
    snapshot: Option<&EngineSnapshot>,
    host: &HostReconcileView,
) -> Vec<Vec<PullRequestId>> {
    let merged: BTreeSet<_> = host.merged_pull_requests.iter().copied().collect();
    let mut graph: BTreeMap<_, _> = host
        .armed_pull_requests
        .iter()
        .filter(|item| !merged.contains(&item.pr))
        .map(|item| (item.pr, item.depends_on.as_slice()))
        .collect();
    if let Some(snapshot) = snapshot {
        for item in &snapshot.queue {
            if !merged.contains(&item.pr)
                && !matches!(
                    item.status,
                    QueueItemStatus::Merged | QueueItemStatus::Evicted { .. }
                )
            {
                graph.entry(item.pr).or_insert(&item.depends_on);
            }
        }
    }
    let mut incoming: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (&pr, deps) in &graph {
        for dep in deps.iter().filter(|dep| graph.contains_key(dep)) {
            incoming.entry(*dep).or_default().push(pr);
        }
    }
    fn reachable(
        start: PullRequestId,
        mut edges: impl FnMut(PullRequestId) -> Vec<PullRequestId>,
    ) -> BTreeSet<PullRequestId> {
        let mut pending = edges(start);
        let mut visited = BTreeSet::new();
        while let Some(pr) = pending.pop() {
            if visited.insert(pr) {
                pending.extend(edges(pr));
            }
        }
        visited
    }
    let mut found = BTreeSet::new();
    let mut cycles = Vec::new();
    for &pr in graph.keys() {
        if found.contains(&pr) {
            continue;
        }
        let forward = reachable(pr, |id| {
            graph.get(&id).map_or_else(Vec::new, |deps| deps.to_vec())
        });
        if forward.contains(&pr) {
            let reverse = reachable(pr, |id| incoming.get(&id).cloned().unwrap_or_default());
            let group: Vec<_> = forward.intersection(&reverse).copied().collect();
            found.extend(group.iter().copied());
            cycles.push(group);
        }
    }
    cycles
}

fn push_batch_facts(events: &mut Vec<EngineEvent>, run: &HostBatchRun) {
    if let Some(rev) = &run.revision {
        events.push(EngineEvent::BatchRevisionReady {
            batch: run.batch,
            revision: rev.clone(),
        });
    }
    match &run.suite {
        HostSuiteState::Passed => {
            events.push(EngineEvent::BatchCiPassed { batch: run.batch });
        }
        HostSuiteState::Failed { reason, kind } => {
            events.push(EngineEvent::BatchCiFailed {
                batch: run.batch,
                reason: reason.clone(),
                kind: *kind,
                culprit_belief: None,
                failure_evidence: None,
            });
        }
        HostSuiteState::Pending => {}
    }
}

fn queue_pr_set(snap: &EngineSnapshot) -> std::collections::BTreeSet<PullRequestId> {
    snap.queue.iter().map(|q| q.pr).collect()
}

/// Replay a plan on a fresh or restored engine and return the resulting snapshot.
pub fn apply_reconcile_plan(
    engine: &mut crate::Engine,
    plan: &ReconcilePlan,
) -> Result<(), crate::EngineError> {
    for event in &plan.events {
        engine.step(event.clone())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::EngineConfig;

    fn enqueue(pr: u64, engine: &mut Engine) {
        engine
            .step(EngineEvent::Enqueue {
                pr: PullRequestId(pr),
                priority: 0,
                integration_deferred: false,
                prerequisites_met: true,
                depends_on: vec![],
                lane: String::new(),
                arm_generation: 0,
                max_batch_size_override: None,
            })
            .unwrap();
    }

    #[test]
    fn tip_failed_tests_syncs_target_branch_health() {
        let host = HostReconcileView {
            branch_tip: Revision("tip".into()),
            armed_pull_requests: vec![],
            batch_runs: vec![],
            merged_pull_requests: vec![],
            tip_failed_tests: vec!["tests/test_tax.py::test_with_tax".into()],
        };
        let plan = reconcile_to_events(None, &host);
        assert!(plan
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::TargetBranchHealth { red: true })));
        let mut engine = Engine::new(EngineConfig::default());
        apply_reconcile_plan(&mut engine, &plan).unwrap();
        let snap = engine.snapshot();
        let green = HostReconcileView {
            tip_failed_tests: vec![],
            ..host.clone()
        };
        let plan2 = reconcile_to_events(Some(snap), &green);
        assert!(plan2
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::TargetBranchHealth { red: false })));
    }

    #[test]
    fn host_cycles_hold_only_the_cycle_and_notify_once() {
        use crate::EngineCommand;

        let armed = |pr, depends_on: Vec<u64>| HostArmedPullRequest {
            pr: PullRequestId(pr),
            priority: 0,
            lane: String::new(),
            integration_deferred: false,
            prerequisites_met: true,
            depends_on: depends_on.into_iter().map(PullRequestId).collect(),
            arm_generation: 0,
        };
        let mut host = HostReconcileView {
            branch_tip: Revision("tip".into()),
            armed_pull_requests: vec![armed(1, vec![2]), armed(2, vec![1]), armed(3, vec![])],
            batch_runs: vec![],
            merged_pull_requests: vec![],
            tip_failed_tests: vec![],
        };
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        let mut commands = vec![];
        for _ in 0..2 {
            let plan = reconcile_to_events(Some(engine.snapshot()), &host);
            for event in plan.events {
                commands.extend(engine.step(event).unwrap().commands);
            }
        }
        assert_eq!(
            engine.snapshot().dependency_cycles,
            [vec![PullRequestId(1), PullRequestId(2)]]
        );
        assert_eq!(
            commands
                .iter()
                .filter(|cmd| matches!(cmd, EngineCommand::NotifyUser { .. }))
                .count(),
            1
        );
        assert!(commands.iter().any(|cmd| matches!(cmd,
            EngineCommand::StartBatch { pull_requests, .. } if pull_requests == &[PullRequestId(3)]
        )));
        let batch = engine.snapshot().batches[0].id;
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch,
                revision: Revision("healthy".into()),
            })
            .unwrap();
        let passed = engine.step(EngineEvent::BatchCiPassed { batch }).unwrap();
        assert!(passed
            .commands
            .iter()
            .any(|cmd| matches!(cmd, EngineCommand::LandTestedRevision { .. })));

        host.armed_pull_requests[1].depends_on.clear();
        let plan = reconcile_to_events(Some(engine.snapshot()), &host);
        apply_reconcile_plan(&mut engine, &plan).unwrap();
        assert!(engine.snapshot().dependency_cycles.is_empty());
        assert!(engine
            .snapshot()
            .queue
            .iter()
            .any(|item| item.pr == PullRequestId(2)));
    }

    #[test]
    fn cold_start_enqueues_armed_prs() {
        let host = HostReconcileView {
            branch_tip: Revision("tip".into()),
            armed_pull_requests: vec![1u64, 2]
                .into_iter()
                .map(|id| HostArmedPullRequest {
                    pr: PullRequestId(id),
                    priority: 0,
                    lane: String::new(),
                    integration_deferred: false,
                    prerequisites_met: true,
                    depends_on: vec![],
                    arm_generation: 0,
                })
                .collect(),
            batch_runs: vec![],
            merged_pull_requests: vec![],
            tip_failed_tests: vec![],
        };
        let plan = reconcile_to_events(None, &host);
        assert!(plan
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::TargetBranchAdvanced { .. })));
        let enq: Vec<_> = plan
            .events
            .iter()
            .filter(|e| matches!(e, EngineEvent::Enqueue { .. }))
            .collect();
        assert_eq!(enq.len(), 2);
        let mut engine = Engine::new(EngineConfig::default());
        apply_reconcile_plan(&mut engine, &plan).unwrap();
        assert_eq!(engine.snapshot().queue.len(), 2);
        assert_eq!(
            engine.snapshot().target_head_revision,
            Revision("tip".into())
        );
    }

    #[test]
    fn stale_snapshot_merge_acks_from_host_merged() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        enqueue(1, &mut engine);
        enqueue(2, &mut engine);
        engine
            .step(EngineEvent::FormationDeadlineElapsed {
                force_partial: true,
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("b0".into()),
            })
            .unwrap();
        engine
            .step(EngineEvent::BatchCiPassed { batch: BatchId(0) })
            .unwrap();
        assert!(!engine.snapshot().land_merge_pending.is_empty());
        let snap = engine.snapshot().clone();
        let host = HostReconcileView {
            branch_tip: snap.target_head_revision.clone(),
            armed_pull_requests: vec![],
            batch_runs: vec![],
            merged_pull_requests: vec![PullRequestId(1), PullRequestId(2)],
            tip_failed_tests: vec![],
        };
        let plan = reconcile_to_events(Some(&snap), &host);
        assert!(plan.events.iter().any(|e| matches!(
            e,
            EngineEvent::MergeSucceeded { pr } if pr.0 == 1
        )));
        let mut restarted = Engine::from_snapshot(snap);
        apply_reconcile_plan(&mut restarted, &plan).unwrap();
        for pr in [1u64, 2] {
            assert!(matches!(
                restarted
                    .snapshot()
                    .queue
                    .iter()
                    .find(|q| q.pr == PullRequestId(pr))
                    .map(|q| &q.status),
                Some(QueueItemStatus::Merged)
            ));
        }
    }

    #[test]
    fn suite_passed_emits_batch_ci_passed() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 1,
            ..EngineConfig::default()
        });
        enqueue(1, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("r0".into()),
            })
            .unwrap();
        let snap = engine.snapshot().clone();
        let host = HostReconcileView {
            branch_tip: snap.target_head_revision.clone(),
            armed_pull_requests: vec![],
            batch_runs: vec![HostBatchRun {
                batch: BatchId(0),
                pull_requests: vec![PullRequestId(1)],
                revision: Some(Revision("r0".into())),
                suite: HostSuiteState::Passed,
                depot_run_id: None,
                observe_external_prs: false,
            }],
            merged_pull_requests: vec![],
            tip_failed_tests: vec![],
        };
        let plan = reconcile_to_events(Some(&snap), &host);
        assert!(plan
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::BatchCiPassed { batch } if batch.0 == 0)));
    }

    #[test]
    fn restart_mid_bisect_applies_failed_suite() {
        let mut engine = Engine::new(EngineConfig {
            max_batch_size: 2,
            ..EngineConfig::default()
        });
        enqueue(10, &mut engine);
        enqueue(11, &mut engine);
        engine
            .step(EngineEvent::BatchRevisionReady {
                batch: BatchId(0),
                revision: Revision("mid-bisect".into()),
            })
            .unwrap();
        let snap = engine.snapshot().clone();
        assert!(matches!(
            snap.batches.first().map(|b| &b.status),
            Some(BatchStatus::Testing { .. })
        ));
        let host = HostReconcileView {
            branch_tip: snap.target_head_revision.clone(),
            armed_pull_requests: vec![],
            batch_runs: vec![HostBatchRun {
                batch: BatchId(0),
                pull_requests: vec![PullRequestId(10), PullRequestId(11)],
                revision: Some(Revision("mid-bisect".into())),
                suite: HostSuiteState::Failed {
                    reason: "pytest failed".into(),
                    kind: CiFailureKind::Unknown,
                },
                depot_run_id: None,
                observe_external_prs: false,
            }],
            merged_pull_requests: vec![],
            tip_failed_tests: vec![],
        };
        let plan = reconcile_to_events(Some(&snap), &host);
        assert!(plan.events.iter().any(|e| matches!(
            e,
            EngineEvent::BatchCiFailed { batch, .. } if batch.0 == 0
        )));
        let mut restarted = Engine::from_snapshot(snap);
        apply_reconcile_plan(&mut restarted, &plan).unwrap();
        assert!(matches!(
            restarted.snapshot().batches.first().map(|b| &b.status),
            Some(BatchStatus::Failed { .. })
        ));
    }

    #[test]
    fn hand_merged_pr_while_queue_active() {
        let mut engine = Engine::new(EngineConfig::default());
        enqueue(20, &mut engine);
        enqueue(21, &mut engine);
        let snap = engine.snapshot().clone();
        let host = HostReconcileView {
            branch_tip: snap.target_head_revision.clone(),
            armed_pull_requests: vec![],
            batch_runs: vec![],
            merged_pull_requests: vec![PullRequestId(20)],
            tip_failed_tests: vec![],
        };
        let plan = reconcile_to_events(Some(&snap), &host);
        assert!(plan
            .events
            .iter()
            .any(|e| matches!(e, EngineEvent::MergeSucceeded { pr } if pr.0 == 20)));
        apply_reconcile_plan(&mut engine, &plan).unwrap();
        assert!(matches!(
            engine
                .snapshot()
                .queue
                .iter()
                .find(|q| q.pr == PullRequestId(20))
                .map(|q| &q.status),
            Some(QueueItemStatus::Merged)
        ));
    }
}
